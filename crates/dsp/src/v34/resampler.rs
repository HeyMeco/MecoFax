//! Arbitrary-baud-rate QAM pulse shaper, matched-filter fractional-delay front-end,
//! T/2 NLMS equalizer, and receiver sync/tracking core for ITU-T V.34 (both 600 baud
//! Control Channel and 2400–3429 baud Primary Channel).

use std::f64::consts::{PI, TAU};

use crate::qam::complex::Cf;
use crate::qam::filters::{FS, srrc};
use crate::qam::frontend::{CarrierDetect, CdEvent, SymPair};
use crate::qam::rxcore::{Gains, Search};

/// Table resolution per symbol for the transmit SRRC pulse (linearly interpolated).
const TX_OVERSAMPLE: usize = 128;
/// Polyphase phases for the receive matched filter (linearly interpolated).
const RX_PHASES: usize = 256;
/// Ring buffer size for the transmit symbol history (must exceed `2 * tx_span + 2`).
const TX_SYM_BUF: usize = 64;
/// Ring buffer size for receive baseband samples (must exceed `2 * max_mf_half + 4`).
const RX_BUF: usize = 256;

/// Half-length of the odd-symmetric Hilbert FIR (257 taps total, 64 non-zero pairs).
/// Suppresses the negative-frequency image across 40–3960 Hz so 3200 and 3429 baud signals
/// experience near-zero image leakage even with tight guard bands near DC/Nyquist.
const HILB_HALF: usize = 128;
const HILB_PAIRS: usize = HILB_HALF / 2; // k = 1, 3, 5, ..., 127
const HILB_BUF: usize = 512;

/// Equalizer half-span in symbols (`DELAY = 12` → 49 T/2 taps spanning 24 symbols).
pub const EQ_DELAY: usize = 12;
pub const EQ_TAPS: usize = 4 * EQ_DELAY + 1;
const EQ_CENTER: usize = 2 * EQ_DELAY;

/// Zero-order modified Bessel function `I_0(x)` for the Kaiser window.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let y = x * x * 0.25;
    for k in 1..20 {
        term *= y / (k * k) as f64;
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

/// Gentle Kaiser window (`beta = 1.5`) over `|t| <= span` symbols: preserves Nyquist
/// zero-ISI of narrow roll-off SRRC pulses (`beta = 0.12..0.25`) to < -45 dB while the
/// 193-tap Hilbert front-end handles negative-frequency image rejection.
fn window(t: f64, span: f64) -> f64 {
    let r = t / span;
    if r.abs() >= 1.0 {
        return 0.0;
    }
    const KAISER_BETA: f64 = 1.5;
    bessel_i0(KAISER_BETA * (1.0 - r * r).sqrt()) / bessel_i0(KAISER_BETA)
}

fn shaped(t: f64, beta: f64, span: usize) -> f64 {
    srrc(t, beta) * window(t, span as f64)
}

/// Arbitrary-baud-rate SRRC pulse shaper + passband modulator.
#[derive(Debug, Clone)]
pub struct V34Shaper {
    baud: f64,
    carrier_hz: f64,
    tx_span: usize,
    /// `h[idx]` for `t = (idx as f64 / TX_OVERSAMPLE) - tx_span`, length `2 * tx_span * TX_OVERSAMPLE + 1`.
    h: Vec<f32>,
    syms: [Cf; TX_SYM_BUF],
    nsym: u64,
    nsamp: u64,
    gain: f32,
}

impl V34Shaper {
    pub fn new(baud: f64, carrier_hz: f64, beta: f64, tx_span: usize, rms: f32) -> Self {
        let half = tx_span * TX_OVERSAMPLE;
        let len = 2 * half + 1;
        let mut h64 = Vec::with_capacity(len);
        for i in 0..len {
            let t = (i as f64 - half as f64) / TX_OVERSAMPLE as f64;
            h64.push(shaped(t, beta, tx_span));
        }
        // Continuous energy ∫ h(t)^2 dt (with t in symbols); normalise to 1.0 so that
        // unit-energy symbols have baseband RMS = 1.0 (sum_m |h(t - m)|^2 ≈ 1).
        let e: f64 = h64.iter().map(|v| v * v).sum::<f64>() / TX_OVERSAMPLE as f64;
        let scale = (1.0 / e).sqrt();
        let h: Vec<f32> = h64.into_iter().map(|v| (v * scale) as f32).collect();
        Self {
            baud,
            carrier_hz,
            tx_span,
            h,
            syms: [Cf::ZERO; TX_SYM_BUF],
            nsym: 0,
            nsamp: 0,
            // Passband RMS of Re{b e^{jωt}} with E|b|^2 = 1 is 1/√2.
            gain: rms * std::f32::consts::SQRT_2,
        }
    }

    #[inline]
    pub fn needs_symbol(&self) -> bool {
        let t_sym = self.nsamp as f64 * self.baud / FS;
        let m_max = (t_sym + self.tx_span as f64).floor() as i64;
        (self.nsym as i64) <= m_max
    }

    #[inline]
    pub fn push_symbol(&mut self, s: Cf) {
        self.syms[(self.nsym as usize) & (TX_SYM_BUF - 1)] = s;
        self.nsym += 1;
    }

    #[inline]
    fn eval_h(&self, dt: f64) -> f32 {
        let pos = (dt + self.tx_span as f64) * TX_OVERSAMPLE as f64;
        if pos <= 0.0 {
            return 0.0;
        }
        let idx = pos as usize;
        if idx + 1 >= self.h.len() {
            return 0.0;
        }
        let frac = (pos - idx as f64) as f32;
        self.h[idx] + frac * (self.h[idx + 1] - self.h[idx])
    }

    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let t_sym = self.nsamp as f64 * self.baud / FS;
        let span = self.tx_span as f64;
        let m_lo = (t_sym - span).ceil().max(0.0) as i64;
        let m_hi = (t_sym + span).floor().min(self.nsym as f64 - 1.0) as i64;
        let mut acc = Cf::ZERO;
        let mut m = m_lo;
        while m <= m_hi {
            let h = self.eval_h(t_sym - m as f64);
            let s = self.syms[(m as usize) & (TX_SYM_BUF - 1)];
            acc.re += s.re * h;
            acc.im += s.im * h;
            m += 1;
        }
        let ph = (TAU * self.carrier_hz * (self.nsamp as f64) / FS).rem_euclid(TAU);
        self.nsamp += 1;
        let (sin_c, cos_c) = ph.sin_cos();
        (acc.re * cos_c as f32 - acc.im * sin_c as f32) * self.gain
    }

    pub fn symbols(&self) -> u64 {
        self.nsym
    }

    pub fn tail_pending(&self, last: u64) -> bool {
        let t_sym = self.nsamp as f64 * self.baud / FS;
        t_sym - last as f64 <= self.tx_span as f64
    }
}

/// Polyphase SRRC matched filter for an arbitrary baud rate.
#[derive(Debug, Clone)]
pub struct V34MatchedFilter {
    /// `taps[p * len + (j + half)]` for `p in 0..=RX_PHASES` (extra phase = wrap to `p=0, n0+1`).
    taps: Vec<f32>,
    pub half: usize,
    pub len: usize,
}

impl V34MatchedFilter {
    pub fn new(baud: f64, beta: f64, rx_span: usize) -> Self {
        let half = ((rx_span as f64) * FS / baud).ceil() as usize;
        let len = 2 * half + 1;
        let mut e = 0.0;
        for j in -(half as i64)..=(half as i64) {
            let v = shaped(j as f64 * baud / FS, beta, rx_span);
            e += v * v;
        }
        let k = 1.0 / e;
        let mut taps = vec![0f32; (RX_PHASES + 1) * len];
        for p in 0..=RX_PHASES {
            for j in -(half as i64)..=(half as i64) {
                let t = (j as f64 + p as f64 / RX_PHASES as f64) * baud / FS;
                taps[p * len + (j + half as i64) as usize] = (shaped(t, beta, rx_span) * k) as f32;
            }
        }
        Self { taps, half, len }
    }
}

/// Arbitrary-baud-rate receiver front end (Hilbert analytic conversion, complex
/// downconverter, matched filter, Gardner timing).
#[derive(Debug, Clone)]
pub struct V34FrontEnd {
    carrier_hz: f64,
    half_step: f64,
    mf: V34MatchedFilter,
    /// Hilbert transformer odd coefficients `h[i]` for lag `k = 2*i + 1`.
    hilb: [f32; HILB_PAIRS],
    hilb_buf: [f32; HILB_BUF],
    hilb_n: u64,
    buf: [Cf; RX_BUF],
    n: u64,
    t_next: f64,
    on_next: bool,
    mid: Cf,
    prev_on: Cf,
    pub gain: f32,
    pub kp: f32,
    pub ki: f32,
    integ: f32,
}

impl V34FrontEnd {
    pub fn new(baud: f64, carrier_hz: f64, beta: f64, rx_span: usize) -> Self {
        let mut hilb = [0.0f32; HILB_PAIRS];
        const H_BETA: f64 = 4.5;
        let i0_b = bessel_i0(H_BETA);
        for (i, slot) in hilb.iter_mut().enumerate() {
            let k = (2 * i + 1) as f64;
            let r = k / (HILB_HALF as f64 + 1.0);
            let w = bessel_i0(H_BETA * (1.0 - r * r).sqrt()) / i0_b;
            *slot = ((2.0 / (PI * k)) * w) as f32;
        }
        Self {
            carrier_hz,
            half_step: FS / (2.0 * baud),
            mf: V34MatchedFilter::new(baud, beta, rx_span),
            hilb,
            hilb_buf: [0.0; HILB_BUF],
            hilb_n: 0,
            buf: [Cf::ZERO; RX_BUF],
            n: 0,
            t_next: 0.0,
            on_next: false,
            mid: Cf::ZERO,
            prev_on: Cf::ZERO,
            gain: 1.0,
            kp: 0.0,
            ki: 0.0,
            integ: 0.0,
        }
    }

    pub fn restart_timing(&mut self) {
        self.t_next = self.n as f64 + 1.0;
        self.on_next = false;
        self.mid = Cf::ZERO;
        self.prev_on = Cf::ZERO;
        self.integ = 0.0;
    }

    pub fn swap_half(&mut self) {
        self.on_next = !self.on_next;
    }

    pub fn integ(&self) -> f32 {
        self.integ
    }

    /// Directly adjust the fractional sampling instant (used by equalizer-centroid timing
    /// during high-order QAM data reception when Gardner is disabled).
    #[inline]
    pub fn nudge_timing(&mut self, delta_samples: f64) {
        self.t_next += delta_samples;
    }

    /// Reset timing integrator (e.g. when switching from Gardner to centroid timing).
    pub fn reset_integ(&mut self) {
        self.integ = 0.0;
    }

    #[inline]
    pub fn push(&mut self, s: f32) -> Option<SymPair> {
        let v = s * self.gain;
        let idx = (self.hilb_n as usize) & (HILB_BUF - 1);
        self.hilb_buf[idx] = v;
        self.hilb_n += 1;

        // Analytic signal at delay HILB_HALF: re = x[n - H], im = sum h[k]*(x[n-H-k] - x[n-H+k]).
        let center = (self.hilb_n.wrapping_sub(1 + HILB_HALF as u64) as usize) & (HILB_BUF - 1);
        let re = self.hilb_buf[center];
        let mut im = 0.0f32;
        for (i, &h) in self.hilb.iter().enumerate() {
            let k = 2 * i + 1;
            let prev = self.hilb_buf[center.wrapping_sub(k) & (HILB_BUF - 1)];
            let next = self.hilb_buf[center.wrapping_add(k) & (HILB_BUF - 1)];
            im += h * (prev - next);
        }

        // Mix analytic signal down by e^{-j 2π fc n / FS}; scale by 0.5 to match Re{b e^{jωt}}.
        let ph = (TAU * self.carrier_hz * (self.n as f64) / FS).rem_euclid(TAU);
        let (sin_c, cos_c) = ph.sin_cos();
        let cs = cos_c as f32;
        let sn = sin_c as f32;
        self.buf[(self.n as usize) & (RX_BUF - 1)] =
            Cf::new(0.5 * (re * cs + im * sn), 0.5 * (im * cs - re * sn));
        self.n += 1;
        let newest = (self.n - 1) as f64;
        let half = self.mf.half as f64;
        let mut res = None;
        while self.t_next + half + 1.0 <= newest {
            let y = self.interp(self.t_next);
            if self.on_next {
                let e = (self.mid.conj() * (y - self.prev_on)).re.clamp(-2.0, 2.0);
                res = Some(SymPair { mid: self.mid, on: y });
                self.prev_on = y;
                self.integ = (self.integ + self.ki * e).clamp(-0.05, 0.05);
                let corr = (self.kp * e + self.integ).clamp(-0.3, 0.3);
                self.t_next -= corr as f64;
            } else {
                self.mid = y;
            }
            self.on_next = !self.on_next;
            self.t_next += self.half_step;
        }
        res
    }

    #[inline]
    fn interp(&self, t: f64) -> Cf {
        let n0 = t.floor() as i64;
        let f = t - n0 as f64;
        let fp = f * RX_PHASES as f64;
        let p0 = (fp.floor() as usize).min(RX_PHASES - 1);
        let alpha = (fp - p0 as f64) as f32;
        let len = self.mf.len;
        let half = self.mf.half as i64;
        let t0 = &self.mf.taps[p0 * len..(p0 + 1) * len];
        let t1 = &self.mf.taps[(p0 + 1) * len..(p0 + 2) * len];
        let mut acc = Cf::ZERO;
        for i in 0..len {
            let h = t0[i] + alpha * (t1[i] - t0[i]);
            let j = i as i64 - half;
            let x = self.buf[((n0 - j) as usize) & (RX_BUF - 1)];
            acc.re += x.re * h;
            acc.im += x.im * h;
        }
        acc
    }
}

/// 49-tap T/2 fractionally spaced complex NLMS equalizer.
#[derive(Debug, Clone)]
pub struct V34Equalizer {
    pub taps: [Cf; EQ_TAPS],
    line: [Cf; 2 * EQ_TAPS],
    pos: usize,
}

impl Default for V34Equalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl V34Equalizer {
    pub fn new() -> Self {
        let mut e = Self { taps: [Cf::ZERO; EQ_TAPS], line: [Cf::ZERO; 2 * EQ_TAPS], pos: 0 };
        e.taps[EQ_CENTER] = Cf::new(1.0, 0.0);
        e
    }

    pub fn init_center(&mut self, c: Cf) {
        self.taps = [Cf::ZERO; EQ_TAPS];
        self.taps[EQ_CENTER] = c;
    }

    pub fn clear_line(&mut self) {
        self.line = [Cf::ZERO; 2 * EQ_TAPS];
        self.pos = 0;
    }

    pub fn scale(&mut self, k: Cf) {
        for t in self.taps.iter_mut() {
            *t *= k;
        }
    }

    #[inline]
    pub fn push_pair(&mut self, mid: Cf, on: Cf) {
        self.push(mid);
        self.push(on);
    }

    #[inline]
    fn push(&mut self, x: Cf) {
        self.pos = if self.pos == 0 { EQ_TAPS - 1 } else { self.pos - 1 };
        self.line[self.pos] = x;
        self.line[self.pos + EQ_TAPS] = x;
    }

    #[inline]
    pub fn output(&self) -> Cf {
        let l = &self.line[self.pos..self.pos + EQ_TAPS];
        let mut re = 0.0;
        let mut im = 0.0;
        for (t, x) in self.taps.iter().zip(l.iter()) {
            re += t.re * x.re - t.im * x.im;
            im += t.re * x.im + t.im * x.re;
        }
        Cf::new(re, im)
    }

    #[inline]
    pub fn update(&mut self, err: Cf, mu: f32, leak: f32) {
        let l = &self.line[self.pos..self.pos + EQ_TAPS];
        let p: f32 = l.iter().map(|x| x.norm_sqr()).sum();
        let k = mu / (p + 1e-3);
        let g = err * k;
        let keep = 1.0 - leak;
        for (t, x) in self.taps.iter_mut().zip(l.iter()) {
            t.re = t.re * keep + g.re * x.re + g.im * x.im;
            t.im = t.im * keep + g.im * x.re - g.re * x.im;
        }
    }

    /// First-order linear timing-offset indicator of the equalizer taps around `EQ_CENTER`.
    /// Positive when the pulse peak has shifted to older taps (front-end is sampling late).
    #[inline]
    pub fn timing_slope(&self) -> f32 {
        let c = self.taps[EQ_CENTER];
        let e = c.norm_sqr();
        if e < 1e-6 {
            return 0.0;
        }
        let diff = self.taps[EQ_CENTER + 1] - self.taps[EQ_CENTER - 1];
        ((diff * c.conj()).re / e).clamp(-2.0, 2.0)
    }
}

/// Parameters for [`V34RxCore`].
#[derive(Debug, Clone, Copy)]
pub struct V34CoreParams {
    pub baud: f64,
    pub carrier_hz: f64,
    pub beta: f64,
    pub rx_span: usize,
    pub a: Cf,
    pub b: Cf,
    pub min_alt: u32,
    pub max_offset_hz: f32,
}

const HIST: usize = 256;
const WAIT: u32 = 24;
const BACK: i64 = 16;

/// Receiver core for arbitrary-baud V.34 signals (Control Channel and Primary Channel).
#[derive(Debug, Clone)]
pub struct V34RxCore {
    pub p: V34CoreParams,
    pub fe: V34FrontEnd,
    pub cd: CarrierDetect,
    pub eq: V34Equalizer,
    pub theta: f32,
    pub omega: f32,
    hist: Vec<SymPair>,
    pub hist_n: u64,
    k: u32,
    alt_run: u32,
    misses: u32,
    f_acc: Cf,
    prev_a1: f32,
    m0: Option<u64>,
    wait: u32,
    pub m_train0: i64,
    pub mse: f32,
    pow_long: f32,
    pow_short: [f32; 8],
    pow_idx: usize,
}

impl V34RxCore {
    pub fn new(p: V34CoreParams) -> Self {
        Self {
            fe: V34FrontEnd::new(p.baud, p.carrier_hz, p.beta, p.rx_span),
            p,
            cd: CarrierDetect::new(),
            eq: V34Equalizer::new(),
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
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.p);
    }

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

    pub fn agc_from_power(&mut self) {
        let p = self.cd.power.max(1.0);
        self.fe.gain = std::f32::consts::SQRT_2 / p.sqrt();
    }

    pub fn search_step(&mut self, known: &[Cf]) -> Search {
        self.k += 1;
        let j = self.hist_n - 1;
        if self.m0.is_none() {
            self.agc_from_power();
            if self.k <= 16 {
                self.fe.kp = 0.2;
                self.fe.ki = 0.0;
            } else {
                self.fe.kp = 0.05;
                self.fe.ki = 0.0;
            }
            if self.k < 4 {
                return Search::Pending;
            }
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
            let e1 = z1.norm_sqr();
            let e2 = z2.norm_sqr();
            let r2 = z * z2.conj();
            let c2 = r2.re / (e0 * e2).sqrt().max(1e-9);
            let a1 = (z * z1.conj()).arg();
            let strong = e0 > 0.02 && e1 > 0.02 && e2 > 0.02;
            let angle_alt =
                a1.abs() > 0.6 && a1.abs() < std::f32::consts::PI - 0.25 && a1 * self.prev_a1 < 0.0;
            let mag_alt = (e0 > 1.8 * e1 && e2 > 1.8 * e1) || (e1 > 1.8 * e0 && e1 > 1.8 * e2);
            let established = self.alt_run >= self.p.min_alt;
            if established && e0 > 0.02 && e2 > 0.02 && c2 < -0.4 {
                self.m0 = Some(j);
                self.wait = 0;
                self.fe.kp = 0.02;
            } else if strong && c2 > 0.5 && (angle_alt || mag_alt) {
                self.alt_run += 1;
                self.misses = 0;
                if self.alt_run > 12 {
                    self.f_acc += r2;
                }
            } else if established && self.misses < 3 {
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
            Some(if i.rem_euclid(2) == 0 { self.p.a } else { self.p.b })
        } else {
            known.get(i as usize).copied()
        }
    }

    fn align(&mut self, known: &[Cf]) -> bool {
        let Some(m0) = self.m0 else { return false };
        let omega = self.f_acc.arg() / 2.0;
        let lim = 2.0 * std::f32::consts::PI * self.p.max_offset_hz / self.p.baud as f32;
        if omega.is_nan() || omega.abs() > lim {
            return false;
        }
        let newest = self.hist_n as i64 - 1;
        let m0 = m0 as i64;
        let lo = m0 - BACK;
        let d = EQ_DELAY as i64;
        if lo - d - 2 < newest - HIST as i64 + 1 || lo < 2 {
            return false;
        }
        let rot = |n: i64| Cf::from_angle(-omega * n as f32);
        let mut best = (0.0f32, 0i64);
        for s in -4i64..=3 {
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
        if best.0 < 0.55 {
            return false;
        }
        let base = best.1;
        self.m_train0 = base;
        self.eq.init_center(Cf::new(1.0, 0.0));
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
        for pass in 0..2 {
            self.eq.clear_line();
            self.theta = g.arg() + omega * (lo - base) as f32;
            let gains = if pass == 0 {
                Gains { mu: 0.15, leak: 0.0, pll_p: 0.05, pll_f: 0.002 }
            } else {
                Gains { mu: 0.08, leak: 0.0, pll_p: 0.05, pll_f: 0.0 }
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

    #[inline]
    pub fn equalize(&mut self, pr: SymPair) -> Cf {
        self.eq.push_pair(pr.mid, pr.on);
        self.eq.output() * Cf::from_angle(-self.theta)
    }

    #[inline]
    pub fn train_index(&self) -> i64 {
        self.hist_n as i64 - 1 - EQ_DELAY as i64 - self.m_train0
    }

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
        if self.theta > std::f32::consts::PI {
            self.theta -= 2.0 * std::f32::consts::PI;
        } else if self.theta < -std::f32::consts::PI {
            self.theta += 2.0 * std::f32::consts::PI;
        }
    }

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

    pub fn snr_db(&self) -> f32 {
        -10.0 * self.mse.max(1e-7).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v34::params::SymbolRate;

    #[test]
    fn shaper_frontend_impulse_fidelity() {
        for sr in [SymbolRate::S2400, SymbolRate::S3000, SymbolRate::S3200, SymbolRate::S3429] {
            let baud = sr.hz();
            let fc = sr.default_carrier_hz();
            let beta = sr.rolloff();
            let mut sh = V34Shaper::new(baud, fc, beta, 16, 10000.0);
            let mut fe = V34FrontEnd::new(baud, fc, beta, 14);
            fe.gain = std::f32::consts::SQRT_2 / 10000.0;
            // Send 400 random unit-energy QPSK symbols and measure raw pre-EQ SNR after settling.
            let mut syms = Vec::new();
            let mut x = 12345u32;
            for _ in 0..400 {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                let re = if (x >> 31) != 0 { 1.0 } else { -1.0 } * std::f32::consts::FRAC_1_SQRT_2;
                let im = if (x >> 30) & 1 != 0 { 1.0 } else { -1.0 } * std::f32::consts::FRAC_1_SQRT_2;
                syms.push(Cf::new(re, im));
            }
            let mut idx = 0;
            let mut samples = Vec::new();
            for _ in 0..1600 {
                while sh.needs_symbol() {
                    sh.push_symbol(if idx < syms.len() { syms[idx] } else { Cf::ZERO });
                    idx += 1;
                }
                samples.push(sh.next_sample());
            }
            // Check exact symbol-spaced sampling at peak offset (no Gardner, just exact delay!).
            fe.restart_timing();
            let mut best_snr = -100.0f32;
            for shift in 0..20 {
                let mut fe2 = V34FrontEnd::new(baud, fc, beta, 14);
                fe2.gain = std::f32::consts::SQRT_2 / 10000.0;
                fe2.t_next = 1.0 + shift as f64 * (FS / baud) / 20.0;
                let mut rx = Vec::new();
                for &s in &samples {
                    if let Some(pr) = fe2.push(s) {
                        rx.push(pr.on);
                    }
                }
                // Best lag + complex gain against syms[50..250].
                for lag in 0..80usize {
                    if lag + 250 >= rx.len() {
                        break;
                    }
                    let mut num = Cf::ZERO;
                    let mut den = 0.0f32;
                    for k in 50..250 {
                        num += rx[lag + k] * syms[k].conj();
                        den += syms[k].norm_sqr();
                    }
                    let g = num.scale(1.0 / den);
                    if g.abs() < 0.2 {
                        continue;
                    }
                    let mut err = 0.0f32;
                    for k in 50..250 {
                        err += (rx[lag + k] * g.conj().scale(1.0 / g.norm_sqr()) - syms[k]).norm_sqr();
                    }
                    let snr = -10.0 * (err / 200.0).max(1e-8).log10();
                    if snr > best_snr {
                        best_snr = snr;
                    }
                }
            }
            assert!(best_snr > 25.0, "{sr:?} raw snr {best_snr:.2} dB");
        }
    }
}
