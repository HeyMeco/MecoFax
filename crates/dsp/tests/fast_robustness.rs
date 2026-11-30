//! The fast receivers must never report `TrainingSucceeded` for anything but their own
//! training sequence.
use mecofax_dsp::qam::sim::*;
use mecofax_dsp::*;

const V29: [Modulation; 2] = [Modulation::V29_9600, Modulation::V29_7200];
const V17: [Modulation; 4] =
    [Modulation::V17_14400, Modulation::V17_12000, Modulation::V17_9600, Modulation::V17_7200];

fn all() -> Vec<Modulation> {
    V29.iter().chain(V17.iter()).copied().collect()
}

fn run_rx(m: Modulation, training: Training, audio: &[i16]) -> CollectSink {
    let mut rx = new_rx(m, training);
    let mut sink = CollectSink::default();
    receive(rx.as_mut(), audio, &mut sink);
    sink
}

fn assert_no_training(m: Modulation, what: &str, audio: &[i16]) {
    for training in [Training::Long, Training::Short] {
        let sink = run_rx(m, training, audio);
        assert_eq!(sink.count(RxStatus::TrainingSucceeded), 0, "{m:?} trained on {what}: {:?}", sink.events);
        assert!(sink.bits.is_empty(), "{m:?} produced bits on {what}");
    }
}

#[test]
fn constructors() {
    for m in all() {
        for t in [Training::Long, Training::Short] {
            assert_eq!(new_tx(m, t).modulation(), m);
            assert_eq!(new_rx(m, t).modulation(), m);
            assert!(!new_tx(m, t).is_done());
        }
    }
}

#[test]
fn silence() {
    let audio = vec![0i16; 8000 * 5];
    for m in all() {
        let sink = run_rx(m, Training::Long, &audio);
        assert!(sink.events.is_empty(), "{m:?}: {:?}", sink.events);
    }
}

#[test]
fn white_noise() {
    for (i, level) in [-40.0, -25.0, -10.0].into_iter().enumerate() {
        let audio = noise(level, 8000 * 4, i as u64);
        for m in all() {
            assert_no_training(m, "noise", &audio);
        }
    }
}

#[test]
fn ced_and_cng() {
    let mut ced = tone(2100.0, -12.0, 8000 * 3);
    ced.extend(vec![0; 800]);
    let mut cng = Vec::new();
    for _ in 0..2 {
        cng.extend(tone(1100.0, -12.0, 4000));
        cng.extend(vec![0i16; 8000]);
    }
    for m in all() {
        assert_no_training(m, "CED", &ced);
        assert_no_training(m, "CNG", &cng);
    }
}

#[test]
fn other_tones() {
    // Unmodulated carriers and tones at the alternation frequencies.
    for f in [500.0, 600.0, 1700.0, 1800.0, 2900.0, 3000.0] {
        let audio = tone(f, -15.0, 8000 * 2);
        for m in all() {
            assert_no_training(m, &format!("{f} Hz"), &audio);
        }
    }
}

#[test]
fn v21_signalling() {
    let mut rng = Rng::new(5);
    // Preamble flags followed by random frame content.
    let mut bits = Vec::new();
    for _ in 0..40 {
        bits.extend([false, true, true, true, true, true, true, false]);
    }
    bits.extend(rng.bits(600));
    for level in [-10.0, -30.0] {
        let audio = v21_fsk(&bits, level);
        for m in all() {
            assert_no_training(m, "V.21", &audio);
        }
    }
}

#[test]
fn v29_receiver_ignores_v17() {
    let data = Rng::new(1).bits(20_000);
    for tm in V17 {
        for training in [Training::Long, Training::Short] {
            let mut tx = new_tx(tm, training);
            let audio = channel(&ChannelConfig { seed: 3, ..Default::default() }, &transmit(tx.as_mut(), &data));
            for rm in V29 {
                assert_no_training(rm, &format!("{tm:?} {training:?}"), &audio);
            }
        }
    }
}

#[test]
fn v17_receiver_ignores_v29() {
    let data = Rng::new(2).bits(20_000);
    for tm in V29 {
        let mut tx = new_tx(tm, Training::Long);
        let audio = channel(&ChannelConfig { seed: 4, ..Default::default() }, &transmit(tx.as_mut(), &data));
        for rm in V17 {
            assert_no_training(rm, &format!("{tm:?}"), &audio);
        }
    }
}

#[test]
fn wrong_rate_is_rejected() {
    let data = Rng::new(3).bits(20_000);
    for family in [&V29[..], &V17[..]] {
        for &tm in family {
            let mut tx = new_tx(tm, Training::Long);
            let audio = channel(&ChannelConfig { seed: 5, ..Default::default() }, &transmit(tx.as_mut(), &data));
            for &rm in family {
                if rm != tm {
                    let sink = run_rx(rm, Training::Long, &audio);
                    assert_eq!(sink.count(RxStatus::TrainingSucceeded), 0, "{rm:?} trained on {tm:?}");
                    assert!(sink.count(RxStatus::TrainingFailed) >= 1, "{rm:?} on {tm:?}: {:?}", sink.events);
                }
            }
        }
    }
}

#[test]
fn trains_after_v21_and_noise() {
    // A receiver listening through V.21 signalling, a 75 ms gap and then the fast modem
    // training must still train and receive the TCF correctly.
    let mut rng = Rng::new(9);
    let fsk = v21_fsk(&rng.bits(300), -12.0);
    for m in all() {
        let tcf = vec![false; m.bit_rate() as usize * 3 / 2];
        let mut tx = new_tx(m, Training::Long);
        let mut audio = fsk.clone();
        audio.extend(vec![0; 600]);
        audio.extend(transmit(tx.as_mut(), &tcf));
        let line = channel(&ChannelConfig { telephone: true, snr_db: Some(35.0), seed: 6, ..Default::default() }, &audio);
        let mut rx = new_rx(m, Training::Long);
        let mut sink = CollectSink::default();
        receive(rx.as_mut(), &line, &mut sink);
        assert_eq!(sink.count(RxStatus::TrainingSucceeded), 1, "{m:?}: {:?}", sink.events);
        let start = sink.events.iter().find(|e| e.1 == RxStatus::TrainingSucceeded).unwrap().0;
        assert_eq!(count_errors(&tcf, &sink.bits[start..]).map(|e| e.1), Some(0), "{m:?}");
    }
}

#[test]
fn reset_returns_to_idle() {
    for m in all() {
        let data = Rng::new(4).bits(5000);
        let mut tx = new_tx(m, Training::Long);
        let audio = transmit(tx.as_mut(), &data);
        let mut rx = new_rx(m, Training::Long);
        let mut sink = CollectSink::default();
        // Interrupt in the middle of the data, reset, then receive a full transmission.
        receive(rx.as_mut(), &audio[..audio.len() * 3 / 4], &mut sink);
        rx.reset();
        let mut sink = CollectSink::default();
        let mut tx = new_tx(m, Training::Long);
        let mut a2 = vec![0i16; 400];
        a2.extend(transmit(tx.as_mut(), &data));
        a2.extend(vec![0; 800]);
        receive(rx.as_mut(), &a2, &mut sink);
        assert_eq!(sink.count(RxStatus::TrainingSucceeded), 1, "{m:?}: {:?}", sink.events);
        assert_eq!(count_errors(&data, &sink.bits).map(|e| e.1), Some(0), "{m:?}");
        assert!(rx.signal_quality().unwrap() > 25.0);
    }
}
