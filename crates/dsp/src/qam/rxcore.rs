//! Receiver core shared by V.29 and V.17: carrier detection, AGC, timing recovery,
//! recognition of the alternation segment and of the phase reversal that starts the
//! equalizer training, alignment against the known training sequence, equalizer
//! initialisation (fresh or from a previous training) and data-aided training with replay
//! of the buffered symbols, carrier phase/frequency tracking (second-order PLL).
//!
//! Both V.29 (§8, Table 5) and V.17 (§5.1, Table 3) start their synchronising signal with
//! alternations `ABAB…AB` and continue with a segment that begins `CDCD…` where `C = -A`
//! and `D = -B`. The receiver therefore detects a long run of symbols with
//! `z[n] ≈ z[n-2]` (and alternating phase steps), estimates the carrier frequency offset
//! from `z[n]·conj(z[n-2])`, and then waits for the reversal `z[n] ≈ -z[n-2]`. The exact
//! position of the first `C` is then found by correlating the buffered samples with the
//! known sequence.

use super::complex::Cf;
use super::equalizer::{DELAY, Equalizer, TAPS};
use super::frontend::{CarrierDetect, CdEvent, FrontEnd, SymPair};
use std::f32::consts::{PI, SQRT_2};

const HIST: usize = 256;
/// Symbols to wait after the phase reversal before aligning.
const WAIT: u32 = 20;
/// Symbols before the reversal used for alignment/replay.
const BACK: i64 = 16;

/// Parameters of the alternation segment.
#[derive(Debug, Clone, Copy)]
pub struct CoreParams {
    pub carrier_hz: u32,
    /// Alternation symbols (normalised to unit average data energy).
    pub a: Cf,
    pub b: Cf,
    /// Minimum run of alternations before a reversal is accepted.
    pub min_alt: u32,
    /// Maximum accepted carrier frequency offset.
    pub max_offset_hz: f32,
}

/// Result of feeding one symbol to the training search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    Pending,
    /// Training sequence recognised and aligned; equalizer initialised and trained on the
    /// buffered symbols.
    Found,
    /// Something looked like a training sequence but was rejected.
    Rejected,
}

/// Gains used while adapting.
#[derive(Debug, Clone, Copy)]
pub struct Gains {
    pub mu: f32,
    pub leak: f32,
    pub pll_p: f32,
    pub pll_f: f32,
}

pub const TRAIN_GAINS: Gains = Gains { mu: 0.08, leak: 0.0, pll_p: 0.05, pll_f: 0.002 };

/// Timing loop gains (proportional, integral) while training.
pub const TIMING_TRAIN: (f32, f32) = (0.01, 3e-5);
/// Timing loop gains (proportional, integral) during data.
pub const TIMING_DATA: (f32, f32) = (0.004, 4e-6);

#[derive(Debug, Clone)]
pub struct RxCore {
    pub p: CoreParams,
    pub fe: FrontEnd,
    pub cd: CarrierDetect,
    pub eq: Equalizer,
    /// Carrier phase applied to the equalizer output.
    pub theta: f32,
    /// Carrier frequency offset, radians per symbol.
    pub omega: f32,
    hist: Vec<SymPair>,
    /// Symbols received since carrier detection.
    pub hist_n: u64,
    // Search state.
    k: u32,
    alt_run: u32,
    misses: u32,
    f_acc: Cf,
    prev_a1: f32,
    m0: Option<u64>,
    wait: u32,
    /// Symbol index (in `hist_n` numbering) of training symbol 0 (the first `C`).
    pub m_train0: i64,
    /// Smoothed normalised squared error.
    pub mse: f32,
    // End-of-signal detection.
    pow_long: f32,
    pow_short: [f32; 8],
    pow_idx: usize,
    /// Equalizer to start the next alignment from (V.17 short training).
    pub pending_start: Option<[Cf; TAPS]>,
}

impl RxCore {
    pub fn new(p: CoreParams) -> Self {
        RxCore {
            p,
            fe: FrontEnd::new(p.carrier_hz),
            cd: CarrierDetect::new(),
            eq: Equalizer::new(),
            theta: 0.0,
            omega: 0.0,
            hist: vec![SymPair::default(); HIST],
            hist_n: 0,
            k: 0,
            alt_run: 0,
            misses: 0,
            f_acc: Cf::ZERO,
            prev_a1: 0.0,
            m0: None,
            wait: 0,
            m_train0: 0,
            mse: 1.0,
            pow_long: 1.0,
            pow_short: [1.0; 8],
            pow_idx: 0,
            pending_start: None,
        }
    }

    /// Full reset (waiting for carrier).
    pub fn reset(&mut self) {
        let eq_taps = self.eq.taps;
        *self = RxCore::new(self.p);
        self.eq.taps = eq_taps;
    }

    /// Feed one input sample to the carrier detector.
    #[inline]
    pub fn detect(&mut self, s: f32) -> Option<CdEvent> {
        let ev = self.cd.push(s);
        if ev == Some(CdEvent::Up) {
            self.fe.restart_timing();
            self.hist_n = 0;
            self.restart_search();
        }
        ev
    }

    /// Restart looking for the alternation segment.
    pub fn restart_search(&mut self) {
        self.k = 0;
        self.alt_run = 0;
        self.misses = 0;
        self.f_acc = Cf::ZERO;
        self.prev_a1 = 0.0;
        self.m0 = None;
        self.wait = 0;
        self.mse = 1.0;
    }

    /// Feed one sample to the front end; records the symbol pair in the history.
    #[inline]
    pub fn front(&mut self, s: f32) -> Option<SymPair> {
        let r = self.fe.push(s);
        if let Some(pair) = r {
            self.hist[(self.hist_n as usize) % HIST] = pair;
            self.hist_n += 1;
        }
        r
    }

    #[inline]
    fn h(&self, j: u64) -> SymPair {
        self.hist[(j as usize) % HIST]
    }

    /// Set AGC from the carrier detector's power estimate (search phase).
    pub fn agc_from_power(&mut self) {
        let p = self.cd.power.max(1.0);
        self.fe.gain = SQRT_2 / p.sqrt();
    }

    /// One symbol of the training search. `known` is the start of the known training
    /// sequence following the alternations (at least ~48 symbols).
    pub fn search_step(&mut self, known: &[Cf]) -> Search {
        self.k += 1;
        let j = self.hist_n - 1;
        if self.m0.is_none() {
            self.agc_from_power();
            if self.k <= 16 {
                self.fe.kp = 0.2;
                self.fe.ki = 0.0;
            } else {
                self.fe.kp = 0.06;
                self.fe.ki = 0.0;
            }
            if self.k < 4 {
                return Search::Pending;
            }
            // Gardner hang-up escape: on-time samples should differ more between symbols
            // than the half-symbol samples.
            if self.alt_run == 0 && self.k.is_multiple_of(8) {
                let mut don = 0.0;
                let mut dmid = 0.0;
                for i in 0..6 {
                    let a = self.h(j - i);
                    let b = self.h(j - i - 1);
                    don += (a.on - b.on).norm_sqr();
                    dmid += (a.mid - b.mid).norm_sqr();
                }
                if dmid > 1.5 * don {
                    self.fe.swap_half();
                }
            }
            let z = self.h(j).on;
            let z1 = self.h(j - 1).on;
            let z2 = self.h(j - 2).on;
            let e0 = z.norm_sqr();
            let e2 = z2.norm_sqr();
            let r2 = z * z2.conj();
            let c2 = r2.re / (e0 * e2).sqrt().max(1e-9);
            let a1 = (z * z1.conj()).arg();
            let e1 = z1.norm_sqr();
            let strong = e0 > 0.02 && e2 > 0.02 && e1 > 0.02;
            // Alternation: the phase steps alternate in sign (A and B at different
            // angles), or the magnitudes alternate (A and B nearly antipodal after the
            // channel, e.g. V.29 at 7200 bit/s). A single tone does neither.
            let angle_alt = a1.abs() > 0.6 && a1.abs() < PI - 0.25 && a1 * self.prev_a1 < 0.0;
            let mag_alt = (e0 > 2.0 * e1 && e2 > 2.0 * e1) || (e1 > 2.0 * e0 && e1 > 2.0 * e2);
            let established = self.alt_run >= self.p.min_alt;
            if established && e0 > 0.02 && e2 > 0.02 && c2 < -0.4 {
                self.m0 = Some(j);
                self.wait = 0;
                self.fe.kp = 0.03;
            } else if strong && c2 > 0.5 && (angle_alt || mag_alt) {
                self.alt_run += 1;
                self.misses = 0;
                if self.alt_run > 12 {
                    self.f_acc += r2;
                }
            } else if established && self.misses < 3 {
                // Channel dispersion smears the transition into segment 3 over a few
                // symbols; tolerate them.
                self.misses += 1;
            } else {
                self.alt_run = 0;
                self.misses = 0;
                self.f_acc = Cf::ZERO;
            }
            self.prev_a1 = a1;
            Search::Pending
        } else {
            self.wait += 1;
            if self.wait < WAIT {
                return Search::Pending;
            }
            let ok = self.align(known);
            self.m0 = None;
            self.alt_run = 0;
            self.f_acc = Cf::ZERO;
            if ok { Search::Found } else { Search::Rejected }
        }
    }

    fn template(&self, i: i64, known: &[Cf]) -> Option<Cf> {
        if i < 0 {
            Some(if i % 2 == 0 { self.p.a } else { self.p.b })
        } else {
            known.get(i as usize).copied()
        }
    }

    /// Saved equalizer coefficients to start from (V.17 short training); `None` for a
    /// fresh start.
    pub fn align_with(&mut self, known: &[Cf], start: Option<&[Cf; TAPS]>) -> bool {
        let Some(m0) = self.m0 else { return false };
        let omega = self.f_acc.arg() / 2.0;
        let lim = 2.0 * PI * self.p.max_offset_hz / 2400.0;
        if omega.is_nan() || omega.abs() > lim {
            return false;
        }
        let newest = self.hist_n as i64 - 1;
        let m0 = m0 as i64;
        let lo = m0 - BACK;
        if lo - DELAY as i64 - 2 < newest - HIST as i64 + 1 || lo < 2 {
            return false;
        }
        let rot = |n: i64| Cf::from_angle(-omega * n as f32);
        // Find the position of the first C.
        let mut best = (0.0f32, 0i64);
        for s in -3i64..=2 {
            let base = m0 + s;
            let mut acc = Cf::ZERO;
            let mut ez = 0.0;
            let mut er = 0.0;
            for jj in lo..=newest {
                let Some(r) = self.template(jj - base, known) else { continue };
                let z = self.h(jj as u64).on * rot(jj - base);
                acc += z * r.conj();
                ez += z.norm_sqr();
                er += r.norm_sqr();
            }
            let rho = acc.abs() / (ez * er).sqrt().max(1e-9);
            if rho > best.0 {
                best = (rho, base);
            }
        }
        if best.0 < 0.75 {
            return false;
        }
        let base = best.1;
        self.m_train0 = base;
        match start {
            Some(t) => self.eq.taps = *t,
            None => self.eq.init_center(Cf::new(1.0, 0.0)),
        }
        // Gain/phase of the equalizer output relative to the reference at symbol `base`.
        let d = DELAY as i64;
        self.eq.clear_line();
        let mut acc = Cf::ZERO;
        let mut er = 0.0;
        for jj in (lo - d)..=newest {
            let pr = self.h(jj as u64);
            self.eq.push_pair(pr.mid, pr.on);
            let jo = jj - d;
            if jo < lo {
                continue;
            }
            let Some(r) = self.template(jo - base, known) else { continue };
            let y = self.eq.output() * rot(jo - base);
            acc += y * r.conj();
            er += r.norm_sqr();
        }
        let g = acc.scale(1.0 / er.max(1e-9));
        if g.abs() < 1e-3 {
            return false;
        }
        self.eq.scale(Cf::new(1.0 / g.abs(), 0.0));
        self.omega = omega;
        // Data-aided training over the buffered symbols, two passes.
        for pass in 0..2 {
            self.eq.clear_line();
            self.theta = g.arg() + omega * (lo - base) as f32;
            let gains = if pass == 0 {
                Gains { mu: 0.15, ..TRAIN_GAINS }
            } else {
                Gains { mu: 0.08, pll_f: 0.0, ..TRAIN_GAINS }
            };
            for jj in (lo - d)..=newest {
                let pr = self.h(jj as u64);
                self.eq.push_pair(pr.mid, pr.on);
                let jo = jj - d;
                if jo < lo {
                    continue;
                }
                let y = self.eq.output() * Cf::from_angle(-self.theta);
                let r = self.template(jo - base, known);
                self.adapt(y, r, gains);
            }
        }
        self.mse = 0.1;
        true
    }

    fn align(&mut self, known: &[Cf]) -> bool {
        let start = self.pending_start;
        self.align_with(known, start.as_ref())
    }

    /// Run the equalizer on a new symbol pair; returns the derotated output.
    #[inline]
    pub fn equalize(&mut self, pr: SymPair) -> Cf {
        self.eq.push_pair(pr.mid, pr.on);
        self.eq.output() * Cf::from_angle(-self.theta)
    }

    /// Training index of the symbol at the equalizer output after the last `equalize`.
    #[inline]
    pub fn train_index(&self) -> i64 {
        self.hist_n as i64 - 1 - DELAY as i64 - self.m_train0
    }

    /// Adapt equalizer and PLL towards decision `d` (if any) and advance the carrier phase.
    #[inline]
    pub fn adapt(&mut self, y: Cf, d: Option<Cf>, g: Gains) {
        if let Some(d) = d {
            let e = d - y;
            if g.mu > 0.0 {
                self.eq.update(e * Cf::from_angle(self.theta), g.mu, g.leak);
            }
            let pe = (y * d.conj()).im / (d.norm_sqr() + 0.05);
            let pe = pe.clamp(-0.5, 0.5);
            self.theta += g.pll_p * pe;
            self.omega += g.pll_f * pe;
            self.mse += (e.norm_sqr() - self.mse) * (1.0 / 64.0);
        }
        self.theta += self.omega;
        if self.theta > PI {
            self.theta -= 2.0 * PI;
        } else if self.theta < -PI {
            self.theta += 2.0 * PI;
        }
    }

    /// Track the received symbol energy; returns true when the signal has clearly ended
    /// (eight consecutive symbols far below the long-term average).
    pub fn signal_ended(&mut self, pr: SymPair) -> bool {
        let e = pr.on.norm_sqr();
        self.pow_short[self.pow_idx] = e;
        self.pow_idx = (self.pow_idx + 1) % 8;
        let short: f32 = self.pow_short.iter().sum::<f32>() / 8.0;
        let ended = short < 0.08 * self.pow_long;
        if !ended {
            self.pow_long += (e - self.pow_long) * (1.0 / 128.0);
        }
        ended
    }

    pub fn reset_signal_tracking(&mut self) {
        self.pow_long = 1.0;
        self.pow_short = [1.0; 8];
    }

    /// Smoothed SNR estimate in dB from the equalizer error.
    pub fn snr_db(&self) -> f32 {
        -10.0 * self.mse.max(1e-6).log10()
    }
}
