//! Tone detection robustness and G.711 round trips through the channel simulator.
mod basic_channel;
use basic_channel::*;
use mecofax_dsp::g711::Law;
use mecofax_dsp::hdlc::HdlcEncoder;
use mecofax_dsp::tones::{DetectedTone, EnergyDetector, ToneDetector, ToneGenerator};
use mecofax_dsp::{Modulation, Training, new_tx};

fn detect(audio: &[i16]) -> Vec<DetectedTone> {
    let mut d = ToneDetector::new();
    audio.chunks(160).flat_map(|c| d.process(c)).collect()
}

fn tone(g: &mut ToneGenerator, ms: usize) -> Vec<i16> {
    let mut v = vec![0i16; ms * 8];
    let n = g.generate(&mut v);
    v.truncate(n);
    v
}

/// Speech-like test signal: voiced segments (harmonics of a gliding pitch with formant
/// weighting), syllabic amplitude modulation and noisy fricatives.
fn speech_like(seed: u64, seconds: usize) -> Vec<i16> {
    let mut rng = Rng::new(seed);
    let mut out = Vec::with_capacity(seconds * 8000);
    let mut phase = vec![0f64; 40];
    for n in 0..seconds * 8000 {
        let t = n as f64 / 8000.0;
        let syll = (t * 4.0).fract();
        let voiced = (t * 1.3).fract() < 0.7;
        let env = (std::f64::consts::PI * syll).sin().powi(2);
        let f0 = 120.0 + 60.0 * (t * 0.9).sin();
        let mut v = 0.0;
        if voiced {
            for (h, ph) in phase.iter_mut().enumerate() {
                let f = f0 * (h + 1) as f64;
                if f > 3500.0 {
                    break;
                }
                *ph += 2.0 * std::f64::consts::PI * f / 8000.0;
                // formants around 500, 1500, 2500 Hz
                let w = (-((f - 500.0) / 200.0).powi(2)).exp()
                    + 0.6 * (-((f - 1500.0) / 250.0).powi(2)).exp()
                    + 0.4 * (-((f - 2500.0) / 300.0).powi(2)).exp()
                    + 0.05;
                v += w * ph.sin();
            }
            v *= 3000.0;
        } else {
            v = rng.gaussian() * 1500.0;
        }
        out.push((v * env).clamp(-32000.0, 32000.0) as i16);
    }
    out
}

#[test]
fn cng_ced_through_impaired_channel() {
    for (i, codec) in [Codec::ALaw, Codec::ULaw].into_iter().enumerate() {
        let ch = Channel::new(i as u64)
            .gain_db(-20.0)
            .telephone_filter(true)
            .freq_offset(8.0)
            .snr_db(15.0)
            .leading_silence_ms(0, 500)
            .codec(codec);
        let a = ch.apply(&tone(&mut ToneGenerator::cng(), 8000));
        assert_eq!(detect(&a), vec![DetectedTone::Cng; 3]);
        let a = ch.apply(&tone(&mut ToneGenerator::ced(), 4000));
        assert_eq!(detect(&a), vec![DetectedTone::Ced]);
    }
}

#[test]
fn ansam_detected_as_ced() {
    // 2100 Hz with 15 Hz, 20 % amplitude modulation (V.8 ANSam)
    let a: Vec<i16> = (0..8000 * 2)
        .map(|n| {
            let t = n as f64 / 8000.0;
            let am = 1.0 + 0.2 * (2.0 * std::f64::consts::PI * 15.0 * t).sin();
            (5000.0 * am * (2.0 * std::f64::consts::PI * 2100.0 * t).sin()) as i16
        })
        .collect();
    assert_eq!(detect(&a), vec![DetectedTone::Ced]);
}

#[test]
fn no_false_tones() {
    let a = speech_like(1, 20);
    assert!(detect(&a).is_empty(), "speech-like");
    let a = Channel::new(1).noise_dbm0(-20.0).apply(&vec![0; 8000 * 5]);
    assert!(detect(&a).is_empty(), "noise");
    // V.21 HDLC preamble and frames
    let mut enc = HdlcEncoder::with_frames(100, [[0xFFu8, 0x13, 0x80, 0, 0, 0, 0]]);
    let a = modulate(new_tx(Modulation::V21, Training::Long).as_mut(), &mut enc);
    assert!(detect(&a).is_empty(), "V.21");
    // V.27 ter (incl. training reversals at 1000/2600 Hz) and V.21 marks
    for m in [Modulation::V27ter4800, Modulation::V27ter2400] {
        let a = modulate(new_tx(m, Training::Long).as_mut(), &mut VecSource::new(random_bits(1, 10_000)));
        assert!(detect(&a).is_empty(), "{m:?}");
    }
}

#[test]
fn energy_detector_on_modem_signal() {
    let mut enc = HdlcEncoder::with_frames(30, [[0xFFu8, 0x13, 0x80]]);
    let mut a = vec![0i16; 4000];
    a.extend(modulate(new_tx(Modulation::V21, Training::Long).as_mut(), &mut enc));
    a.extend(vec![0i16; 4000]);
    let mut e = EnergyDetector::default();
    let mut changes = Vec::new();
    for c in a.chunks(80) {
        if let Some(s) = e.process(c) {
            changes.push(s);
        }
    }
    assert_eq!(changes, vec![true, false]);
}

#[test]
fn g711_round_trip_snr() {
    // SQNR of a -10 dBm0 sine through A-law / µ-law is ~ 38 dB (G.711 / G.712 masks)
    let x = tone(&mut ToneGenerator::new(1004.0, -10.0, Some(1000)), 1000);
    for law in [Law::ALaw, Law::ULaw] {
        let y = law.decode_vec(&law.encode_vec(&x));
        let sig: f64 = x.iter().map(|&v| (v as f64).powi(2)).sum();
        let err: f64 = x.iter().zip(&y).map(|(&a, &b)| ((a - b) as f64).powi(2)).sum();
        let snr = 10.0 * (sig / err).log10();
        assert!(snr > 33.0, "{law:?} SQNR {snr}");
    }
}
