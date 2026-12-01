//! ITU-T V.34 §12 Control Channel modem (1200 bit/s, 600 baud QPSK).
//!
//! Used in T.30 Annex F to carry all control HDLC frames (CSI, DIS, TSI, DCS, CFR, PPS,
//! PPR, MCF, DCN) at 1200 bit/s (4× faster than V.21's 300 bit/s!).
//!
//! * Symbol rate: 600 baud (2 bits/symbol → 1200 bit/s).
//! * Carrier frequency: 1200 Hz (calling station / Channel 1) or 2400 Hz (answering
//!   station / Channel 2), per ITU-T V.34 §12.3.1 (or a shared carrier for half-duplex).
//! * Training: `Sh` (48 symbols `ABAB…`) + `Sh-bar` (16 symbols `CDCD…`) + `PPh` (64 known
//!   scrambled QPSK symbols) + 16 symbols of scrambled ones, followed by data and turn-off.

use crate::qam::complex::Cf;
use crate::qam::filters::dbm0_to_rms;
use crate::qam::frontend::{CdEvent, SymPair};
use crate::qam::rxcore::{Gains, Search};
use crate::v34::resampler::{V34CoreParams, V34RxCore, V34Shaper};
use crate::v34::scrambler::{ScramblerPoly, V34Descrambler, V34Scrambler};
use crate::{BitSink, BitSource, DEFAULT_TX_LEVEL_DBM0, Modulation, RxModem, RxStatus, TxModem};

pub const CC_BAUD: f64 = 600.0;
pub const CC_BIT_RATE: u32 = 1200;
/// Calling-station control channel carrier (V.34 §12.3.1).
pub const CC_CALLER_HZ: f64 = 1200.0;
/// Answering-station control channel carrier (V.34 §12.3.1).
pub const CC_ANSWERER_HZ: f64 = 2400.0;

const CC_BETA: f64 = 0.25;
const CC_TX_SPAN: usize = 6;
const CC_RX_SPAN: usize = 5;

const SH_LEN: usize = 48;
const SH_BAR_LEN: usize = 16;
const PPH_LEN: usize = 64;
const ONES_LEN: usize = 16;
const TURNOFF_ONES: usize = 12;
const TURNOFF_SILENCE: usize = 12;
const TRAIN_SCR_INIT: u32 = 0x1A_5533;

/// QPSK constellation (unit energy): dibit `(b0, b1)` -> `00:(+1,+1), 01:(-1,+1), 11:(-1,-1), 10:(+1,-1)` / √2.
const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
const QPSK: [Cf; 4] = [
    Cf::new(S, S),   // 0: A (00)
    Cf::new(-S, S),  // 1: B (01)
    Cf::new(-S, -S), // 2: C (11) = -A
    Cf::new(S, -S),  // 3: D (10) = -B
];

fn dibit_to_idx(b0: bool, b1: bool) -> usize {
    match (b0, b1) {
        (false, false) => 0,
        (false, true) => 1,
        (true, true) => 2,
        (true, false) => 3,
    }
}

fn idx_to_dibit(idx: usize) -> (bool, bool) {
    match idx & 3 {
        0 => (false, false),
        1 => (false, true),
        2 => (true, true),
        _ => (true, false),
    }
}

fn known_training() -> Vec<Cf> {
    let mut out = Vec::with_capacity(SH_BAR_LEN + PPH_LEN);
    for i in 0..SH_BAR_LEN {
        out.push(QPSK[2 + (i & 1)]); // C, D, C, D, ...
    }
    let mut scr = V34Scrambler::new(ScramblerPoly::Gpc, TRAIN_SCR_INIT);
    for _ in 0..PPH_LEN {
        let b0 = scr.scramble(true);
        let b1 = scr.scramble(true);
        out.push(QPSK[dibit_to_idx(b0, b1)]);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxStage {
    Sh,
    ShBar,
    Pph,
    Ones,
    Data,
    TurnOffOnes,
    TurnOffSilence,
    Tail,
    Done,
}

/// V.34 1200 bit/s Control Channel modulator.
pub struct V34ControlTx {
    shaper: V34Shaper,
    scr: V34Scrambler,
    poly: ScramblerPoly,
    stage: TxStage,
    count: usize,
    last_sym: Option<u64>,
}

impl V34ControlTx {
    /// Create a control-channel modulator. `is_caller = true` uses 1200 Hz + GPC;
    /// `is_caller = false` uses 2400 Hz + GPA (ITU-T V.34 §12.3.1).
    pub fn new(is_caller: bool) -> Self {
        let carrier = if is_caller { CC_CALLER_HZ } else { CC_ANSWERER_HZ };
        let poly = if is_caller { ScramblerPoly::Gpc } else { ScramblerPoly::Gpa };
        Self::with_params(carrier, poly, DEFAULT_TX_LEVEL_DBM0)
    }

    pub fn with_params(carrier_hz: f64, poly: ScramblerPoly, dbm0: f32) -> Self {
        Self {
            shaper: V34Shaper::new(CC_BAUD, carrier_hz, CC_BETA, CC_TX_SPAN, dbm0_to_rms(dbm0)),
            scr: V34Scrambler::new(ScramblerPoly::Gpc, TRAIN_SCR_INIT),
            poly,
            stage: TxStage::Sh,
            count: 0,
            last_sym: None,
        }
    }

    fn next_symbol(&mut self, src: &mut dyn BitSource) -> Option<Cf> {
        loop {
            match self.stage {
                TxStage::Sh => {
                    if self.count < SH_LEN {
                        let s = QPSK[self.count & 1]; // A, B, A, B
                        self.count += 1;
                        return Some(s);
                    }
                    self.stage = TxStage::ShBar;
                    self.count = 0;
                }
                TxStage::ShBar => {
                    if self.count < SH_BAR_LEN {
                        let s = QPSK[2 + (self.count & 1)]; // C, D, C, D
                        self.count += 1;
                        return Some(s);
                    }
                    self.stage = TxStage::Pph;
                    self.count = 0;
                    self.scr = V34Scrambler::new(ScramblerPoly::Gpc, TRAIN_SCR_INIT);
                }
                TxStage::Pph => {
                    if self.count < PPH_LEN {
                        let b0 = self.scr.scramble(true);
                        let b1 = self.scr.scramble(true);
                        self.count += 1;
                        return Some(QPSK[dibit_to_idx(b0, b1)]);
                    }
                    self.stage = TxStage::Ones;
                    self.count = 0;
                    self.scr = V34Scrambler::new(self.poly, 0);
                }
                TxStage::Ones | TxStage::TurnOffOnes => {
                    let lim = if self.stage == TxStage::Ones { ONES_LEN } else { TURNOFF_ONES };
                    if self.count < lim {
                        let b0 = self.scr.scramble(true);
                        let b1 = self.scr.scramble(true);
                        self.count += 1;
                        return Some(QPSK[dibit_to_idx(b0, b1)]);
                    }
                    self.count = 0;
                    self.stage = if self.stage == TxStage::Ones {
                        TxStage::Data
                    } else {
                        TxStage::TurnOffSilence
                    };
                }
                TxStage::Data => {
                    let Some(d0) = src.next_bit() else {
                        self.stage = TxStage::TurnOffOnes;
                        self.count = 0;
                        continue;
                    };
                    let d1 = src.next_bit().unwrap_or(true);
                    let b0 = self.scr.scramble(d0);
                    let b1 = self.scr.scramble(d1);
                    return Some(QPSK[dibit_to_idx(b0, b1)]);
                }
                TxStage::TurnOffSilence => {
                    if self.count < TURNOFF_SILENCE {
                        self.count += 1;
                        return Some(Cf::ZERO);
                    }
                    self.stage = TxStage::Tail;
                }
                TxStage::Tail | TxStage::Done => return None,
            }
        }
    }
}

impl TxModem for V34ControlTx {
    fn modulation(&self) -> Modulation {
        Modulation::V34_2400
    }

    fn generate(&mut self, src: &mut dyn BitSource, out: &mut [i16]) -> usize {
        for (i, o) in out.iter_mut().enumerate() {
            if self.stage == TxStage::Done {
                return i;
            }
            while self.shaper.needs_symbol() {
                match self.next_symbol(src) {
                    Some(s) => self.shaper.push_symbol(s),
                    None => {
                        let last =
                            *self.last_sym.get_or_insert(self.shaper.symbols().saturating_sub(1));
                        if !self.shaper.tail_pending(last) {
                            self.stage = TxStage::Done;
                            return i;
                        }
                        self.shaper.push_symbol(Cf::ZERO);
                    }
                }
            }
            *o = self.shaper.next_sample().round().clamp(-32768.0, 32767.0) as i16;
        }
        out.len()
    }

    fn is_done(&self) -> bool {
        self.stage == TxStage::Done
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RxState {
    Idle,
    Search,
    Train,
    Data,
    Ended,
}

/// V.34 1200 bit/s Control Channel demodulator.
pub struct V34ControlRx {
    core: V34RxCore,
    known: Vec<Cf>,
    poly: ScramblerPoly,
    desc: V34Descrambler,
    state: RxState,
    failed_reported: bool,
    trained: bool,
    ones_bits: u32,
    ones_errs: u32,
}

impl V34ControlRx {
    /// Create a control-channel demodulator listening for the remote side.
    /// `expect_caller = true` listens on 1200 Hz + GPC (answerer receiving from caller);
    /// `expect_caller = false` listens on 2400 Hz + GPA (caller receiving from answerer).
    pub fn new(expect_caller: bool) -> Self {
        let carrier = if expect_caller { CC_CALLER_HZ } else { CC_ANSWERER_HZ };
        let poly = if expect_caller { ScramblerPoly::Gpc } else { ScramblerPoly::Gpa };
        Self::with_params(carrier, poly)
    }

    pub fn with_params(carrier_hz: f64, poly: ScramblerPoly) -> Self {
        let params = V34CoreParams {
            baud: CC_BAUD,
            carrier_hz,
            beta: CC_BETA,
            rx_span: CC_RX_SPAN,
            a: QPSK[0],
            b: QPSK[1],
            min_alt: 18,
            max_offset_hz: 15.0,
        };
        Self {
            core: V34RxCore::new(params),
            known: known_training(),
            poly,
            desc: V34Descrambler::new(poly),
            state: RxState::Idle,
            failed_reported: false,
            trained: false,
            ones_bits: 0,
            ones_errs: 0,
        }
    }

    fn nearest(y: Cf) -> (usize, Cf) {
        let mut best_i = 0;
        let mut best_d = f32::MAX;
        for (i, &p) in QPSK.iter().enumerate() {
            let d = (y - p).norm_sqr();
            if d < best_d {
                best_d = d;
                best_i = i;
            }
        }
        (best_i, QPSK[best_i])
    }

    fn fail(&mut self, sink: &mut dyn BitSink) {
        if !self.failed_reported {
            self.failed_reported = true;
            sink.status(RxStatus::TrainingFailed);
        }
        self.core.restart_search();
        self.state = RxState::Search;
    }

    fn train_symbol(&mut self, pr: SymPair, sink: &mut dyn BitSink) {
        let y = self.core.equalize(pr);
        let i = self.core.train_index();
        let train = Gains { mu: 0.12, leak: 0.0, pll_p: 0.05, pll_f: 0.001 };
        let known_len = self.known.len() as i64;
        if i < known_len {
            let d = if i < 0 {
                if i.rem_euclid(2) == 0 { QPSK[0] } else { QPSK[1] }
            } else {
                self.known[i as usize]
            };
            self.core.adapt(y, Some(d), train);
            if i == known_len - 1 {
                self.desc = V34Descrambler::new(self.poly);
                self.ones_bits = 0;
                self.ones_errs = 0;
            }
            return;
        }
        let (idx, d) = Self::nearest(y);
        self.core.adapt(y, Some(d), Gains { mu: 0.03, leak: 0.0, pll_p: 0.04, pll_f: 0.0005 });
        let (b0, b1) = idx_to_dibit(idx);
        let r0 = self.desc.descramble(b0);
        let r1 = self.desc.descramble(b1);
        let off = i - known_len;
        // Wait 12 symbols (24 bits) for the 23-bit descrambler to self-sync, then check last 4 symbols.
        if off >= 12 {
            for r in [r0, r1] {
                self.ones_bits += 1;
                if !r {
                    self.ones_errs += 1;
                }
            }
        }
        if off == ONES_LEN as i64 - 1 {
            if self.ones_errs <= 1 && self.ones_bits >= 6 {
                self.trained = true;
                self.state = RxState::Data;
                self.core.reset_signal_tracking();
                sink.status(RxStatus::TrainingSucceeded);
            } else {
                self.fail(sink);
            }
        }
    }
}

impl RxModem for V34ControlRx {
    fn modulation(&self) -> Modulation {
        Modulation::V34_2400
    }

    fn process(&mut self, samples: &[i16], sink: &mut dyn BitSink) {
        for &s in samples {
            let s = s as f32;
            match self.core.detect(s) {
                Some(CdEvent::Up) => {
                    sink.status(RxStatus::CarrierUp);
                    self.state = RxState::Search;
                    self.failed_reported = false;
                    self.trained = false;
                }
                Some(CdEvent::Down) => {
                    if self.state != RxState::Idle {
                        if self.state == RxState::Train && !self.failed_reported {
                            sink.status(RxStatus::TrainingFailed);
                        }
                        sink.status(RxStatus::CarrierDown);
                    }
                    self.state = RxState::Idle;
                }
                None => {}
            }
            if self.state == RxState::Idle {
                continue;
            }
            let Some(pr) = self.core.front(s) else { continue };
            match self.state {
                RxState::Search => match self.core.search_step(&self.known) {
                    Search::Found => {
                        self.state = RxState::Train;
                        self.core.fe.kp = 0.015;
                        self.core.fe.ki = 3e-5;
                    }
                    Search::Rejected => self.fail(sink),
                    Search::Pending => {
                        if self.core.hist_n > 300 && !self.failed_reported {
                            self.failed_reported = true;
                            sink.status(RxStatus::TrainingFailed);
                        }
                    }
                },
                RxState::Train => self.train_symbol(pr, sink),
                RxState::Data => {
                    if self.core.signal_ended(pr) {
                        self.state = RxState::Ended;
                        continue;
                    }
                    let y = self.core.equalize(pr);
                    let (idx, d) = Self::nearest(y);
                    self.core.fe.kp = 0.005;
                    self.core.fe.ki = 5e-6;
                    self.core.adapt(
                        y,
                        Some(d),
                        Gains { mu: 0.01, leak: 1e-5, pll_p: 0.03, pll_f: 0.0003 },
                    );
                    let (b0, b1) = idx_to_dibit(idx);
                    sink.put_bit(self.desc.descramble(b0));
                    sink.put_bit(self.desc.descramble(b1));
                }
                RxState::Ended | RxState::Idle => {}
            }
        }
    }

    fn reset(&mut self) {
        self.core.reset();
        self.state = RxState::Idle;
        self.failed_reported = false;
        self.trained = false;
    }

    fn signal_quality(&self) -> Option<f32> {
        if self.trained { Some(self.core.snr_db()) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::{ByteBitSink, ByteBitSource};
    use crate::common::sim::{Channel, Codec};

    #[test]
    fn control_channel_both_directions_with_impairments() {
        for is_caller in [true, false] {
            let payload: Vec<u8> = (0..120u8).map(|i| i.wrapping_mul(53).wrapping_add(7)).collect();
            let mut tx = V34ControlTx::new(is_caller);
            let mut src = ByteBitSource::new(payload.clone());
            let mut audio = vec![0i16; 800];
            let mut buf = [0i16; 160];
            loop {
                let n = tx.generate(&mut src, &mut buf);
                audio.extend_from_slice(&buf[..n]);
                if n < buf.len() {
                    break;
                }
            }
            audio.extend(vec![0i16; 800]);
            let ch = Channel::new(11 + is_caller as u64)
                .telephone_filter(true)
                .snr_db(18.0)
                .freq_offset(3.0)
                .clock_ppm(50.0)
                .codec(Codec::ALaw)
                .apply(&audio);
            let mut rx = V34ControlRx::new(is_caller);
            let mut sink = ByteBitSink::new();
            rx.process(&ch, &mut sink);
            assert!(sink.statuses.contains(&RxStatus::TrainingSucceeded), "caller={is_caller} {:?}", sink.statuses);
            assert!(sink.bytes.len() >= payload.len());
            assert_eq!(&sink.bytes[..payload.len()], &payload[..], "caller={is_caller}");
        }
    }
}
