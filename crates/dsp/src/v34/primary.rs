//! ITU-T V.34 §12 Primary Channel modem (2400 to 33600 bit/s across 2400–3429 baud).
//!
//! Combines:
//! * Arbitrary-baud SRRC pulse shaping and matched filtering ([`crate::v34::resampler`])
//! * 280 ms superframe / `P` mapping frames with switching pattern `SWP` ([`crate::v34::params`])
//! * 8-dimensional spherical shell mapping ([`crate::v34::shell`])
//! * 2D superconstellation up to 1664-QAM with O(1) lattice slicer and 16-state 4D Wei
//!   trellis encoder / 4D Viterbi decoder ([`crate::v34::constellation`])
//! * V.34 self-synchronising GPC/GPA scrambler ([`crate::v34::scrambler`])

use crate::qam::complex::Cf;
use crate::qam::filters::dbm0_to_rms;
use crate::qam::frontend::{CdEvent, SymPair};
use crate::qam::rxcore::{Gains, Search};
use crate::v34::constellation::{Decoded4D, V34Constellation, Viterbi4D, subset_4d_to_2d, wei16_step};
use crate::v34::params::V34Params;
use crate::v34::resampler::{V34CoreParams, V34RxCore, V34Shaper};
use crate::v34::scrambler::{ScramblerPoly, V34Descrambler, V34Scrambler};
use crate::v34::shell::ShellMapper;
use crate::{BitSink, BitSource, DEFAULT_TX_LEVEL_DBM0, Modulation, RxModem, RxStatus, TxModem};

const TX_SPAN: usize = 12;
const RX_SPAN: usize = 10;

const S_LEN: usize = 192;
const S_BAR_LEN: usize = 16;
const TRN_LEN: usize = 768;
/// Verification mapping frames (B1): 8 mapping frames = 64 symbols = 32 four-dimensional symbols.
const B1_FRAMES: usize = 8;
const B1_LOW_RATE_SYMS: usize = 48;
/// Turn-off mapping frames of scrambled ones (ensures Viterbi traceback flushes all data).
const TURNOFF_FRAMES: usize = 6;
const TURNOFF_LOW_RATE_SYMS: usize = 32;
const TURNOFF_SILENCE: usize = 48;
const TRAIN_SCR_INIT: u32 = 0x2E_CDD5;

/// Unit-energy 4-QAM training constellation (`A, B, C=-A, D=-B`).
const SQ: f32 = std::f32::consts::FRAC_1_SQRT_2;
const TRAIN_PTS: [Cf; 4] = [
    Cf::new(SQ, SQ),   // A
    Cf::new(-SQ, SQ),  // B
    Cf::new(-SQ, -SQ), // C = -A
    Cf::new(SQ, -SQ),  // D = -B
];

fn train_dibit(b0: bool, b1: bool) -> usize {
    match (b0, b1) {
        (false, false) => 0,
        (false, true) => 1,
        (true, true) => 2,
        (true, false) => 3,
    }
}

fn known_training() -> Vec<Cf> {
    let mut out = Vec::with_capacity(S_BAR_LEN + TRN_LEN);
    for i in 0..S_BAR_LEN {
        out.push(TRAIN_PTS[2 + (i & 1)]);
    }
    let mut scr = V34Scrambler::new(ScramblerPoly::Gpc, TRAIN_SCR_INIT);
    for _ in 0..TRN_LEN {
        let b0 = scr.scramble(true);
        let b1 = scr.scramble(true);
        out.push(TRAIN_PTS[train_dibit(b0, b1)]);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxStage {
    S,
    SBar,
    Trn,
    B1,
    Data,
    TurnOffOnes,
    TurnOffSilence,
    Tail,
    Done,
}

/// V.34 Primary Channel modulator (2400 to 33600 bit/s).
pub struct V34Tx {
    params: V34Params,
    cons: V34Constellation,
    shell: ShellMapper,
    shaper: V34Shaper,
    scr: V34Scrambler,
    poly: ScramblerPoly,
    stage: TxStage,
    count: usize,
    /// Trellis encoder state (`0..16`).
    conv: u8,
    /// Mapping frame index within the current data frame (`0..params.p`).
    mf_idx: usize,
    /// Buffered 8 symbols of the current mapping frame.
    mf_syms: [Cf; 8],
    mf_pos: usize,
    last_sym: Option<u64>,
}

impl V34Tx {
    pub fn new(m: Modulation) -> Self {
        Self::with_params(V34Params::for_modulation(m), ScramblerPoly::Gpc, DEFAULT_TX_LEVEL_DBM0)
    }

    pub fn with_params(params: V34Params, poly: ScramblerPoly, dbm0: f32) -> Self {
        let shell = ShellMapper::new(params.m);
        let cons = V34Constellation::new_shaped(params.m, params.q, params.k, &shell);
        let shaper = V34Shaper::new(
            params.symbol_rate.hz(),
            params.carrier_hz,
            params.symbol_rate.rolloff(),
            TX_SPAN,
            dbm0_to_rms(dbm0),
        );
        Self {
            params,
            cons,
            shell,
            shaper,
            scr: V34Scrambler::new(ScramblerPoly::Gpc, TRAIN_SCR_INIT),
            poly,
            stage: TxStage::S,
            count: 0,
            conv: 0,
            mf_idx: 0,
            mf_syms: [Cf::ZERO; 8],
            mf_pos: 8,
            last_sym: None,
        }
    }

    pub fn params(&self) -> &V34Params {
        &self.params
    }

    /// Encode one mapping frame of `k_bits` shell bits + `12` coded bits + `8 * q` uncoded bits
    /// into `self.mf_syms[0..8]`.
    fn encode_mapping_frame(&mut self, bits: &[bool], k_bits: usize) {
        let mut pos = 0usize;
        // 1. Shell-mapping integer `r` (`k_bits`, LSB first).
        let mut r = 0u32;
        for i in 0..k_bits {
            if bits[pos] {
                r |= 1u32 << i;
            }
            pos += 1;
        }
        let rings = self.shell.map(r);

        // 2. Four 4D symbols: each takes 3 coded bits (y1, y2, y3) + 2*q uncoded bits.
        let q = self.params.q;
        for d4 in 0..4 {
            let y1 = bits[pos] as u8;
            let y2 = bits[pos + 1] as u8;
            let y3 = bits[pos + 2] as u8;
            pos += 3;
            let (y0, ns) = wei16_step(self.conv, y1, y2);
            self.conv = ns;
            let (s0, s1) = subset_4d_to_2d(y3, y2, y1, y0);

            let mut q0 = 0u8;
            for j in 0..q {
                if bits[pos] {
                    q0 |= 1u8 << j;
                }
                pos += 1;
            }
            let mut q1 = 0u8;
            for j in 0..q {
                if bits[pos] {
                    q1 |= 1u8 << j;
                }
                pos += 1;
            }
            self.mf_syms[2 * d4] = self.cons.point(s0, rings[2 * d4], q0);
            self.mf_syms[2 * d4 + 1] = self.cons.point(s1, rings[2 * d4 + 1], q1);
        }
        self.mf_pos = 0;
    }

    fn encode_ones_frame(&mut self) {
        let k_bits = self.params.k;
        let total = k_bits + 12 + 8 * self.params.q;
        let mut bits = [false; 96];
        for b in bits.iter_mut().take(total) {
            *b = self.scr.scramble(true);
        }
        self.encode_mapping_frame(&bits[..total], k_bits);
    }

    fn next_symbol(&mut self, src: &mut dyn BitSource) -> Option<Cf> {
        loop {
            if self.mf_pos < 8 {
                let s = self.mf_syms[self.mf_pos];
                self.mf_pos += 1;
                return Some(s);
            }
            match self.stage {
                TxStage::S => {
                    if self.count < S_LEN {
                        let s = TRAIN_PTS[self.count & 1];
                        self.count += 1;
                        return Some(s);
                    }
                    self.stage = TxStage::SBar;
                    self.count = 0;
                }
                TxStage::SBar => {
                    if self.count < S_BAR_LEN {
                        let s = TRAIN_PTS[2 + (self.count & 1)];
                        self.count += 1;
                        return Some(s);
                    }
                    self.stage = TxStage::Trn;
                    self.count = 0;
                    self.scr = V34Scrambler::new(ScramblerPoly::Gpc, TRAIN_SCR_INIT);
                }
                TxStage::Trn => {
                    if self.count < TRN_LEN {
                        let b0 = self.scr.scramble(true);
                        let b1 = self.scr.scramble(true);
                        self.count += 1;
                        return Some(TRAIN_PTS[train_dibit(b0, b1)]);
                    }
                    self.stage = TxStage::B1;
                    self.count = 0;
                    self.conv = 0;
                    self.mf_idx = 0;
                    self.scr = V34Scrambler::new(self.poly, 0);
                }
                TxStage::B1 => {
                    if self.params.low_rate {
                        if self.count < B1_LOW_RATE_SYMS {
                            let b = self.scr.scramble(true);
                            self.count += 1;
                            return Some(if b { TRAIN_PTS[0] } else { TRAIN_PTS[2] });
                        }
                        self.stage = TxStage::Data;
                        self.count = 0;
                    } else if self.count < B1_FRAMES {
                        self.count += 1;
                        self.encode_ones_frame();
                    } else {
                        self.stage = TxStage::Data;
                        self.count = 0;
                        self.mf_idx = 0;
                    }
                }
                TxStage::Data => {
                    if self.params.low_rate {
                        match src.next_bit() {
                            Some(bit) => {
                                let b = self.scr.scramble(bit);
                                return Some(if b { TRAIN_PTS[0] } else { TRAIN_PTS[2] });
                            }
                            None => {
                                self.stage = TxStage::TurnOffOnes;
                                self.count = 0;
                                continue;
                            }
                        }
                    }
                    let k_bits = self.params.mapping_frame_k(self.mf_idx);
                    let total = k_bits + 12 + 8 * self.params.q;
                    let mut bits = [false; 96];
                    let mut got = 0usize;
                    for b in bits.iter_mut().take(total) {
                        match src.next_bit() {
                            Some(bit) => {
                                *b = self.scr.scramble(bit);
                                got += 1;
                            }
                            None => {
                                if got == 0 {
                                    break;
                                }
                                *b = self.scr.scramble(true);
                            }
                        }
                    }
                    if got == 0 {
                        self.stage = TxStage::TurnOffOnes;
                        self.count = 0;
                        continue;
                    }
                    self.mf_idx = (self.mf_idx + 1) % self.params.p;
                    self.encode_mapping_frame(&bits[..total], k_bits);
                }
                TxStage::TurnOffOnes => {
                    if self.params.low_rate {
                        if self.count < TURNOFF_LOW_RATE_SYMS {
                            let b = self.scr.scramble(true);
                            self.count += 1;
                            return Some(if b { TRAIN_PTS[0] } else { TRAIN_PTS[2] });
                        }
                        self.stage = TxStage::TurnOffSilence;
                        self.count = 0;
                    } else if self.count < TURNOFF_FRAMES {
                        self.count += 1;
                        self.encode_ones_frame();
                    } else {
                        self.stage = TxStage::TurnOffSilence;
                        self.count = 0;
                    }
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

impl TxModem for V34Tx {
    fn modulation(&self) -> Modulation {
        self.params.modulation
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

const SEARCH_LIMIT: u64 = (S_LEN + 600) as u64;

/// V.34 Primary Channel demodulator (2400 to 33600 bit/s).
pub struct V34Rx {
    params: V34Params,
    cons: V34Constellation,
    shell: ShellMapper,
    core: V34RxCore,
    known: Vec<Cf>,
    viterbi: Viterbi4D,
    poly: ScramblerPoly,
    desc: V34Descrambler,
    state: RxState,
    failed_reported: bool,
    trained: bool,
    /// Paired 2D symbol buffer to feed 4D symbols into `viterbi`.
    pending_r0: Option<Cf>,
    /// Accumulates 4 decoded 4D symbols (= 1 mapping frame).
    mf_buf: [Decoded4D; 4],
    mf_fill: usize,
    /// Number of mapping frames decoded since start of B1.
    mf_total: usize,
    /// Mapping frame index within the current data frame (`0..params.p`).
    data_mf_idx: usize,
    ones_bits: u32,
    ones_errs: u32,
    err_acc: f32,
    err_n: u32,
    /// Equalizer-centroid timing integrator (samples/symbol) during data mode.
    centroid_integ: f64,
    centroid_ref: f32,
}

impl V34Rx {
    pub fn new(m: Modulation) -> Self {
        Self::with_params(V34Params::for_modulation(m), ScramblerPoly::Gpc)
    }

    pub fn with_params(params: V34Params, poly: ScramblerPoly) -> Self {
        let shell = ShellMapper::new(params.m);
        let cons = V34Constellation::new_shaped(params.m, params.q, params.k, &shell);
        let core_params = V34CoreParams {
            baud: params.symbol_rate.hz(),
            carrier_hz: params.carrier_hz,
            beta: params.symbol_rate.rolloff(),
            rx_span: RX_SPAN,
            a: TRAIN_PTS[0],
            b: TRAIN_PTS[1],
            min_alt: 28,
            max_offset_hz: 15.0,
        };
        Self {
            params,
            cons,
            shell,
            core: V34RxCore::new(core_params),
            known: known_training(),
            viterbi: Viterbi4D::new(),
            poly,
            desc: V34Descrambler::new(poly),
            state: RxState::Idle,
            failed_reported: false,
            trained: false,
            pending_r0: None,
            mf_buf: [Decoded4D::default(); 4],
            mf_fill: 0,
            mf_total: 0,
            data_mf_idx: 0,
            ones_bits: 0,
            ones_errs: 0,
            err_acc: 0.0,
            err_n: 0,
            centroid_integ: 0.0,
            centroid_ref: 0.0,
        }
    }

    pub fn params(&self) -> &V34Params {
        &self.params
    }

    fn fail(&mut self, sink: &mut dyn BitSink) {
        if !self.failed_reported {
            self.failed_reported = true;
            sink.status(RxStatus::TrainingFailed);
        }
        self.core.restart_search();
        self.state = RxState::Search;
    }

    fn start_decode(&mut self) {
        self.viterbi.reset(true);
        self.desc = V34Descrambler::new(self.poly);
        self.pending_r0 = None;
        self.mf_fill = 0;
        self.mf_total = 0;
        self.data_mf_idx = 0;
        self.ones_bits = 0;
        self.ones_errs = 0;
    }

    fn emit_decoded_4d(&mut self, d: Decoded4D, sink: &mut dyn BitSink) {
        self.mf_buf[self.mf_fill] = d;
        self.mf_fill += 1;
        if self.mf_fill < 4 {
            return;
        }
        self.mf_fill = 0;
        let is_b1 = self.mf_total < B1_FRAMES;
        let k_bits = if is_b1 {
            self.params.k
        } else {
            let k = self.params.mapping_frame_k(self.data_mf_idx);
            self.data_mf_idx = (self.data_mf_idx + 1) % self.params.p;
            k
        };

        let rings = [
            self.mf_buf[0].ring0,
            self.mf_buf[0].ring1,
            self.mf_buf[1].ring0,
            self.mf_buf[1].ring1,
            self.mf_buf[2].ring0,
            self.mf_buf[2].ring1,
            self.mf_buf[3].ring0,
            self.mf_buf[3].ring1,
        ];
        let r = self.shell.demap(rings);
        let q = self.params.q;

        let mut frame_bits = [false; 96];
        let mut n = 0usize;
        for i in 0..k_bits {
            frame_bits[n] = (r >> i) & 1 != 0;
            n += 1;
        }
        for d4 in &self.mf_buf {
            let c = d4.coded3;
            frame_bits[n] = c & 1 != 0;
            frame_bits[n + 1] = (c >> 1) & 1 != 0;
            frame_bits[n + 2] = (c >> 2) & 1 != 0;
            n += 3;
            let q0 = d4.q0;
            for j in 0..q {
                frame_bits[n] = (q0 >> j) & 1 != 0;
                n += 1;
            }
            let q1 = d4.q1;
            for j in 0..q {
                frame_bits[n] = (q1 >> j) & 1 != 0;
                n += 1;
            }
        }

        let check_b1 = is_b1 && self.mf_total >= 4;
        for &b in &frame_bits[..n] {
            let db = self.desc.descramble(b);
            if self.trained {
                sink.put_bit(db);
            } else if check_b1 {
                self.ones_bits += 1;
                if !db {
                    self.ones_errs += 1;
                }
            }
        }
        if is_b1 && self.mf_total == B1_FRAMES - 1 && !self.trained {
            if self.ones_errs <= 2 && self.ones_bits >= 32 {
                self.trained = true;
                self.state = RxState::Data;
                self.core.reset_signal_tracking();
                sink.status(RxStatus::TrainingSucceeded);
            } else {
                self.fail(sink);
            }
        }
        self.mf_total += 1;
    }

    fn update_timing(&mut self, kp: f64, ki: f64) {
        // First-order equalizer-slope timing recovery: linear O(delta) around optimum,
        // zero self-noise on 1664-QAM, and free of Gardner beta=0.12 bias.
        // Clamp integrator to ±250 ppm (±0.0006 samples/symbol) so dispersive channels
        // cannot wind up the loop.
        let ce = (self.core.eq.timing_slope() - self.centroid_ref).clamp(-1.0, 1.0) as f64;
        self.centroid_integ = (self.centroid_integ + ki * ce).clamp(-0.0006, 0.0006);
        let corr = (kp * ce + self.centroid_integ).clamp(-0.01, 0.01);
        self.core.fe.nudge_timing(-corr);
    }

    fn tcm_symbol(&mut self, y: Cf, gains: Gains, sink: &mut dyn BitSink) {
        let d = self.cons.nearest_any(y);
        self.core.adapt(y, Some(d), gains);
        self.update_timing(0.006, 3e-5);
        if let Some(r0) = self.pending_r0.take() {
            if let Some(dec) = self.viterbi.push(&self.cons, r0, y) {
                self.emit_decoded_4d(dec, sink);
            }
        } else {
            self.pending_r0 = Some(y);
        }
    }

    fn flush(&mut self, sink: &mut dyn BitSink) {
        if self.state == RxState::Data && !self.params.low_rate {
            for dec in self.viterbi.flush() {
                self.emit_decoded_4d(dec, sink);
            }
        }
    }

    fn train_symbol(&mut self, pr: SymPair, sink: &mut dyn BitSink) {
        let y = self.core.equalize(pr);
        let i = self.core.train_index();
        let known_len = self.known.len() as i64;
        let (mu, pll_p, pll_f) = if i < 300 {
            self.core.fe.kp = 0.006;
            self.core.fe.ki = 0.0;
            (0.25, 0.04, 0.001)
        } else if i < 550 {
            if i == 300 {
                self.centroid_ref = self.core.eq.timing_slope();
                self.centroid_integ = 0.0;
                self.core.fe.reset_integ();
                self.core.fe.kp = 0.0;
                self.core.fe.ki = 0.0;
            }
            (0.08, 0.020, 0.0004)
        } else {
            (0.02, 0.010, 0.00015)
        };
        let train = Gains { mu, leak: 0.0, pll_p, pll_f };
        if i < known_len {
            let d = if i < 0 {
                if i.rem_euclid(2) == 0 { TRAIN_PTS[0] } else { TRAIN_PTS[1] }
            } else {
                self.known[i as usize]
            };
            if i >= known_len - 128 {
                self.err_acc += (d - y).norm_sqr();
                self.err_n += 1;
            }
            self.core.adapt(y, Some(d), train);
            if i >= 300 {
                self.update_timing(0.008, 2.5e-5);
            }
            if i == known_len - 1 {
                let mse = self.err_acc / self.err_n.max(1) as f32;
                if mse > self.mse_limit() {
                    self.fail(sink);
                    return;
                }
                self.start_decode();
                // Keep the converged clock-offset integrator; re-zero slope reference.
                self.centroid_ref = self.core.eq.timing_slope();
            }
            return;
        }
        if self.params.low_rate {
            let bit = (y - TRAIN_PTS[0]).norm_sqr() < (y - TRAIN_PTS[2]).norm_sqr();
            let d = if bit { TRAIN_PTS[0] } else { TRAIN_PTS[2] };
            self.core.adapt(y, Some(d), Gains { mu: 0.01, leak: 0.0, pll_p: 0.03, pll_f: 0.0005 });
            let db = self.desc.descramble(bit);
            let off = i - known_len;
            if off >= 24 {
                self.ones_bits += 1;
                if !db {
                    self.ones_errs += 1;
                }
            }
            if off == B1_LOW_RATE_SYMS as i64 - 1 {
                if self.ones_errs <= 1 && self.ones_bits >= 16 {
                    self.trained = true;
                    self.state = RxState::Data;
                    self.core.reset_signal_tracking();
                    sink.status(RxStatus::TrainingSucceeded);
                } else {
                    self.fail(sink);
                }
            }
            return;
        }
        // B1 (and buffered data while Viterbi pipeline fills).
        self.tcm_symbol(y, self.data_gains(), sink);
    }

    fn mse_limit(&self) -> f32 {
        if self.params.constellation_size >= 1024 {
            0.02
        } else if self.params.constellation_size >= 256 {
            0.035
        } else if self.params.constellation_size >= 64 {
            0.06
        } else {
            0.12
        }
    }

    fn data_gains(&self) -> Gains {
        if self.params.constellation_size >= 256 {
            Gains { mu: 0.005, leak: 0.0, pll_p: 0.006, pll_f: 0.00008 }
        } else {
            Gains { mu: 0.008, leak: 0.0, pll_p: 0.010, pll_f: 0.00012 }
        }
    }
}

impl RxModem for V34Rx {
    fn modulation(&self) -> Modulation {
        self.params.modulation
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
                        self.err_acc = 0.0;
                        self.err_n = 0;
                        self.core.fe.kp = 0.01;
                        self.core.fe.ki = 3e-5;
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
                    if self.params.low_rate {
                        let bit = (y - TRAIN_PTS[0]).norm_sqr() < (y - TRAIN_PTS[2]).norm_sqr();
                        let d = if bit { TRAIN_PTS[0] } else { TRAIN_PTS[2] };
                        self.core.adapt(y, Some(d), self.data_gains());
                        sink.put_bit(self.desc.descramble(bit));
                    } else {
                        let g = self.data_gains();
                        self.tcm_symbol(y, g, sink);
                    }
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

    fn roundtrip(m: Modulation, ch: Channel) -> (Vec<u8>, Vec<u8>, Option<f32>) {
        let payload: Vec<u8> = (0..600usize).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
        let mut tx = V34Tx::new(m);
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
        audio.extend(vec![0i16; 1600]);
        let audio = ch.apply(&audio);
        let mut rx = V34Rx::new(m);
        let mut sink = ByteBitSink::new();
        rx.process(&audio, &mut sink);
        assert!(
            sink.statuses.contains(&RxStatus::TrainingSucceeded),
            "{m:?}: statuses={:?}",
            sink.statuses
        );
        (payload, sink.bytes, rx.signal_quality())
    }

    #[test]
    fn all_14_v34_rates_clean_and_alaw() {
        for &m in Modulation::V34_RATES {
            let (sent, got, snr) = roundtrip(m, Channel::new(m.bit_rate() as u64).codec(Codec::ALaw));
            assert!(got.len() >= sent.len(), "{m:?}: got {} < {}", got.len(), sent.len());
            assert_eq!(&got[..sent.len()], &sent[..], "{m:?} snr={snr:?}");
        }
    }

    #[test]
    fn v34_33600_with_alaw_freq_and_clock_offset() {
        let ch = Channel::new(336)
            .codec(Codec::ALaw)
            .freq_offset(2.0)
            .clock_ppm(30.0)
            .gain_db(-6.0);
        let (sent, got, snr) = roundtrip(Modulation::V34_33600, ch);
        assert_eq!(&got[..sent.len()], &sent[..], "33600 snr={snr:?}");
    }

    #[test]
    fn v34_19200_telephone_filter_and_awgn() {
        // 300–3400 Hz telephone filter + 28 dB AWGN + freq/clock offset + µ-law.
        // At 2400 baud / 1800 Hz carrier (300–3300 Hz), the entire spectrum fits inside the
        // 300–3400 Hz PSTN passband (matching what V.34 Phase 2 line probing selects).
        let sr = crate::v34::SymbolRate::S2400;
        let params = V34Params::new(19200, sr, sr.default_carrier_hz()).unwrap();
        let payload: Vec<u8> = (0..600usize).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
        let mut tx = V34Tx::with_params(params, ScramblerPoly::Gpc, DEFAULT_TX_LEVEL_DBM0);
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
        audio.extend(vec![0i16; 1600]);
        let ch = Channel::new(192)
            .telephone_filter(true)
            .snr_db(28.0)
            .freq_offset(3.0)
            .clock_ppm(40.0)
            .codec(Codec::ULaw)
            .apply(&audio);
        let mut rx = V34Rx::with_params(params, ScramblerPoly::Gpc);
        let mut sink = ByteBitSink::new();
        rx.process(&ch, &mut sink);
        assert!(sink.statuses.contains(&RxStatus::TrainingSucceeded), "{:?}", sink.statuses);
        assert_eq!(&sink.bytes[..payload.len()], &payload[..], "snr={:?}", rx.signal_quality());
    }
}
