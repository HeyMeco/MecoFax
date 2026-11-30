//! ITU-T V.17 modem (14400, 12000, 9600 and 7200 bit/s, trellis coded) for facsimile.
//!
//! * Carrier 1800 Hz (§2.1), 2400 baud (§2.2), square-root raised cosine shaping (§2.4).
//! * Signal element coding (§2.3, Figure 1/V.17): the first two bits of each group,
//!   `Q1 Q2`, are differentially encoded into `Y1 Y2` (Table 1/V.17, i.e. modulo-4
//!   addition of `Q1 + 2·Q2` to `Y1 + 2·Y2`), a systematic non-linear 8-state
//!   convolutional encoder adds the redundant bit `Y0`, and `Y0 Y1 Y2` together with the
//!   uncoded bits `Q3…Q6` select a point of the 16/32/64/128-point constellations
//!   (Figures 2–5/V.17); see [`crate::qam`] for the tables.
//! * Scrambler `1 + x^-18 + x^-23` (§4).
//! * Training (§5.1, Table 3/V.17): segment 1, 256 symbols `ABAB…`; segment 2, the
//!   equalizer training signal: scrambled binary ones at 4800 bit/s from the initial state
//!   that yields `CDCDCDCDCDCDBDBD…` (Table 4), dibits `00→C, 01→D, 11→A, 10→B`, 2976
//!   symbols for the long train and 38 for the short (resync) train; segment 3 (long train
//!   only), the 64-symbol bridge: the 16-bit pattern of Table 5 sent eight times,
//!   scrambled, as differentially encoded dibits on A/B/C/D (Table 6); segment 4,
//!   48 symbols of scrambled binary ones at the data rate with the convolutional encoder
//!   starting from state 0.
//! * Turn-off (§5.2, Table 7/V.17): 32 symbols of scrambled ones, then 48 symbol intervals
//!   of silence.
//!
//! The receiver trains on the known segment 2, decides long/short train by checking whether
//! segment 2 continues after symbol 38, decodes segment 4 with the Viterbi decoder and
//! verifies it descrambles to ones before reporting [`RxStatus::TrainingSucceeded`]. With
//! the short train it starts from the equalizer saved at the last successful long training
//! of the same instance (kept across [`RxModem::reset`]).
use crate::qam::complex::Cf;
use crate::qam::equalizer::TAPS;
use crate::qam::filters::{QamShaper, dbm0_to_rms};
use crate::qam::frontend::{CdEvent, SymPair};
use crate::qam::rxcore::{CoreParams, Gains, RxCore, Search};
use crate::qam::scrambler::{Descrambler, Scrambler};
use crate::qam::v17const::{
    V17_ABCD, Viterbi, diff_decode, diff_encode, energy, raw_constellation,
    trellis_step,
};
use crate::*;

const CARRIER_HZ: u32 = 1800;
const SEG1: usize = 256;
const SEG2_LONG: usize = 2976;
const SEG2_SHORT: usize = 38;
const BRIDGE: usize = 64;
const SEG4: usize = 48;
const TURNOFF_ONES: usize = 32;
const TURNOFF_SILENCE: usize = 48;
/// Initial scrambler state producing the segment 2 pattern of Table 4/V.17 (register bit
/// `k` = scrambled bit `k+1` bit times ago).
pub const SEG2_SCRAMBLER_INIT: u32 = 0x2E_CDD5;
/// Bridge pattern of Table 5/V.17, B0 first.
const BRIDGE_BITS: u16 = 0b1000_1000_1000_0000;

/// Data bits per symbol.
fn bits_per_symbol(m: Modulation) -> usize {
    match m {
        Modulation::V17_7200 => 3,
        Modulation::V17_9600 => 4,
        Modulation::V17_12000 => 5,
        Modulation::V17_14400 => 6,
        _ => panic!("not a V.17 modulation: {m:?}"),
    }
}

/// Index into A, B, C, D for a segment 2 dibit (first bit, second bit), Table 4/V.17.
fn seg2_symbol(b1: bool, b2: bool) -> usize {
    match (b1, b2) {
        (false, false) => 2,
        (false, true) => 3,
        (true, true) => 0,
        (true, false) => 1,
    }
}

/// Bridge dibit to rotation in +90° steps (Table 6/V.17).
fn bridge_step(b1: bool, b2: bool) -> usize {
    match (b1, b2) {
        (false, false) => 1,
        (false, true) => 0,
        (true, false) => 2,
        (true, true) => 3,
    }
}

/// Differential state (`Y1 + 2·Y2`) used to initialise the data encoder from a
/// synchronising element. The elements are 90° rotations of each other (A→B→C→D), as are
/// the data quadrants, so this follows the 7200 bit/s constellation, where A, B, C, D are
/// data points. Only the first symbol of segment 4 depends on it.
fn diff_from_sync(t: usize) -> u8 {
    (3 - t as u8) & 3
}

/// The segment 2 training sequence (indices into A, B, C, D).
fn segment2(len: usize) -> Vec<u8> {
    let mut scr = Scrambler::new(SEG2_SCRAMBLER_INIT);
    (0..len)
        .map(|_| {
            let b1 = scr.scramble(true);
            let b2 = scr.scramble(true);
            seg2_symbol(b1, b2) as u8
        })
        .collect()
}

struct Constellation {
    data: Vec<Cf>,
    sync: [Cf; 4],
}

fn constellation(m: Modulation) -> Constellation {
    let raw = raw_constellation(bits_per_symbol(m));
    let k = 1.0 / energy(raw).sqrt();
    Constellation {
        data: raw.iter().map(|&(x, y)| Cf::new(x as f32 * k, y as f32 * k)).collect(),
        sync: V17_ABCD.map(|(x, y)| Cf::new(x as f32 * k, y as f32 * k)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxStage {
    Alternation,
    Training,
    Bridge,
    Ones,
    Data,
    TurnOffOnes,
    TurnOffSilence,
    Tail,
    Done,
}

/// V.17 modulator.
pub struct V17Tx {
    m: Modulation,
    training: Training,
    nbits: usize,
    cons: Constellation,
    shaper: QamShaper,
    scr: Scrambler,
    stage: TxStage,
    count: usize,
    /// Last synchronising element sent (index into A, B, C, D).
    last_sync: usize,
    first_bridge: usize,
    diff: u8,
    conv: u8,
    last_sym: Option<u64>,
}

impl V17Tx {
    pub fn new(m: Modulation, training: Training) -> Self {
        Self::with_level(m, training, DEFAULT_TX_LEVEL_DBM0)
    }

    /// Modulator with a transmit level in dBm0.
    pub fn with_level(m: Modulation, training: Training, dbm0: f32) -> Self {
        V17Tx {
            m,
            training,
            nbits: bits_per_symbol(m),
            cons: constellation(m),
            shaper: QamShaper::new(CARRIER_HZ, dbm0_to_rms(dbm0)),
            scr: Scrambler::new(SEG2_SCRAMBLER_INIT),
            stage: TxStage::Alternation,
            count: 0,
            last_sync: 0,
            first_bridge: 0,
            diff: 0,
            conv: 0,
            last_sym: None,
        }
    }

    fn sync(&mut self, t: usize) -> Cf {
        self.last_sync = t;
        self.cons.sync[t]
    }

    /// Trellis-encode one group of scrambled bits (`bits[0]` = Q1).
    fn encode(&mut self, bits: &[bool]) -> Cf {
        let q = bits[0] as u8 | ((bits[1] as u8) << 1);
        self.diff = diff_encode(q, self.diff);
        let y1 = self.diff & 1;
        let y2 = self.diff >> 1;
        let (y0, ns) = trellis_step(self.conv, y1, y2);
        self.conv = ns;
        let mut label = ((y2 << 2) | (y1 << 1) | y0) as usize;
        for (i, &b) in bits[2..].iter().enumerate() {
            label |= (b as usize) << (3 + i);
        }
        self.cons.data[label]
    }

    fn scrambled_ones(&mut self) -> Cf {
        let mut b = [false; 6];
        for v in b.iter_mut().take(self.nbits) {
            *v = self.scr.scramble(true);
        }
        let n = self.nbits;
        self.encode(&b[..n])
    }

    fn start_segment4(&mut self) {
        self.stage = TxStage::Ones;
        self.count = 0;
        let t = if self.training == Training::Long { self.first_bridge } else { self.last_sync };
        self.diff = diff_from_sync(t);
        self.conv = 0;
    }

    fn next_symbol(&mut self, src: &mut dyn BitSource) -> Option<Cf> {
        loop {
            match self.stage {
                TxStage::Alternation => {
                    if self.count < SEG1 {
                        self.count += 1;
                        return Some(self.sync((self.count - 1) & 1));
                    }
                    self.stage = TxStage::Training;
                    self.count = 0;
                    self.scr = Scrambler::new(SEG2_SCRAMBLER_INIT);
                }
                TxStage::Training => {
                    let len =
                        if self.training == Training::Long { SEG2_LONG } else { SEG2_SHORT };
                    if self.count < len {
                        self.count += 1;
                        let b1 = self.scr.scramble(true);
                        let b2 = self.scr.scramble(true);
                        return Some(self.sync(seg2_symbol(b1, b2)));
                    }
                    self.count = 0;
                    if self.training == Training::Long {
                        self.stage = TxStage::Bridge;
                    } else {
                        self.start_segment4();
                    }
                }
                TxStage::Bridge => {
                    if self.count < BRIDGE {
                        let bit = |n: usize| (BRIDGE_BITS >> (n % 16)) & 1 == 1;
                        let b1 = self.scr.scramble(bit(2 * self.count));
                        let b2 = self.scr.scramble(bit(2 * self.count + 1));
                        let t = (self.last_sync + bridge_step(b1, b2)) & 3;
                        if self.count == 0 {
                            self.first_bridge = t;
                        }
                        self.count += 1;
                        return Some(self.sync(t));
                    }
                    self.start_segment4();
                }
                TxStage::Ones | TxStage::TurnOffOnes => {
                    let len = if self.stage == TxStage::Ones { SEG4 } else { TURNOFF_ONES };
                    if self.count < len {
                        self.count += 1;
                        return Some(self.scrambled_ones());
                    }
                    self.count = 0;
                    self.stage = if self.stage == TxStage::Ones {
                        TxStage::Data
                    } else {
                        TxStage::TurnOffSilence
                    };
                }
                TxStage::Data => {
                    let n = self.nbits;
                    let mut b = [false; 6];
                    let mut got = 0;
                    for v in b.iter_mut().take(n) {
                        match src.next_bit() {
                            Some(bit) => {
                                *v = self.scr.scramble(bit);
                                got += 1;
                            }
                            None => {
                                if got == 0 {
                                    break;
                                }
                                *v = self.scr.scramble(true);
                            }
                        }
                    }
                    if got == 0 {
                        self.stage = TxStage::TurnOffOnes;
                        self.count = 0;
                        continue;
                    }
                    return Some(self.encode(&b[..n]));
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

impl TxModem for V17Tx {
    fn modulation(&self) -> Modulation {
        self.m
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

/// V.17 demodulator.
pub struct V17Rx {
    m: Modulation,
    training: Training,
    nbits: usize,
    cons: Constellation,
    core: RxCore,
    known: Vec<Cf>,
    viterbi: Viterbi,
    state: RxState,
    failed_reported: bool,
    trained: bool,
    /// Equalizer from the last successful long training.
    saved_eq: Option<[Cf; TAPS]>,
    /// Training detected as long (true) or short.
    long: bool,
    matches: u32,
    err_acc: f32,
    err_n: u32,
    /// Training index of the first segment 4 symbol.
    seg4: i64,
    /// Training index of the first symbol fed to the Viterbi decoder.
    vit_first: i64,
    vit_in: i64,
    vit_out: i64,
    prev_u: u8,
    desc: Descrambler,
    ones_bits: u32,
    ones_errs: u32,
}

const SEARCH_LIMIT: u64 = (SEG1 + 840) as u64;

impl V17Rx {
    pub fn new(m: Modulation, training: Training) -> Self {
        let cons = constellation(m);
        let known = segment2(SEG2_LONG).iter().map(|&t| cons.sync[t as usize]).collect();
        let params = CoreParams {
            carrier_hz: CARRIER_HZ,
            a: cons.sync[0],
            b: cons.sync[1],
            min_alt: 32,
            max_offset_hz: 20.0,
        };
        V17Rx {
            m,
            training,
            nbits: bits_per_symbol(m),
            viterbi: Viterbi::new(cons.data.clone()),
            cons,
            core: RxCore::new(params),
            known,
            state: RxState::Idle,
            failed_reported: false,
            trained: false,
            saved_eq: None,
            long: true,
            matches: 0,
            err_acc: 0.0,
            err_n: 0,
            seg4: 0,
            vit_first: 0,
            vit_in: 0,
            vit_out: 0,
            prev_u: 0,
            desc: Descrambler::new(),
            ones_bits: 0,
            ones_errs: 0,
        }
    }

    /// The training type this receiver was created for.
    pub fn training(&self) -> Training {
        self.training
    }

    /// True if an equalizer from a previous successful long training is available for a
    /// short (resync) training.
    pub fn has_saved_equalizer(&self) -> bool {
        self.saved_eq.is_some()
    }

    fn fail(&mut self, sink: &mut dyn BitSink) {
        if !self.failed_reported {
            self.failed_reported = true;
            sink.status(RxStatus::TrainingFailed);
        }
        self.core.restart_search();
        self.state = RxState::Search;
    }

    fn nearest(points: &[Cf], y: Cf) -> Cf {
        let mut best = points[0];
        let mut bd = f32::MAX;
        for &p in points {
            let d = (y - p).norm_sqr();
            if d < bd {
                bd = d;
                best = p;
            }
        }
        best
    }

    fn start_viterbi(&mut self, first: i64, known_state: bool) {
        self.viterbi.reset(known_state);
        self.vit_first = first;
        self.vit_in = 0;
        self.vit_out = 0;
        self.desc = Descrambler::new();
        self.ones_bits = 0;
        self.ones_errs = 0;
        // The transmitter initialises the differential encoder from a synchronising
        // element; only the first decoded dibit depends on this.
        self.prev_u = 0;
    }

    /// Decode one Viterbi output label (training index `di`).
    fn emit(&mut self, label: u8, di: i64, sink: &mut dyn BitSink) {
        let u = (label >> 1) & 3;
        let q = diff_decode(u, self.prev_u);
        self.prev_u = u;
        let mut bits = [false; 6];
        bits[0] = q & 1 != 0;
        bits[1] = q & 2 != 0;
        for (i, b) in bits.iter_mut().enumerate().take(self.nbits).skip(2) {
            *b = (label >> (i + 1)) & 1 != 0;
        }
        let verify_lo = self.seg4 + 20;
        let verify_hi = self.seg4 + 44;
        for &b in bits.iter().take(self.nbits) {
            let d = self.desc.descramble(b);
            if self.trained {
                sink.put_bit(d);
            } else if di >= verify_lo && di < verify_hi {
                self.ones_bits += 1;
                if !d {
                    self.ones_errs += 1;
                }
            }
        }
        if !self.trained && di == verify_hi - 1 {
            if self.ones_errs <= 2 && self.ones_bits >= 60 {
                self.trained = true;
                self.state = RxState::Data;
                self.core.reset_signal_tracking();
                if self.long {
                    self.saved_eq = Some(self.core.eq.taps);
                }
                sink.status(RxStatus::TrainingSucceeded);
            } else {
                self.fail(sink);
            }
        }
    }

    /// One trellis-coded symbol (segment 4 or data).
    fn tcm_symbol(&mut self, y: Cf, gains: Gains, sink: &mut dyn BitSink) {
        let d = Self::nearest(&self.cons.data, y);
        self.core.adapt(y, Some(d), gains);
        self.vit_in += 1;
        if let Some(label) = self.viterbi.push(y) {
            let di = self.vit_first + self.vit_out;
            self.vit_out += 1;
            self.emit(label, di, sink);
        }
    }

    fn flush(&mut self, sink: &mut dyn BitSink) {
        if self.state == RxState::Data {
            for label in self.viterbi.flush() {
                let di = self.vit_first + self.vit_out;
                self.vit_out += 1;
                self.emit(label, di, sink);
            }
        }
    }

    fn train_symbol(&mut self, pr: SymPair, sink: &mut dyn BitSink) {
        let y = self.core.equalize(pr);
        let i = self.core.train_index();
        let mu = if i < 300 { 0.25 } else if i < 1000 { 0.1 } else { 0.03 };
        let train = Gains { mu, leak: 0.0, pll_p: 0.04, pll_f: 0.001 };
        if i < SEG2_SHORT as i64 {
            let d = if i < 0 {
                if i % 2 == 0 { self.core.p.a } else { self.core.p.b }
            } else {
                self.known[i as usize]
            };
            if i >= 8 {
                self.err_acc += (d - y).norm_sqr();
                self.err_n += 1;
            }
            self.core.adapt(y, Some(d), train);
            return;
        }
        if i < SEG2_SHORT as i64 + 8 {
            // Long or short train? Segment 2 continues only for the long train.
            if (y - self.known[i as usize]).norm_sqr() < 0.3 {
                self.matches += 1;
            }
            self.core.adapt(y, None, train);
            if i == SEG2_SHORT as i64 + 7 {
                self.long = self.matches >= 6;
                if !self.long {
                    let mse = self.err_acc / self.err_n.max(1) as f32;
                    if mse > self.mse_limit() {
                        self.fail(sink);
                        return;
                    }
                    self.seg4 = SEG2_SHORT as i64;
                    self.start_viterbi(i + 1, false);
                } else {
                    self.err_acc = 0.0;
                    self.err_n = 0;
                }
            }
            return;
        }
        if self.long && i < SEG2_LONG as i64 {
            let d = self.known[i as usize];
            if i >= SEG2_LONG as i64 - 256 {
                self.err_acc += (d - y).norm_sqr();
                self.err_n += 1;
            }
            self.core.adapt(y, Some(d), train);
            if i == SEG2_LONG as i64 - 1 {
                let mse = self.err_acc / self.err_n.max(1) as f32;
                if mse > self.mse_limit() {
                    self.fail(sink);
                }
            }
            return;
        }
        if self.long && i < (SEG2_LONG + BRIDGE) as i64 {
            let d = Self::nearest(&self.cons.sync, y);
            self.core.adapt(y, Some(d), Gains { mu: 0.01, ..train });
            if i == (SEG2_LONG + BRIDGE) as i64 - 1 {
                self.seg4 = i + 1;
                self.start_viterbi(i + 1, true);
            }
            return;
        }
        self.tcm_symbol(y, Gains { mu: 0.01, leak: 0.0, pll_p: 0.03, pll_f: 0.0005 }, sink);
    }

    /// Maximum normalised equalizer MSE accepted at the end of segment 2.
    fn mse_limit(&self) -> f32 {
        match self.nbits {
            3 => 0.1,
            4 => 0.06,
            5 => 0.04,
            _ => 0.025,
        }
    }

    fn data_gains(&self) -> Gains {
        Gains { mu: 0.005, leak: 1e-5, pll_p: 0.02, pll_f: 0.0003 }
    }
}

impl RxModem for V17Rx {
    fn modulation(&self) -> Modulation {
        self.m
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
                    self.core.pending_start = self.saved_eq;
                }
                Some(CdEvent::Down) => {
                    if self.state != RxState::Idle {
                        self.flush(sink);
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
                        self.long = true;
                        self.matches = 0;
                        self.err_acc = 0.0;
                        self.err_n = 0;
                        self.core.fe.kp = crate::qam::rxcore::TIMING_TRAIN.0;
                        self.core.fe.ki = crate::qam::rxcore::TIMING_TRAIN.1;
                    }
                    Search::Rejected => self.fail(sink),
                    Search::Pending => {
                        if self.core.hist_n > SEARCH_LIMIT && !self.failed_reported {
                            self.failed_reported = true;
                            sink.status(RxStatus::TrainingFailed);
                        }
                    }
                },
                RxState::Train => self.train_symbol(pr, sink),
                RxState::Data => {
                    if self.core.signal_ended(pr) {
                        self.flush(sink);
                        self.state = RxState::Ended;
                        continue;
                    }
                    let y = self.core.equalize(pr);
                    let g = self.data_gains();
                    self.core.fe.kp = crate::qam::rxcore::TIMING_DATA.0;
                    self.core.fe.ki = crate::qam::rxcore::TIMING_DATA.1;
                    self.tcm_symbol(y, g, sink);
                }
                RxState::Ended | RxState::Idle => {}
            }
        }
    }

    /// Back to waiting for carrier. The equalizer of the last successful long training is
    /// kept for a subsequent short (resync) training.
    fn reset(&mut self) {
        self.core.reset();
        self.state = RxState::Idle;
        self.failed_reported = false;
        self.trained = false;
    }

    /// Estimated SNR in dB (average data symbol energy over the smoothed equalizer
    /// mean-square error), available once trained.
    fn signal_quality(&self) -> Option<f32> {
        if self.trained { Some(self.core.snr_db()) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment2_matches_table4() {
        // C D C D C D C D C D C D B D B D
        let want = [2u8, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 1, 3, 1, 3];
        assert_eq!(&segment2(16)[..], &want[..]);
    }
}
