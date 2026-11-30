//! ITU-T V.27 ter: 4800 bit/s (8-phase DPSK, 1600 baud) and 2400 bit/s (4-phase DPSK,
//! 1200 baud) modem, as used by T.30 for image transfer and TCF.
//!
//! Implemented from the Recommendation (Blue Book, 1988):
//! * § 2.1: carrier 1800 Hz. § 2.1.1/2.1.2: raised-cosine spectrum shaping divided equally
//!   between transmitter and receiver (square-root raised cosine filters here): 50 % roll-off at
//!   4800 bit/s; at 2400 bit/s "a minimum of 50 %" — we use 90 % ([`ROLLOFF_2400`]).
//! * § 2.3.2, Table 1: tribits, left-hand (first) bit first in time, Gray-coded phase changes
//!   001→0°, 000→45°, 010→90°, 011→135°, 111→180°, 110→225°, 100→270°, 101→315°.
//! * § 2.4.2, Table 2: dibits 00→0°, 01→90°, 11→180°, 10→270°.
//! * § 2.5.1, Tables 3/4 and Appendix I: turn-on sequence. Optional segment 1 (unmodulated
//!   carrier, 185–200 ms) and segment 2 (20 ms silence) for talker echo protection — off by
//!   default, as in T.30. Segment 3: continuous 180° reversals (50 SI long / 14 SI short).
//!   Segment 4: 0°/180° equalizer conditioning pattern taken from every third bit of the
//!   scrambler sequence (scrambler preset to 0011110, ones applied), 1074 SI long / 58 SI short.
//!   Segment 5: 8 SI of scrambled ones in normal (8- or 4-phase) mode.
//! * § 2.5.2, Table 5: turn-off: remaining data, 5–10 ms of scrambled ones (we send 10 ms),
//!   then 20 ms of no energy.
//! * § 5.3: received line signal detector ON above -43 dBm0, OFF below -48 dBm0 (we switch
//!   on at -45 dBm0 for margin).
//! * § 9 and Figures I-1/I-2: self-synchronising scrambler 1 + x^-6 + x^-7 with the guard
//!   against repetitive patterns (comparisons with the bits 8, 9 and 12 periods earlier and a
//!   counter that inverts one bit after 32 periods without a "no-coincidence" event).
//!
//! The receiver: energy detector, complex down-conversion, interpolating matched filter
//! (polyphase RRC), square-law timing acquisition on the segment 3 reversals, Gardner timing
//! tracking, T/2 fractionally spaced LMS equalizer (reference-trained on segment 4, then
//! decision directed), second-order decision-directed carrier phase/frequency loop (±7 Hz,
//! § 3), differential decoding and descrambling. `TrainingSucceeded` is only reported after
//! segment 4 has been received and matched against the known pattern.

use crate::common::{Complex, Nco, dbm0_to_rms, rrc, sat16};
use crate::*;
use core::f32::consts::{PI, TAU};

/// Roll-off used at 4800 bit/s (§ 2.1.1).
pub const ROLLOFF_4800: f64 = 0.5;
/// Roll-off used at 2400 bit/s (§ 2.1.2 requires at least 50 %).
pub const ROLLOFF_2400: f64 = 0.9;
/// Carrier frequency (§ 2.1).
pub const CARRIER_HZ: f32 = 1800.0;

/// Segment lengths in symbol intervals (Table 3): (segment 3, segment 4).
const LONG_TRAIN: (usize, usize) = (50, 1074);
const SHORT_TRAIN: (usize, usize) = (14, 58);
const SEG5_SYMBOLS: usize = 8;
/// Pulse half-span in symbols (TX and RX filters).
const SPAN: usize = 4;

/// Phase change (in units of 45°) for a tribit `b1 b2 b3` (b1 first in time), Table 1.
const PHASE_4800: [u8; 8] = [1, 0, 2, 3, 6, 7, 5, 4];
/// Phase change (in units of 45°) for a dibit `b1 b2`, Table 2.
const PHASE_2400: [u8; 4] = [0, 2, 6, 4];
/// Inverse of [`PHASE_4800`].
const TRIBIT_OF_PHASE: [u8; 8] = [0b001, 0b000, 0b010, 0b011, 0b111, 0b110, 0b100, 0b101];
/// Inverse of [`PHASE_2400`], indexed by phase / 90°.
const DIBIT_OF_PHASE: [u8; 4] = [0b00, 0b01, 0b11, 0b10];

fn constellation(idx: u8) -> Complex {
    Complex::expj(idx as f32 * (PI / 4.0))
}

/// V.27 ter scrambler / descrambler (§ 9, Figures I-1 and I-2).
///
/// The register holds the line (scrambled) bits, bit 0 being the most recent. The guard
/// compares each line bit with the bits 8, 9 and 12 periods earlier; a counter is reset when
/// the bit differs from all three, otherwise incremented, and when it reaches 33 the next
/// line bit is inverted (and the counter reset).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scrambler {
    reg: u32,
    count: u32,
}

impl Scrambler {
    pub fn new() -> Self {
        Self::default()
    }

    /// The state used for the segment 4 training pattern: first seven stages loaded with
    /// 0011110, right-hand-most first in time (Appendix I).
    pub fn training() -> Self {
        Self { reg: 0x3C, count: 0 }
    }

    #[inline]
    fn guard(&mut self, line: u32) {
        let r = self.reg;
        if ((r >> 7) ^ line) & ((r >> 8) ^ line) & ((r >> 11) ^ line) & 1 != 0 {
            self.count = 0;
        } else {
            self.count += 1;
        }
    }

    /// Scramble one data bit, returning the line bit.
    #[inline]
    pub fn scramble(&mut self, bit: bool) -> bool {
        let mut out = (bit as u32 ^ (self.reg >> 5) ^ (self.reg >> 6)) & 1;
        if self.count >= 33 {
            out ^= 1;
            self.count = 0;
        } else {
            self.guard(out);
        }
        self.reg = ((self.reg << 1) | out) & 0xFFF;
        out == 1
    }

    /// Descramble one line bit, returning the data bit.
    #[inline]
    pub fn descramble(&mut self, line: bool) -> bool {
        let l = line as u32;
        let mut out = (l ^ (self.reg >> 5) ^ (self.reg >> 6)) & 1;
        if self.count >= 33 {
            out ^= 1;
            self.count = 0;
        } else {
            self.guard(l);
        }
        self.reg = ((self.reg << 1) | l) & 0xFFF;
        out == 1
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

struct Params {
    baud: u32,
    bits: usize,
    beta: f64,
}

fn params(m: Modulation) -> Params {
    match m {
        Modulation::V27ter4800 => Params { baud: 1600, bits: 3, beta: ROLLOFF_4800 },
        Modulation::V27ter2400 => Params { baud: 1200, bits: 2, beta: ROLLOFF_2400 },
        _ => panic!("V.27 ter supports only V27ter2400 and V27ter4800, not {m:?}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxSeg {
    /// Segment 1: unmodulated carrier (samples left).
    Tep(usize),
    /// Segment 2: silence (samples left).
    Silence(usize),
    /// Segment 3 (symbols left).
    Reversals(usize),
    /// Segment 4 (symbols left).
    Conditioning(usize),
    /// Segment 5 (symbols left).
    ScrambledOnes(usize),
    Data,
    /// Turn-off segment A (symbols left).
    Trailer(usize),
    /// Turn-off segment B (symbols left, zero symbols while the pulse tails decay).
    Off(usize),
    Done,
}

/// V.27 ter modulator.
pub struct V27terTx {
    m: Modulation,
    baud: u32,
    bits: usize,
    amp: f32,
    /// Polyphase pulse table: `phases` rows of `2*SPAN+1` taps.
    table: Vec<f32>,
    ntaps: usize,
    phase_div: u32,
    ring: [Complex; 16],
    syms_made: u64,
    sym_samples: u64,
    carrier: Nco,
    seg: TxSeg,
    state: u8,
    scr: Scrambler,
    tep: bool,
    short: bool,
}

impl V27terTx {
    /// Modulator using the long training sequence without echo protection (T.30 usage).
    pub fn new(m: Modulation) -> Self {
        let p = params(m);
        let g = gcd(p.baud, SAMPLE_RATE);
        let phases = (SAMPLE_RATE / g) as usize;
        let ntaps = 2 * SPAN + 1;
        let mut table = vec![0f32; phases * ntaps];
        for r in 0..phases {
            let frac = r as f64 * g as f64 / SAMPLE_RATE as f64;
            for j in 0..ntaps {
                table[r * ntaps + j] = rrc(frac + j as f64 - SPAN as f64, p.beta) as f32;
            }
        }
        let mut s = Self {
            m,
            baud: p.baud,
            bits: p.bits,
            amp: 0.0,
            table,
            ntaps,
            phase_div: g,
            ring: [Complex::ZERO; 16],
            syms_made: 0,
            sym_samples: 0,
            carrier: Nco::new(CARRIER_HZ, SAMPLE_RATE as f32),
            seg: TxSeg::Reversals(0),
            state: 0,
            scr: Scrambler::new(),
            tep: false,
            short: false,
        };
        s.set_level(DEFAULT_TX_LEVEL_DBM0);
        s.restart();
        s
    }

    /// Enable the talker echo protection segments 1 and 2 (190 ms carrier + 20 ms silence).
    pub fn with_tep(mut self, tep: bool) -> Self {
        self.tep = tep;
        self.restart();
        self
    }

    /// Use the short training sequence (Table 3, sequence a).
    pub fn with_short_training(mut self, short: bool) -> Self {
        self.short = short;
        self.restart();
        self
    }

    /// Builder form of [`set_level`](Self::set_level).
    pub fn with_level(mut self, dbm0: f32) -> Self {
        self.set_level(dbm0);
        self
    }

    /// Transmit level (mean power of random data) in dBm0.
    pub fn set_level(&mut self, dbm0: f32) {
        self.amp = dbm0_to_rms(dbm0) * core::f32::consts::SQRT_2;
    }

    /// Start a new transmission (turn-on sequence again).
    pub fn restart(&mut self) {
        let (s3, _) = if self.short { SHORT_TRAIN } else { LONG_TRAIN };
        self.seg = if self.tep { TxSeg::Tep(SAMPLE_RATE as usize * 190 / 1000) } else { TxSeg::Reversals(s3) };
        self.ring = [Complex::ZERO; 16];
        self.syms_made = 0;
        self.sym_samples = 0;
        self.state = 0;
        self.scr = Scrambler::new();
    }

    fn map_bits(&mut self, bits: u8) {
        let step = if self.bits == 3 { PHASE_4800[bits as usize] } else { PHASE_2400[bits as usize] };
        self.state = (self.state + step) & 7;
    }

    /// Produce the next symbol (or `None` when the transmission is complete).
    fn next_symbol(&mut self, src: &mut dyn BitSource) -> Option<Complex> {
        let (_, s4) = if self.short { SHORT_TRAIN } else { LONG_TRAIN };
        loop {
            match self.seg {
                TxSeg::Reversals(n) => {
                    if n == 0 {
                        self.seg = TxSeg::Conditioning(s4);
                        self.scr = Scrambler::training();
                        continue;
                    }
                    self.seg = TxSeg::Reversals(n - 1);
                    self.state = (self.state + 4) & 7;
                    return Some(constellation(self.state));
                }
                TxSeg::Conditioning(n) => {
                    if n == 0 {
                        self.seg = TxSeg::ScrambledOnes(SEG5_SYMBOLS);
                        continue;
                    }
                    self.seg = TxSeg::Conditioning(n - 1);
                    let b = self.scr.scramble(true);
                    self.scr.scramble(true);
                    self.scr.scramble(true);
                    if b {
                        self.state = (self.state + 4) & 7;
                    }
                    return Some(constellation(self.state));
                }
                TxSeg::ScrambledOnes(n) | TxSeg::Trailer(n) => {
                    if n == 0 {
                        self.seg = if matches!(self.seg, TxSeg::ScrambledOnes(_)) {
                            TxSeg::Data
                        } else {
                            TxSeg::Off((self.baud as usize * 20).div_ceil(1000) + 2 * SPAN)
                        };
                        continue;
                    }
                    self.seg = if matches!(self.seg, TxSeg::ScrambledOnes(_)) { TxSeg::ScrambledOnes(n - 1) } else { TxSeg::Trailer(n - 1) };
                    let mut v = 0u8;
                    for _ in 0..self.bits {
                        v = (v << 1) | self.scr.scramble(true) as u8;
                    }
                    self.map_bits(v);
                    return Some(constellation(self.state));
                }
                TxSeg::Data => {
                    let Some(first) = src.next_bit() else {
                        // turn-off segment A: 10 ms of scrambled ones
                        self.seg = TxSeg::Trailer((self.baud as usize * 10).div_ceil(1000));
                        continue;
                    };
                    let mut v = self.scr.scramble(first) as u8;
                    for _ in 1..self.bits {
                        let b = src.next_bit().unwrap_or(true);
                        v = (v << 1) | self.scr.scramble(b) as u8;
                    }
                    self.map_bits(v);
                    return Some(constellation(self.state));
                }
                TxSeg::Off(n) => {
                    if n == 0 {
                        self.seg = TxSeg::Done;
                        return None;
                    }
                    self.seg = TxSeg::Off(n - 1);
                    return Some(Complex::ZERO);
                }
                TxSeg::Done => return None,
                TxSeg::Tep(_) | TxSeg::Silence(_) => unreachable!(),
            }
        }
    }
}

impl TxModem for V27terTx {
    fn modulation(&self) -> Modulation {
        self.m
    }

    fn generate(&mut self, src: &mut dyn BitSource, out: &mut [i16]) -> usize {
        let mut n = 0;
        while n < out.len() {
            match self.seg {
                TxSeg::Done => break,
                TxSeg::Tep(left) => {
                    out[n] = sat16(self.amp * self.carrier.next().re);
                    n += 1;
                    self.seg = if left <= 1 { TxSeg::Silence(SAMPLE_RATE as usize * 20 / 1000) } else { TxSeg::Tep(left - 1) };
                }
                TxSeg::Silence(left) => {
                    out[n] = 0;
                    self.carrier.advance();
                    n += 1;
                    if left <= 1 {
                        let (s3, _) = if self.short { SHORT_TRAIN } else { LONG_TRAIN };
                        self.seg = TxSeg::Reversals(s3);
                    } else {
                        self.seg = TxSeg::Silence(left - 1);
                    }
                }
                _ => {
                    let num = self.sym_samples * self.baud as u64;
                    let q = num / SAMPLE_RATE as u64;
                    let r = ((num % SAMPLE_RATE as u64) / self.phase_div as u64) as usize;
                    let mut finished = false;
                    while self.syms_made <= q {
                        match self.next_symbol(src) {
                            Some(c) => {
                                self.ring[(self.syms_made % 16) as usize] = c;
                                self.syms_made += 1;
                            }
                            None => {
                                finished = true;
                                break;
                            }
                        }
                    }
                    if finished {
                        break;
                    }
                    let taps = &self.table[r * self.ntaps..(r + 1) * self.ntaps];
                    let mut b = Complex::ZERO;
                    for (j, &h) in taps.iter().enumerate() {
                        if (j as u64) > q {
                            break;
                        }
                        let c = self.ring[((q - j as u64) % 16) as usize];
                        b.re += c.re * h;
                        b.im += c.im * h;
                    }
                    let lo = self.carrier.next();
                    out[n] = sat16(self.amp * (b.re * lo.re - b.im * lo.im));
                    n += 1;
                    self.sym_samples += 1;
                }
            }
        }
        n
    }

    fn is_done(&self) -> bool {
        self.seg == TxSeg::Done
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RxState {
    /// Waiting for energy.
    Idle,
    /// Energy present: looking for segment 3 (square-law timing acquisition).
    Search,
    /// Timing acquired: checking that the symbols are 180° reversals.
    Verify,
    /// Tracking segment 3, waiting for the start of segment 4.
    Seg3,
    /// Training on segment 4.
    Train,
    /// Receiving data.
    Data,
    /// Training failed; waiting for the carrier to drop.
    Failed,
}

const RING: usize = 1024;
const MF_PHASES: usize = 64;
const EQ_LEN: usize = 20;
const EQ_CENTER: usize = 10;
const ENERGY_WIN: usize = 40;

/// V.27 ter demodulator.
pub struct V27terRx {
    m: Modulation,
    baud: u32,
    bits: usize,
    sps: f64,
    k: i64,
    mf: Vec<f32>,
    mf_taps: usize,
    lo: Nco,
    ring: Vec<Complex>,
    n: i64,
    // energy detection
    en_ring: [f32; ENERGY_WIN],
    en_pos: usize,
    en_sum: f32,
    on_power: f32,
    off_power: f32,
    on_count: u32,
    gap: u32,
    since_up: u32,
    state: RxState,
    // search
    sq_c: Complex,
    sq_p: f32,
    lock_count: u32,
    rot: Vec<Complex>,
    rot_div: u32,
    // symbol processing
    strobe_t: f64,
    ontime: bool,
    last_on: Complex,
    last_mid: Complex,
    have_last: bool,
    skip: u32,
    gain: f32,
    eq: [Complex; EQ_LEN],
    eqbuf: [Complex; EQ_LEN],
    theta: f32,
    omega: f32,
    verify: Vec<Complex>,
    onset: i64,
    seg3_count: u32,
    prev_d: f32,
    hist: u32,
    train_i: usize,
    prs: Scrambler,
    ref_sym: f32,
    mismatches: u32,
    prev_idx: u8,
    desc: Scrambler,
    mse: f32,
}

impl V27terRx {
    pub fn new(m: Modulation) -> Self {
        let p = params(m);
        let sps = SAMPLE_RATE as f64 / p.baud as f64;
        let k = (SPAN as f64 * sps).ceil() as i64;
        let mf_taps = 2 * k as usize;
        let mut mf = vec![0f32; (MF_PHASES + 1) * mf_taps];
        for ph in 0..=MF_PHASES {
            let mu = ph as f64 / MF_PHASES as f64;
            for j in 0..mf_taps {
                let i = j as f64 - (k - 1) as f64;
                mf[ph * mf_taps + j] = (rrc((i - mu) / sps, p.beta) / sps) as f32;
            }
        }
        let g = gcd(p.baud, SAMPLE_RATE);
        let period = (SAMPLE_RATE / g) as usize;
        let rot = (0..period).map(|r| Complex::expj(-TAU * (r as f32 * g as f32) / SAMPLE_RATE as f32)).collect();
        let mut s = Self {
            m,
            baud: p.baud,
            bits: p.bits,
            sps,
            k,
            mf,
            mf_taps,
            lo: Nco::new(-CARRIER_HZ, SAMPLE_RATE as f32),
            ring: vec![Complex::ZERO; RING],
            n: 0,
            en_ring: [0.0; ENERGY_WIN],
            en_pos: 0,
            en_sum: 0.0,
            on_power: 10f32.powf(-4.5),
            off_power: 10f32.powf(-4.8),
            on_count: 0,
            gap: 0,
            since_up: 0,
            state: RxState::Idle,
            sq_c: Complex::ZERO,
            sq_p: 0.0,
            lock_count: 0,
            rot,
            rot_div: g,
            strobe_t: 0.0,
            ontime: true,
            last_on: Complex::ZERO,
            last_mid: Complex::ZERO,
            have_last: false,
            skip: 0,
            gain: 1.0,
            eq: [Complex::ZERO; EQ_LEN],
            eqbuf: [Complex::ZERO; EQ_LEN],
            theta: 0.0,
            omega: 0.0,
            verify: Vec::with_capacity(32),
            onset: 0,
            seg3_count: 0,
            prev_d: 1.0,
            hist: 0,
            train_i: 0,
            prs: Scrambler::training(),
            ref_sym: 1.0,
            mismatches: 0,
            prev_idx: 0,
            desc: Scrambler::new(),
            mse: 1.0,
        };
        s.go_idle();
        s
    }

    /// Custom carrier detect thresholds (dBm0). Default: ON at -45 dBm0 (§ 5.3 requires ON
    /// above -43 dBm0), OFF below -48 dBm0.
    pub fn set_thresholds(&mut self, on_dbm0: f32, off_dbm0: f32) {
        self.on_power = 10f32.powf(on_dbm0 / 10.0);
        self.off_power = 10f32.powf(off_dbm0 / 10.0);
    }

    /// True once training succeeded and data is being received.
    pub fn is_receiving_data(&self) -> bool {
        self.state == RxState::Data
    }

    fn go_idle(&mut self) {
        self.state = RxState::Idle;
        self.on_count = 0;
        self.gap = 0;
        self.since_up = 0;
        self.mse = 1.0;
    }

    fn start_search(&mut self) {
        self.state = RxState::Search;
        self.sq_c = Complex::ZERO;
        self.sq_p = 0.0;
        self.lock_count = 0;
    }

    /// Matched filter output at (fractional) sample time `t`.
    fn mf_at(&self, t: f64) -> Complex {
        let mut m = t.floor() as i64;
        let mut ph = ((t - m as f64) * MF_PHASES as f64).round() as usize;
        if ph > MF_PHASES {
            ph = MF_PHASES;
        }
        if ph == MF_PHASES {
            ph = 0;
            m += 1;
        }
        let taps = &self.mf[ph * self.mf_taps..(ph + 1) * self.mf_taps];
        let start = m - (self.k - 1);
        let mut acc = Complex::ZERO;
        for (j, &h) in taps.iter().enumerate() {
            let z = self.ring[((start + j as i64) as usize) % RING];
            acc.re += z.re * h;
            acc.im += z.im * h;
        }
        acc
    }

    fn search_step(&mut self) {
        let t = self.n - 1 - self.k;
        if t < 0 {
            return;
        }
        let y = self.mf_at(t as f64);
        let p2 = y.norm_sqr();
        let idx = ((t as u64 * self.baud as u64) % SAMPLE_RATE as u64) as u32 / self.rot_div;
        let alpha = 1.0 / (3.0 * self.sps as f32);
        self.sq_c += (self.rot[idx as usize] * p2 - self.sq_c) * alpha;
        self.sq_p += (p2 - self.sq_p) * alpha;
        if self.sq_p > 1e-9 && self.sq_c.abs() > 0.3 * self.sq_p {
            self.lock_count += 1;
        } else {
            self.lock_count = 0;
        }
        if self.lock_count as f64 >= 4.0 * self.sps {
            // |y|^2 peaks (symbol centres of the reversal pattern) at t0 + k*sps
            let t0 = -self.sq_c.arg() as f64 / (2.0 * std::f64::consts::PI) * self.sps;
            // rewind to catch the start of segment 3, but not before the energy onset
            let target = (t as f64 - 6.0 * self.sps).max(self.onset as f64 + self.sps);
            let kk = ((target - t0) / self.sps).floor();
            self.strobe_t = t0 + kk * self.sps;
            self.ontime = true;
            self.have_last = false;
            self.skip = (EQ_CENTER / 2) as u32;
            self.gain = 1.0 / (2.0 * self.sq_p).sqrt();
            self.eq = [Complex::ZERO; EQ_LEN];
            self.eq[EQ_CENTER] = Complex::ONE;
            self.eqbuf = [Complex::ZERO; EQ_LEN];
            self.theta = 0.0;
            self.omega = 0.0;
            self.verify.clear();
            self.state = RxState::Verify;
        }
    }

    fn timing_gain(&self) -> f64 {
        let lambda = match self.state {
            RxState::Verify | RxState::Seg3 => 0.08,
            RxState::Train => 0.03,
            _ => 0.01,
        };
        lambda * self.sps / std::f64::consts::TAU
    }

    fn strobe(&mut self, sink: &mut dyn BitSink) {
        let y = self.mf_at(self.strobe_t) * self.gain;
        self.eqbuf.copy_within(0..EQ_LEN - 1, 1);
        self.eqbuf[0] = y;
        let mut adj = 0.0;
        if self.ontime {
            if self.have_last {
                // Gardner timing error detector: negative when sampling late
                let e = ((self.last_on - y) * self.last_mid.conj()).re;
                adj = self.timing_gain() * e.clamp(-1.0, 1.0) as f64;
            }
            self.last_on = y;
            self.have_last = true;
            let mut z = Complex::ZERO;
            for (w, x) in self.eq.iter().zip(self.eqbuf.iter()) {
                z += *w * *x;
            }
            self.symbol(z, sink);
        } else {
            self.last_mid = y;
        }
        self.ontime = !self.ontime;
        self.strobe_t += self.sps / 2.0 + adj;
    }

    fn slice(&self, zr: Complex) -> u8 {
        let a = zr.arg();
        if self.bits == 3 {
            ((a / (PI / 4.0)).round() as i32).rem_euclid(8) as u8
        } else {
            (((a / (PI / 2.0)).round() as i32).rem_euclid(4) * 2) as u8
        }
    }

    fn adapt(&mut self, zr: Complex, d: Complex, mu: f32, pll_a: f32, pll_b: f32) {
        let er = d - zr;
        self.mse += (er.norm_sqr() - self.mse) * 0.02;
        let e = er * Complex::expj(self.theta);
        let pw: f32 = self.eqbuf.iter().map(|c| c.norm_sqr()).sum::<f32>() + 1e-3;
        let step = mu / pw;
        for (w, x) in self.eq.iter_mut().zip(self.eqbuf.iter()) {
            *w += e * x.conj() * step;
        }
        let pe = (zr * d.conj()).arg();
        self.omega += pll_b * pe;
        self.theta = crate::common::wrap_phase(self.theta + self.omega + pll_a * pe);
    }

    fn fail(&mut self, sink: &mut dyn BitSink) {
        self.state = RxState::Failed;
        sink.status(RxStatus::TrainingFailed);
    }

    fn emit_symbol_bits(&mut self, idx: u8, sink: &mut dyn BitSink) {
        let diff = idx.wrapping_sub(self.prev_idx) & 7;
        self.prev_idx = idx;
        if self.bits == 3 {
            let t = TRIBIT_OF_PHASE[diff as usize];
            for s in [2, 1, 0] {
                let b = self.desc.descramble((t >> s) & 1 == 1);
                sink.put_bit(b);
            }
        } else {
            let t = DIBIT_OF_PHASE[(diff / 2) as usize];
            for s in [1, 0] {
                let b = self.desc.descramble((t >> s) & 1 == 1);
                sink.put_bit(b);
            }
        }
    }

    fn symbol(&mut self, z: Complex, sink: &mut dyn BitSink) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        let zr = z * Complex::expj(-self.theta);
        match self.state {
            RxState::Verify => {
                self.verify.push(zr);
                if self.verify.len() < 8 {
                    return;
                }
                // sliding window over the last 8 symbols: all must be 180° reversals
                let v = &self.verify[self.verify.len() - 8..];
                let bad = v
                    .windows(2)
                    .filter(|w| (w[1] * w[0].conj()).re > -0.5 * w[1].abs() * w[0].abs())
                    .count();
                if bad > 0 {
                    if self.verify.len() >= 24 {
                        self.start_search();
                    }
                    return;
                }
                let mut acc = Complex::ZERO;
                let mut pw = 0.0f32;
                for c in v {
                    acc += *c * *c;
                    pw += c.norm_sqr();
                }
                self.theta = 0.5 * acc.arg();
                self.gain /= (pw / v.len() as f32).sqrt().max(1e-6);
                let last = *v.last().unwrap() * Complex::expj(-self.theta);
                self.prev_d = if last.re >= 0.0 { 1.0 } else { -1.0 };
                self.hist = 0xFF;
                self.seg3_count = 8;
                self.state = RxState::Seg3;
            }
            RxState::Seg3 => {
                let d = if zr.re >= 0.0 { 1.0 } else { -1.0 };
                self.adapt(zr, Complex::new(d, 0.0), 0.05, 0.15, 0.004);
                let bit = d != self.prev_d;
                self.prev_d = d;
                self.hist = (self.hist << 1) | bit as u32;
                self.seg3_count += 1;
                // segment 4 starts 0°,180°,180°,180°,180°,180°,0° (Table 4) after reversals
                if self.hist & 0x1FF == 0b1_1011_1110 {
                    self.prs = Scrambler::training();
                    for _ in 0..7 * 3 {
                        self.prs.scramble(true);
                    }
                    self.train_i = 7;
                    self.ref_sym = d;
                    self.mismatches = 0;
                    self.state = RxState::Train;
                } else if self.seg3_count > 120 {
                    self.fail(sink);
                }
            }
            RxState::Train => {
                let (_, short4) = SHORT_TRAIN;
                let (_, long4) = LONG_TRAIN;
                let idx = self.slice(zr);
                let ref_idx = if self.ref_sym > 0.0 { 0 } else { 4 };
                if (self.train_i == short4 || self.train_i == long4) && idx.wrapping_sub(ref_idx) & 7 == 6 {
                    // first symbol of segment 5 (always a 270° change, Table 4)
                    let l = self.train_i - 7;
                    let allowed = 2 + l as u32 / 50;
                    if self.mismatches > allowed {
                        self.fail(sink);
                        return;
                    }
                    sink.status(RxStatus::TrainingSucceeded);
                    self.state = RxState::Data;
                    self.desc = self.prs;
                    self.prev_idx = ref_idx;
                    self.adapt(zr, constellation(idx), 0.03, 0.08, 0.002);
                    self.emit_symbol_bits(idx, sink);
                    return;
                }
                if self.train_i >= long4 {
                    self.fail(sink);
                    return;
                }
                let eb = self.prs.scramble(true);
                self.prs.scramble(true);
                self.prs.scramble(true);
                let r = if eb { -self.ref_sym } else { self.ref_sym };
                let diff = idx.wrapping_sub(ref_idx) & 7;
                let got = match diff {
                    0 => Some(false),
                    4 => Some(true),
                    _ => None,
                };
                if got != Some(eb) {
                    self.mismatches += 1;
                }
                let mu = if self.train_i < 100 { 0.15 } else { 0.06 };
                self.adapt(zr, Complex::new(r, 0.0), mu, 0.12, 0.003);
                self.ref_sym = r;
                self.train_i += 1;
                if self.train_i < 40 && self.mismatches > 5 {
                    self.fail(sink);
                }
            }
            RxState::Data => {
                let idx = self.slice(zr);
                self.adapt(zr, constellation(idx), 0.03, 0.08, 0.002);
                self.emit_symbol_bits(idx, sink);
            }
            _ => {}
        }
    }
}

impl RxModem for V27terRx {
    fn modulation(&self) -> Modulation {
        self.m
    }

    fn process(&mut self, samples: &[i16], sink: &mut dyn BitSink) {
        let scale = 1.0 / dbm0_to_rms(0.0);
        for &s in samples {
            let x = s as f32 * scale;
            let p_new = x * x;
            self.en_sum += p_new - self.en_ring[self.en_pos];
            self.en_ring[self.en_pos] = p_new;
            self.en_pos = (self.en_pos + 1) % ENERGY_WIN;
            let power = (self.en_sum / ENERGY_WIN as f32).max(0.0);
            self.ring[(self.n as usize) % RING] = self.lo.next() * x;
            self.n += 1;
            if (self.n as usize).is_multiple_of(4096) {
                // avoid drift of the running sum
                self.en_sum = self.en_ring.iter().sum();
            }

            if self.state == RxState::Idle {
                if power >= self.on_power {
                    self.on_count += 1;
                    if self.on_count >= 16 {
                        sink.status(RxStatus::CarrierUp);
                        self.since_up = 0;
                        self.onset = self.n - 16;
                        self.gap = 0;
                        self.start_search();
                    }
                } else {
                    self.on_count = 0;
                }
                continue;
            }
            self.since_up = self.since_up.saturating_add(1);
            if power < self.off_power {
                if matches!(self.state, RxState::Data | RxState::Failed) {
                    sink.status(RxStatus::CarrierDown);
                    self.go_idle();
                    continue;
                }
                self.gap += 1;
                if self.gap > 320 {
                    sink.status(RxStatus::CarrierDown);
                    self.go_idle();
                    continue;
                }
            } else {
                self.gap = 0;
            }
            if !matches!(self.state, RxState::Data | RxState::Failed) && self.since_up > 2 * SAMPLE_RATE {
                self.fail(sink);
                continue;
            }
            match self.state {
                RxState::Search => self.search_step(),
                RxState::Verify | RxState::Seg3 | RxState::Train | RxState::Data => {
                    let limit = (self.n - 2 - self.k) as f64;
                    while self.strobe_t <= limit
                        && matches!(self.state, RxState::Verify | RxState::Seg3 | RxState::Train | RxState::Data)
                    {
                        self.strobe(sink);
                    }
                }
                _ => {}
            }
        }
    }

    fn reset(&mut self) {
        let (on, off) = (self.on_power, self.off_power);
        *self = Self::new(self.m);
        self.on_power = on;
        self.off_power = off;
    }

    fn signal_quality(&self) -> Option<f32> {
        match self.state {
            RxState::Train | RxState::Data => Some(10.0 * self.mse.max(1e-6).log10()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn training_prs_matches_table_4() {
        // Table 4/V.27 ter: PRS at the start and end of segment 4 and during segment 5.
        let s = |v: &[bool]| v.iter().map(|&b| if b { '1' } else { '0' }).collect::<String>();
        for l in [58usize, 1074] {
            let mut g = Scrambler::training();
            let bits: Vec<bool> = (0..3 * l + 24).map(|_| g.scramble(true)).collect();
            assert_eq!(s(&bits[..21]), "011101101100100101001");
            assert_eq!(s(&bits[3 * l - 12..3 * l]), "110100010001");
            assert_eq!(s(&bits[3 * l..3 * l + 24]), "100110101010000000111111");
        }
    }

    #[test]
    fn scrambler_roundtrip_and_guard() {
        let mut rng = crate::common::Rng::new(1);
        let mut s = Scrambler::new();
        let mut d = Scrambler::new();
        let data: Vec<bool> = (0..20000).map(|i| if i < 10000 { rng.next_bool() } else { i % 8 < 3 }).collect();
        let line: Vec<bool> = data.iter().map(|&b| s.scramble(b)).collect();
        let back: Vec<bool> = line.iter().map(|&b| d.descramble(b)).collect();
        assert_eq!(data, back);
        // the guard breaks up the period-8 pattern: the line must not be periodic with period 8
        let tail = &line[15000..];
        let periodic = tail.iter().zip(&tail[8..]).all(|(a, b)| a == b);
        assert!(!periodic);
    }

    #[test]
    fn descrambler_self_synchronises() {
        let mut s = Scrambler::new();
        let mut d = Scrambler { reg: 0x5A5, count: 17 };
        let data: Vec<bool> = (0..3000).map(|i| (i * 7 + i / 5) % 3 == 0).collect();
        let line: Vec<bool> = data.iter().map(|&b| s.scramble(b)).collect();
        let back: Vec<bool> = line.iter().map(|&b| d.descramble(b)).collect();
        assert_eq!(&data[100..], &back[100..]);
    }

    #[test]
    fn phase_tables_are_inverse() {
        for t in 0..8u8 {
            assert_eq!(TRIBIT_OF_PHASE[PHASE_4800[t as usize] as usize], t);
        }
        for t in 0..4u8 {
            assert_eq!(DIBIT_OF_PHASE[(PHASE_2400[t as usize] / 2) as usize], t);
        }
    }
}
