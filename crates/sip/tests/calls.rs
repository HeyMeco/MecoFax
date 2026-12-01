//! Two SipService instances calling each other directly over loopback (register=false).

use mecofax_sip::*;
use std::time::Duration;
use tokio::sync::mpsc::Receiver;
use tokio::time::timeout;

fn init_log() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
}

fn account(id: &str, registrar: String, t38: T38Mode, numbers: &[&str]) -> AccountConfig {
    AccountConfig {
        id: id.into(),
        enabled: true,
        display_name: Some(format!("Fax {id}")),
        registrar,
        outbound_proxy: None,
        transport: Transport::Udp,
        username: format!("user-{id}"),
        auth_username: None,
        password: "secret".into(),
        domain: None,
        register: false,
        register_expires: 300,
        codecs: vec![Codec::Pcma, Codec::Pcmu],
        t38,
        numbers: numbers
            .iter()
            .map(|n| NumberConfig {
                number: n.to_string(),
                outgoing_caller_id: Some(n.to_string()),
                dial_prefix: None,
            })
            .collect(),
    }
}

fn config(rtp_base: u16) -> SipConfig {
    SipConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        rtp_port_min: rtp_base,
        rtp_port_max: rtp_base + 40,
        nat: NatConfig::default(),
        user_agent: "MecoFax-test".into(),
    }
}

struct Pair {
    a: SipService,
    b: SipService,
    b_rx: Receiver<IncomingCall>,
    _a_rx: Receiver<IncomingCall>,
}

/// B (callee) is started first; A's account points at B.
async fn pair(rtp_base: u16, a_t38: T38Mode, b_t38: T38Mode, b_numbers: &[&str]) -> Pair {
    init_log();
    let (b, b_rx) = SipService::start(
        config(rtp_base + 50),
        vec![account("b", "127.0.0.1:9".into(), b_t38, b_numbers)],
    )
    .await
    .unwrap();
    let a_acc = account(
        "a",
        format!("127.0.0.1:{}", b.local_port()),
        a_t38,
        &["4930111"],
    );
    let (a, a_rx) = SipService::start(config(rtp_base), vec![a_acc])
        .await
        .unwrap();
    Pair {
        a,
        b,
        b_rx,
        _a_rx: a_rx,
    }
}

fn dial(dest: &str, secs: u32) -> DialRequest {
    DialRequest {
        account_id: "a".into(),
        destination: dest.into(),
        from_number: Some("4930111".into()),
        timeout_secs: secs,
    }
}

fn tone(freq: f64, n0: usize) -> [i16; 160] {
    let mut f = [0i16; 160];
    for (i, s) in f.iter_mut().enumerate() {
        let t = (n0 + i) as f64 / 8000.0;
        *s = (8000.0 * (2.0 * std::f64::consts::PI * freq * t).sin()) as i16;
    }
    f
}

/// Goertzel power of `freq` in `x`.
fn power(x: &[i16], freq: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * freq / 8000.0;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &v in x {
        let s = v as f64 + c * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    s1 * s1 + s2 * s2 - c * s1 * s2
}

/// Run audio for `frames` ticks on both calls: send tones, return what was received.
async fn exchange_audio(a: &mut Call, b: &mut Call, frames: usize) -> (Vec<i16>, Vec<i16>) {
    let mut ra = Vec::new();
    let mut rb = Vec::new();
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    for k in 0..frames {
        tick.tick().await;
        a.audio()
            .expect("a audio")
            .send_frame(&tone(1000.0, k * 160));
        b.audio()
            .expect("b audio")
            .send_frame(&tone(1800.0, k * 160));
        ra.extend_from_slice(&a.audio().unwrap().recv_frame());
        rb.extend_from_slice(&b.audio().unwrap().recv_frame());
    }
    (ra, rb)
}

async fn incoming(rx: &mut Receiver<IncomingCall>) -> Call {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("incoming call")
        .expect("channel")
        .call
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn call_audio_t38_and_bye() {
    let mut p = pair(41000, T38Mode::Initiate, T38Mode::Accept, &["4930999"]).await;
    let dialing = {
        let a = p.a.clone();
        tokio::spawn(async move { a.dial(dial("030999", 10)).await })
    };
    let mut b_call = incoming(&mut p.b_rx).await;
    assert_eq!(b_call.account_id(), "b");
    assert_eq!(b_call.called_number(), "030999");
    assert_eq!(b_call.remote().number, "4930111"); // caller id from the number config
    assert_eq!(b_call.remote().display_name.as_deref(), Some("Fax a"));
    assert!(b_call.audio().is_none());
    b_call.answer().await.unwrap();
    let mut a_call = timeout(Duration::from_secs(5), dialing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(a_call.id(), b_call.id());
    assert_eq!(a_call.audio().unwrap().codec(), Codec::Pcma);

    // audio both ways
    let (ra, rb) = exchange_audio(&mut a_call, &mut b_call, 50).await;
    let ra = &ra[160 * 15..];
    let rb = &rb[160 * 15..];
    assert!(
        power(ra, 1800.0) > 100.0 * power(ra, 1000.0),
        "A should hear 1800 Hz"
    );
    assert!(
        power(rb, 1000.0) > 100.0 * power(rb, 1800.0),
        "B should hear 1000 Hz"
    );
    assert!(power(ra, 1800.0) > 1e9);

    // T.38 re-INVITE by the caller
    let (res, ev) = tokio::join!(
        a_call.request_t38(),
        timeout(Duration::from_secs(5), b_call.next_event())
    );
    res.unwrap();
    assert!(matches!(ev.unwrap(), CallEvent::SwitchedToT38));
    assert!(a_call.audio().is_none() && b_call.audio().is_none());
    let ta = a_call.t38().unwrap();
    let tb = b_call.t38().unwrap();
    assert_eq!(ta.remote.port(), tb.socket.local_addr().unwrap().port());
    assert_eq!(tb.remote.port(), ta.socket.local_addr().unwrap().port());
    assert_eq!(ta.params.version, 3);
    assert_eq!(ta.params.max_bit_rate, 33600);
    assert_eq!(tb.params.max_datagram, 400);
    ta.socket.send_to(b"udptl-from-a", ta.remote).await.unwrap();
    tb.socket.send_to(b"udptl-from-b", tb.remote).await.unwrap();
    let mut buf = [0u8; 64];
    let (n, _) = timeout(Duration::from_secs(2), tb.socket.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], b"udptl-from-a");
    let (n, _) = timeout(Duration::from_secs(2), ta.socket.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], b"udptl-from-b");

    // BYE from the callee
    b_call.hangup().await;
    let ev = timeout(Duration::from_secs(5), a_call.next_event())
        .await
        .unwrap();
    assert!(matches!(ev, CallEvent::Ended { .. }), "{ev:?}");
    p.a.shutdown().await;
    p.b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t38_rejected_when_off_and_bye_from_caller() {
    let mut p = pair(41200, T38Mode::Initiate, T38Mode::Off, &[]).await;
    let dialing = {
        let a = p.a.clone();
        tokio::spawn(async move { a.dial(dial("4930999", 10)).await })
    };
    let mut b_call = incoming(&mut p.b_rx).await;
    b_call.answer().await.unwrap();
    let mut a_call = dialing.await.unwrap().unwrap();
    match a_call.request_t38().await {
        Err(CallError::Rejected { code: 488, .. }) => {}
        other => panic!("expected 488, got {other:?}"),
    }
    assert!(a_call.t38().is_none());
    // still in audio
    let (ra, _) = exchange_audio(&mut a_call, &mut b_call, 30).await;
    assert!(power(&ra[160 * 12..], 1800.0) > 1e9);
    a_call.hangup().await;
    let ev = timeout(Duration::from_secs(5), b_call.next_event())
        .await
        .unwrap();
    assert!(matches!(ev, CallEvent::Ended { .. }), "{ev:?}");
    p.a.shutdown().await;
    p.b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_reject_and_unknown_number() {
    let mut p = pair(41400, T38Mode::Accept, T38Mode::Accept, &["4930999"]).await;
    // busy
    let dialing = {
        let a = p.a.clone();
        tokio::spawn(async move { a.dial(dial("4930999", 10)).await })
    };
    incoming(&mut p.b_rx).await.reject(486).await.unwrap();
    assert!(matches!(dialing.await.unwrap(), Err(CallError::Busy)));
    // declined
    let dialing = {
        let a = p.a.clone();
        tokio::spawn(async move { a.dial(dial("4930999", 10)).await })
    };
    incoming(&mut p.b_rx).await.reject(603).await.unwrap();
    match dialing.await.unwrap() {
        Err(CallError::Rejected { code: 603, .. }) => {}
        other => panic!("{:?}", other.map(|_| ())),
    }
    // number not configured on B → 404, no IncomingCall
    match p.a.dial(dial("4930555", 10)).await {
        Err(CallError::Rejected { code: 404, .. }) => {}
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert!(p.b_rx.try_recv().is_err());
    // unknown account
    let mut r = dial("1", 1);
    r.account_id = "nope".into();
    assert!(matches!(p.a.dial(r).await, Err(CallError::UnknownAccount)));
    p.a.shutdown().await;
    p.b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_answer_timeout_cancels() {
    let mut p = pair(41600, T38Mode::Accept, T38Mode::Accept, &[]).await;
    let dialing = {
        let a = p.a.clone();
        tokio::spawn(async move { a.dial(dial("4930999", 2)).await })
    };
    let mut b_call = incoming(&mut p.b_rx).await;
    // B never answers; A gives up after 2 s and sends CANCEL; B sees the call end.
    let r = timeout(Duration::from_secs(8), dialing)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(r, Err(CallError::NoAnswer)), "{:?}", r.map(|_| ()));
    let ev = timeout(Duration::from_secs(5), b_call.next_event())
        .await
        .unwrap();
    assert!(
        matches!(ev, CallEvent::Ended { ref reason } if reason == "cancelled"),
        "{ev:?}"
    );
    assert!(matches!(b_call.answer().await, Err(CallError::Ended)));
    p.a.shutdown().await;
    p.b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_calls() {
    let mut p = pair(41800, T38Mode::Accept, T38Mode::Accept, &[]).await;
    let mut dialing = Vec::new();
    for i in 0..3 {
        let a = p.a.clone();
        dialing.push(tokio::spawn(async move {
            a.dial(dial(&format!("49309{i}"), 10)).await
        }));
    }
    let mut b_calls = Vec::new();
    for _ in 0..3 {
        let mut c = incoming(&mut p.b_rx).await;
        c.answer().await.unwrap();
        b_calls.push(c);
    }
    let mut a_calls = Vec::new();
    for d in dialing {
        a_calls.push(d.await.unwrap().unwrap());
    }
    // pair them up by call id and check media is separate
    for a in a_calls.iter_mut() {
        let b = b_calls.iter_mut().find(|b| b.id() == a.id()).unwrap();
        let (ra, rb) = exchange_audio(a, b, 25).await;
        assert!(power(&ra[160 * 12..], 1800.0) > 1e9);
        assert!(power(&rb[160 * 12..], 1000.0) > 1e9);
    }
    for a in a_calls {
        a.hangup().await;
    }
    for mut b in b_calls {
        let ev = timeout(Duration::from_secs(5), b.next_event())
            .await
            .unwrap();
        assert!(matches!(ev, CallEvent::Ended { .. }));
    }
    p.a.shutdown().await;
    p.b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn direct_t38_in_initial_invite() {
    // A raw UAC offering only T.38 in the INVITE; B answers with T.38 directly.
    init_log();
    let (b, mut b_rx) = SipService::start(
        config(42000),
        vec![account("b", "127.0.0.1:9".into(), T38Mode::Accept, &[])],
    )
    .await
    .unwrap();
    let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let me = sock.local_addr().unwrap();
    let udptl = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let sdp_ = format!(
        "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=image {} udptl t38\r\na=T38FaxVersion:1\r\na=T38MaxBitRate:14400\r\na=T38FaxRateManagement:transferredTCF\r\na=T38FaxMaxDatagram:300\r\na=T38FaxUdpEC:t38UDPRedundancy\r\n",
        udptl.local_addr().unwrap().port()
    );
    let invite = format!(
        "INVITE sip:4930999@127.0.0.1:{bp} SIP/2.0\r\nVia: SIP/2.0/UDP {me};branch=z9hG4bK-t38direct;rport\r\nFrom: <sip:gw@127.0.0.1>;tag=gw1\r\nTo: <sip:4930999@127.0.0.1>\r\nCall-ID: direct-t38\r\nCSeq: 1 INVITE\r\nContact: <sip:gw@{me}>\r\nMax-Forwards: 70\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp_}",
        sdp_.len(),
        bp = b.local_port()
    );
    sock.send_to(invite.as_bytes(), ("127.0.0.1", b.local_port()))
        .await
        .unwrap();
    let mut call = incoming(&mut b_rx).await;
    let answering = tokio::spawn(async move {
        call.answer().await.unwrap();
        call
    });
    // read responses until 200 OK, then ACK
    let mut buf = vec![0u8; 4096];
    let ok = loop {
        let (n, _) = timeout(Duration::from_secs(5), sock.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8_lossy(&buf[..n]).to_string();
        if text.starts_with("SIP/2.0 200") {
            break text;
        }
    };
    assert!(ok.contains("m=image "), "{ok}");
    // offered version 1, answered with version 0 (sdp::OUR_MAX_T38_VERSION)
    assert!(ok.contains("a=T38FaxVersion:0"), "{ok}");
    let to = ok
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("to:"))
        .unwrap()
        .to_string();
    let ack = format!(
        "ACK sip:4930999@127.0.0.1:{bp} SIP/2.0\r\nVia: SIP/2.0/UDP {me};branch=z9hG4bK-t38ack;rport\r\nFrom: <sip:gw@127.0.0.1>;tag=gw1\r\n{to}\r\nCall-ID: direct-t38\r\nCSeq: 1 ACK\r\nMax-Forwards: 70\r\nContent-Length: 0\r\n\r\n",
        bp = b.local_port()
    );
    sock.send_to(ack.as_bytes(), ("127.0.0.1", b.local_port()))
        .await
        .unwrap();
    let mut call = timeout(Duration::from_secs(5), answering)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(call.next_event().await, CallEvent::SwitchedToT38));
    let t = call.t38().unwrap();
    assert_eq!(t.remote, udptl.local_addr().unwrap());
    assert_eq!(t.params.max_datagram, 300);
    assert_eq!(t.params.version, 0);
    t.socket.send_to(b"x", t.remote).await.unwrap();
    let (n, _) = timeout(Duration::from_secs(2), udptl.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], b"x");
    assert!(call.audio().is_none());
    b.shutdown().await;
}
