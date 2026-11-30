//! Performance sweeps (ignored by default; they take a while and only print results):
//!
//! ```text
//! cargo test -p mecofax-dsp --test fast_sweep -- --ignored --nocapture
//! ```
use mecofax_dsp::qam::sim::*;
use mecofax_dsp::*;

const ALL: [Modulation; 6] = [
    Modulation::V29_7200,
    Modulation::V29_9600,
    Modulation::V17_7200,
    Modulation::V17_9600,
    Modulation::V17_12000,
    Modulation::V17_14400,
];

fn run(m: Modulation, cfg: &ChannelConfig, nbits: usize) -> Loopback {
    let bits = Rng::new(cfg.seed + 77).bits(nbits);
    let mut tx = new_tx(m, Training::Long);
    let mut rx = new_rx(m, Training::Long);
    loopback(tx.as_mut(), rx.as_mut(), cfg, &bits)
}

/// Bit errors in 50k-bit transfers for every modulation under each impairment.
#[test]
#[ignore]
fn sweep_conditions() {
    let conds: Vec<(&str, ChannelConfig)> = vec![
        ("alaw", ChannelConfig::default()),
        ("ulaw", ChannelConfig { law: Law::MuLaw, ..Default::default() }),
        ("-35dBm0", ChannelConfig { level_dbm0: -35.0, ..Default::default() }),
        ("+7Hz", ChannelConfig { freq_offset_hz: 7.0, ..Default::default() }),
        ("-7Hz", ChannelConfig { freq_offset_hz: -7.0, ..Default::default() }),
        ("+100ppm", ChannelConfig { clock_ppm: 100.0, ..Default::default() }),
        ("-100ppm", ChannelConfig { clock_ppm: -100.0, ..Default::default() }),
        ("tel", ChannelConfig { telephone: true, ..Default::default() }),
        (
            "all",
            ChannelConfig {
                telephone: true,
                freq_offset_hz: 7.0,
                clock_ppm: -100.0,
                level_dbm0: -30.0,
                law: Law::MuLaw,
                ..Default::default()
            },
        ),
    ];
    for m in ALL {
        for (name, c) in &conds {
            let r = run(m, c, 50000);
            println!("{m:?} {name}: trained={} errors={:?} snr_est={:?}", r.trained(), r.errors, r.quality);
        }
    }
}

/// CPU time per second of audio (run with `--release` for meaningful numbers).
#[test]
#[ignore]
fn cpu_cost() {
    use std::time::Instant;
    for m in ALL {
        let bits = Rng::new(1).bits(m.bit_rate() as usize * 60);
        let mut tx = new_tx(m, Training::Long);
        let t0 = Instant::now();
        let audio = transmit(tx.as_mut(), &bits);
        let ttx = t0.elapsed().as_secs_f64();
        let cfg = ChannelConfig { telephone: true, snr_db: Some(35.0), ..Default::default() };
        let line = channel(&cfg, &audio);
        let mut rx = new_rx(m, Training::Long);
        let mut sink = CollectSink::default();
        let t0 = Instant::now();
        receive(rx.as_mut(), &line, &mut sink);
        let trx = t0.elapsed().as_secs_f64();
        let secs = line.len() as f64 / 8000.0;
        let errs = count_errors(&bits, &sink.bits).map(|e| e.1);
        println!(
            "{m:?}: {secs:.1} s audio, tx {:.2} ms/s, rx {:.2} ms/s, errors {errs:?}",
            ttx * 1000.0 / secs,
            trx * 1000.0 / secs
        );
    }
}

/// Training reliability over many random channels (phase, leading silence, offsets).
#[test]
#[ignore]
fn stress_training() {
    for m in ALL {
        let snr = match m.bit_rate() {
            14400 => 30.0,
            12000 => 27.0,
            9600 => 24.0,
            _ => 21.0,
        };
        let mut bad = Vec::new();
        for seed in 0..60u64 {
            let mut rng = Rng::new(seed);
            let c = ChannelConfig {
                snr_db: Some(snr + 3.0),
                telephone: seed % 2 == 0,
                freq_offset_hz: rng.uniform() * 14.0 - 7.0,
                clock_ppm: rng.uniform() * 200.0 - 100.0,
                level_dbm0: -10.0 - 25.0 * rng.uniform() as f32,
                law: if seed % 3 == 0 { Law::MuLaw } else { Law::ALaw },
                seed: seed + 5000,
                ..Default::default()
            };
            let r = run(m, &c, 8000);
            if !r.perfect() {
                bad.push((seed, r.events.clone(), r.errors));
            }
        }
        println!("{m:?}: {} bad of 60 {:?}", bad.len(), bad);
    }
}

/// Training failures / bit errors over 4 × 50k bits per SNR (A-law, with and without the
/// telephone filter). Format: `snr:failed_trainings/bit_errors`.
#[test]
#[ignore]
fn sweep_snr() {
    for m in ALL {
        for tel in [false, true] {
            let mut line = format!("{m:?} tel={tel}:");
            for snr in 14..=30 {
                let mut fails = 0;
                let mut errs = 0;
                for seed in 0..4 {
                    let c = ChannelConfig {
                        snr_db: Some(snr as f32),
                        telephone: tel,
                        seed: seed * 1000 + snr as u64,
                        ..Default::default()
                    };
                    let r = run(m, &c, 50000);
                    if !r.trained() {
                        fails += 1;
                    } else {
                        errs += r.errors.map(|e| e.1).unwrap_or(50000);
                    }
                }
                line += &format!(" {snr}:{fails}/{errs}");
            }
            println!("{line}");
        }
    }
}
