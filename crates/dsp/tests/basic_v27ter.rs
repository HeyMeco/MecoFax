//! V.27 ter loopback tests through the channel simulator.
mod basic_channel;
use basic_channel::*;
use mecofax_dsp::v27ter::{V27terRx, V27terTx};
use mecofax_dsp::{Modulation, RxModem, RxStatus, Training, new_rx, new_tx};

struct Outcome {
    rec: Recorder,
    errors: usize,
    offset: Option<usize>,
}

fn run_with(tx: &mut V27terTx, rx: &mut dyn RxModem, ch: &Channel, nbits: usize, seed: u64) -> Outcome {
    let data = random_bits(seed, nbits);
    let audio = modulate(tx, &mut VecSource::new(data.clone()));
    let mut audio = ch.apply(&audio);
    audio.extend(silence(100));
    let mut rec = Recorder::default();
    basic_channel::demodulate(rx, &audio, &mut rec);
    let (offset, errors) = align_errors(&rec.bits, &data, 64);
    Outcome { rec, errors, offset }
}

fn run(m: Modulation, ch: &Channel, nbits: usize, seed: u64) -> Outcome {
    let mut tx = V27terTx::new(m);
    let mut rx = V27terRx::new(m);
    run_with(&mut tx, &mut rx, ch, nbits, seed)
}

fn check(m: Modulation, ch: Channel, nbits: usize, seed: u64, max_errors: usize) {
    let o = run(m, &ch, nbits, seed);
    let st = o.rec.status_list();
    assert_eq!(
        st,
        vec![RxStatus::CarrierUp, RxStatus::TrainingSucceeded, RxStatus::CarrierDown],
        "{m:?} {ch:?}: statuses {:?}",
        o.rec.statuses
    );
    // seg 5 delivers scrambled ones (descrambled = 1s) right before the data
    let ones = if m == Modulation::V27ter4800 { 24 } else { 16 };
    assert_eq!(o.offset, Some(ones), "{m:?} {ch:?}: data offset");
    assert!(o.errors <= max_errors, "{m:?} {ch:?}: {} bit errors in {nbits}", o.errors);
}

const M48: Modulation = Modulation::V27ter4800;
const M24: Modulation = Modulation::V27ter2400;

#[test]
fn clean_loopback_4800() {
    check(M48, Channel::new(1), 12_000, 1, 0);
}

#[test]
fn clean_loopback_2400() {
    check(M24, Channel::new(2), 12_000, 2, 0);
}

#[test]
fn impaired_4800() {
    for (i, codec) in [Codec::ALaw, Codec::ULaw].into_iter().enumerate() {
        let ch = Channel::new(10 + i as u64)
            .gain_db(-3.0)
            .telephone_filter(true)
            .freq_offset(if i == 0 { 7.0 } else { -7.0 })
            .clock_ppm(if i == 0 { 100.0 } else { -100.0 })
            .snr_db(25.0)
            .leading_silence_ms(0, 300)
            .codec(codec);
        check(M48, ch, 12_000, 3 + i as u64, 0);
    }
}

#[test]
fn impaired_2400() {
    for (i, codec) in [Codec::ALaw, Codec::ULaw].into_iter().enumerate() {
        let ch = Channel::new(20 + i as u64)
            .gain_db(-3.0)
            .telephone_filter(true)
            .freq_offset(if i == 0 { -7.0 } else { 7.0 })
            .clock_ppm(if i == 0 { -100.0 } else { 100.0 })
            .snr_db(20.0)
            .leading_silence_ms(0, 300)
            .codec(codec);
        check(M24, ch, 12_000, 5 + i as u64, 0);
    }
}

#[test]
fn levels() {
    // -6 dBm0 .. -43 dBm0 received level (tx at -10 dBm0)
    for (i, g) in [4.0f32, -10.0, -20.0, -30.0, -33.0].into_iter().enumerate() {
        for (j, m) in [M48, M24].into_iter().enumerate() {
            let codec = if j == 0 { Codec::ALaw } else { Codec::ULaw };
            let ch = Channel::new(30 + i as u64).gain_db(g).snr_db(25.0).codec(codec).leading_silence_ms(10, 200);
            check(m, ch, 10_000, 40 + i as u64, 0);
        }
    }
}

#[test]
fn start_phase_and_offsets_sweep() {
    // many random leading silences => arbitrary sample offsets and carrier phases
    for i in 0..12u64 {
        let m = if i % 2 == 0 { M48 } else { M24 };
        let ch = Channel::new(100 + i).leading_silence_ms(0, 50).snr_db(30.0).codec(Codec::ULaw);
        check(m, ch, 3_000, 200 + i, 0);
    }
}

#[test]
fn tep_and_short_training() {
    let ch = Channel::new(7).snr_db(30.0).telephone_filter(true).codec(Codec::ALaw);
    for m in [M48, M24] {
        let mut tx = V27terTx::new(m).with_tep(true);
        let mut rx = V27terRx::new(m);
        let o = run_with(&mut tx, &mut rx, &ch, 5000, 9);
        assert_eq!(o.rec.status_list(), vec![RxStatus::CarrierUp, RxStatus::TrainingSucceeded, RxStatus::CarrierDown], "TEP {m:?}");
        assert_eq!(o.errors, 0);
        let mut tx = V27terTx::new(m).with_short_training(true);
        let mut rx = V27terRx::new(m);
        let o = run_with(&mut tx, &mut rx, &ch, 5000, 10);
        assert_eq!(o.rec.status_list(), vec![RxStatus::CarrierUp, RxStatus::TrainingSucceeded, RxStatus::CarrierDown], "short {m:?}");
        assert_eq!(o.errors, 0);
    }
}

#[test]
fn back_to_back_transmissions() {
    for m in [M48, M24] {
        let mut rx = V27terRx::new(m);
        let mut audio = Vec::new();
        let mut datas = Vec::new();
        for k in 0..3u64 {
            let data = random_bits(50 + k, 3000);
            let mut tx = V27terTx::new(m);
            audio.extend(modulate(&mut tx, &mut VecSource::new(data.clone())));
            audio.extend(silence(75));
            datas.push(data);
        }
        let audio = Channel::new(3).snr_db(40.0).codec(Codec::ALaw).apply(&audio);
        let mut rec = Recorder::default();
        basic_channel::demodulate(&mut rx, &audio, &mut rec);
        let st = rec.status_list();
        assert_eq!(st.len(), 9, "{m:?}: {:?}", rec.statuses);
        for k in 0..3 {
            assert_eq!(&st[3 * k..3 * k + 3], &[RxStatus::CarrierUp, RxStatus::TrainingSucceeded, RxStatus::CarrierDown]);
            let start = rec.statuses[3 * k + 1].0;
            let end = rec.statuses[3 * k + 2].0;
            let (_, e) = align_errors(&rec.bits[start..end], &datas[k], 64);
            assert_eq!(e, 0, "{m:?} transmission {k}");
        }
        // after reset the receiver works again
        rx.reset();
        let o = run_with(&mut V27terTx::new(m), &mut rx, &Channel::new(4), 2000, 77);
        assert_eq!(o.errors, 0);
    }
}

fn assert_no_training(m: Modulation, audio: &[i16], what: &str) {
    let mut rx = V27terRx::new(m);
    let mut rec = Recorder::default();
    basic_channel::demodulate(&mut rx, audio, &mut rec);
    assert_eq!(rec.count(RxStatus::TrainingSucceeded), 0, "{what} {m:?}: {:?}", rec.statuses);
    assert!(rec.bits.is_empty(), "{what}: bits delivered");
}

#[test]
fn no_false_training() {
    use mecofax_dsp::tones::ToneGenerator;
    let mut rng = Rng::new(5);
    let noise: Vec<i16> = (0..8000 * 3).map(|_| (rng.gaussian() * 4000.0) as i16).collect();
    let mut ced = vec![0i16; 8000 * 3];
    ToneGenerator::ced().generate(&mut ced);
    let mut cng = vec![0i16; 8000 * 4];
    ToneGenerator::cng().generate(&mut cng);
    let carrier = {
        let mut v = vec![0i16; 8000 * 2];
        ToneGenerator::new(1800.0, -10.0, None).generate(&mut v);
        v
    };
    // V.21 HDLC flags
    let v21 = {
        let mut tx = new_tx(Modulation::V21, Training::Long);
        let mut src = mecofax_dsp::hdlc::HdlcEncoder::with_frames(60, [[0xFFu8, 0x13, 0x80, 1, 2, 3]]);
        modulate(tx.as_mut(), &mut src)
    };
    for m in [M48, M24] {
        assert_no_training(m, &silence(2000), "silence");
        assert_no_training(m, &noise, "noise");
        assert_no_training(m, &ced, "CED");
        assert_no_training(m, &cng, "CNG");
        assert_no_training(m, &carrier, "carrier");
        assert_no_training(m, &v21, "V.21");
    }
    // the other V.27ter rate must not train either
    let a48 = modulate(&mut V27terTx::new(M48), &mut VecSource::new(random_bits(1, 2000)));
    let a24 = modulate(&mut V27terTx::new(M24), &mut VecSource::new(random_bits(1, 2000)));
    assert_no_training(M24, &a48, "4800 into 2400");
    assert_no_training(M48, &a24, "2400 into 4800");
}

#[test]
fn factory_functions() {
    for m in [M48, M24] {
        let mut tx = new_tx(m, Training::Long);
        let mut rx = new_rx(m, Training::Long);
        assert_eq!(tx.modulation(), m);
        assert_eq!(rx.modulation(), m);
        let data = random_bits(3, 1000);
        let audio = modulate(tx.as_mut(), &mut VecSource::new(data.clone()));
        let mut rec = Recorder::default();
        basic_channel::demodulate(rx.as_mut(), &audio, &mut rec);
        rx.process(&silence(100), &mut rec);
        assert_eq!(align_errors(&rec.bits, &data, 64).1, 0);
        assert!(rx.signal_quality().is_none());
    }
}

#[test]
fn tx_spectrum_and_timing() {
    // Table 3: long training without protection is 708 ms (4800) / 943 ms (2400);
    // the turn-off sequence (Table 5) adds 10 ms of scrambled ones and 20 ms of silence.
    for (m, train_ms, bits_per_s) in [(M48, 707.5, 4800.0), (M24, 943.3, 2400.0)] {
        let n = 4800;
        let audio = modulate(&mut V27terTx::new(m), &mut VecSource::new(random_bits(9, n)));
        let ms = audio.len() as f64 / 8.0;
        let baud = if m == M48 { 1600.0 } else { 1200.0 };
        // + 10 ms of scrambled ones + 20 ms silence + the pulse tails (2 x 4 symbols)
        let want = train_ms + n as f64 / bits_per_s * 1000.0 + 30.0 + 8000.0 / baud;
        assert!((ms - want).abs() < 2.0, "{m:?}: {ms} ms vs {want}");
        // turn-off segment B: the last 20 ms carry no energy
        assert!(audio[audio.len() - 160..].iter().all(|&s| s == 0));
        // level of the data part ~ -10 dBm0
        let l = mecofax_dsp::common::level_dbm0(&audio[8000..audio.len() - 400]);
        assert!((l + 10.0).abs() < 0.7, "{m:?} level {l}");
    }
}
