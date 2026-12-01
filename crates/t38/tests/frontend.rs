//! Two T38FrontEnds back to back through a simulated lossy UDPTL link.

use mecofax_dsp::{Modulation, Training};
use mecofax_t30::{Command, Event, RxMode, Tone};
use mecofax_t38::ifp::{DataField, DataType, FieldType, IfpPacket, Indicator};
use mecofax_t38::udptl::UdptlEncoder;
use mecofax_t38::{ErrorCorrection, RateManagement, T38FrontEnd, T38Params};

/// Small deterministic PRNG (xorshift64*).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
}

#[derive(Clone, Copy)]
struct Link {
    loss: f64,
    dup: f64,
    min_delay: u64,
    max_delay: u64,
}

impl Link {
    fn perfect() -> Self {
        Link {
            loss: 0.0,
            dup: 0.0,
            min_delay: 20,
            max_delay: 20,
        }
    }
    fn lossy() -> Self {
        Link {
            loss: 0.08,
            dup: 0.05,
            min_delay: 10,
            max_delay: 70,
        }
    }
}

struct Side {
    fe: T38FrontEnd,
    events: Vec<(u64, Event)>,
    inflight: Vec<(u64, Vec<u8>)>, // datagrams travelling towards this side
}

struct Sim {
    now: u64,
    a: Side,
    b: Side,
    link: Link,
    rng: Rng,
    sent: usize,
}

impl Sim {
    fn new(pa: T38Params, pb: T38Params, link: Link, seed: u64) -> Self {
        Sim {
            now: 0,
            a: Side {
                fe: T38FrontEnd::new(pa),
                events: vec![],
                inflight: vec![],
            },
            b: Side {
                fe: T38FrontEnd::new(pb),
                events: vec![],
                inflight: vec![],
            },
            link,
            rng: Rng(seed),
            sent: 0,
        }
    }

    fn transmit(
        link: Link,
        rng: &mut Rng,
        now: u64,
        out: Vec<Vec<u8>>,
        to: &mut Side,
        sent: &mut usize,
    ) {
        for d in out {
            *sent += 1;
            if rng.chance(link.loss) {
                continue;
            }
            let copies = if rng.chance(link.dup) { 2 } else { 1 };
            for _ in 0..copies {
                let delay = rng.range(link.min_delay, link.max_delay);
                to.inflight.push((now + delay, d.clone()));
            }
        }
    }

    /// Advance the simulation by `ms` in 5 ms steps. `react` is called with new events.
    fn run(&mut self, ms: u64, mut react: impl FnMut(u64, bool, &Event, &mut T38FrontEnd)) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 5;
            let now = self.now;
            for which in [true, false] {
                let (me, other) = if which {
                    (&mut self.a, &mut self.b)
                } else {
                    (&mut self.b, &mut self.a)
                };
                // deliver datagrams due now (in arrival order)
                me.inflight.sort_by_key(|(t, _)| *t);
                let due: Vec<_> = me
                    .inflight
                    .iter()
                    .filter(|(t, _)| *t <= now)
                    .cloned()
                    .collect();
                me.inflight.retain(|(t, _)| *t > now);
                let mut evs = Vec::new();
                for (_, d) in due {
                    evs.extend(me.fe.handle_datagram(now, &d));
                }
                let mut out = Vec::new();
                evs.extend(me.fe.poll(now, &mut out));
                Self::transmit(self.link, &mut self.rng, now, out, other, &mut self.sent);
                for e in evs {
                    react(now, which, &e, &mut me.fe);
                    me.events.push((now, e));
                }
            }
        }
    }
}

fn params(ec: ErrorCorrection) -> T38Params {
    T38Params {
        error_correction: ec,
        ..T38Params::default()
    }
}

fn evs(side: &Side) -> Vec<Event> {
    side.events.iter().map(|(_, e)| e.clone()).collect()
}

fn image_bytes(evs: &[Event]) -> Vec<u8> {
    evs.iter()
        .filter_map(|e| match e {
            Event::ImageData(d) => Some(d.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn frames(evs: &[Event], want_fast: bool) -> Vec<(Vec<u8>, bool)> {
    evs.iter()
        .filter_map(|e| match e {
            Event::HdlcFrame { data, crc_ok, fast } if *fast == want_fast => {
                Some((data.clone(), *crc_ok))
            }
            _ => None,
        })
        .collect()
}

fn dis_frames() -> Vec<Vec<u8>> {
    vec![
        vec![
            0xFF, 0x03, 0x40, b'1', b'2', b'3', b'4', b' ', b' ', b' ', b' ',
        ], // CSI
        vec![
            0xFF, 0x13, 0x80, 0x00, 0xCE, 0xF4, 0x80, 0x80, 0x81, 0x80, 0x80,
        ], // DIS
    ]
}

#[test]
fn ced_and_hdlc_over_perfect_link() {
    let mut sim = Sim::new(
        T38Params::default(),
        T38Params::default(),
        Link::perfect(),
        1,
    );
    sim.b.fe.execute(0, Command::Receive(RxMode::Hdlc));
    sim.a.fe.execute(0, Command::SendTone(Tone::Ced));
    let mut done_at = Vec::new();
    let mut step = 0;
    sim.run(8000, |now, is_a, e, fe| {
        if is_a && *e == Event::TxDone {
            done_at.push(now);
            step += 1;
            match step {
                1 => fe.execute(now, Command::Silence { ms: 75 }),
                2 => fe.execute(
                    now,
                    Command::SendHdlc {
                        frames: dis_frames(),
                    },
                ),
                _ => {}
            }
        }
    });
    // CED 3 s, silence 75 ms, HDLC: 1 s preamble + 2 frames * (11 + 3) bytes at 300 bit/s
    assert_eq!(done_at.len(), 3);
    assert!((3000..=3010).contains(&done_at[0]), "{done_at:?}");
    assert!((3075..=3090).contains(&done_at[1]), "{done_at:?}");
    let hdlc_ms = done_at[2] - done_at[1];
    let expect = 1000 + (2 * 14 * 8 * 1000) / 300;
    assert!(
        hdlc_ms.abs_diff(expect) <= 10,
        "hdlc took {hdlc_ms} ms, expected {expect}"
    );

    let b = evs(&sim.b);
    assert_eq!(
        b,
        vec![
            Event::ToneDetected(Tone::Ced),
            Event::CarrierUp { fast: false },
            Event::HdlcFrame {
                data: dis_frames()[0].clone(),
                crc_ok: true,
                fast: false
            },
            Event::HdlcFrame {
                data: dis_frames()[1].clone(),
                crc_ok: true,
                fast: false
            },
            Event::CarrierDown { fast: false },
        ]
    );
    // The frames arrive paced, not in a burst: first frame complete well after the preamble.
    let first_frame_at = sim
        .b
        .events
        .iter()
        .find(|(_, e)| matches!(e, Event::HdlcFrame { .. }))
        .unwrap()
        .0;
    assert!(first_frame_at > done_at[1] + 1000 + 250, "{first_frame_at}");
    assert!(sim.a.events.iter().all(|(_, e)| *e == Event::TxDone));
}

#[test]
fn hdlc_over_lossy_link_with_redundancy() {
    for seed in 1..=20 {
        let mut sim = Sim::new(
            params(ErrorCorrection::Redundancy(3)),
            params(ErrorCorrection::Redundancy(3)),
            Link::lossy(),
            seed,
        );
        sim.b.fe.execute(0, Command::Receive(RxMode::Hdlc));
        sim.a.fe.execute(
            0,
            Command::SendHdlc {
                frames: dis_frames(),
            },
        );
        sim.run(4000, |_, _, _, _| {});
        let b = evs(&sim.b);
        assert_eq!(
            frames(&b, false),
            dis_frames()
                .into_iter()
                .map(|f| (f, true))
                .collect::<Vec<_>>(),
            "seed {seed}: {b:?}"
        );
        assert_eq!(
            b.iter()
                .filter(|e| **e == Event::CarrierUp { fast: false })
                .count(),
            1,
            "seed {seed}"
        );
        assert_eq!(
            b.last(),
            Some(&Event::CarrierDown { fast: false }),
            "seed {seed}"
        );
    }
}

#[test]
fn tcf_transferred_over_lossy_link() {
    for seed in 1..=10 {
        let mut sim = Sim::new(
            params(ErrorCorrection::Redundancy(3)),
            params(ErrorCorrection::Redundancy(3)),
            Link::lossy(),
            seed,
        );
        let m = Modulation::V17_14400;
        sim.b.fe.execute(
            0,
            Command::Receive(RxMode::Tcf {
                modulation: m,
                training: Training::Long,
            }),
        );
        sim.a.fe.execute(
            0,
            Command::SendTcf {
                modulation: m,
                training: Training::Long,
            },
        );
        let mut tx_done = None;
        sim.run(5000, |now, is_a, e, _| {
            if is_a && *e == Event::TxDone {
                tx_done = Some(now);
            }
        });
        let t = tx_done.expect("TxDone");
        assert!(t.abs_diff(1393 + 1500) <= 10, "{t}");
        let b = evs(&sim.b);
        assert_eq!(
            b,
            vec![
                Event::CarrierUp { fast: true },
                Event::TrainingSucceeded,
                Event::TcfResult {
                    total_bytes: 2700,
                    longest_zero_run_bytes: 2700
                },
                Event::CarrierDown { fast: true },
            ],
            "seed {seed}"
        );
    }
}

#[test]
fn tcf_local_rate_management() {
    let p = T38Params {
        rate_management: RateManagement::LocalTcf,
        ..T38Params::default()
    };
    let mut sim = Sim::new(p.clone(), p, Link::perfect(), 3);
    let m = Modulation::V29_9600;
    sim.b.fe.execute(
        0,
        Command::Receive(RxMode::Tcf {
            modulation: m,
            training: Training::Long,
        }),
    );
    sim.a.fe.execute(
        0,
        Command::SendTcf {
            modulation: m,
            training: Training::Long,
        },
    );
    sim.run(3000, |_, _, _, _| {});
    let b = evs(&sim.b);
    assert_eq!(
        b,
        vec![
            Event::CarrierUp { fast: true },
            Event::TrainingSucceeded,
            Event::TcfResult {
                total_bytes: 1800,
                longest_zero_run_bytes: 1800
            },
            Event::CarrierDown { fast: true },
        ]
    );
    // only indicators and one sig-end were sent (no TCF data)
    assert!(sim.sent < 10, "{}", sim.sent);
}

fn pseudo_image(n: usize, seed: u64) -> Vec<u8> {
    let mut r = Rng(seed);
    (0..n).map(|_| r.next() as u8).collect()
}

#[test]
fn image_data_integrity_and_pacing() {
    for (seed, ec) in [
        (11, ErrorCorrection::Redundancy(3)),
        (12, ErrorCorrection::Redundancy(2)),
        (
            13,
            ErrorCorrection::Fec {
                span: 3,
                entries: 3,
            },
        ),
    ] {
        let mut sim = Sim::new(
            params(ec),
            params(ec),
            Link {
                loss: 0.05,
                ..Link::lossy()
            },
            seed,
        );
        let m = Modulation::V29_9600;
        let img = pseudo_image(12_000, seed);
        sim.b.fe.execute(
            0,
            Command::Receive(RxMode::Image {
                modulation: m,
                training: Training::Long,
            }),
        );
        sim.a.fe.execute(
            0,
            Command::SendImage {
                modulation: m,
                training: Training::Long,
                data: img.clone(),
            },
        );
        let mut tx_done = None;
        sim.run(14_000, |now, is_a, e, _| {
            if is_a && *e == Event::TxDone {
                tx_done = Some(now);
            }
        });
        // 12000 bytes at 9600 bit/s = 10 s, plus 234 ms training
        let t = tx_done.expect("TxDone");
        assert!(t.abs_diff(10_234) <= 10, "{t}");
        let b = evs(&sim.b);
        assert_eq!(b[0], Event::CarrierUp { fast: true });
        assert_eq!(b[1], Event::TrainingSucceeded);
        assert_eq!(b.last(), Some(&Event::CarrierDown { fast: true }));
        assert_eq!(image_bytes(&b), img, "ec {ec:?}");
        // Paced: the data arrives over ~10 s, i.e. many ImageData events spread in time.
        let times: Vec<u64> = sim
            .b
            .events
            .iter()
            .filter(|(_, e)| matches!(e, Event::ImageData(_)))
            .map(|(t, _)| *t)
            .collect();
        assert!(times.len() > 300, "{}", times.len());
        assert!(times.last().unwrap() - times[0] > 9_000);
    }
}

#[test]
fn image_respects_small_max_datagram() {
    let p = T38Params {
        max_datagram: 72,
        error_correction: ErrorCorrection::Redundancy(2),
        ..T38Params::default()
    };
    let mut fe = T38FrontEnd::new(p);
    let img = pseudo_image(3000, 5);
    fe.execute(
        0,
        Command::SendImage {
            modulation: Modulation::V17_14400,
            training: Training::Short,
            data: img,
        },
    );
    let mut now = 0;
    let mut n = 0;
    while now < 3000 {
        let mut out = Vec::new();
        fe.poll(now, &mut out);
        for d in out {
            assert!(d.len() <= 72, "{}", d.len());
            n += 1;
        }
        now += 5;
    }
    assert!(n > 60);
}

#[test]
fn ecm_frames_over_lossy_link() {
    let ec = ErrorCorrection::Redundancy(3);
    let mut sim = Sim::new(params(ec), params(ec), Link::lossy(), 99);
    let m = Modulation::V17_12000;
    let frames_tx: Vec<Vec<u8>> = (0..12u8)
        .map(|i| {
            let mut f = vec![0xFF, 0x03, 0x06, i];
            f.extend(pseudo_image(256, i as u64 + 1));
            f
        })
        .collect();
    sim.b.fe.execute(
        0,
        Command::Receive(RxMode::EcmImage {
            modulation: m,
            training: Training::Long,
        }),
    );
    sim.a.fe.execute(
        0,
        Command::SendEcmFrames {
            modulation: m,
            training: Training::Long,
            frames: frames_tx.clone(),
        },
    );
    sim.run(5000, |_, _, _, _| {});
    let b = evs(&sim.b);
    assert_eq!(
        frames(&b, true),
        frames_tx.into_iter().map(|f| (f, true)).collect::<Vec<_>>()
    );
    assert_eq!(b.last(), Some(&Event::CarrierDown { fast: true }));
}

#[test]
fn full_exchange_sequence_and_cng() {
    // Sender: CNG while listening, then receives DIS, sends DCS + TCF, gets CFR, page, MCF.
    let mut sim = Sim::new(
        params(ErrorCorrection::Redundancy(2)),
        params(ErrorCorrection::Redundancy(2)),
        Link::lossy(),
        7,
    );
    let m = Modulation::V17_9600;
    let page = pseudo_image(4000, 77);
    // A = sender
    sim.a.fe.execute(0, Command::SendTone(Tone::Cng));
    sim.a.fe.execute(0, Command::Receive(RxMode::Hdlc));
    // B = receiver: CED, then DIS
    sim.b.fe.execute(0, Command::Receive(RxMode::Hdlc));
    let mut b_state = 0;
    let mut a_state = 0;
    let mut a_tx_done = 0;
    let page2 = page.clone();
    sim.run(40_000, move |now, is_a, e, fe| {
        if is_a {
            match (a_state, e) {
                (0, Event::HdlcFrame { data, .. }) if data[1] == 0x13 => a_state = 1,
                (1, Event::CarrierDown { fast: false }) => {
                    a_state = 2;
                    fe.execute(now, Command::Silence { ms: 75 });
                    fe.execute(
                        now,
                        Command::SendHdlc {
                            frames: vec![vec![0xFF, 0x13, 0x83, 0, 0x46]],
                        },
                    );
                    fe.execute(now, Command::Silence { ms: 75 });
                    fe.execute(
                        now,
                        Command::SendTcf {
                            modulation: m,
                            training: Training::Long,
                        },
                    );
                    fe.execute(now, Command::Receive(RxMode::Idle));
                }
                (2, Event::TxDone) => {}
                (2, Event::HdlcFrame { .. }) => {}
                (
                    3,
                    Event::HdlcFrame {
                        data, crc_ok: true, ..
                    },
                ) if data[2] == 0x84 => {
                    a_state = 4; // CFR
                }
                (4, Event::CarrierDown { fast: false }) => {
                    a_state = 5;
                    fe.execute(now, Command::Silence { ms: 75 });
                    fe.execute(
                        now,
                        Command::SendImage {
                            modulation: m,
                            training: Training::Short,
                            data: page2.clone(),
                        },
                    );
                    fe.execute(now, Command::Silence { ms: 75 });
                    fe.execute(
                        now,
                        Command::SendHdlc {
                            frames: vec![vec![0xFF, 0x13, 0x2F]],
                        },
                    ); // EOP
                    fe.execute(now, Command::Receive(RxMode::Hdlc));
                }
                (
                    5,
                    Event::HdlcFrame {
                        data, crc_ok: true, ..
                    },
                ) if data[2] == 0x8C => a_state = 6, // MCF
                _ => {}
            }
            // State 2 queued Silence, DCS, Silence, TCF: switch to receiving (for CFR) on the
            // 4th TxDone, at the nominal end of TCF, while its signal tail is still pending.
            if a_state == 2 && *e == Event::TxDone {
                a_tx_done += 1;
                if a_tx_done == 4 {
                    a_state = 3;
                    fe.execute(now, Command::Receive(RxMode::Hdlc));
                }
            }
        } else {
            match (b_state, e) {
                (0, Event::ToneDetected(Tone::Cng)) => {
                    b_state = 1;
                    fe.execute(now, Command::SendTone(Tone::Ced));
                    fe.execute(now, Command::Silence { ms: 75 });
                    fe.execute(
                        now,
                        Command::SendHdlc {
                            frames: dis_frames(),
                        },
                    );
                    fe.execute(now, Command::Receive(RxMode::Hdlc));
                }
                (
                    1,
                    Event::HdlcFrame {
                        data, crc_ok: true, ..
                    },
                ) if data[2] == 0x83 => {
                    b_state = 2; // DCS
                    fe.execute(
                        now,
                        Command::Receive(RxMode::Tcf {
                            modulation: m,
                            training: Training::Long,
                        }),
                    );
                }
                (
                    2,
                    Event::TcfResult {
                        longest_zero_run_bytes,
                        ..
                    },
                ) => {
                    assert!(*longest_zero_run_bytes >= 1200);
                    b_state = 3;
                    fe.execute(now, Command::Silence { ms: 75 });
                    fe.execute(
                        now,
                        Command::SendHdlc {
                            frames: vec![vec![0xFF, 0x13, 0x84]],
                        },
                    );
                    fe.execute(
                        now,
                        Command::Receive(RxMode::Image {
                            modulation: m,
                            training: Training::Short,
                        }),
                    );
                }
                (3, Event::CarrierDown { fast: true }) => b_state = 4,
                (
                    4,
                    Event::HdlcFrame {
                        data, crc_ok: true, ..
                    },
                ) if data[2] == 0x2F => b_state = 5,
                (5, Event::CarrierDown { fast: false }) => {
                    b_state = 6;
                    fe.execute(now, Command::Silence { ms: 75 });
                    fe.execute(
                        now,
                        Command::SendHdlc {
                            frames: vec![vec![0xFF, 0x13, 0x8C]],
                        },
                    );
                    fe.execute(now, Command::Receive(RxMode::Hdlc));
                }
                _ => {}
            }
        }
    });
    let b = evs(&sim.b);
    assert_eq!(
        b.iter()
            .filter(|e| **e == Event::ToneDetected(Tone::Cng))
            .count(),
        1
    );
    assert_eq!(image_bytes(&b), page);
    let a = evs(&sim.a);
    assert!(a.contains(&Event::ToneDetected(Tone::Ced)));
    let mcf = frames(&a, false)
        .into_iter()
        .any(|(f, ok)| ok && f == vec![0xFF, 0x13, 0x8C]);
    assert!(mcf, "{a:?}");
}

/// Feed raw IFP packets (as a gateway would send them) into a front-end.
struct RawSender {
    enc: UdptlEncoder,
    version: u8,
}
impl RawSender {
    fn new(version: u8) -> Self {
        Self {
            enc: UdptlEncoder::new(ErrorCorrection::None, 1400),
            version,
        }
    }
    fn dg(&mut self, p: IfpPacket) -> Vec<u8> {
        self.enc.encode(&p.encode(self.version).unwrap())
    }
}

fn drive(fe: &mut T38FrontEnd, from: u64, to: u64) -> Vec<Event> {
    let mut ev = Vec::new();
    let mut t = from;
    while t <= to {
        let mut out = Vec::new();
        ev.extend(fe.poll(t, &mut out));
        t += 10;
    }
    ev
}

#[test]
fn gateway_without_sig_end_times_out() {
    let mut fe = T38FrontEnd::new(T38Params::default());
    fe.execute(0, Command::Receive(RxMode::Hdlc));
    let mut s = RawSender::new(0);
    let mut ev = fe.handle_datagram(0, &s.dg(IfpPacket::indicator(Indicator::V21Preamble)));
    ev.extend(drive(&mut fe, 0, 900));
    ev.extend(fe.handle_datagram(
        1000,
        &s.dg(IfpPacket::data(
            DataType::V21,
            vec![
                DataField::new(FieldType::HdlcData, wire(&[0xFF, 0x13, 0x80])),
                DataField::empty(FieldType::HdlcFcsOk),
            ],
        )),
    ));
    assert_eq!(
        ev,
        vec![
            Event::CarrierUp { fast: false },
            Event::HdlcFrame {
                data: vec![0xFF, 0x13, 0x80],
                crc_ok: true,
                fast: false
            }
        ]
    );
    assert!(fe.next_timeout().unwrap() <= 2000);
    let ev = drive(&mut fe, 1010, 2500);
    assert_eq!(ev, vec![Event::CarrierDown { fast: false }]);

    // Fast data without sig-end, then a V.21 preamble ends the fast carrier implicitly.
    fe.execute(
        2500,
        Command::Receive(RxMode::Image {
            modulation: Modulation::V29_9600,
            training: Training::Long,
        }),
    );
    let mut ev = fe.handle_datagram(
        2600,
        &s.dg(IfpPacket::indicator(Indicator::V29_9600Training)),
    );
    ev.extend(fe.handle_datagram(
        2900,
        &s.dg(IfpPacket::data(
            DataType::V29_9600,
            vec![DataField::new(FieldType::T4NonEcmData, wire(&[1, 2, 3]))],
        )),
    ));
    ev.extend(fe.handle_datagram(3000, &s.dg(IfpPacket::indicator(Indicator::V21Preamble))));
    assert_eq!(
        ev,
        vec![
            Event::CarrierUp { fast: true },
            Event::TrainingSucceeded,
            Event::ImageData(vec![1, 2, 3]),
            Event::CarrierDown { fast: true },
            Event::CarrierUp { fast: false },
        ]
    );
}

#[test]
fn fast_signal_before_receive_mode_switch() {
    // DCS sig-end and the TCF training indicator arrive before the engine switched to Tcf.
    let mut fe = T38FrontEnd::new(T38Params::default());
    fe.execute(0, Command::Receive(RxMode::Hdlc));
    let mut s = RawSender::new(0);
    let mut ev = fe.handle_datagram(0, &s.dg(IfpPacket::indicator(Indicator::V21Preamble)));
    ev.extend(fe.handle_datagram(
        10,
        &s.dg(IfpPacket::data(
            DataType::V21,
            vec![
                DataField::new(FieldType::HdlcData, wire(&[0xFF, 0x13, 0x83])),
                DataField::empty(FieldType::HdlcFcsOkSigEnd),
            ],
        )),
    ));
    ev.extend(fe.handle_datagram(
        20,
        &s.dg(IfpPacket::indicator(Indicator::V17_14400LongTraining)),
    ));
    ev.extend(fe.handle_datagram(
        30,
        &s.dg(IfpPacket::data(
            DataType::V17_14400,
            vec![DataField::new(FieldType::T4NonEcmData, vec![0u8; 100])],
        )),
    ));
    assert_eq!(
        ev,
        vec![
            Event::CarrierUp { fast: false },
            Event::HdlcFrame {
                data: vec![0xFF, 0x13, 0x83],
                crc_ok: true,
                fast: false
            },
            Event::CarrierDown { fast: false },
        ]
    );
    let m = Modulation::V17_14400;
    fe.execute(
        40,
        Command::Receive(RxMode::Tcf {
            modulation: m,
            training: Training::Long,
        }),
    );
    let mut out = Vec::new();
    let mut ev = fe.poll(40, &mut out);
    ev.extend(fe.handle_datagram(
        50,
        &s.dg(IfpPacket::data(
            DataType::V17_14400,
            vec![DataField::new(FieldType::T4NonEcmSigEnd, vec![0u8; 50])],
        )),
    ));
    assert_eq!(
        ev,
        vec![
            Event::CarrierUp { fast: true },
            Event::TrainingSucceeded,
            Event::TcfResult {
                total_bytes: 150,
                longest_zero_run_bytes: 150
            },
            Event::CarrierDown { fast: true },
        ]
    );
}

#[test]
fn version0_and_bad_fcs() {
    let p = T38Params {
        version: 0,
        ..T38Params::default()
    };
    let mut fe = T38FrontEnd::new(p.clone());
    fe.execute(0, Command::Receive(RxMode::Hdlc));
    let mut s = RawSender::new(0);
    let mut ev = fe.handle_datagram(0, &s.dg(IfpPacket::indicator(Indicator::V21Preamble)));
    ev.extend(fe.handle_datagram(
        10,
        &s.dg(IfpPacket::data(
            DataType::V21,
            vec![
                DataField::new(FieldType::HdlcData, wire(&[0xFF, 0x03, 0x01])),
                DataField::empty(FieldType::HdlcFcsBad),
                DataField::new(FieldType::HdlcData, wire(&[0xFF, 0x13, 0x02])),
                DataField::empty(FieldType::HdlcFcsOk),
                DataField::empty(FieldType::HdlcSigEnd),
            ],
        )),
    ));
    assert_eq!(
        ev,
        vec![
            Event::CarrierUp { fast: false },
            Event::HdlcFrame {
                data: vec![0xFF, 0x03, 0x01],
                crc_ok: false,
                fast: false
            },
            Event::HdlcFrame {
                data: vec![0xFF, 0x13, 0x02],
                crc_ok: true,
                fast: false
            },
            Event::CarrierDown { fast: false },
        ]
    );
    // Two version-0 front-ends back to back.
    let mut sim = Sim::new(p.clone(), p, Link::lossy(), 5);
    sim.b.fe.execute(0, Command::Receive(RxMode::Hdlc));
    sim.a.fe.execute(
        0,
        Command::SendHdlc {
            frames: dis_frames(),
        },
    );
    sim.run(4000, |_, _, _, _| {});
    assert_eq!(frames(&evs(&sim.b), false).len(), 2);
}

#[test]
fn loss_without_redundancy_marks_frames_bad() {
    // 30% loss, no error correction: frames are either missing or reported with crc_ok=false,
    // and the carrier is eventually reported down (sig-end or timeout).
    let mut bad_seen = false;
    for seed in 1..=10 {
        let mut sim = Sim::new(
            params(ErrorCorrection::None),
            params(ErrorCorrection::None),
            Link {
                loss: 0.3,
                dup: 0.0,
                min_delay: 20,
                max_delay: 20,
            },
            seed,
        );
        sim.b.fe.execute(0, Command::Receive(RxMode::Hdlc));
        sim.a.fe.execute(
            0,
            Command::SendHdlc {
                frames: dis_frames(),
            },
        );
        sim.run(8000, |_, _, _, _| {});
        let b = evs(&sim.b);
        for (f, ok) in frames(&b, false) {
            if ok {
                assert!(dis_frames().contains(&f), "seed {seed}");
            } else {
                bad_seen = true;
            }
        }
        if b.contains(&Event::CarrierUp { fast: false }) {
            assert_eq!(
                b.last(),
                Some(&Event::CarrierDown { fast: false }),
                "seed {seed}: {b:?}"
            );
        }
    }
    assert!(bad_seen);
}

#[test]
fn cng_is_preempted_and_finished_sends_no_signal() {
    let mut fe = T38FrontEnd::new(params(ErrorCorrection::None));
    fe.execute(0, Command::SendTone(Tone::Cng));
    let mut out = Vec::new();
    assert!(fe.poll(0, &mut out).is_empty());
    assert_eq!(out.len(), 3); // repeated indicator
    out.clear();
    assert!(fe.poll(5000, &mut out).is_empty()); // CNG never completes
    assert!(out.is_empty());
    fe.execute(5000, Command::Silence { ms: 100 });
    let ev = fe.poll(5000, &mut out);
    assert!(ev.is_empty());
    assert_eq!(out.len(), 3); // no-signal x3
    let ev = fe.poll(5100, &mut out);
    assert_eq!(ev, vec![Event::TxDone]);
    fe.execute(5100, Command::SendTone(Tone::Ced));
    out.clear();
    fe.poll(5100, &mut out);
    fe.execute(5200, Command::Finished);
    out.clear();
    let ev = fe.poll(5200, &mut out);
    assert!(ev.is_empty());
    assert_eq!(out.len(), 3); // no-signal
    assert!(!fe.is_transmitting());
}

/// `no-signal` after an HDLC burst comes `signal_tail_ms` after its nominal end (the
/// receiving gateway still plays out FCS and flag), but TxDone is reported at the
/// nominal end. A FRITZ!Box truncated the DCS when `no-signal` came right at the end.
#[test]
fn no_signal_waits_for_signal_tail() {
    let cfg = mecofax_t38::FrontEndConfig::default();
    let mut fe = T38FrontEnd::new(params(ErrorCorrection::None));
    fe.execute(
        0,
        Command::SendHdlc {
            frames: vec![vec![0xFF, 0x13, 0x83, 0, 0x46, 0xF8, 0x44]],
        },
    );
    let version = T38Params::default().version;
    let is_no_signal = |d: &Vec<u8>| {
        mecofax_t38::udptl::UdptlDecoder::new()
            .push(d)
            .unwrap()
            .iter()
            .any(|p| {
                IfpPacket::decode(&p.ifp, version).is_ok_and(|i| {
                    i.msg == mecofax_t38::ifp::MsgType::Indicator(Indicator::NoSignal)
                })
            })
    };
    let mut out = Vec::new();
    let mut tx_done_at = None;
    let mut no_signal_at = None;
    for now in (0..5000).step_by(10) {
        let ev = fe.poll(now, &mut out);
        if tx_done_at.is_none() && ev.contains(&Event::TxDone) {
            tx_done_at = Some(now);
        }
        if no_signal_at.is_none() && out.iter().any(is_no_signal) {
            no_signal_at = Some(now);
        }
        out.clear();
    }
    let (done, ns) = (tx_done_at.expect("TxDone"), no_signal_at.expect("no-signal"));
    // preamble + 10 octets + FCS/flag at 300 bit/s
    let end = cfg.v21_preamble_ms as u64 + ((7 * 8 + 24) * 1000u64).div_ceil(300);
    assert!(done.abs_diff(end) <= 10, "TxDone at {done}, expected ~{end}");
    assert!(
        ns.abs_diff(end + cfg.signal_tail_ms as u64) <= 10,
        "no-signal at {ns}, expected ~{}",
        end + cfg.signal_tail_ms as u64
    );
    assert!(!fe.is_transmitting());
}

/// HDLC end markers travel in packets of their own, after the frame's data (as spandsp
/// and the FRITZ!Box send them). A FRITZ!Box drops the data of a packet that also carries
/// `fcs-OK-sig-end`, which cut the last octet off our DCS.
#[test]
fn hdlc_end_markers_in_own_packets() {
    for ec in [ErrorCorrection::None, ErrorCorrection::Redundancy(3)] {
        let p = params(ec);
        let version = p.version;
        let mut fe = T38FrontEnd::new(p);
        // TSI + DCS as sent to the FRITZ!Box
        let tsi = [vec![0xFF, 0x03, 0x43], b"27388854 102 94+    ".to_vec()].concat();
        let dcs = vec![0xFF, 0x13, 0x83, 0x00, 0x62, 0xF8, 0x44];
        fe.execute(0, Command::SendHdlc { frames: vec![tsi.clone(), dcs.clone()] });
        let mut dec = mecofax_t38::udptl::UdptlDecoder::new();
        let mut pkts: Vec<(u64, IfpPacket)> = Vec::new();
        let mut out = Vec::new();
        for now in (0..6000).step_by(5) {
            fe.poll(now, &mut out);
            for d in out.drain(..) {
                for del in dec.push(&d).unwrap() {
                    pkts.push((now, IfpPacket::decode(&del.ifp, version).unwrap()));
                }
            }
        }
        let is_end = |f: &DataField| {
            matches!(
                f.field_type,
                FieldType::HdlcFcsOk | FieldType::HdlcFcsOkSigEnd | FieldType::HdlcSigEnd
            )
        };
        let mut data_bytes = 0usize;
        let mut ends = Vec::new();
        for (at, pkt) in &pkts {
            let has_data = pkt.fields.iter().any(|f| f.field_type == FieldType::HdlcData);
            let has_end = pkt.fields.iter().any(is_end);
            assert!(!(has_data && has_end), "{ec:?}: data and end marker in one packet: {pkt:?}");
            for f in &pkt.fields {
                if f.field_type == FieldType::HdlcData {
                    data_bytes += f.data.len();
                } else if is_end(f) {
                    ends.push((*at, f.field_type, data_bytes));
                }
            }
        }
        // one end marker per frame, each after all of that frame's octets
        assert_eq!(
            ends.iter().map(|e| (e.1, e.2)).collect::<Vec<_>>(),
            vec![
                (FieldType::HdlcFcsOk, tsi.len()),
                (FieldType::HdlcFcsOkSigEnd, tsi.len() + dcs.len()),
            ],
            "{ec:?}"
        );
        // the DCS end marker is not sent before the DCS octets have been transmitted
        let preamble = mecofax_t38::FrontEndConfig::default().v21_preamble_ms as u64;
        let dcs_done = preamble + (((tsi.len() * 8 + 24 + dcs.len() * 8) * 1000) / 300) as u64;
        assert!(ends[1].0 + 5 >= dcs_done, "{ec:?}: sig-end at {} < {dcs_done}", ends[1].0);
    }
}

/// Octets as carried by T.38 (MSB-first transmission order).
fn wire(b: &[u8]) -> Vec<u8> {
    b.iter().map(|x| x.reverse_bits()).collect()
}

#[test]
fn t38_v3_v8_and_v34_full_sequence_over_lossy_link() {
    let p_a = T38Params {
        version: 3,
        max_bit_rate: 33600,
        error_correction: ErrorCorrection::Redundancy(3),
        ..T38Params::default()
    };
    let p_b = T38Params {
        version: 3,
        max_bit_rate: 28800,
        error_correction: ErrorCorrection::Redundancy(3),
        ..T38Params::default()
    };
    let mut sim = Sim::new(p_a, p_b, Link::lossy(), 3401);

    // 1. V.8: B sends ANSam, A detects Tone::Ansam and sends CM, B detects CM and sends JM.
    sim.a.fe.execute(0, Command::Receive(RxMode::V8));
    sim.b.fe.execute(0, Command::Receive(RxMode::V8));
    sim.b.fe.execute(0, Command::SendTone(Tone::Ansam));

    let mut a_sent_cm = false;
    let mut b_sent_jm = false;
    let mut a_started_v34 = false;
    let mut b_started_v34 = false;
    let mut a_ready = None;
    let mut b_ready = None;

    sim.run(4000, |now, is_a, ev, fe| {
        if is_a && *ev == Event::ToneDetected(Tone::Ansam) && !a_sent_cm {
            a_sent_cm = true;
            fe.execute(now, Command::SendV8Menu { is_jm: false, v34_hdx: true });
        }
        if !is_a && matches!(ev, Event::V8MenuReceived { is_jm: false, v34_hdx: true }) && !b_sent_jm
        {
            b_sent_jm = true;
            fe.execute(now, Command::SendV8Menu { is_jm: true, v34_hdx: true });
        }
        if is_a && matches!(ev, Event::V8MenuReceived { is_jm: true, v34_hdx: true }) && !a_started_v34
        {
            a_started_v34 = true;
            fe.execute(now, Command::SendV8Cj);
            fe.execute(now, Command::StartV34 { role: mecofax_t30::Role::Sender, max_bit_rate: 33600 });
        }
        if !is_a && *ev == Event::V8CjReceived && !b_started_v34 {
            b_started_v34 = true;
            fe.execute(now, Command::StartV34 { role: mecofax_t30::Role::Receiver, max_bit_rate: 28800 });
        }
        if let Event::V34Ready { modulation, control_rate } = *ev {
            assert_eq!(control_rate, 1200);
            if is_a {
                a_ready = Some(modulation);
            } else {
                b_ready = Some(modulation);
            }
        }
    });

    // Both sides should have negotiated the common minimum rate (28,800 bit/s).
    assert_eq!(a_ready, Some(Modulation::V34_28800));
    assert_eq!(b_ready, Some(Modulation::V34_28800));

    // 2. Control Channel (1200 bps): B sends CSI+DIS, A receives on RxMode::V34Control.
    let t_ctrl = sim.now;
    sim.a.fe.execute(t_ctrl, Command::Receive(RxMode::V34Control));
    let dis = vec![0xFF, 0x13, 0x80, 0x00, 0xEE, 0xF8, 0x80];
    sim.b.fe.execute(t_ctrl, Command::SendV34Control { frames: vec![dis.clone()] });
    sim.run(2000, |_, _, _, _| {});
    assert!(sim.a.events.iter().any(|(_, e)| {
        matches!(e, Event::HdlcFrame { data, crc_ok: true, fast: false } if *data == dis)
    }));

    // 3. Primary Channel: A sends ECM FCD frames + RCP, B receives on RxMode::V34Primary.
    let t_pri = sim.now;
    sim.b.fe.execute(t_pri, Command::Receive(RxMode::V34Primary));
    let fcd: Vec<Vec<u8>> = (0..6u8)
        .map(|i| {
            let mut f = vec![0xFF, 0x03, 0x06, i];
            f.extend(pseudo_image(256, i as u64 + 42));
            f
        })
        .collect();
    sim.a.fe.execute(t_pri, Command::SendV34Primary { frames: fcd.clone() });
    sim.run(2500, |_, _, _, _| {});
    let got_fast: Vec<Vec<u8>> = sim
        .b
        .events
        .iter()
        .filter_map(|(_, e)| match e {
            Event::HdlcFrame { data, crc_ok: true, fast: true } => Some(data.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(got_fast, fcd);

    // 4. Rate step-down: A sends V34RateStepDown(24000), B receives Event::V34RateChanged.
    let t_sd = sim.now;
    sim.a.fe.execute(t_sd, Command::V34RateStepDown { max_bit_rate: 24000 });
    sim.run(1000, |_, _, _, _| {});
    assert!(sim.b.events.iter().any(|(_, e)| *e == Event::V34RateChanged { modulation: Modulation::V34_24000 }));
}
