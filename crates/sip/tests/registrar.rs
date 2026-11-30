//! Registration against an in-process mini registrar (raw UDP, digest auth with qop=auth).

use md5::{Digest, Md5};
use mecofax_sip::*;
use rsipstack::sip::{HeadersExt, SipMessage};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::timeout;

const REALM: &str = "mecofax.test";

fn md5_hex(s: &str) -> String {
    Md5::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Default)]
struct RegState {
    /// verified REGISTERs: (username, contact, expires)
    registers: Vec<(String, String, u32)>,
    auth_failures: usize,
    too_brief: usize,
}

struct Registrar {
    addr: SocketAddr,
    state: Arc<Mutex<RegState>>,
}

fn params(v: &str) -> HashMap<String, String> {
    let v = v.trim();
    let v = v.strip_prefix("Digest").unwrap_or(v);
    let mut out = HashMap::new();
    for part in v.split(',') {
        if let Some((k, val)) = part.split_once('=') {
            out.insert(
                k.trim().to_ascii_lowercase(),
                val.trim().trim_matches('"').to_string(),
            );
        }
    }
    out
}

/// `password`: expected password; `grant`: expires granted; `min_expires`: 423 below this.
async fn start_registrar(password: &'static str, grant: u32, min_expires: u32) -> Registrar {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    let state = Arc::new(Mutex::new(RegState::default()));
    let st = state.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 8192];
        let mut nonce_n = 0;
        loop {
            let (n, src) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(SipMessage::Request(req)) = SipMessage::try_from(&buf[..n]) else {
                continue;
            };
            if req.method != rsipstack::sip::Method::Register {
                continue;
            }
            let via = req.via_header().unwrap().value().replace(
                ";rport",
                &format!(";received={};rport={}", src.ip(), src.port()),
            );
            let base = format!(
                "Via: {via}\r\nFrom: {}\r\nTo: {};tag=reg1\r\nCall-ID: {}\r\nCSeq: {}\r\n",
                req.from_header().unwrap().value(),
                req.to_header().unwrap().value(),
                req.call_id_header().unwrap().value(),
                req.cseq_header().unwrap().value(),
            );
            let auth = req.authorization_header().map(|a| params(a.value()));
            let user = |p: &HashMap<String, String>| p.get("username").cloned().unwrap_or_default();
            let ok = auth.as_ref().is_some_and(|p| {
                let ha1 = md5_hex(&format!("{}:{REALM}:{password}", user(p)));
                let ha2 = md5_hex(&format!("REGISTER:{}", p["uri"]));
                let expect = md5_hex(&format!(
                    "{ha1}:{}:{}:{}:{}:{ha2}",
                    p["nonce"], p["nc"], p["cnonce"], p["qop"]
                ));
                p.get("qop").map(String::as_str) == Some("auth")
                    && p.get("realm").map(String::as_str) == Some(REALM)
                    && p["response"] == expect
            });
            let reply = if !ok {
                if auth.is_some() {
                    st.lock().unwrap().auth_failures += 1;
                }
                nonce_n += 1;
                format!(
                    "SIP/2.0 401 Unauthorized\r\n{base}WWW-Authenticate: Digest realm=\"{REALM}\", nonce=\"n{nonce_n}x\", qop=\"auth\", algorithm=MD5\r\nContent-Length: 0\r\n\r\n"
                )
            } else {
                let expires: u32 = req
                    .expires_header()
                    .and_then(|e| e.value().trim().parse().ok())
                    .unwrap_or(3600);
                let contact = req.contact_header().unwrap().value().to_string();
                if expires != 0 && expires < min_expires {
                    st.lock().unwrap().too_brief += 1;
                    format!(
                        "SIP/2.0 423 Interval Too Brief\r\n{base}Min-Expires: {min_expires}\r\nContent-Length: 0\r\n\r\n"
                    )
                } else {
                    let g = if expires == 0 {
                        0
                    } else {
                        grant.max(min_expires)
                    };
                    st.lock().unwrap().registers.push((
                        user(auth.as_ref().unwrap()),
                        contact.clone(),
                        expires,
                    ));
                    format!(
                        "SIP/2.0 200 OK\r\n{base}Contact: {contact};expires={g}\r\nContent-Length: 0\r\n\r\n"
                    )
                }
            };
            sock.send_to(reply.as_bytes(), src).await.unwrap();
        }
    });
    Registrar { addr, state }
}

fn account(
    id: &str,
    user: &str,
    password: &str,
    registrar: SocketAddr,
    expires: u32,
) -> AccountConfig {
    AccountConfig {
        id: id.into(),
        enabled: true,
        display_name: None,
        registrar: registrar.to_string(),
        outbound_proxy: None,
        transport: Transport::Udp,
        username: user.into(),
        auth_username: None,
        password: password.into(),
        domain: Some("fritz.box".into()),
        register: true,
        register_expires: expires,
        codecs: vec![Codec::Pcma],
        t38: T38Mode::Accept,
        numbers: vec![],
    }
}

fn config() -> SipConfig {
    SipConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        rtp_port_min: 43000,
        rtp_port_max: 43100,
        nat: NatConfig {
            use_rport: true,
            keepalive_secs: 1,
            ..NatConfig::default()
        },
        user_agent: "MecoFax-test".into(),
    }
}

async fn wait_status(
    svc: &SipService,
    id: &str,
    pred: impl Fn(&RegistrationState) -> bool,
) -> AccountStatus {
    let mut rx = svc.status();
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(s) = rx.borrow_and_update().iter().find(|s| s.account_id == id)
                && pred(&s.registration)
            {
                return s.clone();
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| panic!("status of {id}: {:?}", svc.status().borrow()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn register_refresh_and_unregister() {
    let r = start_registrar("pw1", 6, 0).await;
    let (svc, _rx) = SipService::start(config(), vec![account("acc", "620", "pw1", r.addr, 300)])
        .await
        .unwrap();
    let st = wait_status(&svc, "acc", |s| {
        matches!(s, RegistrationState::Registered { .. })
    })
    .await;
    assert_eq!(
        st.registration,
        RegistrationState::Registered { expires_in_secs: 6 }
    );
    let contact = st.contact.unwrap();
    assert!(contact.starts_with("sip:620@127.0.0.1:"), "{contact}");
    assert!(
        contact.to_ascii_lowercase().contains("transport=udp"),
        "{contact}"
    );
    {
        let s = r.state.lock().unwrap();
        assert_eq!(s.registers.len(), 1);
        assert_eq!(s.registers[0].0, "620");
        assert_eq!(s.registers[0].2, 300);
        assert_eq!(s.auth_failures, 0);
    }
    // refresh at ~80 % of 6 s
    timeout(Duration::from_secs(9), async {
        while r.state.lock().unwrap().registers.len() < 2 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("refresh REGISTER");
    // outgoing calls are allowed now (fails later with no answer, but not NotRegistered)
    svc.shutdown().await;
    let s = r.state.lock().unwrap();
    assert_eq!(
        s.registers.last().unwrap().2,
        0,
        "unregister with Expires: 0"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_password_fails_and_blocks_dialing() {
    let r = start_registrar("right", 60, 0).await;
    let (svc, _rx) = SipService::start(config(), vec![account("acc", "620", "wrong", r.addr, 300)])
        .await
        .unwrap();
    let st = wait_status(&svc, "acc", |s| {
        matches!(s, RegistrationState::Failed { .. })
    })
    .await;
    match st.registration {
        RegistrationState::Failed {
            status_code,
            reason,
        } => {
            assert_eq!(status_code, Some(401));
            assert!(reason.contains("authentication"), "{reason}");
        }
        _ => unreachable!(),
    }
    assert!(r.state.lock().unwrap().auth_failures >= 1);
    let d = DialRequest {
        account_id: "acc".into(),
        destination: "123".into(),
        from_number: None,
        timeout_secs: 5,
    };
    assert!(matches!(svc.dial(d).await, Err(CallError::NotRegistered)));
    svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interval_too_brief() {
    let r = start_registrar("pw", 60, 120).await;
    let (svc, _rx) = SipService::start(config(), vec![account("acc", "620", "pw", r.addr, 30)])
        .await
        .unwrap();
    let st = wait_status(&svc, "acc", |s| {
        matches!(s, RegistrationState::Registered { .. })
    })
    .await;
    assert_eq!(
        st.registration,
        RegistrationState::Registered {
            expires_in_secs: 120
        }
    );
    {
        let s = r.state.lock().unwrap();
        assert_eq!(s.too_brief, 1);
        assert_eq!(s.registers[0].2, 120);
    }
    svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_username_on_two_registrars_and_routing() {
    let r1 = start_registrar("pw", 60, 0).await;
    let r2 = start_registrar("pw", 60, 0).await;
    let (svc, mut rx) = SipService::start(
        config(),
        vec![
            account("one", "620", "pw", r1.addr, 300),
            account("two", "620", "pw", r2.addr, 300),
        ],
    )
    .await
    .unwrap();
    let s1 = wait_status(&svc, "one", |s| {
        matches!(s, RegistrationState::Registered { .. })
    })
    .await;
    let s2 = wait_status(&svc, "two", |s| {
        matches!(s, RegistrationState::Registered { .. })
    })
    .await;
    let (c1, c2) = (s1.contact.unwrap(), s2.contact.unwrap());
    assert_ne!(c1, c2, "contacts must be unique per account");
    // the registrar of account "two" delivers a call to its registered contact
    let gw = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let me = gw.local_addr().unwrap();
    let ruri = c2.split(';').next().unwrap();
    let invite = format!(
        "INVITE {ruri} SIP/2.0\r\nVia: SIP/2.0/UDP {me};branch=z9hG4bK-route2;rport\r\nFrom: \"Caller\" <sip:0301234@fritz.box>;tag=f1\r\nTo: <sip:4930777@fritz.box>\r\nCall-ID: route-two\r\nCSeq: 1 INVITE\r\nContact: <sip:gw@{me}>\r\nMax-Forwards: 70\r\nContent-Length: 0\r\n\r\n"
    );
    gw.send_to(invite.as_bytes(), ("127.0.0.1", svc.local_port()))
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
        .call;
    assert_eq!(call.account_id(), "two");
    // FRITZ!Box style: Request-URI user is our contact user, the called number is in To
    assert_eq!(call.called_number(), "4930777");
    assert_eq!(call.remote().number, "0301234");
    assert_eq!(call.remote().display_name.as_deref(), Some("Caller"));
    // 100 Trying and 180 Ringing were sent
    let mut buf = vec![0u8; 4096];
    let mut codes = Vec::new();
    while codes.len() < 2 {
        let (n, _) = timeout(Duration::from_secs(3), gw.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        codes.push(String::from_utf8_lossy(&buf[..12]).to_string());
        let _ = n;
    }
    assert!(codes.iter().any(|c| c.contains("100")), "{codes:?}");
    assert!(codes.iter().any(|c| c.contains("180")), "{codes:?}");
    call.reject(486).await.unwrap();
    let (n, _) = timeout(Duration::from_secs(3), gw.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("SIP/2.0 486"));
    // accounts can be removed at runtime (unregisters)
    svc.set_accounts(vec![account("one", "620", "pw", r1.addr, 300)])
        .await;
    assert_eq!(r2.state.lock().unwrap().registers.last().unwrap().2, 0);
    assert_eq!(svc.status().borrow().len(), 1);
    svc.shutdown().await;
}
