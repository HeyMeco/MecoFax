//! ITU-T V.29 modem (9600 and 7200 bit/s) as used by T.30 for facsimile.
//!
//! * Carrier 1700 Hz (§2.1), 2400 baud (§3), square-root raised cosine shaping (§11).
//! * Signal space coding (§2.2, Tables 1 and 2): at 9600 bit/s quadbits, `Q1` selects the
//!   amplitude, `Q2 Q3 Q4` the phase change relative to the previous element; at 7200 bit/s
//!   tribits map to `Q2 Q3 Q4` with `Q1 = 0`.
//! * Scrambler `1 + x^-18 + x^-23` (§9, Appendix II); its register is fed with zeros during
//!   segments 1–3, so it starts from the all-zero state at segment 4.
//! * Synchronising signal (§8, Table 5): segment 1 48 symbols of silence, segment 2
//!   128 symbols `ABAB…`, segment 3 384 symbols `C`/`D` per the `1 + x^-6 + x^-7` sequence
//!   started from `0101010` (Appendix I), segment 4 48 symbols of scrambled ones.
//! * V.29 has no defined turn-off sequence; after the data the transmitter sends 32
//!   symbols of scrambled ones (so the far receiver can flush its pipeline) and lets the
//!   pulse shaping filter ring out.
//!
//! The receiver recognises the synchronising signal (alternations, then the phase reversal
//! at the start of segment 3), trains a fractionally spaced equalizer on the known
//! segment 3, checks the equalizer error, then verifies that segment 4 descrambles to
//! binary ones before reporting [`RxStatus::TrainingSucceeded`].
use crate::qam::complex::Cf;
use crate::qam::filters::{QamShaper, dbm0_to_rms};
use crate::qam::frontend::{CdEvent, SymPair};
use crate::qam::rxcore::{CoreParams, Gains, RxCore, Search};
use crate::qam::scrambler::{Descrambler, Scrambler};
use crate::*;

const CARRIER_HZ: u32 = 1700;
const SEG1: usize = 48;
const SEG2: usize = 128;
const SEG3: usize = 384;
const SEG4: usize = 48;
const TRAILER: usize = 32;

/// Phase change (in units of 45°) for `Q2 Q3 Q4` (index `Q2<<2 | Q3<<1 | Q4`), Table 1/V.29.
const PHASE_CHANGE: [u8; 8] = [1, 0, 2, 3, 6, 7, 5, 4];
/// Inverse of [`PHASE_CHANGE`].
const PHASE_BITS: [u8; 8] = [0b001, 0b000, 0b010, 0b011, 0b111, 0b110, 0b100, 0b101];

fn is_9600(m: Modulation) -> bool {
    match m {
        Modulation::V29_9600 => true,
        Modulation::V29_7200 => false,
        _ => panic!("not a V.29 modulation: {m:?}"),
    }
}

/// Signal element for absolute phase `k` (×45°) and amplitude bit `q1` (Table 2/V.29),
/// in raw units.
fn raw_point(k: u8, q1: bool) -> Cf {
    let ang = k as f32 * std::f32::consts::FRAC_PI_4;
    let amp = match (k.is_multiple_of(2), q1) {
        (true, false) => 3.0,
        (true, true) => 5.0,
        (false, false) => std::f32::consts::SQRT_2,
        (false, true) => 3.0 * std::f32::consts::SQRT_2,
    };
    Cf::from_angle(ang).scale(amp)
}

/// Normalisation factor: 1/sqrt(average data symbol energy).
fn norm(nine6: bool) -> f32 {
    if nine6 { 1.0 / 13.5f32.sqrt() } else { 1.0 / 5.5f32.sqrt() }
}

/// Training elements (absolute phase index, amplitude bit) for A, B, C, D (Figure 4/V.29).
fn training_elements(nine6: bool) -> [(u8, bool); 4] {
    [(4, false), (7, nine6), (0, false), (3, nine6)]
}

/// The equalizer conditioning pattern of segment 3: `false` = C, `true` = D.
fn segment3_pattern() -> Vec<bool> {
    let mut reg: u8 = 0b0101010;
    (0..SEG3)
        .map(|_| {
            let bit = reg & 1;
            let fb = (reg ^ (reg >> 1)) & 1;
            reg = (reg >> 1) | (fb << 6);
            bit == 1
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxStage {
    Silence,
    Alternation,
    Conditioning,
    Ones,
    Data,
    Trailer,
    Tail,
    Done,
}

/// V.29 modulator.
pub struct V29Tx {
    m: Modulation,
    nine6: bool,
    shaper: QamShaper,
    scr: Scrambler,
    stage: TxStage,
    count: usize,
    pattern: Vec<bool>,
    /// Absolute phase (×45°) of the previous element.
    phase: u8,
    k: f32,
    last_sym: Option<u64>,
}

impl V29Tx {
    pub fn new(m: Modulation) -> Self {
        Self::with_level(m, DEFAULT_TX_LEVEL_DBM0)
    }

    /// Modulator with a transmit level in dBm0 (data segment power).
    pub fn with_level(m: Modulation, dbm0: f32) -> Self {
        let nine6 = is_9600(m);
        V29Tx {
            m,
            nine6,
            shaper: QamShaper::new(CARRIER_HZ, dbm0_to_rms(dbm0)),
            scr: Scrambler::new(0),
            stage: TxStage::Silence,
            count: 0,
            pattern: segment3_pattern(),
            phase: 0,
            k: norm(nine6),
            last_sym: None,
        }
    }

    fn element(&self, k: u8, q1: bool) -> Cf {
        raw_point(k, q1).scale(self.k)
    }

    /// Differentially encode one group of scrambled bits.
    fn encode(&mut self, bits: &[bool]) -> Cf {
        let (q1, rest) = if self.nine6 { (bits[0], &bits[1..]) } else { (false, bits) };
        let idx = ((rest[0] as usize) << 2) | ((rest[1] as usize) << 1) | rest[2] as usize;
        self.phase = (self.phase + PHASE_CHANGE[idx]) & 7;
        self.element(self.phase, q1)
    }

    fn bits_per_symbol(&self) -> usize {
        if self.nine6 { 4 } else { 3 }
    }

    /// Next symbol, `None` when the transmission (excluding the filter tail) is over.
    fn next_symbol(&mut self, src: &mut dyn BitSource) -> Option<Cf> {
        loop {
            match self.stage {
                TxStage::Silence => {
                    if self.count < SEG1 {
                        self.count += 1;
                        return Some(Cf::ZERO);
                    }
                    self.stage = TxStage::Alternation;
                    self.count = 0;
                }
                TxStage::Alternation => {
                    if self.count < SEG2 {
                        let el = training_elements(self.nine6)[self.count & 1];
                        self.count += 1;
                        return Some(self.element(el.0, el.1));
                    }
                    self.stage = TxStage::Conditioning;
                    self.count = 0;
                }
                TxStage::Conditioning => {
                    if self.count < SEG3 {
                        let d = self.pattern[self.count];
                        let el = training_elements(self.nine6)[if d { 3 } else { 2 }];
                        self.count += 1;
                        self.phase = el.0;
                        return Some(self.element(el.0, el.1));
                    }
                    self.stage = TxStage::Ones;
                    self.count = 0;
                    self.scr = Scrambler::new(0);
                }
                TxStage::Ones | TxStage::Trailer => {
                    let len = if self.stage == TxStage::Ones { SEG4 } else { TRAILER };
                    if self.count < len {
                        self.count += 1;
                        let mut b = [false; 4];
                        for v in b.iter_mut().take(self.bits_per_symbol()) {
                            *v = self.scr.scramble(true);
                        }
                        let n = self.bits_per_symbol();
                        return Some(self.encode(&b[..n]));
                    }
                    self.count = 0;
                    self.stage = if self.stage == TxStage::Ones { TxStage::Data } else { TxStage::Tail };
                }
                TxStage::Data => {
                    let n = self.bits_per_symbol();
                    let mut b = [false; 4];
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
                        self.stage = TxStage::Trailer;
                        self.count = 0;
                        continue;
                    }
                    return Some(self.encode(&b[..n]));
                }
                TxStage::Tail | TxStage::Done => return None,
            }
        }
    }
}

impl TxModem for V29Tx {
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
                        let last = *self.last_sym.get_or_insert(self.shaper.symbols().saturating_sub(1));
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
    /// Signal ended; waiting for the carrier detector to drop.
    Ended,
}

/// V.29 demodulator.
pub struct V29Rx {
    m: Modulation,
    nine6: bool,
    core: RxCore,
    known: Vec<Cf>,
    /// Data points: index `phase*2 + q1`.
    points: Vec<(u8, bool, Cf)>,
    state: RxState,
    failed_reported: bool,
    trained: bool,
    prev_phase: u8,
    desc: Descrambler,
    ones_bits: u32,
    ones_errs: u32,
    train_err: f32,
    train_n: u32,
}

/// Symbols allowed between carrier detection and recognised training.
const SEARCH_LIMIT: u64 = (SEG2 + SEG3 + SEG4 + 200) as u64;

impl V29Rx {
    pub fn new(m: Modulation) -> Self {
        let nine6 = is_9600(m);
        let k = norm(nine6);
        let el = training_elements(nine6);
        let pt = |i: usize| raw_point(el[i].0, el[i].1).scale(k);
        let known = segment3_pattern().iter().map(|&d| if d { pt(3) } else { pt(2) }).collect();
        let mut points = Vec::new();
        for ph in 0..8u8 {
            points.push((ph, false, raw_point(ph, false).scale(k)));
            if nine6 {
                points.push((ph, true, raw_point(ph, true).scale(k)));
            }
        }
        let params = CoreParams {
            carrier_hz: CARRIER_HZ,
            a: pt(0),
            b: pt(1),
            min_alt: 16,
            max_offset_hz: 20.0,
        };
        V29Rx {
            m,
            nine6,
            core: RxCore::new(params),
            known,
            points,
            state: RxState::Idle,
            failed_reported: false,
            trained: false,
            prev_phase: 0,
            desc: Descrambler::new(),
            ones_bits: 0,
            ones_errs: 0,
            train_err: 0.0,
            train_n: 0,
        }
    }

    fn fail(&mut self, sink: &mut dyn BitSink) {
        if !self.failed_reported {
            self.failed_reported = true;
            sink.status(RxStatus::TrainingFailed);
        }
        self.core.restart_search();
        self.state = RxState::Search;
    }

    fn slice(&self, y: Cf) -> (u8, bool, Cf) {
        let mut best = self.points[0];
        let mut bd = f32::MAX;
        for &p in &self.points {
            let d = (y - p.2).norm_sqr();
            if d < bd {
                bd = d;
                best = p;
            }
        }
        best
    }

    /// Decide and decode one data symbol; calls `out` with each descrambled bit.
    fn decode(&mut self, y: Cf, gains: Gains, mut out: impl FnMut(bool)) {
        let (ph, q1, p) = self.slice(y);
        self.core.adapt(y, Some(p), gains);
        let change = (ph + 8 - self.prev_phase) & 7;
        self.prev_phase = ph;
        let b = PHASE_BITS[change as usize];
        if self.nine6 {
            out(self.desc.descramble(q1));
        }
        out(self.desc.descramble(b & 4 != 0));
        out(self.desc.descramble(b & 2 != 0));
        out(self.desc.descramble(b & 1 != 0));
    }

    fn train_symbol(&mut self, pr: SymPair, sink: &mut dyn BitSink) {
        let y = self.core.equalize(pr);
        let i = self.core.train_index();
        if i < SEG3 as i64 {
            let d = if i < 0 {
                if i % 2 == 0 { self.core.p.a } else { self.core.p.b }
            } else {
                self.known[i as usize]
            };
            let mu = if i < 200 { 0.25 } else if i < 300 { 0.12 } else { 0.06 };
            let g = Gains { mu, leak: 0.0, pll_p: 0.04, pll_f: 0.001 };
            if i >= SEG3 as i64 - 96 {
                self.train_err += (d - y).norm_sqr();
                self.train_n += 1;
            }
            self.core.adapt(y, Some(d), g);
            if i == SEG3 as i64 - 1 {
                let mse = self.train_err / self.train_n.max(1) as f32;
                let limit = if self.nine6 { 0.04 } else { 0.08 };
                if mse > limit {
                    self.fail(sink);
                    return;
                }
                // Reference phase for the first segment 4 element: the last segment 3
                // element (C at 0°, D at 135°).
                let last_d = segment3_pattern()[SEG3 - 1];
                self.prev_phase = training_elements(self.nine6)[if last_d { 3 } else { 2 }].0;
                self.desc = Descrambler::new();
                self.ones_bits = 0;
                self.ones_errs = 0;
            }
            return;
        }
        // Segment 4: scrambled ones.
        let j = i - SEG3 as i64;
        let g = Gains { mu: 0.02, leak: 0.0, pll_p: 0.03, pll_f: 0.0005 };
        let mut errs = 0;
        let mut n = 0;
        self.decode(y, g, |b| {
            n += 1;
            if !b {
                errs += 1;
            }
        });
        if j >= 10 {
            self.ones_bits += n;
            self.ones_errs += errs;
        }
        if j == 40 {
            if self.ones_errs <= 2 && self.ones_bits >= 60 {
                self.trained = true;
                self.state = RxState::Data;
                self.core.reset_signal_tracking();
                self.core.fe.kp = crate::qam::rxcore::TIMING_DATA.0;
                self.core.fe.ki = crate::qam::rxcore::TIMING_DATA.1;
                sink.status(RxStatus::TrainingSucceeded);
            } else {
                self.fail(sink);
            }
        }
    }
}

impl RxModem for V29Rx {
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
                        self.train_err = 0.0;
                        self.train_n = 0;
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
                        self.state = RxState::Ended;
                        continue;
                    }
                    let y = self.core.equalize(pr);
                    let g = Gains { mu: 0.008, leak: 1e-5, pll_p: 0.02, pll_f: 0.0003 };
                    self.decode(y, g, |b| sink.put_bit(b));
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
    fn segment3_starts_cdcdcdc() {
        let p = segment3_pattern();
        assert_eq!(&p[..7], &[false, true, false, true, false, true, false]);
        // 1 + x^-6 + x^-7 recursion.
        for n in 7..p.len() {
            assert_eq!(p[n], p[n - 6] ^ p[n - 7]);
        }
    }

    #[test]
    fn phase_table_inverse() {
        for (idx, &ch) in PHASE_CHANGE.iter().enumerate() {
            assert_eq!(PHASE_BITS[ch as usize] as usize, idx);
        }
        // Table 1/V.29: 001 -> 0°, 111 -> 180°.
        assert_eq!(PHASE_CHANGE[0b001], 0);
        assert_eq!(PHASE_CHANGE[0b111], 4);
    }

    #[test]
    fn training_points() {
        let pt = |e: (u8, bool)| raw_point(e.0, e.1);
        let close = |a: Cf, x: f32, y: f32| (a.re - x).abs() < 1e-5 && (a.im - y).abs() < 1e-5;
        let t = training_elements(true);
        assert!(close(pt(t[0]), -3.0, 0.0));
        assert!(close(pt(t[1]), 3.0, -3.0));
        assert!(close(pt(t[2]), 3.0, 0.0));
        assert!(close(pt(t[3]), -3.0, 3.0));
        let t = training_elements(false);
        assert!(close(pt(t[1]), 1.0, -1.0));
        assert!(close(pt(t[3]), -1.0, 1.0));
    }
}
