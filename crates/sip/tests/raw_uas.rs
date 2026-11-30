//! Outgoing call against a scripted raw UAS: 407 digest challenge on INVITE, then
//! remote-initiated re-INVITEs (offerless refresh, T.38, back to audio) and BYE.

use md5::{Digest, Md5};
use mecofax_sip::*;
use rsipstack::sip::{HeadersExt, Request, SipMessage};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::timeout;

fn md5_hex(s: &str) -> String {
    Md5::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Uas {
    sock: UdpSocket,
    buf: Vec<u8>,
}

impl Uas {
    async fn recv(&mut self) -> (SipMessage, SocketAddr) {
        loop {
            let (n, src) = timeout(Duration::from_secs(5), self.sock.recv_from(&mut self.buf))
                .await
                .unwrap()
                .unwrap();
            if let Ok(m) = SipMessage::try_from(&self.buf[..n]) {
                return (m, src);
            }
        }
    }
    async fn recv_request(&mut self, method: rsipstack::sip::Method) -> (Request, SocketAddr) {
        loop {
            if let (SipMessage::Request(r), src) = self.recv().await
                && r.method == method
            {
                return (r, src);
            }
        }
    }
    async fn recv_response(&mut self, code: u16) -> rsipstack::sip::Response {
        loop {
            if let (SipMessage::Response(r), _) = self.recv().await
                && r.status_code.code() == code
            {
                return r;
            }
        }
    }
    async fn send(&self, text: &str, to: SocketAddr) {
        self.sock.send_to(text.as_bytes(), to).await.unwrap();
    }
}

fn reply(req: &Request, status: &str, to_tag: Option<&str>, extra: &str, body: &str) -> String {
    let to = req.to_header().unwrap().value().to_string();
    let to = match to_tag {
        Some(t) if !to.contains("tag=") => format!("{to};tag={t}"),
        _ => to,
    };
    let mut via = String::new();
    for h in req.headers.iter() {
        if let rsipstack::sip::Header::Via(v) = h {
            via.push_str(&format!("Via: {}\r\n", v.value()));
        }
    }
    format!(
        "SIP/2.0 {status}\r\n{via}From: {}\r\nTo: {to}\r\nCall-ID: {}\r\nCSeq: {}\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        req.from_header().unwrap().value(),
        req.call_id_header().unwrap().value(),
        req.cseq_header().unwrap().value(),
        body.len()
    )
}

fn audio_sdp(port: u16) -> String {
    format!(
        "v=0\r\no=uas 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio {port} RTP/AVP 0 101\r\na=rtpmap:0 PCMU/8000\r\na=rtpmap:101 telephone-event/8000\r\n"
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn digest_on_invite_and_remote_reinvites() {
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let mut uas = Uas {
        sock: UdpSocket::bind("127.0.0.1:0").await.unwrap(),
        buf: vec![0; 8192],
    };
    let uas_addr = uas.sock.local_addr().unwrap();
    let rtp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let acc = AccountConfig {
        id: "a".into(),
        enabled: true,
        display_name: None,
        registrar: uas_addr.to_string(),
        outbound_proxy: None,
        transport: Transport::Udp,
        username: "alice".into(),
        auth_username: Some("alice-auth".into()),
        password: "s3cret".into(),
        domain: Some("example.test".into()),
        register: false,
        register_expires: 300,
        codecs: vec![Codec::Pcmu],
        t38: T38Mode::Accept,
        numbers: vec![NumberConfig {
            number: "4930111".into(),
            outgoing_caller_id: None,
            dial_prefix: Some("*7#".into()),
        }],
    };
    let cfg = SipConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        rtp_port_min: 44000,
        rtp_port_max: 44040,
        nat: NatConfig::default(),
        user_agent: "MecoFax-test".into(),
    };
    let (svc, _rx) = SipService::start(cfg, vec![acc]).await.unwrap();
    let dialing = {
        let svc = svc.clone();
        tokio::spawn(async move {
            svc.dial(DialRequest {
                account_id: "a".into(),
                destination: "030 123".into(),
                from_number: Some("4930111".into()),
                timeout_secs: 10,
            })
            .await
        })
    };
    // INVITE #1 -> 407
    let (inv, src) = uas.recv_request(rsipstack::sip::Method::Invite).await;
    assert_eq!(inv.uri.to_string(), "sip:*7%23030123@example.test"); // escaped per RFC 3261
    assert!(String::from_utf8_lossy(&inv.body).contains("m=audio"));
    let chal =
        "Proxy-Authenticate: Digest realm=\"proxy.test\", nonce=\"abc123\", algorithm=MD5\r\n";
    uas.send(
        &reply(
            &inv,
            "407 Proxy Authentication Required",
            Some("t1"),
            chal,
            "",
        ),
        src,
    )
    .await;
    // INVITE #2 with Proxy-Authorization
    let (inv2, src) = uas.recv_request(rsipstack::sip::Method::Invite).await;
    let pa = inv2
        .headers
        .iter()
        .find_map(|h| match h {
            rsipstack::sip::Header::ProxyAuthorization(p) => Some(p.value().to_string()),
            _ => None,
        })
        .expect("Proxy-Authorization");
    let get = |k: &str| {
        pa.split(',')
            .find_map(|p| {
                p.trim()
                    .trim_start_matches("Digest ")
                    .strip_prefix(&format!("{k}="))
                    .map(|v| v.trim_matches('"').to_string())
            })
            .unwrap()
    };
    assert_eq!(get("username"), "alice-auth");
    let ha1 = md5_hex("alice-auth:proxy.test:s3cret");
    let ha2 = md5_hex(&format!("INVITE:{}", get("uri")));
    assert_eq!(get("response"), md5_hex(&format!("{ha1}:abc123:{ha2}")));
    assert!(inv2.cseq_header().unwrap().seq().unwrap() > inv.cseq_header().unwrap().seq().unwrap());
    // 180 then 200
    uas.send(&reply(&inv2, "180 Ringing", Some("t2"), "", ""), src)
        .await;
    let contact = format!("Contact: <sip:uas@{uas_addr}>\r\nContent-Type: application/sdp\r\n");
    uas.send(
        &reply(
            &inv2,
            "200 OK",
            Some("t2"),
            &contact,
            &audio_sdp(rtp.local_addr().unwrap().port()),
        ),
        src,
    )
    .await;
    let (ack, _) = uas.recv_request(rsipstack::sip::Method::Ack).await;
    assert_eq!(ack.uri.to_string(), format!("sip:uas@{uas_addr}"));
    let mut call = timeout(Duration::from_secs(5), dialing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(call.audio().unwrap().codec(), Codec::Pcmu);

    // our RTP reaches the UAS, and symmetric RTP: the UAS's packets are received
    call.audio().unwrap().send_frame(&[1000; 160]);
    let mut b = [0u8; 400];
    let (n, our_rtp) = timeout(Duration::from_secs(2), rtp.recv_from(&mut b))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 172);
    assert_eq!(b[1] & 0x7F, 0);

    // in-dialog request template from the INVITE we received
    let our_contact = inv2.contact_header().unwrap().value().to_string();
    let our_uri = mecofax_sip::util::split_name_addr(&our_contact).1;
    let from_us = inv2.from_header().unwrap().value().to_string();
    let to_us = format!("<sip:uas@{uas_addr}>;tag=t2");
    let call_id = inv2.call_id_header().unwrap().value().to_string();
    let mk = |method: &str, cseq: u32, branch: &str, ctype: &str, body: &str| {
        format!(
            "{method} {our_uri} SIP/2.0\r\nVia: SIP/2.0/UDP {uas_addr};branch=z9hG4bK{branch};rport\r\nFrom: {to_us}\r\nTo: {from_us}\r\nCall-ID: {call_id}\r\nCSeq: {cseq} {method}\r\nContact: <sip:uas@{uas_addr}>\r\nMax-Forwards: 70\r\n{ctype}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };
    let ack_for = |cseq: u32, branch: &str| {
        format!(
            "ACK {our_uri} SIP/2.0\r\nVia: SIP/2.0/UDP {uas_addr};branch=z9hG4bK{branch};rport\r\nFrom: {to_us}\r\nTo: {from_us}\r\nCall-ID: {call_id}\r\nCSeq: {cseq} ACK\r\nMax-Forwards: 70\r\nContent-Length: 0\r\n\r\n"
        )
    };
    let sip_target: SocketAddr = format!("127.0.0.1:{}", svc.local_port()).parse().unwrap();

    // 1. offerless re-INVITE (session refresh): 200 OK carries our current audio SDP
    uas.send(&mk("INVITE", 10, "r1", "", ""), sip_target).await;
    let r = uas.recv_response(200).await;
    let body = String::from_utf8_lossy(&r.body).to_string();
    assert!(body.contains("m=audio"), "{body}");
    uas.send(&ack_for(10, "r1a"), sip_target).await;

    // 2. re-INVITE to T.38
    let udptl = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let t38 = format!(
        "v=0\r\no=uas 1 2 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=image {} udptl t38\r\na=T38FaxVersion:0\r\na=T38MaxBitRate:14400\r\na=T38FaxRateManagement:transferredTCF\r\na=T38FaxMaxDatagram:160\r\na=T38FaxUdpEC:t38UDPRedundancy\r\n",
        udptl.local_addr().unwrap().port()
    );
    uas.send(
        &mk(
            "INVITE",
            11,
            "r2",
            "Content-Type: application/sdp\r\n",
            &t38,
        ),
        sip_target,
    )
    .await;
    let r = uas.recv_response(200).await;
    let body = String::from_utf8_lossy(&r.body).to_string();
    assert!(
        body.contains("m=image") && body.contains("T38FaxVersion:0"),
        "{body}"
    );
    uas.send(&ack_for(11, "r2a"), sip_target).await;
    assert!(matches!(
        timeout(Duration::from_secs(3), call.next_event())
            .await
            .unwrap(),
        CallEvent::SwitchedToT38
    ));
    let ch = call.t38().unwrap();
    assert_eq!(ch.remote, udptl.local_addr().unwrap());
    assert_eq!(ch.params.max_datagram, 160);
    assert!(call.audio().is_none());

    // 3. back to audio (rare)
    uas.send(
        &mk(
            "INVITE",
            12,
            "r3",
            "Content-Type: application/sdp\r\n",
            &audio_sdp(rtp.local_addr().unwrap().port()),
        ),
        sip_target,
    )
    .await;
    let r = uas.recv_response(200).await;
    assert!(String::from_utf8_lossy(&r.body).contains("m=audio"));
    uas.send(&ack_for(12, "r3a"), sip_target).await;
    assert!(matches!(
        timeout(Duration::from_secs(3), call.next_event())
            .await
            .unwrap(),
        CallEvent::SwitchedToAudio
    ));
    assert!(call.t38().is_none());
    call.audio().unwrap().send_frame(&[0; 160]);
    let (_, new_rtp) = timeout(Duration::from_secs(2), rtp.recv_from(&mut b))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(new_rtp, our_rtp, "new RTP socket after switching back");

    // 4. BYE from the remote
    uas.send(&mk("BYE", 13, "r4", "", ""), sip_target).await;
    let _ = uas.recv_response(200).await;
    assert!(matches!(
        timeout(Duration::from_secs(3), call.next_event())
            .await
            .unwrap(),
        CallEvent::Ended { .. }
    ));
    svc.shutdown().await;
}
