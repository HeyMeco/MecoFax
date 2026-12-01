//! Integration tests for ITU-T V.8 and V.34 (Super G3, up to 33,600 bit/s) DSP.

use mecofax_dsp::bits::{ByteBitSink, ByteBitSource};
use mecofax_dsp::common::sim::{Channel, Codec};
use mecofax_dsp::v34::{
    MphMessage, ProbeAnalyzer, ProbeGenerator, ScramblerPoly, SymbolRate, V34ControlRx,
    V34ControlTx, V34Params, V34Rx, V34Tx,
};
use mecofax_dsp::v8::{AnsamDetector, AnsamGenerator, AnswerTone, V8Menu, V8Rx, V8RxEvent, V8Tx};
use mecofax_dsp::{
    DEFAULT_TX_LEVEL_DBM0, Modulation, RxModem, RxStatus, Training, TxModem, new_rx, new_tx,
};

fn gen_all(tx: &mut dyn TxModem, payload: &[u8]) -> Vec<i16> {
    let mut src = ByteBitSource::new(payload.to_vec());
    let mut out = vec![0i16; 800];
    let mut buf = [0i16; 160];
    loop {
        let n = tx.generate(&mut src, &mut buf);
        out.extend_from_slice(&buf[..n]);
        if n < buf.len() {
            break;
        }
    }
    out.extend(vec![0i16; 1600]);
    out
}

#[test]
fn v8_ansam_cm_jm_cj_through_alaw_and_noise() {
    let mut ansam = AnsamGenerator::new(1500);
    let mut samples = vec![0i16; 12000];
    ansam.generate(&mut samples);
    let noisy = Channel::new(8).codec(Codec::ALaw).snr_db(22.0).apply(&samples);
    let mut det = AnsamDetector::new();
    let mut got = None;
    for chunk in noisy.chunks(160) {
        if let Some(t) = det.process(chunk) {
            got = Some(t);
            break;
        }
    }
    assert_eq!(got, Some(AnswerTone::Ansam));

    let cm = V8Menu::fax_v34_hdx();
    let mut tx = V8Tx::menu(false, &cm, 3);
    let mut audio = vec![0i16; 400];
    let mut buf = [0i16; 160];
    while !tx.is_done() {
        let n = tx.generate(&mut buf);
        audio.extend_from_slice(&buf[..n]);
    }
    audio.extend(vec![0i16; 400]);
    let impaired = Channel::new(81).codec(Codec::ALaw).snr_db(20.0).freq_offset(3.0).apply(&audio);
    let mut rx = V8Rx::new();
    let mut events = Vec::new();
    for chunk in impaired.chunks(160) {
        events.extend(rx.process(chunk));
    }
    assert!(events.iter().any(|e| matches!(e, V8RxEvent::Menu { is_jm: false, menu } if menu.v34_hdx)));
}

#[test]
fn v34_probe_and_mph_negotiate_clean_and_bandlimited_lines() {
    let mut pgen = ProbeGenerator::new(260);
    let mut audio = vec![0i16; 2400];
    pgen.generate(&mut audio);

    let clean = Channel::new(10).codec(Codec::ALaw).apply(&audio);
    let mut a1 = ProbeAnalyzer::new();
    for chunk in clean.chunks(160) {
        a1.push(chunk);
    }
    let rec_clean = a1.finish().recommend(33600);
    assert!(rec_clean.bit_rate >= 28800, "clean A-law rec={rec_clean:?}");

    let pstn = Channel::new(11).telephone_filter(true).snr_db(24.0).codec(Codec::ULaw).apply(&audio);
    let mut a2 = ProbeAnalyzer::new();
    for chunk in pstn.chunks(160) {
        a2.push(chunk);
    }
    let rec_pstn = a2.finish().recommend(33600);
    assert!(rec_pstn.bit_rate >= 12000 && rec_pstn.bit_rate <= 28800, "pstn rec={rec_pstn:?}");

    let mph = MphMessage {
        max_bit_rate: rec_clean.bit_rate,
        control_rate: 1200,
        symbol_rate: rec_clean.symbol_rate,
        high_carrier: true,
        ack: false,
    };
    let mut ctrl_tx = V34ControlTx::new(true);
    let pcm = gen_all(&mut ctrl_tx, &mph.encode());
    let impaired = Channel::new(12).codec(Codec::ALaw).snr_db(20.0).apply(&pcm);
    let mut ctrl_rx = V34ControlRx::new(true);
    let mut sink = ByteBitSink::new();
    ctrl_rx.process(&impaired, &mut sink);
    assert!(sink.statuses.contains(&RxStatus::TrainingSucceeded));
    let decoded = sink.bytes.windows(6).find_map(MphMessage::decode);
    assert_eq!(decoded, Some(mph));
}

#[test]
fn v34_primary_factory_and_rates_with_impairments() {
    let payload: Vec<u8> = (0..1024usize).map(|i| ((i * 131 + 7) & 0xFF) as u8).collect();
    for (m, ch) in [
        (Modulation::V34_14400, Channel::new(1).codec(Codec::ALaw).snr_db(24.0).freq_offset(3.0)),
        (Modulation::V34_24000, Channel::new(2).codec(Codec::ULaw).snr_db(30.0).clock_ppm(35.0)),
        (Modulation::V34_28800, Channel::new(3).codec(Codec::ALaw).gain_db(-12.0).freq_offset(-2.0)),
        (Modulation::V34_33600, Channel::new(4).codec(Codec::ALaw).gain_db(-6.0).clock_ppm(-25.0)),
    ] {
        let mut tx = new_tx(m, Training::Long);
        let audio = ch.apply(&gen_all(tx.as_mut(), &payload));
        let mut rx = new_rx(m, Training::Long);
        let mut sink = ByteBitSink::new();
        rx.process(&audio, &mut sink);
        assert!(sink.statuses.contains(&RxStatus::TrainingSucceeded), "{m:?}: {:?}", sink.statuses);
        assert_eq!(&sink.bytes[..payload.len()], &payload[..], "{m:?}");
    }
}

#[test]
fn v34_primary_2400_baud_over_pstn_filter() {
    let sr = SymbolRate::S2400;
    for (bps, snr) in [(14400u32, 24.0f32), (16800, 28.0), (19200, 32.0)] {
        let params = V34Params::new(bps, sr, sr.default_carrier_hz()).unwrap();
        let payload: Vec<u8> = (0..800usize).map(|i| ((i * 53 + 11) & 0xFF) as u8).collect();
        let mut tx = V34Tx::with_params(params, ScramblerPoly::Gpc, DEFAULT_TX_LEVEL_DBM0);
        let audio = Channel::new(99 + bps as u64)
            .telephone_filter(true)
            .snr_db(snr)
            .freq_offset(2.0)
            .clock_ppm(30.0)
            .codec(Codec::ALaw)
            .apply(&gen_all(&mut tx, &payload));
        let mut rx = V34Rx::with_params(params, ScramblerPoly::Gpc);
        let mut sink = ByteBitSink::new();
        rx.process(&audio, &mut sink);
        assert!(sink.statuses.contains(&RxStatus::TrainingSucceeded), "{bps}: {:?}", sink.statuses);
        assert_eq!(&sink.bytes[..payload.len()], &payload[..], "{bps}");
    }
}
