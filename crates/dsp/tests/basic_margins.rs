//! Performance margin sweeps (ignored by default; run with `--ignored --nocapture`).
mod basic_channel;
use basic_channel::*;
use mecofax_dsp::{Modulation, RxStatus, Training, new_rx, new_tx};

fn trial(m: Modulation, snr: f32, seed: u64, nbits: usize, full: bool) -> (bool, usize) {
    let data = random_bits(seed, nbits);
    let mut tx = new_tx(m, Training::Long);
    // V.21 has no training: send a preamble of marks (as T.30's flag preamble would)
    let mut sent = if m == Modulation::V21 { vec![true; 60] } else { Vec::new() };
    sent.extend_from_slice(&data);
    let audio = modulate(tx.as_mut(), &mut VecSource::new(sent));
    let mut ch = Channel::new(seed).snr_db(snr).codec(if seed.is_multiple_of(2) { Codec::ALaw } else { Codec::ULaw });
    if full {
        let off = [-7.0f32, 7.0, -10.0, 10.0][seed as usize % 4];
        let off = if m == Modulation::V21 { off } else { off.clamp(-7.0, 7.0) };
        ch = ch
            .telephone_filter(true)
            .freq_offset(off)
            .clock_ppm(if seed.is_multiple_of(3) { 100.0 } else { -100.0 })
            .gain_db(-((seed % 30) as f32))
            .leading_silence_ms(0, 200);
    }
    let mut audio = ch.apply(&audio);
    audio.extend(silence(100));
    let mut rx = new_rx(m, Training::Long);
    let mut rec = Recorder::default();
    demodulate(rx.as_mut(), &audio, &mut rec);
    let trained = rec.count(RxStatus::TrainingSucceeded) == 1;
    let (_, e) = align_errors(&rec.bits, &data, 200);
    (trained, e)
}

#[test]
#[ignore]
fn sweep() {
    let only = std::env::var("SWEEP").unwrap_or_default();
    for (m, snrs) in [
        (Modulation::V27ter4800, [12.0f32, 15.0, 18.0, 21.0, 25.0]),
        (Modulation::V27ter2400, [8.0, 10.0, 12.0, 15.0, 20.0]),
        (Modulation::V21, [6.0, 8.0, 10.0, 12.0, 15.0]),
    ] {
        if !only.is_empty() && !format!("{m:?}").contains(&only) {
            continue;
        }
        for full in [false, true] {
            for snr in snrs {
                let mut fails = 0;
                let mut errs = 0;
                let trials = 20;
                for s in 0..trials {
                    let (t, e) = trial(m, snr, 1000 + s, 10_000, full);
                    if !t {
                        fails += 1;
                    }
                    errs += e;
                }
                println!("{m:?} full={full} snr={snr}: train fails {fails}/{trials}, BER {:.2e}", errs as f64 / (trials * 10_000) as f64);
            }
        }
    }
}
