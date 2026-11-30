//! V.17 loopback tests through the simulated telephone channel.
use mecofax_dsp::qam::sim::*;
use mecofax_dsp::*;

const NBITS: usize = 50_000;

fn bits(seed: u64) -> Vec<bool> {
    Rng::new(seed).bits(NBITS)
}

fn check(m: Modulation, cfg: ChannelConfig, data: &[bool]) {
    let mut tx = new_tx(m, Training::Long);
    let mut rx = new_rx(m, Training::Long);
    let r = loopback(tx.as_mut(), rx.as_mut(), &cfg, data);
    assert!(r.perfect(), "{m:?} {cfg:?}: {:?} errors {:?} q {:?}", r.events, r.errors, r.quality);
    assert_eq!(r.events.first().map(|e| e.1), Some(RxStatus::CarrierUp));
    assert_eq!(r.events.iter().filter(|e| e.1 == RxStatus::TrainingFailed).count(), 0);
}

macro_rules! v17_tests {
    ($name:ident, $m:expr, $snr:expr) => {
        mod $name {
            use super::*;
            const M: Modulation = $m;

            #[test]
            fn alaw() {
                check(M, ChannelConfig { law: Law::ALaw, seed: 11, ..Default::default() }, &bits(1));
            }

            #[test]
            fn ulaw() {
                check(M, ChannelConfig { law: Law::MuLaw, seed: 12, ..Default::default() }, &bits(2));
            }

            #[test]
            fn levels() {
                for (i, level) in [-10.0, -20.0, -30.0, -35.0].into_iter().enumerate() {
                    let cfg = ChannelConfig { level_dbm0: level, seed: 20 + i as u64, ..Default::default() };
                    check(M, cfg, &bits(3 + i as u64));
                }
            }

            #[test]
            fn freq_offset() {
                for (i, f) in [7.0, -7.0].into_iter().enumerate() {
                    let cfg = ChannelConfig { freq_offset_hz: f, seed: 30 + i as u64, ..Default::default() };
                    check(M, cfg, &bits(7 + i as u64));
                }
            }

            #[test]
            fn clock_offset() {
                for (i, ppm) in [100.0, -100.0].into_iter().enumerate() {
                    let cfg = ChannelConfig { clock_ppm: ppm, seed: 40 + i as u64, ..Default::default() };
                    check(M, cfg, &bits(9 + i as u64));
                }
            }

            #[test]
            fn telephone_filter() {
                check(M, ChannelConfig { telephone: true, seed: 50, ..Default::default() }, &bits(11));
            }

            #[test]
            fn awgn() {
                for seed in 0..2 {
                    let cfg = ChannelConfig { snr_db: Some($snr), seed: 60 + seed, ..Default::default() };
                    check(M, cfg, &bits(12 + seed));
                }
            }

            #[test]
            fn everything_combined() {
                let cfg = ChannelConfig {
                    law: Law::MuLaw,
                    level_dbm0: -30.0,
                    snr_db: Some($snr + 3.0),
                    freq_offset_hz: 7.0,
                    clock_ppm: -100.0,
                    telephone: true,
                    seed: 70,
                    ..Default::default()
                };
                check(M, cfg, &bits(14));
            }

            #[test]
            fn tcf_zeros() {
                // T.30 TCF: 1.5 s of zeros.
                let n = M.bit_rate() as usize * 3 / 2;
                let zeros = vec![false; n];
                let mut tx = new_tx(M, Training::Long);
                let mut rx = new_rx(M, Training::Long);
                let cfg = ChannelConfig { telephone: true, seed: 80, ..Default::default() };
                let r = loopback(tx.as_mut(), rx.as_mut(), &cfg, &zeros);
                assert!(r.perfect(), "{:?} {:?}", r.events, r.errors);
            }

            #[test]
            fn short_train_after_long_train() {
                // Same receiver instance: long train (TCF), reset, then short trains
                // (pages) that rely on the equalizer kept from the long train.
                let cfg = |seed| ChannelConfig {
                    telephone: true,
                    snr_db: Some($snr + 3.0),
                    freq_offset_hz: 3.0,
                    clock_ppm: 50.0,
                    seed,
                    ..Default::default()
                };
                let mut rx = new_rx(M, Training::Short);
                let mut tx = new_tx(M, Training::Long);
                let tcf = vec![false; M.bit_rate() as usize * 3 / 2];
                assert!(loopback(tx.as_mut(), rx.as_mut(), &cfg(100), &tcf).perfect());
                for page in 0..3 {
                    rx.reset();
                    let mut tx = new_tx(M, Training::Short);
                    let data = bits(200 + page);
                    let r = loopback(tx.as_mut(), rx.as_mut(), &cfg(101 + page), &data);
                    assert!(r.perfect(), "page {page}: {:?} {:?}", r.events, r.errors);
                }
            }

            #[test]
            fn short_train_duration() {
                let mut tx = new_tx(M, Training::Short);
                let audio = transmit(tx.as_mut(), &[]);
                // 256 + 38 + 48 training symbols, 32 + 48 turn-off symbols, filter tail.
                let syms = audio.len() as f64 * 2400.0 / 8000.0;
                assert!((422.0..430.0).contains(&syms), "{syms}");
                let mut tx = new_tx(M, Training::Long);
                let audio = transmit(tx.as_mut(), &[]);
                let syms = audio.len() as f64 * 2400.0 / 8000.0;
                assert!((3424.0..3432.0).contains(&syms), "{syms}");
            }

            #[test]
            fn long_train_into_short_receiver() {
                // A receiver expecting a short train with no saved equalizer still
                // recognises a long train.
                let mut tx = new_tx(M, Training::Long);
                let mut rx = new_rx(M, Training::Short);
                let cfg = ChannelConfig { telephone: true, seed: 110, ..Default::default() };
                let r = loopback(tx.as_mut(), rx.as_mut(), &cfg, &bits(17));
                assert!(r.perfect(), "{:?} {:?}", r.events, r.errors);
            }

            #[test]
            fn talker_echo_protection_tone() {
                // Optional TEP (§5.3): 190 ms of unmodulated carrier and 20 ms of silence
                // before the training.
                let data = bits(18);
                let mut audio = tone(1800.0, -10.0, 1520);
                audio.extend(std::iter::repeat_n(0, 160));
                let mut tx = new_tx(M, Training::Long);
                audio.extend(transmit(tx.as_mut(), &data));
                let line = channel(&ChannelConfig { telephone: true, seed: 120, ..Default::default() }, &audio);
                let mut rx = new_rx(M, Training::Long);
                let mut sink = CollectSink::default();
                receive(rx.as_mut(), &line, &mut sink);
                assert_eq!(sink.count(RxStatus::TrainingSucceeded), 1, "{:?}", sink.events);
                assert_eq!(sink.count(RxStatus::TrainingFailed), 0, "{:?}", sink.events);
                assert_eq!(count_errors(&data, &sink.bits).map(|e| e.1), Some(0));
            }

            #[test]
            fn back_to_back() {
                let a = bits(15);
                let b = bits(16);
                let mut tx1 = new_tx(M, Training::Long);
                let mut tx2 = new_tx(M, Training::Short);
                let mut audio = transmit(tx1.as_mut(), &a);
                audio.extend(std::iter::repeat_n(0, 600)); // 75 ms gap
                audio.extend(transmit(tx2.as_mut(), &b));
                let cfg = ChannelConfig { telephone: true, seed: 90, ..Default::default() };
                let line = channel(&cfg, &audio);
                let mut rx = new_rx(M, Training::Long);
                let mut sink = CollectSink::default();
                receive(rx.as_mut(), &line, &mut sink);
                assert_eq!(sink.count(RxStatus::TrainingSucceeded), 2, "{:?}", sink.events);
                assert_eq!(sink.count(RxStatus::CarrierDown), 2, "{:?}", sink.events);
                let second = sink.events.iter().filter(|e| e.1 == RxStatus::TrainingSucceeded).nth(1).unwrap().0;
                assert_eq!(count_errors(&a, &sink.bits[..second]).map(|e| e.1), Some(0));
                assert_eq!(count_errors(&b, &sink.bits[second..]).map(|e| e.1), Some(0));
            }
        }
    };
}

v17_tests!(v17_14400, Modulation::V17_14400, 30.0);
v17_tests!(v17_12000, Modulation::V17_12000, 27.0);
v17_tests!(v17_9600, Modulation::V17_9600, 24.0);
v17_tests!(v17_7200, Modulation::V17_7200, 21.0);
