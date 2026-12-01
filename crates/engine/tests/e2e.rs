//! Two engines on localhost fax each other over real SIP/RTP (G.711) and T.38.
use std::sync::Arc;
use std::time::Duration;

use mecofax_engine::*;
use mecofax_sip::{Codec, T38Mode, Transport as SipTransport};

struct AcceptAll(MaxSpeed);
impl IncomingPolicy for AcceptAll {
    fn decide(&self, _a: &str, _called: &str, _caller: &str) -> IncomingDecision {
        IncomingDecision::Answer { delay: Duration::ZERO, options: opts("+49 30 222", self.0) }
    }
}

fn opts(id: &str, max_speed: MaxSpeed) -> FaxOptions {
    FaxOptions { station_id: id.into(), ecm: true, max_speed, allow_2d_compression: true, answer_tone: true }
}

fn account(id: &str, user: &str, peer_port: u16, t38: T38Mode) -> AccountConfig {
    AccountConfig {
        id: id.into(),
        enabled: true,
        display_name: None,
        registrar: format!("127.0.0.1:{peer_port}"),
        outbound_proxy: None,
        transport: SipTransport::Udp,
        username: user.into(),
        auth_username: None,
        password: String::new(),
        domain: None,
        register: false,
        register_expires: 300,
        codecs: vec![Codec::Pcma, Codec::Pcmu],
        t38,
        numbers: vec![],
    }
}

fn sip(port: u16, rtp: u16) -> SipConfig {
    SipConfig {
        bind: format!("127.0.0.1:{port}").parse().unwrap(),
        rtp_port_min: rtp,
        rtp_port_max: rtp + 20,
        ..SipConfig::default()
    }
}

fn page(seed: u32) -> Bitmap {
    let mut b = Bitmap::new(1728, 400, Resolution::Fine);
    for y in 0..400 {
        for x in 0..1728 {
            if (x / 16 + y / 16 + seed).is_multiple_of(3) {
                b.set(x, y, true);
            }
        }
    }
    b
}

#[allow(clippy::too_many_arguments)]
async fn fax(
    base: u16,
    a_t38: T38Mode,
    b_t38: T38Mode,
    a_speed: MaxSpeed,
    b_speed: MaxSpeed,
    expect: Transport,
    expect_rate: u32,
    // Super G3 result on the sending and the receiving side.
    expect_v34: (V34Status, V34Status),
) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let (pa, pb) = (base, base + 1);
    let (ea, mut rxa) = Engine::start(
        sip(pa, base + 100),
        vec![account("a", "alice", pb, a_t38)],
        Arc::new(AcceptAll(a_speed)),
    )
    .await
    .unwrap();
    let (eb, mut rxb) = Engine::start(
        sip(pb, base + 200),
        vec![account("b", "bob", pa, b_t38)],
        Arc::new(AcceptAll(b_speed)),
    )
    .await
    .unwrap();
    let pages = vec![page(0), page(1)];
    ea.send(SendRequest {
        job_id: "j1".into(),
        account_id: "a".into(),
        from_number: None,
        destination: "100".into(),
        pages: pages.clone(),
        options: opts("+49 30 111", a_speed),
        ring_timeout: Duration::from_secs(20),
    });
    let result = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            match rxa.recv().await.unwrap() {
                EngineEvent::SendFinished { result, .. } => break result,
                EngineEvent::SendProgress { phase, info, .. } => eprintln!("A progress {phase:?} {info:?}"),
                _ => {}
            }
        }
    })
    .await
    .expect("send finished in time");
    let received = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let EngineEvent::FaxReceived(f) = rxb.recv().await.unwrap() {
                break f;
            }
        }
    })
    .await
    .expect("fax received");
    assert!(result.success, "send failed: {result:?}");
    assert_eq!(result.pages_sent, 2);
    assert_eq!(result.info.transport, Some(expect));
    assert_eq!(result.info.bit_rate, Some(expect_rate));
    assert_eq!(result.info.remote_id.as_deref(), Some("+49 30 222"));
    assert!(received.failure.is_none(), "{:?}", received.failure);
    assert_eq!(received.pages.len(), 2);
    assert_eq!(received.pages[1], pages[1]);
    assert_eq!(received.info.bit_rate, Some(expect_rate));
    assert_eq!(received.info.remote_id.as_deref(), Some("+49 30 111"));

    // Detailed transmission info.
    assert_eq!((result.info.v34, received.info.v34), (Some(expect_v34.0), Some(expect_v34.1)));
    for info in [&result.info, &received.info] {
        assert!(info.modulation.as_deref().is_some_and(|m| m.ends_with(&expect_rate.to_string())), "{:?}", info.modulation);
        assert_eq!(info.codec.as_deref(), Some("PCMA"));
        assert_eq!(info.t38.is_some(), expect == Transport::T38);
        assert!(info.log.iter().any(|l| l.text.starts_with("negotiated ")), "{:#?}", info.log);
        assert!(info.log.windows(2).all(|w| w[0].t_ms <= w[1].t_ms), "log in time order");
    }
    let caps = result.info.remote_caps.as_ref().expect("receiver capabilities from DIS");
    assert!(caps.ecm && caps.modulations.contains(&"V.17".to_string()), "{caps:?}");
    assert_eq!(
        received.info.pages.iter().map(|p| (p.number, p.bad_rows)).collect::<Vec<_>>(),
        vec![(1, 0), (2, 0)]
    );
    ea.shutdown().await;
    eb.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn g711_fax_between_two_engines() {
    fax(26060, T38Mode::Off, T38Mode::Off, MaxSpeed::V17_14400, MaxSpeed::V17_14400, Transport::G711, 14400, (V34Status::Disabled, V34Status::Disabled)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t38_fax_between_two_engines() {
    // The receiving side initiates the T.38 re-INVITE right after answering.
    fax(27060, T38Mode::Accept, T38Mode::Initiate, MaxSpeed::V17_14400, MaxSpeed::V17_14400, Transport::T38, 14400, (V34Status::Disabled, V34Status::Disabled)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn g711_v34_33600_fax_between_two_engines() {
    fax(28060, T38Mode::Off, T38Mode::Off, MaxSpeed::V34_33600, MaxSpeed::V34_33600, Transport::G711, 33600, (V34Status::Used, V34Status::Used)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t38_v3_v34_33600_fax_between_two_engines() {
    fax(29060, T38Mode::Accept, T38Mode::Initiate, MaxSpeed::V34_33600, MaxSpeed::V34_33600, Transport::T38, 33600, (V34Status::Used, V34Status::Used)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t38_v34_falls_back_to_v17_peer() {
    fax(30060, T38Mode::Accept, T38Mode::Initiate, MaxSpeed::V34_33600, MaxSpeed::V17_14400, Transport::T38, 14400, (V34Status::T38Version, V34Status::Disabled)).await;
}
