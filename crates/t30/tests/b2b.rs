//! Back-to-back tests: two sessions connected through a simulated "ideal wire" at the
//! Command/Event level, with realistic signal durations and configurable impairments.
mod common;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use common::{test_page, RawCodec};
use mecofax_t30::{
    Command, Config, Event, FaxError, MaxSpeed, Modulation, Notification, Outcome, PageList, Role,
    RxMode, Session, SessionApi, Tone, Training,
};
use mecofax_t4::{Bitmap, Compression, Resolution};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FastKind {
    Tcf,
    Image,
    Ecm,
}

#[derive(Debug, Clone)]
enum Delivery {
    /// V.21 signal: delivered if the receiver is not idle.
    V21(Event),
    /// V.8 menu/CJ signal: delivered in V8 mode.
    V8(Event),
    /// V.34 Phase 2 complete: delivered directly to node.
    V34Direct(Event),
    /// V.34 Control Channel signal: delivered in V34Control or V34Primary mode.
    V34Ctrl(Event),
    /// V.34 Primary Channel signal: delivered in V34Primary mode.
    V34Primary(Event),
    /// Tone: delivered in Hdlc or V8 mode.
    Tone(Tone),
    /// Start of a fast signal (after training): the receiver must be listening with the
    /// same modulation, training and kind.
    FastStart { sig: u64, m: Modulation, training: Training, kind: FastKind },
    /// Part of a fast signal, delivered only if its start was accepted.
    Fast { sig: u64, ev: Event },
}

#[derive(Default)]
struct Impair {
    /// Probability that a V.21 frame arrives with a bad FCS / is lost.
    hdlc_bad: f64,
    hdlc_drop: f64,
    /// TCF from node 0 fails at these speeds.
    fail_train: HashSet<Modulation>,
    /// ECM frame loss probability per modulation (node 0 → node 1).
    ecm_loss: HashMap<Modulation, f64>,
    /// The first N image transmissions of node 0 are badly corrupted.
    corrupt_images: u32,
    /// Node i transmits nothing to the peer from this time on.
    mute_from: [Option<u64>; 2],
    /// Cancel node i at this time.
    cancel_at: [Option<u64>; 2],
}

struct Node {
    session: Session,
    mode: RxMode,
    queue: VecDeque<Command>,
    busy_until: Option<u64>,
    notes: Vec<Notification>,
    finished: bool,
    commands: Vec<Command>,
}

impl Node {
    fn new(session: Session) -> Self {
        Self {
            session,
            mode: RxMode::Idle,
            queue: VecDeque::new(),
            busy_until: None,
            notes: Vec::new(),
            finished: false,
            commands: Vec::new(),
        }
    }
}

struct Sim {
    nodes: [Node; 2],
    agenda: Vec<(u64, u64, usize, Delivery)>,
    seq: u64,
    sig: u64,
    accepted: HashSet<u64>,
    now: u64,
    rng: StdRng,
    imp: Impair,
    images_sent: u32,
    present: [bool; 2],
    v34_max: [Option<u32>; 2],
    v34_mod: Option<Modulation>,
}

fn train_ms(m: Modulation, t: Training) -> u64 {
    match m {
        Modulation::V17_7200 | Modulation::V17_9600 | Modulation::V17_12000 | Modulation::V17_14400 => {
            if t == Training::Long { 1393 } else { 142 }
        }
        Modulation::V29_7200 | Modulation::V29_9600 => 253,
        Modulation::V27ter4800 => 708,
        Modulation::V27ter2400 => 943,
        Modulation::V21 => 0,
        m if m.is_v34() => 280,
        _ => 0,
    }
}

fn bits_ms(bits: usize, rate: u32) -> u64 {
    (bits as u64 * 1000).div_ceil(rate as u64)
}

impl Sim {
    fn new(a: Session, b: Session, imp: Impair, seed: u64) -> Self {
        Sim {
            nodes: [Node::new(a), Node::new(b)],
            agenda: Vec::new(),
            seq: 0,
            sig: 0,
            accepted: HashSet::new(),
            now: 0,
            rng: StdRng::seed_from_u64(seed),
            imp,
            images_sent: 0,
            present: [true, true],
            v34_max: [None, None],
            v34_mod: None,
        }
    }

    fn schedule(&mut self, at: u64, to: usize, d: Delivery) {
        self.seq += 1;
        self.agenda.push((at, self.seq, to, d));
    }

    fn muted(&self, from: usize) -> bool {
        !self.present[from] || self.imp.mute_from[from].is_some_and(|t| self.now >= t)
    }

    /// Start a transmit command of node `i`; returns its duration.
    fn start_tx(&mut self, i: usize, cmd: &Command) -> u64 {
        let t = self.now;
        let peer = 1 - i;
        let muted = self.muted(i);
        match cmd {
            Command::Silence { ms } => *ms as u64,
            Command::SendTone(tone) => {
                if !muted {
                    self.schedule(t + 500, peer, Delivery::Tone(*tone));
                }
                3000
            }
            Command::SendHdlc { frames } => {
                let mut at = t + 1000;
                if !muted {
                    self.schedule(t + 100, peer, Delivery::V21(Event::CarrierUp { fast: false }));
                }
                for f in frames {
                    at += bits_ms((f.len() + 3) * 8, 300);
                    if muted {
                        continue;
                    }
                    let r: f64 = self.rng.random();
                    if r < self.imp.hdlc_drop {
                        continue;
                    }
                    let crc_ok = r >= self.imp.hdlc_drop + self.imp.hdlc_bad;
                    let mut data = f.clone();
                    if !crc_ok && data.len() > 3 {
                        data[3] ^= 0x55;
                    }
                    self.schedule(at, peer, Delivery::V21(Event::HdlcFrame { data, crc_ok, fast: false }));
                }
                if !muted {
                    self.schedule(at + 27, peer, Delivery::V21(Event::CarrierDown { fast: false }));
                }
                at + 54 - t
            }
            Command::SendTcf { modulation, training } => {
                let tr = train_ms(*modulation, *training);
                let end = t + tr + 1500;
                if !muted {
                    self.sig += 1;
                    let sig = self.sig;
                    self.schedule(
                        t + tr,
                        peer,
                        Delivery::FastStart { sig, m: *modulation, training: *training, kind: FastKind::Tcf },
                    );
                    let total = (modulation.bit_rate() as usize * 3 / 2) / 8;
                    let zeros = if i == 0 && self.imp.fail_train.contains(modulation) { 20 } else { total };
                    self.schedule(
                        end,
                        peer,
                        Delivery::Fast {
                            sig,
                            ev: Event::TcfResult { total_bytes: total, longest_zero_run_bytes: zeros },
                        },
                    );
                    self.schedule(end, peer, Delivery::Fast { sig, ev: Event::CarrierDown { fast: true } });
                }
                end - t
            }
            Command::SendImage { modulation, training, data } => {
                let tr = train_ms(*modulation, *training);
                let rate = modulation.bit_rate();
                let dur = tr + bits_ms(data.len() * 8, rate);
                let mut data = data.clone();
                if i == 0 {
                    self.images_sent += 1;
                    if self.images_sent <= self.imp.corrupt_images {
                        for (k, b) in data.iter_mut().enumerate() {
                            if k > 7 && k % 3 == 0 {
                                *b ^= 0xFF;
                            }
                        }
                    }
                }
                if !muted {
                    self.sig += 1;
                    let sig = self.sig;
                    self.schedule(
                        t + tr,
                        peer,
                        Delivery::FastStart { sig, m: *modulation, training: *training, kind: FastKind::Image },
                    );
                    let chunk = (rate as usize / 8 / 5).max(1); // 200 ms chunks
                    let mut sent = 0;
                    for c in data.chunks(chunk) {
                        sent += c.len();
                        let at = t + tr + bits_ms(sent * 8, rate);
                        self.schedule(at, peer, Delivery::Fast { sig, ev: Event::ImageData(c.to_vec()) });
                    }
                    self.schedule(t + dur, peer, Delivery::Fast { sig, ev: Event::CarrierDown { fast: true } });
                }
                dur
            }
            Command::SendEcmFrames { modulation, training, frames } => {
                let tr = train_ms(*modulation, *training);
                let rate = modulation.bit_rate();
                let mut at = t + tr + 200;
                self.sig += 1;
                let sig = self.sig;
                if !muted {
                    self.schedule(
                        t + tr,
                        peer,
                        Delivery::FastStart { sig, m: *modulation, training: *training, kind: FastKind::Ecm },
                    );
                }
                let loss = if i == 0 { self.imp.ecm_loss.get(modulation).copied().unwrap_or(0.0) } else { 0.0 };
                for f in frames {
                    at += bits_ms((f.len() + 3) * 8, rate);
                    if muted {
                        continue;
                    }
                    let is_fcd = f.len() > 2 && f[2] == 0x06;
                    if is_fcd && self.rng.random::<f64>() < loss {
                        continue;
                    }
                    self.schedule(
                        at,
                        peer,
                        Delivery::Fast { sig, ev: Event::HdlcFrame { data: f.clone(), crc_ok: true, fast: true } },
                    );
                }
                if !muted {
                    self.schedule(at + 10, peer, Delivery::Fast { sig, ev: Event::CarrierDown { fast: true } });
                }
                at + 10 - t
            }
            Command::SendV8Menu { is_jm, v34_hdx } => {
                if !muted {
                    self.schedule(
                        t + 300,
                        peer,
                        Delivery::V8(Event::V8MenuReceived { is_jm: *is_jm, v34_hdx: *v34_hdx }),
                    );
                }
                1800
            }
            Command::SendV8Cj => {
                if !muted {
                    self.schedule(t + 100, peer, Delivery::V8(Event::V8CjReceived));
                }
                100
            }
            Command::StartV34 { max_bit_rate, .. } => {
                self.v34_max[i] = Some(*max_bit_rate);
                if let (Some(a), Some(b)) = (self.v34_max[0], self.v34_max[1]) {
                    let rate = (a.min(b) / 2400).clamp(1, 14) * 2400;
                    let m = Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_14400);
                    self.v34_mod = Some(m);
                    for n in 0..2 {
                        self.schedule(
                            t + 400,
                            n,
                            Delivery::V34Direct(Event::V34Ready { modulation: m, control_rate: 1200 }),
                        );
                    }
                }
                0
            }
            Command::SendV34Control { frames } => {
                let mut at = t + 120;
                if !muted {
                    self.schedule(t + 40, peer, Delivery::V34Ctrl(Event::CarrierUp { fast: false }));
                }
                for f in frames {
                    at += bits_ms((f.len() + 3) * 8, 1200);
                    if muted {
                        continue;
                    }
                    let r: f64 = self.rng.random();
                    if r < self.imp.hdlc_drop {
                        continue;
                    }
                    let crc_ok = r >= self.imp.hdlc_drop + self.imp.hdlc_bad;
                    let mut data = f.clone();
                    if !crc_ok && data.len() > 3 {
                        data[3] ^= 0x55;
                    }
                    self.schedule(at, peer, Delivery::V34Ctrl(Event::HdlcFrame { data, crc_ok, fast: false }));
                }
                if !muted {
                    self.schedule(at + 20, peer, Delivery::V34Ctrl(Event::CarrierDown { fast: false }));
                }
                at + 30 - t
            }
            Command::SendV34Primary { frames } => {
                let m = self.v34_mod.unwrap_or(Modulation::V34_33600);
                let rate = m.bit_rate();
                let mut at = t + 280 + 60;
                if !muted {
                    self.schedule(t + 100, peer, Delivery::V34Primary(Event::CarrierUp { fast: true }));
                    self.schedule(t + 280, peer, Delivery::V34Primary(Event::TrainingSucceeded));
                }
                let loss = if i == 0 { self.imp.ecm_loss.get(&m).copied().unwrap_or(0.0) } else { 0.0 };
                for f in frames {
                    at += bits_ms((f.len() + 3) * 8, rate);
                    if muted {
                        continue;
                    }
                    let is_fcd = f.len() > 2 && f[2] == 0x06;
                    if is_fcd && self.rng.random::<f64>() < loss {
                        continue;
                    }
                    self.schedule(
                        at,
                        peer,
                        Delivery::V34Primary(Event::HdlcFrame { data: f.clone(), crc_ok: true, fast: true }),
                    );
                }
                if !muted {
                    self.schedule(at + 10, peer, Delivery::V34Primary(Event::CarrierDown { fast: true }));
                }
                at + 10 - t
            }
            Command::V34RateStepDown { max_bit_rate } => {
                let rate = (*max_bit_rate / 2400).clamp(1, 14) * 2400;
                let m = Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_2400);
                self.v34_mod = Some(m);
                if !muted {
                    self.schedule(t + 100, peer, Delivery::V34Direct(Event::V34RateChanged { modulation: m }));
                }
                120
            }
            Command::Receive(_) | Command::Finished => 0,
        }
    }

    fn pump(&mut self, i: usize) {
        while let Some(c) = self.nodes[i].session.poll_command() {
            self.nodes[i].commands.push(c.clone());
            // V.8 full-duplex commands interrupt in-flight ANSam / V.8 menu without TxDone.
            match &c {
                Command::SendV8Menu { .. } | Command::SendV8Cj => {
                    self.nodes[i].busy_until = None;
                    self.nodes[i].queue.clear();
                }
                Command::StartV34 { role: Role::Receiver, .. } => {
                    self.nodes[i].busy_until = None;
                }
                _ => {}
            }
            self.nodes[i].queue.push_back(c);
        }
        while let Some(n) = self.nodes[i].session.poll_notification() {
            self.nodes[i].notes.push(n);
        }
        while self.nodes[i].busy_until.is_none() {
            let Some(cmd) = self.nodes[i].queue.pop_front() else { break };
            match cmd {
                Command::Receive(m) => self.nodes[i].mode = m,
                Command::Finished => {
                    self.nodes[i].finished = true;
                    self.nodes[i].mode = RxMode::Idle;
                    self.nodes[i].queue.clear();
                }
                Command::SendTone(Tone::Cng) => {}
                c @ Command::StartV34 { .. } => {
                    let _ = self.start_tx(i, &c);
                }
                c => {
                    let d = self.start_tx(i, &c);
                    self.nodes[i].busy_until = Some(self.now + d);
                }
            }
        }
    }

    fn deliver(&mut self, to: usize, d: Delivery) {
        let mode = self.nodes[to].mode;
        if self.nodes[to].finished {
            return;
        }
        let ev = match d {
            Delivery::V21(ev) => {
                if mode == RxMode::Idle {
                    return;
                }
                ev
            }
            Delivery::V8(ev) => {
                if mode != RxMode::V8 {
                    return;
                }
                ev
            }
            Delivery::V34Direct(ev) => ev,
            Delivery::V34Ctrl(ev) => {
                if !matches!(mode, RxMode::V34Control | RxMode::V34Primary) {
                    return;
                }
                ev
            }
            Delivery::V34Primary(ev) => {
                if mode != RxMode::V34Primary {
                    return;
                }
                ev
            }
            Delivery::Tone(t) => {
                if !matches!(mode, RxMode::Hdlc | RxMode::V8) {
                    return;
                }
                Event::ToneDetected(t)
            }
            Delivery::FastStart { sig, m, training, kind } => {
                let ok = match mode {
                    RxMode::Tcf { modulation, training: tr } => {
                        kind == FastKind::Tcf && modulation == m && tr == training
                    }
                    RxMode::Image { modulation, training: tr } => {
                        kind == FastKind::Image && modulation == m && tr == training
                    }
                    RxMode::EcmImage { modulation, training: tr } => {
                        kind == FastKind::Ecm && modulation == m && tr == training
                    }
                    _ => false,
                };
                if !ok {
                    eprintln!("[{}] node {} not listening for fast signal {:?} {:?} {:?} (mode {:?})", self.now, to, kind, m, training, mode);
                    return;
                }
                self.accepted.insert(sig);
                self.nodes[to].session.handle_event(self.now, Event::CarrierUp { fast: true });
                Event::TrainingSucceeded
            }
            Delivery::Fast { sig, ev } => {
                if !self.accepted.contains(&sig) {
                    return;
                }
                ev
            }
        };
        self.nodes[to].session.handle_event(self.now, ev);
    }

    /// Run until both sessions finished (or the single present one). Panics on deadlock.
    fn run(&mut self, limit_ms: u64) {
        for i in 0..2 {
            if self.present[i] {
                self.nodes[i].session.start(0);
            }
        }
        loop {
            for i in 0..2 {
                if self.present[i] {
                    self.pump(i);
                }
            }
            let done = (0..2).all(|i| !self.present[i] || self.nodes[i].session.outcome().is_some());
            if done {
                // let the remaining transmissions (DCN) reach the peer
                if self.agenda.is_empty() && self.nodes.iter().all(|n| n.busy_until.is_none()) {
                    break;
                }
            }
            // candidates: (time, priority, kind)
            let mut best: Option<(u64, u8, usize, usize)> = None; // (t, prio, kind, idx)
            let mut consider = |c: (u64, u8, usize, usize)| {
                if best.is_none_or(|b| (c.0, c.1, c.3) < (b.0, b.1, b.3)) {
                    best = Some(c);
                }
            };
            for i in 0..2 {
                if !self.present[i] {
                    continue;
                }
                if let Some(t) = self.nodes[i].busy_until {
                    consider((t, 0, 0, i));
                }
                if let Some(t) = self.nodes[i].session.next_timeout() {
                    consider((t.max(self.now), 3, 2, i));
                }
                if let Some(t) = self.imp.cancel_at[i] {
                    consider((t.max(self.now), 2, 3, i));
                }
            }
            if let Some((k, a)) = self.agenda.iter().enumerate().min_by_key(|(_, a)| (a.0, a.1)) {
                consider((a.0, 1, 1, k));
            }
            let Some((t, _, kind, idx)) = best else {
                if done {
                    break;
                }
                panic!("deadlock at {} ms", self.now);
            };
            assert!(t <= limit_ms, "simulation exceeded {limit_ms} ms");
            self.now = t;
            match kind {
                0 => {
                    self.nodes[idx].busy_until = None;
                    if !self.nodes[idx].finished {
                        self.nodes[idx].session.handle_event(t, Event::TxDone);
                    }
                }
                1 => {
                    let (_, _, to, d) = self.agenda.swap_remove(idx);
                    if self.present[to] {
                        self.deliver(to, d);
                    }
                }
                2 => self.nodes[idx].session.handle_timeout(t),
                _ => {
                    self.imp.cancel_at[idx] = None;
                    self.nodes[idx].session.cancel(t);
                }
            }
        }
    }

    fn outcome(&self, i: usize) -> Outcome {
        self.nodes[i].session.outcome().cloned().expect("finished")
    }

    fn received_pages(&self, i: usize) -> Vec<(Bitmap, u32)> {
        self.nodes[i]
            .notes
            .iter()
            .filter_map(|n| match n {
                Notification::PageReceived { image, bad_rows, .. } => Some((image.clone(), *bad_rows)),
                _ => None,
            })
            .collect()
    }

    fn fallbacks(&self, i: usize) -> Vec<Modulation> {
        self.nodes[i]
            .notes
            .iter()
            .filter_map(|n| match n {
                Notification::Fallback { to } => Some(*to),
                _ => None,
            })
            .collect()
    }

    fn count_frames(&self, i: usize, fcf: u8) -> usize {
        self.nodes[i]
            .commands
            .iter()
            .map(|c| match c {
                Command::SendHdlc { frames } | Command::SendV34Control { frames } => {
                    frames.iter().filter(|f| f.len() > 2 && f[2] & 0xFE == fcf & 0xFE).count()
                }
                _ => 0,
            })
            .sum()
    }
}

fn cfg(role: Role, id: &str) -> Config {
    let mut c = Config::new(role, id);
    c.max_speed = MaxSpeed::V17_14400;
    c.codec = Arc::new(RawCodec);
    c
}

fn cfg_v34(role: Role, id: &str) -> Config {
    let mut c = Config::new(role, id);
    c.codec = Arc::new(RawCodec);
    c
}

fn pages(n: u32, res: Resolution) -> Vec<Bitmap> {
    (0..n).map(|i| test_page(i, 1728, 40 + i * 7, res)).collect()
}

/// Trace one impaired run: `SEED=4 [ECM=1] cargo test --test b2b debug_seed -- --ignored`.
#[test]
#[ignore]
fn debug_seed() {
    let _ = tracing_subscriber::fmt().with_env_filter("debug").with_test_writer().try_init();
    let seed: u64 = std::env::var("SEED").map(|s| s.parse().unwrap()).unwrap_or(0);
    let mut r = cfg(Role::Receiver, "2");
    r.ecm = std::env::var("ECM").is_ok();
    let imp = Impair { hdlc_bad: 0.1, hdlc_drop: 0.05, ..Default::default() };
    let sim = run_pair(cfg(Role::Sender, "1"), r, pages(3, Resolution::Fine), imp, 100 + seed);
    eprintln!("{:?}\n{:?}", sim.outcome(0), sim.outcome(1));
}

fn run_pair(
    tx_cfg: Config,
    rx_cfg: Config,
    doc: Vec<Bitmap>,
    imp: Impair,
    seed: u64,
) -> Sim {
    let a = Session::new(tx_cfg, Some(Box::new(PageList(doc))));
    let b = Session::new(rx_cfg, None);
    let mut sim = Sim::new(a, b, imp, seed);
    sim.run(30 * 60 * 1000);
    sim
}

fn assert_pages_equal(got: &[(Bitmap, u32)], want: &[Bitmap]) {
    assert_eq!(got.len(), want.len(), "page count");
    for (k, ((g, bad), w)) in got.iter().zip(want).enumerate() {
        assert_eq!(*bad, 0, "page {k} bad rows");
        assert_eq!(g.width, w.width, "page {k} width");
        assert_eq!(g.height, w.height, "page {k} height");
        assert_eq!(g.data, w.data, "page {k} data");
    }
}

fn negotiated(sim: &Sim, i: usize) -> mecofax_t30::Negotiated {
    sim.outcome(i).negotiated.expect("negotiated")
}

#[test]
fn ecm_single_page_v17() {
    let doc = pages(1, Resolution::Fine);
    let sim = run_pair(cfg(Role::Sender, "+49 1111"), cfg(Role::Receiver, "+49 2222"), doc.clone(), Impair::default(), 1);
    let (o_tx, o_rx) = (sim.outcome(0), sim.outcome(1));
    assert!(o_tx.success, "{o_tx:?}");
    assert!(o_rx.success, "{o_rx:?}");
    assert_eq!(o_tx.pages, 1);
    assert_eq!(o_rx.pages, 1);
    assert_eq!(o_tx.remote_id.as_deref(), Some("+49 2222"));
    assert_eq!(o_rx.remote_id.as_deref(), Some("+49 1111"));
    let n = negotiated(&sim, 0);
    assert_eq!(n.modulation, Modulation::V17_14400);
    assert!(n.ecm);
    assert_eq!(n.compression, Compression::MMR);
    assert_eq!(n.resolution, Resolution::Fine);
    assert_eq!(n.width, 1728);
    assert_eq!(negotiated(&sim, 1), n);
    assert_pages_equal(&sim.received_pages(1), &doc);
    // DCN sent by the sender at the end
    assert_eq!(sim.count_frames(0, 0xFA), 1);
    assert!(sim.now < 30_000, "took {} ms", sim.now);
}

#[test]
fn ecm_multi_page_and_multi_block() {
    // Large pages: more than 256 frames (2 blocks) per page.
    let doc: Vec<Bitmap> = (0..5).map(|i| test_page(i, 1728, 320 + i * 3, Resolution::Fine)).collect();
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), doc.clone(), Impair::default(), 2);
    assert!(sim.outcome(0).success);
    assert!(sim.outcome(1).success);
    assert_eq!(sim.outcome(0).pages, 5);
    assert_pages_equal(&sim.received_pages(1), &doc);
    let started: Vec<u32> = sim.nodes[1]
        .notes
        .iter()
        .filter_map(|n| if let Notification::PageStarted { page } = n { Some(*page) } else { None })
        .collect();
    assert_eq!(started, vec![0, 1, 2, 3, 4]);
}

#[test]
fn non_ecm_multi_page() {
    let mut r = cfg(Role::Receiver, "2");
    r.ecm = false;
    let doc = pages(5, Resolution::Fine);
    let sim = run_pair(cfg(Role::Sender, "1"), r, doc.clone(), Impair::default(), 3);
    assert!(sim.outcome(0).success, "{:?}", sim.outcome(0));
    assert!(sim.outcome(1).success);
    assert_eq!(sim.outcome(0).pages, 5);
    let n = negotiated(&sim, 0);
    assert!(!n.ecm);
    assert_eq!(n.compression, Compression::MR);
    assert_pages_equal(&sim.received_pages(1), &doc);
    // 4 MPS + 1 EOP
    assert_eq!(sim.count_frames(0, 0x4E), 4);
    assert_eq!(sim.count_frames(0, 0x2E), 1);
}

#[test]
fn remote_v27ter_mh_only() {
    let mut r = cfg(Role::Receiver, "2");
    r.ecm = false;
    r.max_speed = MaxSpeed::V27ter4800;
    r.compressions = vec![Compression::MH];
    r.accept_resolutions = vec![Resolution::Standard];
    let doc = pages(2, Resolution::Fine);
    let sim = run_pair(cfg(Role::Sender, "1"), r, doc.clone(), Impair::default(), 4);
    assert!(sim.outcome(0).success);
    let n = negotiated(&sim, 0);
    assert_eq!(n.modulation, Modulation::V27ter4800);
    assert_eq!(n.compression, Compression::MH);
    assert_eq!(n.resolution, Resolution::Standard);
    let got = sim.received_pages(1);
    assert_eq!(got.len(), 2);
    for (g, w) in got.iter().zip(&doc) {
        let want = w.convert_resolution(Resolution::Standard);
        assert_eq!(g.0.height, want.height);
        assert_eq!(g.0.data, want.data);
    }
}

#[test]
fn local_max_speed_and_compression_limits() {
    let mut s = cfg(Role::Sender, "1");
    s.max_speed = MaxSpeed::V29_9600;
    s.compressions = vec![Compression::MH];
    let doc = pages(1, Resolution::Standard);
    let sim = run_pair(s, cfg(Role::Receiver, "2"), doc.clone(), Impair::default(), 5);
    assert!(sim.outcome(0).success);
    let n = negotiated(&sim, 0);
    assert_eq!(n.modulation, Modulation::V29_9600);
    assert_eq!(n.compression, Compression::MH);
    assert!(n.ecm);
    assert_pages_equal(&sim.received_pages(1), &doc);
}

#[test]
fn training_failure_falls_back() {
    let imp = Impair {
        fail_train: [Modulation::V17_14400, Modulation::V17_12000, Modulation::V17_9600].into_iter().collect(),
        ..Default::default()
    };
    let doc = pages(2, Resolution::Fine);
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), doc.clone(), imp, 6);
    assert!(sim.outcome(0).success);
    assert_eq!(
        sim.fallbacks(0),
        vec![Modulation::V17_12000, Modulation::V17_9600, Modulation::V17_7200]
    );
    assert_eq!(negotiated(&sim, 0).modulation, Modulation::V17_7200);
    assert_eq!(negotiated(&sim, 1).modulation, Modulation::V17_7200);
    assert_pages_equal(&sim.received_pages(1), &doc);
    // 3 FTT from the receiver
    assert_eq!(sim.count_frames(1, 0x44), 3);
}

#[test]
fn training_fails_everywhere() {
    let mut r = cfg(Role::Receiver, "2");
    r.max_speed = MaxSpeed::V27ter4800;
    let imp = Impair {
        fail_train: [Modulation::V27ter4800, Modulation::V27ter2400].into_iter().collect(),
        ..Default::default()
    };
    let sim = run_pair(cfg(Role::Sender, "1"), r, pages(1, Resolution::Fine), imp, 7);
    let o = sim.outcome(0);
    assert!(!o.success);
    assert_eq!(o.error, Some(FaxError::TrainingFailed));
    assert_eq!(sim.outcome(1).error, Some(FaxError::RemoteDisconnect));
}

#[test]
fn ecm_frame_loss_ppr() {
    let imp = Impair { ecm_loss: [(Modulation::V17_14400, 0.2)].into_iter().collect(), ..Default::default() };
    let doc: Vec<Bitmap> = (0..3).map(|i| test_page(i, 1728, 300, Resolution::Fine)).collect();
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), doc.clone(), imp, 8);
    assert!(sim.outcome(0).success, "{:?}", sim.outcome(0));
    assert!(sim.outcome(1).success);
    assert!(sim.count_frames(1, 0xBC) >= 3, "PPRs expected");
    assert_pages_equal(&sim.received_pages(1), &doc);
}

#[test]
fn ecm_persistent_loss_ctc_fallback() {
    // Nothing gets through at 14400: after 4 PPRs the sender changes speed with CTC.
    let imp = Impair { ecm_loss: [(Modulation::V17_14400, 1.0)].into_iter().collect(), ..Default::default() };
    let doc = pages(2, Resolution::Fine);
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), doc.clone(), imp, 9);
    assert!(sim.outcome(0).success, "{:?}", sim.outcome(0));
    assert_eq!(sim.count_frames(1, 0xBC), 4);
    assert_eq!(sim.count_frames(0, 0x12), 1); // CTC
    assert_eq!(sim.count_frames(1, 0xC4), 1); // CTR
    assert_eq!(sim.fallbacks(0), vec![Modulation::V17_12000]);
    assert_eq!(negotiated(&sim, 1).modulation, Modulation::V17_12000);
    assert_pages_equal(&sim.received_pages(1), &doc);
}

#[test]
fn ecm_loss_at_all_speeds_fails() {
    let mut r = cfg(Role::Receiver, "2");
    r.max_speed = MaxSpeed::V27ter4800;
    let imp = Impair {
        ecm_loss: [(Modulation::V27ter4800, 1.0), (Modulation::V27ter2400, 1.0)].into_iter().collect(),
        ..Default::default()
    };
    let sim = run_pair(cfg(Role::Sender, "1"), r, pages(1, Resolution::Fine), imp, 10);
    assert_eq!(sim.outcome(0).error, Some(FaxError::EcmFailure));
    assert!(!sim.outcome(1).success);
}

#[test]
fn rtn_retrain_and_resend() {
    let mut r = cfg(Role::Receiver, "2");
    r.ecm = false;
    let imp = Impair { corrupt_images: 1, ..Default::default() };
    let doc = pages(3, Resolution::Fine);
    let sim = run_pair(cfg(Role::Sender, "1"), r, doc.clone(), imp, 11);
    assert!(sim.outcome(0).success, "{:?}", sim.outcome(0));
    assert!(sim.outcome(1).success);
    assert_eq!(sim.count_frames(1, 0x4C), 1); // RTN
    assert_eq!(sim.fallbacks(0), vec![Modulation::V17_12000]);
    assert_pages_equal(&sim.received_pages(1), &doc);
}

#[test]
fn rtn_twice_rejects_page() {
    let mut r = cfg(Role::Receiver, "2");
    r.ecm = false;
    let imp = Impair { corrupt_images: 2, ..Default::default() };
    let doc = pages(2, Resolution::Fine);
    let sim = run_pair(cfg(Role::Sender, "1"), r, doc, imp, 12);
    let o = sim.outcome(0);
    assert_eq!(o.error, Some(FaxError::PageRejected));
    assert_eq!(o.pages, 0);
    let orx = sim.outcome(1);
    assert_eq!(orx.error, Some(FaxError::RemoteDisconnect));
    // The receiver delivers its (bad) copy at the end.
    let got = sim.received_pages(1);
    assert_eq!(got.len(), 1);
    assert!(got[0].1 > 0);
}

#[test]
fn hdlc_corruption_is_survived() {
    let mut ok = 0;
    let total = 16;
    for seed in 0..total {
        for ecm in [true, false] {
            let mut r = cfg(Role::Receiver, "2");
            r.ecm = ecm;
            let imp = Impair { hdlc_bad: 0.1, hdlc_drop: 0.05, ..Default::default() };
            let doc = pages(3, Resolution::Fine);
            let sim = run_pair(cfg(Role::Sender, "1"), r, doc.clone(), imp, 100 + seed);
            let (o0, o1) = (sim.outcome(0), sim.outcome(1));
            if o0.success {
                ok += 1;
                // Everything the sender saw confirmed must have arrived, exactly once.
                assert_pages_equal(&sim.received_pages(1), &doc);
            } else {
                assert!(o0.error.is_some());
                assert!(o0.pages <= o1.pages, "seed {seed}: {o0:?} {o1:?}");
            }
        }
    }
    assert!(ok >= total * 2 * 3 / 4, "only {ok} of {} succeeded", total * 2);
}

#[test]
fn crp_on_corrupted_command() {
    // Corrupt everything a bit; check that CRP is used and the session still succeeds
    // for at least one seed where CRP occurred.
    let mut saw_crp = false;
    for seed in 0..30 {
        let imp = Impair { hdlc_bad: 0.25, ..Default::default() };
        let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), pages(1, Resolution::Fine), imp, 300 + seed);
        if sim.count_frames(1, 0x1A) > 0 && sim.outcome(0).success {
            saw_crp = true;
            break;
        }
    }
    assert!(saw_crp);
}

#[test]
fn no_remote_fax() {
    let a = Session::new(cfg(Role::Sender, "1"), Some(Box::new(PageList(pages(1, Resolution::Fine)))));
    let b = Session::new(cfg(Role::Receiver, "2"), None);
    let mut sim = Sim::new(a, b, Impair::default(), 13);
    sim.present[1] = false;
    sim.run(60_000);
    let o = sim.outcome(0);
    assert_eq!(o.error, Some(FaxError::NoRemoteFax));
    assert!((35_000..36_000).contains(&sim.now));
    // CNG was sent, no DCN.
    assert!(sim.nodes[0].commands.contains(&Command::SendTone(Tone::Cng)));
    assert_eq!(sim.count_frames(0, 0xFA), 0);
}

#[test]
fn receiver_no_caller() {
    let a = Session::new(cfg(Role::Sender, "1"), Some(Box::new(PageList(pages(1, Resolution::Fine)))));
    let b = Session::new(cfg(Role::Receiver, "2"), None);
    let mut sim = Sim::new(a, b, Impair::default(), 14);
    sim.present[0] = false;
    sim.run(60_000);
    assert_eq!(sim.outcome(1).error, Some(FaxError::NoRemoteFax));
    // DIS repeated every ~T4
    assert!(sim.count_frames(1, 0x80) >= 6, "{}", sim.count_frames(1, 0x80));
}

#[test]
fn remote_goes_silent() {
    // The receiver stops transmitting after the DIS: the sender never sees CFR.
    let imp = Impair { mute_from: [None, Some(6_800)], ..Default::default() };
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), pages(1, Resolution::Fine), imp, 15);
    let o = sim.outcome(0);
    assert_eq!(o.error, Some(FaxError::NoResponse));
    assert_eq!(sim.count_frames(0, 0x82), 3, "DCS sent 3 times");
}

#[test]
fn remote_silent_after_page() {
    let mut r = cfg(Role::Receiver, "2");
    r.ecm = false;
    // mute the receiver after CFR (roughly at 14 s): MPS goes unanswered.
    let imp = Impair { mute_from: [None, Some(13_800)], ..Default::default() };
    let sim = run_pair(cfg(Role::Sender, "1"), r, pages(2, Resolution::Fine), imp, 16);
    let o = sim.outcome(0);
    assert_eq!(o.error, Some(FaxError::NoResponse), "{o:?}");
    assert_eq!(sim.count_frames(0, 0x4E), 3, "MPS sent 3 times");
}

#[test]
fn sender_cancel_mid_call() {
    let doc = pages(5, Resolution::Fine);
    let imp = Impair { cancel_at: [Some(25_000), None], ..Default::default() };
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), doc, imp, 17);
    let (o0, o1) = (sim.outcome(0), sim.outcome(1));
    assert_eq!(o0.error, Some(FaxError::Cancelled));
    assert!(!o0.success);
    assert!(o0.pages < 5);
    assert_eq!(o1.error, Some(FaxError::RemoteDisconnect));
    // The receiver may have confirmed one more page than the sender saw confirmed.
    assert!(o1.pages == o0.pages || o1.pages == o0.pages + 1, "{o0:?} {o1:?}");
    assert_eq!(sim.count_frames(0, 0xFA), 1);
}

#[test]
fn receiver_cancel_mid_call() {
    let doc = pages(5, Resolution::Fine);
    let imp = Impair { cancel_at: [None, Some(20_000)], ..Default::default() };
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), doc, imp, 18);
    let (o0, o1) = (sim.outcome(0), sim.outcome(1));
    assert_eq!(o1.error, Some(FaxError::Cancelled));
    assert_eq!(o0.error, Some(FaxError::RemoteDisconnect));
    assert!(o0.pages < 5);
    assert_eq!(sim.count_frames(1, 0xFA), 1);
}

#[test]
fn cancel_before_contact() {
    let a = Session::new(cfg(Role::Sender, "1"), Some(Box::new(PageList(pages(1, Resolution::Fine)))));
    let b = Session::new(cfg(Role::Receiver, "2"), None);
    let mut sim = Sim::new(a, b, Impair { cancel_at: [Some(1_000), None], ..Default::default() }, 19);
    sim.present[1] = false;
    sim.run(10_000);
    assert_eq!(sim.outcome(0).error, Some(FaxError::Cancelled));
    assert_eq!(sim.now, 1_000);
    assert_eq!(sim.nodes[0].commands.last(), Some(&Command::Finished));
}

#[test]
fn wide_and_ultrafine_pages_are_converted() {
    let mut r = cfg(Role::Receiver, "2");
    r.accept_resolutions = vec![Resolution::Standard, Resolution::Fine];
    let doc = vec![
        test_page(1, 2432, 200, Resolution::Fine),
        test_page(2, 3456, 400, Resolution::UltraFine),
    ];
    let sim = run_pair(cfg(Role::Sender, "1"), r, doc, Impair::default(), 20);
    assert!(sim.outcome(0).success);
    let got = sim.received_pages(1);
    assert_eq!(got.len(), 2);
    assert_eq!((got[0].0.width, got[0].0.height), (1728, 142));
    assert_eq!((got[1].0.width, got[1].0.height), (1728, 200));
    assert!(got.iter().all(|g| g.0.resolution == Resolution::Fine));
}

#[test]
fn notifications_order() {
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), pages(2, Resolution::Fine), Impair::default(), 21);
    let kinds: Vec<&str> = sim.nodes[0]
        .notes
        .iter()
        .filter_map(|n| match n {
            Notification::RemoteId(_) => Some("id"),
            Notification::Negotiated(_) => Some("neg"),
            Notification::PageStarted { .. } => Some("start"),
            Notification::PageDone { .. } => Some("done"),
            Notification::PageReceived { .. } => Some("recv"),
            Notification::Fallback { .. } => Some("fallback"),
            Notification::RemoteDis(_) | Notification::Log { .. } => None,
        })
        .collect();
    assert_eq!(kinds, vec!["id", "neg", "start", "done", "start", "done"]);
    let kinds: Vec<&str> = sim.nodes[1]
        .notes
        .iter()
        .filter_map(|n| match n {
            Notification::RemoteId(_) => Some("id"),
            Notification::Negotiated(_) => Some("neg"),
            Notification::PageStarted { .. } => Some("start"),
            Notification::PageDone { .. } => Some("done"),
            Notification::PageReceived { .. } => Some("recv"),
            Notification::Fallback { .. } => Some("fallback"),
            Notification::RemoteDis(_) | Notification::Log { .. } => None,
        })
        .collect();
    assert_eq!(kinds, vec!["id", "neg", "start", "recv", "done", "start", "recv", "done"]);

    // The sender reports the receiver's DIS, and both sides record a protocol log.
    assert!(sim.nodes[0].notes.iter().any(|n| matches!(n, Notification::RemoteDis(d) if d.ready_to_receive)));
    for node in &sim.nodes {
        let log: Vec<&str> = node
            .notes
            .iter()
            .filter_map(|n| match n {
                Notification::Log { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(log.iter().any(|l| l.starts_with("negotiated ")), "{log:?}");
        assert!(log.iter().all(|l| !l.starts_with("t30[")), "log lines carry no session tag: {log:?}");
    }
}

#[test]
fn command_sequences() {
    let sim = run_pair(cfg(Role::Sender, "1"), cfg(Role::Receiver, "2"), pages(1, Resolution::Fine), Impair::default(), 22);
    let rx = &sim.nodes[1].commands;
    // T.30: 1.8 to 2.5 s of silence after answering, before CED
    assert_eq!(rx[0], Command::Silence { ms: 2000 });
    assert_eq!(rx[1], Command::SendTone(Tone::Ced));
    assert_eq!(rx[2], Command::Silence { ms: 75 });
    assert!(matches!(&rx[3], Command::SendHdlc { frames } if frames.len() == 2 && frames[0][2] == 0x40 && frames[1][2] == 0x80));
    let tx = &sim.nodes[0].commands;
    assert_eq!(tx[0], Command::Receive(RxMode::Hdlc));
    assert_eq!(tx[1], Command::SendTone(Tone::Cng));
    assert_eq!(tx[2], Command::Silence { ms: 75 });
    // TSI + DCS with the X bit set
    assert!(matches!(&tx[3], Command::SendHdlc { frames } if frames[0][2] == 0x43 && frames[1][2] == 0x83 && frames[1][1] == 0x13 && frames[0][1] == 0x03));
    assert_eq!(tx[4], Command::Silence { ms: 75 });
    assert!(matches!(tx[5], Command::SendTcf { modulation: Modulation::V17_14400, training: Training::Long }));
    // First page after CFR uses the short V.17 training; RCP frames at the end of the block.
    let ecm = tx.iter().find_map(|c| match c {
        Command::SendEcmFrames { training, frames, .. } => Some((*training, frames.clone())),
        _ => None,
    });
    let (tr, frames) = ecm.expect("ecm frames");
    assert_eq!(tr, Training::Short);
    assert_eq!(&frames[frames.len() - 3..], &[vec![0xFF, 0x13, 0x86], vec![0xFF, 0x13, 0x86], vec![0xFF, 0x13, 0x86]]);
}

#[test]
fn v34_33600_multi_page_ecm() {
    let doc = pages(3, Resolution::Fine);
    let sim = run_pair(
        cfg_v34(Role::Sender, "+49 34 111"),
        cfg_v34(Role::Receiver, "+49 34 222"),
        doc.clone(),
        Impair::default(),
        101,
    );
    assert!(sim.outcome(0).success, "{:?}", sim.outcome(0));
    assert!(sim.outcome(1).success, "{:?}", sim.outcome(1));
    assert_eq!(sim.outcome(0).pages, 3);
    assert_eq!(sim.outcome(1).pages, 3);
    let n = negotiated(&sim, 0);
    assert_eq!(n.modulation, Modulation::V34_33600);
    assert!(n.ecm);
    assert_eq!(negotiated(&sim, 1), n);
    assert_pages_equal(&sim.received_pages(1), &doc);
    // No TCF should be transmitted in T.30 Annex F V.34 mode.
    assert!(!sim.nodes[0].commands.iter().any(|c| matches!(c, Command::SendTcf { .. })));
}

#[test]
fn v34_rate_stepdown_on_repeated_ppr() {
    let doc = pages(1, Resolution::Fine);
    let mut imp = Impair::default();
    imp.ecm_loss.insert(Modulation::V34_33600, 1.0);
    let sim = run_pair(
        cfg_v34(Role::Sender, "1"),
        cfg_v34(Role::Receiver, "2"),
        doc.clone(),
        imp,
        102,
    );
    assert!(sim.outcome(0).success, "{:?}", sim.outcome(0));
    assert!(sim.outcome(1).success, "{:?}", sim.outcome(1));
    assert_eq!(sim.fallbacks(0), vec![Modulation::V34_31200]);
    assert_eq!(negotiated(&sim, 0).modulation, Modulation::V34_31200);
    assert_eq!(negotiated(&sim, 1).modulation, Modulation::V34_31200);
    assert_pages_equal(&sim.received_pages(1), &doc);
    // Step-down uses V34RateStepDown rather than legacy CTC.
    assert!(sim.nodes[0].commands.iter().any(|c| matches!(c, Command::V34RateStepDown { max_bit_rate: 31200 })));
    assert_eq!(sim.count_frames(0, 0x12), 0);
}

#[test]
fn v34_falls_back_to_v17_both_directions() {
    let doc = pages(1, Resolution::Fine);
    // V.34 sender -> legacy V.17 receiver
    let sim1 = run_pair(
        cfg_v34(Role::Sender, "1"),
        cfg(Role::Receiver, "2"),
        doc.clone(),
        Impair::default(),
        103,
    );
    assert!(sim1.outcome(0).success && sim1.outcome(1).success);
    assert_eq!(negotiated(&sim1, 0).modulation, Modulation::V17_14400);
    assert_pages_equal(&sim1.received_pages(1), &doc);

    // Legacy V.17 sender -> V.34 receiver
    let sim2 = run_pair(
        cfg(Role::Sender, "1"),
        cfg_v34(Role::Receiver, "2"),
        doc.clone(),
        Impair::default(),
        104,
    );
    assert!(sim2.outcome(0).success && sim2.outcome(1).success);
    assert_eq!(negotiated(&sim2, 0).modulation, Modulation::V17_14400);
    assert_pages_equal(&sim2.received_pages(1), &doc);
}
