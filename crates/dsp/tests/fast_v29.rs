//! V.29 loopback tests through the simulated telephone channel.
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

macro_rules! v29_tests {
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
                    freq_offset_hz: -7.0,
                    clock_ppm: 100.0,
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
            fn back_to_back() {
                let a = bits(15);
                let b = bits(16);
                let mut tx1 = new_tx(M, Training::Long);
                let mut tx2 = new_tx(M, Training::Long);
                let mut audio = transmit(tx1.as_mut(), &a);
                audio.extend(std::iter::repeat_n(0, 600)); // 75 ms gap
                audio.extend(transmit(tx2.as_mut(), &b));
                let line = channel(&ChannelConfig { seed: 90, ..Default::default() }, &audio);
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

v29_tests!(v29_9600, Modulation::V29_9600, 24.0);
v29_tests!(v29_7200, Modulation::V29_7200, 21.0);

#[test]
fn transmit_level_and_duration() {
    let mut tx = new_tx(Modulation::V29_9600, Training::Long);
    let audio = transmit(tx.as_mut(), &bits(99)[..9600]);
    // 608 training symbols + 2400 data symbols + 32 trailer, plus the filter tail.
    let syms = audio.len() as f64 * 2400.0 / 8000.0;
    assert!((3040.0..3060.0).contains(&syms), "{syms}");
    // Segment 1 is silent.
    assert!(audio[..150].iter().all(|&s| s.abs() < 50));
    let data = &audio[3000..9000];
    let rms = (data.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / data.len() as f64).sqrt();
    let dbm0 = 20.0 * (rms / mecofax_dsp::qam::filters::dbm0_to_rms(0.0) as f64).log10();
    assert!((dbm0 + 10.0).abs() < 0.5, "{dbm0}");
}
