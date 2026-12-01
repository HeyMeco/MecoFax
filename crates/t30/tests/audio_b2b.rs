//! AudioFrontEnd tests with fake modems: two sessions connected through two front-ends
//! exchanging sample blocks. The fake modems encode one bit as a run of samples with a
//! fixed amplitude (V.21: ±4000 × 4 samples; fast modems: ±12000 × 1 sample, preceded by
//! a modulation-specific "training" level), so the tests do not depend on the real DSP.
mod common;

use std::sync::Arc;

use common::{test_page, RawCodec};
use mecofax_dsp::{BitSink, BitSource, Modulation, RxModem, RxStatus, Training, TxModem};
use mecofax_t30::audio::{AudioFrontEnd, ModemFactory};
use mecofax_t30::{
    Command, Config, Event, Notification, Outcome, PageList, Role, RxMode, Session, SessionApi,
};
use mecofax_t4::{Bitmap, Resolution};

const V21_LEVEL: i16 = 4000;
const V21_SPB: usize = 4;
const FAST_LEVEL: i16 = 12000;

fn train_level(m: Modulation) -> i16 {
    let idx = [
        Modulation::V27ter2400,
        Modulation::V27ter4800,
        Modulation::V29_7200,
        Modulation::V29_9600,
        Modulation::V17_7200,
        Modulation::V17_9600,
        Modulation::V17_12000,
        Modulation::V17_14400,
    ]
    .iter()
    .position(|&x| x == m)
    .unwrap_or(0);
    15000 + 500 * idx as i16
}

fn is_train_level(s: i16) -> bool {
    (15000..=18500).contains(&s) && s % 500 == 0
}

struct FakeTx {
    m: Modulation,
    train_left: usize,
    level: i16,
    spb: usize,
    cur: i16,
    left: usize,
    done: bool,
    /// Invert data bits (a "broken" line at this speed).
    invert: bool,
}

impl FakeTx {
    fn new(m: Modulation, training: Training, invert: bool) -> Self {
        let (train_left, level, spb) = if m == Modulation::V21 {
            (0, V21_LEVEL, V21_SPB)
        } else {
            (if training == Training::Long { 64 } else { 16 }, FAST_LEVEL, 1)
        };
        Self { m, train_left, level, spb, cur: 0, left: 0, done: false, invert }
    }
}

impl TxModem for FakeTx {
    fn modulation(&self) -> Modulation {
        self.m
    }
    fn generate(&mut self, src: &mut dyn BitSource, out: &mut [i16]) -> usize {
        if self.done {
            return 0;
        }
        for (i, s) in out.iter_mut().enumerate() {
            if self.train_left > 0 {
                self.train_left -= 1;
                *s = train_level(self.m);
                continue;
            }
            if self.left == 0 {
                match src.next_bit() {
                    Some(b) => {
                        let b = b ^ self.invert;
                        self.cur = if b { self.level } else { -self.level };
                        self.left = self.spb;
                    }
                    None => {
                        self.done = true;
                        return i;
                    }
                }
            }
            *s = self.cur;
            self.left -= 1;
        }
        out.len()
    }
    fn is_done(&self) -> bool {
        self.done
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RxSt {
    Idle,
    Training,
    Data,
    Failed,
}

struct FakeRx {
    m: Modulation,
    st: RxSt,
    count: usize,
    gap: usize,
    pos: usize,
}

impl FakeRx {
    fn new(m: Modulation) -> Self {
        Self { m, st: RxSt::Idle, count: 0, gap: 0, pos: 0 }
    }
}

impl RxModem for FakeRx {
    fn modulation(&self) -> Modulation {
        self.m
    }
    fn reset(&mut self) {
        self.st = RxSt::Idle;
        self.count = 0;
        self.gap = 0;
    }
    fn process(&mut self, samples: &[i16], sink: &mut dyn BitSink) {
        for &s in samples {
            if self.m == Modulation::V21 {
                let data = s == V21_LEVEL || s == -V21_LEVEL;
                match self.st {
                    RxSt::Idle => {
                        if data {
                            sink.status(RxStatus::CarrierUp);
                            self.st = RxSt::Data;
                            self.pos = 0;
                            self.gap = 0;
                        } else {
                            continue;
                        }
                    }
                    _ => {
                        if !data {
                            self.gap += 1;
                            if self.gap >= 8 {
                                sink.status(RxStatus::CarrierDown);
                                self.st = RxSt::Idle;
                            }
                            continue;
                        }
                    }
                }
                self.gap = 0;
                if self.pos.is_multiple_of(V21_SPB) {
                    sink.put_bit(s > 0);
                }
                self.pos += 1;
                continue;
            }
            let data = s == FAST_LEVEL || s == -FAST_LEVEL;
            let mine = s == train_level(self.m);
            let foreign = is_train_level(s) && !mine;
            match self.st {
                RxSt::Idle => {
                    if mine {
                        self.count += 1;
                        if self.count == 4 {
                            sink.status(RxStatus::CarrierUp);
                            self.st = RxSt::Training;
                        }
                    } else if foreign {
                        self.count += 1;
                        if self.count == 4 {
                            sink.status(RxStatus::CarrierUp);
                            sink.status(RxStatus::TrainingFailed);
                            self.st = RxSt::Failed;
                        }
                    } else {
                        self.count = 0;
                    }
                }
                RxSt::Training => {
                    if data {
                        sink.status(RxStatus::TrainingSucceeded);
                        self.st = RxSt::Data;
                        self.gap = 0;
                        sink.put_bit(s > 0);
                    } else if !mine {
                        sink.status(RxStatus::CarrierDown);
                        self.reset();
                    }
                }
                RxSt::Data => {
                    if data {
                        self.gap = 0;
                        sink.put_bit(s > 0);
                    } else {
                        self.gap += 1;
                        if self.gap >= 4 {
                            sink.status(RxStatus::CarrierDown);
                            self.reset();
                        }
                    }
                }
                RxSt::Failed => {
                    if data || is_train_level(s) {
                        self.gap = 0;
                    } else {
                        self.gap += 1;
                        if self.gap >= 4 {
                            sink.status(RxStatus::CarrierDown);
                            self.reset();
                        }
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct FakeFactory {
    /// Transmitters at these speeds produce inverted bits (TCF fails).
    broken: Vec<Modulation>,
}

impl ModemFactory for FakeFactory {
    fn new_tx(&self, m: Modulation, training: Training) -> Box<dyn TxModem> {
        Box::new(FakeTx::new(m, training, self.broken.contains(&m)))
    }
    fn new_rx(&self, m: Modulation, _training: Training) -> Box<dyn RxModem> {
        Box::new(FakeRx::new(m))
    }
}

fn fe(broken: Vec<Modulation>) -> AudioFrontEnd {
    AudioFrontEnd::with_modem_factory(Box::new(FakeFactory { broken }))
}

struct Run {
    outcomes: [Outcome; 2],
    notes: [Vec<Notification>; 2],
    events: [Vec<Event>; 2],
}

fn run_audio(
    tx_cfg: Config,
    rx_cfg: Config,
    doc: Vec<Bitmap>,
    broken: Vec<Modulation>,
    block: usize,
) -> Run {
    let mut sessions = [
        Session::new(tx_cfg, Some(Box::new(PageList(doc)))),
        Session::new(rx_cfg, None),
    ];
    let mut fes = [fe(broken), fe(Vec::new())];
    let mut rx = [vec![0i16; block], vec![0i16; block]];
    let mut tx = [vec![0i16; block], vec![0i16; block]];
    let mut notes = [Vec::new(), Vec::new()];
    let mut events = [Vec::new(), Vec::new()];
    let mut now = 0u64;
    let mut sample_clock = 0u64;
    for s in sessions.iter_mut() {
        s.start(0);
    }
    let mut after_done = 0;
    loop {
        for i in 0..2 {
            while let Some(c) = sessions[i].poll_command() {
                fes[i].execute(c);
            }
            while let Some(n) = sessions[i].poll_notification() {
                notes[i].push(n);
            }
        }
        if sessions.iter().all(|s| s.outcome().is_some()) {
            after_done += 1;
            if after_done > 10 {
                break;
            }
        }
        assert!(now < 600_000, "audio session did not finish");
        for i in 0..2 {
            let evs = fes[i].process(&rx[i], &mut tx[i]);
            for ev in evs {
                events[i].push(ev.clone());
                sessions[i].handle_event(now, ev);
            }
        }
        rx[0].copy_from_slice(&tx[1]);
        rx[1].copy_from_slice(&tx[0]);
        sample_clock += block as u64;
        now = sample_clock / 8;
        for s in sessions.iter_mut() {
            if s.next_timeout().is_some_and(|t| t <= now) {
                s.handle_timeout(now);
            }
        }
    }
    Run {
        outcomes: [sessions[0].outcome().unwrap().clone(), sessions[1].outcome().unwrap().clone()],
        notes,
        events,
    }
}

fn cfg(role: Role, ecm: bool) -> Config {
    let mut c = Config::new(role, if role == Role::Sender { "+1 111" } else { "+2 222" });
    c.max_speed = mecofax_t30::MaxSpeed::V17_14400;
    c.codec = Arc::new(RawCodec);
    c.ecm = ecm;
    c
}

fn received(notes: &[Notification]) -> Vec<Bitmap> {
    notes
        .iter()
        .filter_map(|n| match n {
            Notification::PageReceived { image, bad_rows: 0, .. } => Some(image.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn audio_ecm_two_pages() {
    let doc: Vec<Bitmap> = (0..2).map(|i| test_page(i, 1728, 30, Resolution::Fine)).collect();
    let r = run_audio(cfg(Role::Sender, true), cfg(Role::Receiver, true), doc.clone(), vec![], 160);
    assert!(r.outcomes[0].success, "{:?}", r.outcomes[0]);
    assert!(r.outcomes[1].success, "{:?}", r.outcomes[1]);
    assert_eq!(r.outcomes[0].remote_id.as_deref(), Some("+2 222"));
    assert_eq!(r.outcomes[1].remote_id.as_deref(), Some("+1 111"));
    assert_eq!(received(&r.notes[1]), doc);
    // The sender detected CED and the receiver saw fast HDLC frames.
    assert!(r.events[0].contains(&Event::ToneDetected(mecofax_t30::Tone::Ced)));
    assert!(r.events[1].iter().any(|e| matches!(e, Event::HdlcFrame { fast: true, crc_ok: true, .. })));
    assert!(r.events[1].iter().any(|e| matches!(e, Event::TcfResult { .. })));
}

#[test]
fn audio_non_ecm_odd_block_size() {
    let doc = vec![test_page(3, 1728, 25, Resolution::Standard)];
    let r = run_audio(cfg(Role::Sender, false), cfg(Role::Receiver, false), doc.clone(), vec![], 77);
    assert!(r.outcomes[0].success, "{:?}", r.outcomes[0]);
    assert!(r.outcomes[1].success);
    assert_eq!(received(&r.notes[1]), doc);
    assert!(r.events[1].iter().filter(|e| matches!(e, Event::ImageData(_))).count() > 5);
}

#[test]
fn audio_training_fallback() {
    let doc = vec![test_page(1, 1728, 20, Resolution::Fine)];
    let r = run_audio(
        cfg(Role::Sender, true),
        cfg(Role::Receiver, true),
        doc.clone(),
        vec![Modulation::V17_14400],
        160,
    );
    assert!(r.outcomes[0].success, "{:?}", r.outcomes[0]);
    assert!(r.notes[0].contains(&Notification::Fallback { to: Modulation::V17_12000 }));
    assert_eq!(r.outcomes[1].negotiated.as_ref().unwrap().modulation, Modulation::V17_12000);
    assert_eq!(received(&r.notes[1]), doc);
}

/// Front-end level: HDLC frames, TCF and image data across two front-ends.
#[test]
fn frontend_signals() {
    let mut a = fe(vec![]);
    let mut b = fe(vec![]);
    b.execute(Command::Receive(RxMode::Hdlc));
    let frames = vec![vec![0xFF, 0x03, 0x40, b'1', b'2'], vec![0xFF, 0x13, 0x80, 0x00, 0xEE, 0x88]];
    a.execute(Command::SendHdlc { frames: frames.clone() });
    let mut evs_a = Vec::new();
    let mut evs_b = Vec::new();
    let mut buf = vec![0i16; 33];
    let mut rx = vec![0i16; 33];
    for _ in 0..2000 {
        evs_a.extend(a.process(&[0; 33], &mut buf));
        rx.copy_from_slice(&buf);
        evs_b.extend(b.process(&rx, &mut [0; 33]));
    }
    assert_eq!(evs_a, vec![Event::TxDone]);
    let got: Vec<_> = evs_b
        .iter()
        .filter_map(|e| match e {
            Event::HdlcFrame { data, crc_ok: true, fast: false } => Some(data.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(got, frames);
    assert_eq!(evs_b.first(), Some(&Event::CarrierUp { fast: false }));
    assert_eq!(evs_b.last(), Some(&Event::CarrierDown { fast: false }));

    // TCF
    let m = Modulation::V29_9600;
    b.execute(Command::Receive(RxMode::Tcf { modulation: m, training: Training::Long }));
    a.execute(Command::Silence { ms: 75 });
    a.execute(Command::SendTcf { modulation: m, training: Training::Long });
    let mut evs_a = Vec::new();
    let mut evs_b = Vec::new();
    for _ in 0..1000 {
        evs_a.extend(a.process(&[0; 33], &mut buf));
        rx.copy_from_slice(&buf);
        evs_b.extend(b.process(&rx, &mut [0; 33]));
    }
    assert_eq!(evs_a, vec![Event::TxDone, Event::TxDone]);
    let expect = 9600 * 3 / 2 / 8;
    assert!(evs_b.contains(&Event::TcfResult { total_bytes: expect, longest_zero_run_bytes: expect }), "{evs_b:?}");
    assert!(evs_b.contains(&Event::TrainingSucceeded));

    // Image data
    let data: Vec<u8> = (0..3000u32).map(|i| (i * 7 + 3) as u8).collect();
    b.execute(Command::Receive(RxMode::Image { modulation: m, training: Training::Short }));
    a.execute(Command::SendImage { modulation: m, training: Training::Short, data: data.clone() });
    let mut got = Vec::new();
    let mut down = false;
    for _ in 0..1000 {
        a.process(&[0; 33], &mut buf);
        rx.copy_from_slice(&buf);
        for e in b.process(&rx, &mut [0; 33]) {
            match e {
                Event::ImageData(d) => got.extend(d),
                Event::CarrierDown { fast: true } => down = true,
                _ => {}
            }
        }
    }
    assert!(down);
    assert_eq!(got, data);

    // CNG keeps playing while listening, until the next transmit command.
    a.execute(Command::Receive(RxMode::Hdlc));
    a.execute(Command::SendTone(mecofax_t30::Tone::Cng));
    let mut out = vec![0i16; 160];
    let e = a.process(&[0; 160], &mut out);
    assert!(e.is_empty());
    assert!(out.iter().any(|&s| s != 0));
    a.execute(Command::Silence { ms: 10 });
    let e = a.process(&[0; 160], &mut out);
    assert_eq!(e, vec![Event::TxDone]);
    assert!(out.iter().all(|&s| s == 0));
    a.execute(Command::Finished);
    a.process(&[0; 160], &mut out);
    assert!(out.iter().all(|&s| s == 0));
}
