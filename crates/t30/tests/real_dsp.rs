//! End-to-end: two T.30 sessions through two AudioFrontEnds using the *real* DSP modems,
//! connected by a G.711 A-law "line" (with optional noise), in simulated time.
mod common;

use std::sync::Arc;

use common::{test_page, RawCodec};
use mecofax_dsp::g711;
use mecofax_t30::audio::AudioFrontEnd;
use mecofax_t30::{Config, MaxSpeed, Notification, Outcome, PageList, Role, Session, SessionApi};
use mecofax_t4::Resolution;

struct Side {
    s: Session,
    fe: AudioFrontEnd,
    received: Vec<mecofax_t4::Bitmap>,
}

impl Side {
    fn pump(&mut self, now: u64) {
        while let Some(c) = self.s.poll_command() {
            self.fe.execute(c);
        }
        while let Some(n) = self.s.poll_notification() {
            if let Notification::PageReceived { image, .. } = n {
                self.received.push(image);
            }
        }
        if let Some(t) = self.s.next_timeout()
            && now >= t {
                self.s.handle_timeout(now);
            }
    }
}

fn line(x: &[i16], noise: &mut u64, noise_amp: i32) -> Vec<i16> {
    x.iter()
        .map(|&s| {
            *noise ^= *noise << 13;
            *noise ^= *noise >> 7;
            *noise ^= *noise << 17;
            let n = if noise_amp > 0 { ((*noise % (2 * noise_amp as u64 + 1)) as i32) - noise_amp } else { 0 };
            let v = (s as i32 / 2 + n).clamp(-32768, 32767) as i16; // -6 dB line loss
            g711::alaw_to_linear(g711::linear_to_alaw(v))
        })
        .collect()
}

fn init() { let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_test_writer().try_init(); }

fn run(max: MaxSpeed, ecm: bool, pages: u32, noise_amp: i32) -> (Outcome, Outcome, Vec<mecofax_t4::Bitmap>) { run_c(max, ecm, pages, noise_amp, false) }

fn run_c(max: MaxSpeed, ecm: bool, pages: u32, noise_amp: i32, real_codec: bool) -> (Outcome, Outcome, Vec<mecofax_t4::Bitmap>) {
    init();
    let codec = Arc::new(RawCodec);
    let mut cs = Config::new(Role::Sender, "+49 30 111");
    cs.max_speed = max;
    cs.ecm = ecm;
    if !real_codec { cs.codec = codec.clone(); }
    let mut cr = Config::new(Role::Receiver, "+49 30 222");
    cr.ecm = ecm;
    if !real_codec { cr.codec = codec; }
    let doc: Vec<_> = (0..pages).map(|i| test_page(i, 1728, 120, Resolution::Fine)).collect();
    let mut a = Side { s: Session::new(cs, Some(Box::new(PageList(doc)))), fe: AudioFrontEnd::new(), received: vec![] };
    let mut b = Side { s: Session::new(cr, None), fe: AudioFrontEnd::new(), received: vec![] };
    a.s.start(0);
    b.s.start(0);
    let mut a_to_b = vec![0i16; 160];
    let mut b_to_a = vec![0i16; 160];
    let mut noise = 0x1234_5678_9abc_def0u64;
    let mut now = 0u64;
    while now < 180_000 && (a.s.outcome().is_none() || b.s.outcome().is_none()) {
        a.pump(now);
        b.pump(now);
        let rx_a = line(&b_to_a, &mut noise, noise_amp);
        let rx_b = line(&a_to_b, &mut noise, noise_amp);
        let mut tx_a = vec![0i16; 160];
        let mut tx_b = vec![0i16; 160];
        for e in a.fe.process(&rx_a, &mut tx_a) {
            a.s.handle_event(now, e);
        }
        for e in b.fe.process(&rx_b, &mut tx_b) {
            b.s.handle_event(now, e);
        }
        a_to_b = tx_a;
        b_to_a = tx_b;
        now += 20;
    }
    let oa = a.s.outcome().cloned().expect("sender finished");
    let ob = b.s.outcome().cloned().expect("receiver finished");
    (oa, ob, b.received)
}

#[test]
fn v27ter_4800_ecm_two_pages() {
    let (a, b, rx) = run(MaxSpeed::V27ter4800, true, 2, 0);
    assert!(a.success, "sender: {a:?}");
    assert!(b.success, "receiver: {b:?}");
    assert_eq!(rx.len(), 2);
    assert_eq!(rx[1], test_page(1, 1728, 120, Resolution::Fine));
}

#[test]
fn v27ter_4800_non_ecm_with_noise() {
    let (a, b, rx) = run_c(MaxSpeed::V27ter4800, false, 2, 150, true);
    assert!(a.success, "sender: {a:?}");
    assert!(b.success, "receiver: {b:?}");
    assert_eq!(rx.len(), 2);
    assert_eq!(rx[0], test_page(0, 1728, 120, Resolution::Fine));
}

#[test]
fn v27ter_ecm_real_codec() {
    let (a, b, rx) = run_c(MaxSpeed::V27ter4800, true, 1, 100, true);
    assert!(a.success && b.success, "{a:?} {b:?}");
    assert_eq!(rx[0], test_page(0, 1728, 120, Resolution::Fine));
}

#[test]
fn v17_14400_ecm_three_pages() {
    let (a, b, rx) = run_c(MaxSpeed::V17_14400, true, 3, 60, true);
    assert!(a.success && b.success, "{a:?} {b:?}");
    assert_eq!(a.negotiated.as_ref().unwrap().modulation, mecofax_dsp::Modulation::V17_14400);
    assert_eq!(rx.len(), 3);
    assert_eq!(rx[2], test_page(2, 1728, 120, Resolution::Fine));
}

#[test]
fn v17_14400_non_ecm() {
    let (a, b, rx) = run_c(MaxSpeed::V17_14400, false, 2, 60, true);
    assert!(a.success && b.success, "{a:?} {b:?}");
    assert_eq!(rx.len(), 2);
}

#[test]
fn v29_9600_ecm() {
    let (a, b, rx) = run_c(MaxSpeed::V29_9600, true, 2, 60, true);
    assert!(a.success && b.success, "{a:?} {b:?}");
    assert_eq!(a.negotiated.as_ref().unwrap().modulation, mecofax_dsp::Modulation::V29_9600);
    assert_eq!(rx.len(), 2);
}

#[test]
fn v34_33600_ecm_two_pages_real_audio() {
    let (a, b, rx) = run_c(MaxSpeed::V34_33600, true, 2, 0, true);
    assert!(a.success && b.success, "sender={a:?} receiver={b:?}");
    assert_eq!(a.negotiated.as_ref().unwrap().modulation, mecofax_dsp::Modulation::V34_33600);
    assert_eq!(b.negotiated.as_ref().unwrap().modulation, mecofax_dsp::Modulation::V34_33600);
    assert_eq!(rx.len(), 2);
    assert_eq!(rx[0], test_page(0, 1728, 120, Resolution::Fine));
    assert_eq!(rx[1], test_page(1, 1728, 120, Resolution::Fine));
}

#[test]
fn v34_sender_falls_back_to_v17_receiver_real_audio() {
    init();
    let mut cs = Config::new(Role::Sender, "+49 30 111");
    cs.max_speed = MaxSpeed::V34_33600;
    let mut cr = Config::new(Role::Receiver, "+49 30 222");
    cr.max_speed = MaxSpeed::V17_14400;
    let doc = vec![test_page(0, 1728, 120, Resolution::Fine)];
    let mut a = Side { s: Session::new(cs, Some(Box::new(PageList(doc.clone())))), fe: AudioFrontEnd::new(), received: vec![] };
    let mut b = Side { s: Session::new(cr, None), fe: AudioFrontEnd::new(), received: vec![] };
    a.s.start(0);
    b.s.start(0);
    let mut a_to_b = vec![0i16; 160];
    let mut b_to_a = vec![0i16; 160];
    let mut noise = 0x55aa_1234_5678_9abcu64;
    let mut now = 0u64;
    while now < 180_000 && (a.s.outcome().is_none() || b.s.outcome().is_none()) {
        a.pump(now);
        b.pump(now);
        let rx_a = line(&b_to_a, &mut noise, 40);
        let rx_b = line(&a_to_b, &mut noise, 40);
        let mut tx_a = vec![0i16; 160];
        let mut tx_b = vec![0i16; 160];
        for e in a.fe.process(&rx_a, &mut tx_a) {
            a.s.handle_event(now, e);
        }
        for e in b.fe.process(&rx_b, &mut tx_b) {
            b.s.handle_event(now, e);
        }
        a_to_b = tx_a;
        b_to_a = tx_b;
        now += 20;
    }
    let oa = a.s.outcome().cloned().expect("sender finished");
    let ob = b.s.outcome().cloned().expect("receiver finished");
    assert!(oa.success && ob.success, "{oa:?} {ob:?}");
    assert_eq!(oa.negotiated.as_ref().unwrap().modulation, mecofax_dsp::Modulation::V17_14400);
    assert_eq!(b.received, doc);
}
