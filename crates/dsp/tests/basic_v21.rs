//! V.21 channel 2 and HDLC-over-V.21 tests through the channel simulator.
mod basic_channel;
use basic_channel::*;
use mecofax_dsp::hdlc::{HdlcBitSink, HdlcEncoder, HdlcEvent, V21_PREAMBLE_FLAGS};
use mecofax_dsp::tones::ToneGenerator;
use mecofax_dsp::v21::{V21Rx, V21Tx};
use mecofax_dsp::{Modulation, RxModem, RxStatus, Training, new_rx, new_tx};

const TX_LEVEL: f32 = mecofax_dsp::DEFAULT_TX_LEVEL_DBM0;

/// Random bits after a short mark preamble; returns bit errors and the status list.
fn bits_trial(ch: &Channel, nbits: usize, seed: u64) -> (usize, Vec<RxStatus>) {
    let data = random_bits(seed, nbits);
    let mut sent = vec![true; 40];
    sent.extend_from_slice(&data);
    let audio = modulate(&mut V21Tx::new(), &mut VecSource::new(sent));
    let mut audio = ch.apply(&audio);
    audio.extend(silence(100));
    let mut rx = V21Rx::new();
    let mut rec = Recorder::default();
    demodulate(&mut rx, &audio, &mut rec);
    let (_, e) = align_errors(&rec.bits, &data, 60);
    (e, rec.status_list())
}

const UP_DOWN: [RxStatus; 3] = [RxStatus::CarrierUp, RxStatus::TrainingSucceeded, RxStatus::CarrierDown];

#[test]
fn clean_loopback() {
    let (e, st) = bits_trial(&Channel::new(1), 12_000, 1);
    assert_eq!(st, UP_DOWN);
    assert_eq!(e, 0);
}

#[test]
fn impaired_loopback_15db() {
    let mut i = 0u64;
    for codec in [Codec::ALaw, Codec::ULaw] {
        for off in [-10.0f32, 10.0] {
            for level in [-6.0f32, -25.0, -43.0] {
                i += 1;
                let ch = Channel::new(i)
                    .gain_db(level - TX_LEVEL)
                    .telephone_filter(true)
                    .freq_offset(off)
                    .clock_ppm(if i.is_multiple_of(2) { 100.0 } else { -100.0 })
                    .snr_db(15.0)
                    .leading_silence_ms(0, 500)
                    .codec(codec);
                let (e, st) = bits_trial(&ch, 10_000, 100 + i);
                assert_eq!(st, UP_DOWN, "{ch:?}");
                assert_eq!(e, 0, "{ch:?}");
            }
        }
    }
}

#[test]
fn below_threshold_no_carrier() {
    // -50 dBm0 is below the -48 dBm0 off threshold: no carrier at all
    let ch = Channel::new(3).gain_db(-50.0 - TX_LEVEL);
    let (_, st) = bits_trial(&ch, 600, 1);
    assert!(st.is_empty(), "{st:?}");
}

fn hdlc_trial(ch: &Channel, frames: &[Vec<u8>]) -> Vec<HdlcEvent> {
    let mut enc = HdlcEncoder::with_frames(V21_PREAMBLE_FLAGS, frames);
    let audio = modulate(&mut V21Tx::new(), &mut enc);
    let mut audio = ch.apply(&audio);
    audio.extend(silence(100));
    let mut rx = V21Rx::new();
    let mut sink = HdlcBitSink::new();
    demodulate(&mut rx, &audio, &mut sink);
    sink.take_events()
}

fn frames_of(ev: &[HdlcEvent]) -> Vec<(Vec<u8>, bool)> {
    ev.iter()
        .filter_map(|e| match e {
            HdlcEvent::Frame { data, crc_ok } => Some((data.clone(), *crc_ok)),
            _ => None,
        })
        .collect()
}

#[test]
fn hdlc_frames_over_v21() {
    let mut rng = Rng::new(77);
    // DIS-like, TSI-like (20 digits) and a long frame with many 0xFF/0x7E bytes
    let frames = vec![
        vec![0xFF, 0x13, 0x80, 0x00, 0xEE, 0xF8, 0x80, 0x80, 0x91, 0x80, 0x80],
        [vec![0xFF, 0x03, 0x43], b"   12345 678 90+    ".to_vec()].concat(),
        (0..120).map(|i| if i % 3 == 0 { 0xFF } else if i % 3 == 1 { 0x7E } else { rng.next_u64() as u8 }).collect(),
    ];
    for (i, codec) in [Codec::Linear, Codec::ALaw, Codec::ULaw].into_iter().enumerate() {
        let ch = Channel::new(i as u64)
            .gain_db(-15.0)
            .telephone_filter(true)
            .freq_offset(5.0)
            .snr_db(15.0)
            .leading_silence_ms(0, 300)
            .codec(codec);
        let ev = hdlc_trial(&ch, &frames);
        assert_eq!(ev.first(), Some(&HdlcEvent::Status(RxStatus::CarrierUp)));
        assert!(ev.contains(&HdlcEvent::FlagSync));
        assert_eq!(ev.last(), Some(&HdlcEvent::Status(RxStatus::CarrierDown)));
        let got = frames_of(&ev);
        assert_eq!(got.len(), 3, "{ev:?}");
        for (g, f) in got.iter().zip(&frames) {
            assert_eq!(&g.0, f);
            assert!(g.1);
        }
    }
}

#[test]
fn hdlc_preamble_duration() {
    // T.30 § 5.3.1: 1 s ± 15 % of flags before the first frame
    let mut enc = HdlcEncoder::with_frames(V21_PREAMBLE_FLAGS, [[0xFFu8, 0x13, 0x80]]);
    let audio = modulate(&mut V21Tx::new(), &mut enc);
    let preamble_s = (V21_PREAMBLE_FLAGS * 8) as f64 / 300.0;
    assert!((0.85..=1.15).contains(&preamble_s));
    assert!(audio.len() > (preamble_s * 8000.0) as usize);
}

#[test]
fn hdlc_bad_frames_flagged_at_low_snr() {
    // at very low SNR some frames are corrupted: they must be delivered with crc_ok=false
    // (or lost), never as good frames with wrong content
    let frames: Vec<Vec<u8>> = (0..20u8).map(|k| (0..40).map(|i| i ^ k).collect()).collect();
    let ch = Channel::new(5).snr_db(-1.0).codec(Codec::ALaw);
    let ev = hdlc_trial(&ch, &frames);
    for (data, ok) in frames_of(&ev) {
        if ok {
            assert!(frames.contains(&data));
        }
    }
}

#[test]
fn back_to_back_and_reset() {
    let mut audio = Vec::new();
    for k in 0..3u8 {
        let mut enc = HdlcEncoder::with_frames(10, [[0xFFu8, 0x13, k, k, k]]);
        audio.extend(modulate(&mut V21Tx::new(), &mut enc));
        audio.extend(silence(75));
    }
    let audio = Channel::new(9).snr_db(40.0).codec(Codec::ULaw).apply(&audio);
    let mut rx = new_rx(Modulation::V21, Training::Long);
    let mut sink = HdlcBitSink::new();
    demodulate(rx.as_mut(), &audio, &mut sink);
    let ev = sink.take_events();
    let st: Vec<_> = ev.iter().filter(|e| matches!(e, HdlcEvent::Status(_))).collect();
    assert_eq!(st.len(), 9);
    assert_eq!(frames_of(&ev), (0..3u8).map(|k| (vec![0xFF, 0x13, k, k, k], true)).collect::<Vec<_>>());
    rx.reset();
    let mut enc = HdlcEncoder::with_frames(10, [[0xFFu8, 0x13, 9, 9]]);
    let mut tx = new_tx(Modulation::V21, Training::Long);
    let a = modulate(tx.as_mut(), &mut enc);
    let mut sink = HdlcBitSink::new();
    demodulate(rx.as_mut(), &[a, silence(50)].concat(), &mut sink);
    assert_eq!(sink.frames(), vec![(vec![0xFF, 0x13, 9, 9], true)]);
}

fn assert_quiet(audio: &[i16], what: &str) {
    let mut rx = V21Rx::new();
    let mut sink = HdlcBitSink::new();
    demodulate(&mut rx, audio, &mut sink);
    let ev = sink.take_events();
    assert!(!ev.iter().any(|e| matches!(e, HdlcEvent::Status(RxStatus::CarrierUp))), "{what}: carrier on");
    assert!(frames_of(&ev).is_empty(), "{what}");
}

#[test]
fn no_carrier_on_tones_noise_silence() {
    let mut ced = vec![0i16; 8000 * 3];
    ToneGenerator::ced().generate(&mut ced);
    assert_quiet(&ced, "CED");
    let mut cng = vec![0i16; 8000 * 4];
    ToneGenerator::cng().generate(&mut cng);
    assert_quiet(&cng, "CNG");
    let mut ansam = vec![0i16; 8000 * 2];
    ToneGenerator::new(2100.0, -6.0, None).generate(&mut ansam);
    assert_quiet(&Channel::new(1).snr_db(20.0).codec(Codec::ALaw).apply(&ansam), "CED noisy");
    assert_quiet(&silence(3000), "silence");
    assert_quiet(&Channel::new(2).noise_dbm0(-55.0).apply(&silence(3000)), "low noise");
}

#[test]
fn no_frames_from_fast_modem() {
    let data = random_bits(1, 20000);
    let audio = modulate(new_tx(Modulation::V27ter4800, Training::Long).as_mut(), &mut VecSource::new(data));
    let mut rx = V21Rx::new();
    let mut sink = HdlcBitSink::new();
    demodulate(&mut rx, &audio, &mut sink);
    assert!(sink.frames().iter().all(|f| !f.1));
}

#[test]
fn signal_quality_reports_level() {
    let mut enc = HdlcEncoder::with_frames(40, [[1u8, 2, 3]]);
    let audio = modulate(&mut V21Tx::with_level(-20.0), &mut enc);
    let mut rx = V21Rx::new();
    let mut rec = Recorder::default();
    rx.process(&audio[..4000], &mut rec);
    let q = rx.signal_quality().unwrap();
    assert!((q + 20.0).abs() < 1.5, "{q}");
}
