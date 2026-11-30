//! Shared DSP building blocks: complex numbers, oscillators, filters, level conversions and
//! a small channel simulator ([`sim`]) used by the tests.
//!
//! # Level convention
//! Levels are expressed in dBm0 using the G.711 convention: a sine wave whose peak reaches
//! the A-law overload point (±32768 in 16-bit linear PCM) has a level of +3.14 dBm0
//! (ITU-T G.711, Table 1/G.711 note). Hence 0 dBm0 is a sine of peak amplitude ≈ 22 827,
//! i.e. an RMS of ≈ 16 141 linear units.

use core::f32::consts::PI;
use core::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

/// Peak amplitude (16-bit linear) of the +3.14 dBm0 full-scale sine.
pub const FULL_SCALE: f32 = 32768.0;
/// Level of the full-scale sine in dBm0 (G.711, A-law).
#[allow(clippy::approx_constant)] // G.711's 3.14 dBm0, not pi
pub const FULL_SCALE_DBM0: f32 = 3.14;

/// Peak amplitude of a sine at `dbm0`.
pub fn dbm0_to_amplitude(dbm0: f32) -> f32 {
    FULL_SCALE * 10f32.powf((dbm0 - FULL_SCALE_DBM0) / 20.0)
}

/// RMS value (16-bit linear units) of a signal at `dbm0`.
pub fn dbm0_to_rms(dbm0: f32) -> f32 {
    dbm0_to_amplitude(dbm0) * core::f32::consts::FRAC_1_SQRT_2
}

/// Mean square (16-bit linear units squared) of a signal at `dbm0`.
pub fn dbm0_to_power(dbm0: f32) -> f32 {
    let r = dbm0_to_rms(dbm0);
    r * r
}

/// Convert a mean square value (16-bit linear units squared) to dBm0.
pub fn power_to_dbm0(power: f32) -> f32 {
    if power <= 0.0 {
        return -200.0;
    }
    10.0 * (power / dbm0_to_power(0.0)).log10()
}

/// Level of a block of samples in dBm0 (mean square over the whole block).
pub fn level_dbm0(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return -200.0;
    }
    let p: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / samples.len() as f64;
    power_to_dbm0(p as f32)
}

/// Convert a float sample to i16 with rounding and saturation.
#[inline]
pub fn sat16(x: f32) -> i16 {
    let r = x.round();
    if r >= 32767.0 {
        32767
    } else if r <= -32768.0 {
        -32768
    } else {
        r as i16
    }
}

/// A complex number with `f32` parts.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    pub const ZERO: Complex = Complex { re: 0.0, im: 0.0 };
    pub const ONE: Complex = Complex { re: 1.0, im: 0.0 };

    #[inline]
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }
    /// `r * e^{j theta}`.
    #[inline]
    pub fn from_polar(r: f32, theta: f32) -> Self {
        let (s, c) = theta.sin_cos();
        Self { re: r * c, im: r * s }
    }
    /// `e^{j theta}`.
    #[inline]
    pub fn expj(theta: f32) -> Self {
        Self::from_polar(1.0, theta)
    }
    #[inline]
    pub fn conj(self) -> Self {
        Self { re: self.re, im: -self.im }
    }
    #[inline]
    pub fn norm_sqr(self) -> f32 {
        self.re * self.re + self.im * self.im
    }
    #[inline]
    pub fn abs(self) -> f32 {
        self.norm_sqr().sqrt()
    }
    #[inline]
    pub fn arg(self) -> f32 {
        self.im.atan2(self.re)
    }
    #[inline]
    pub fn scale(self, k: f32) -> Self {
        Self { re: self.re * k, im: self.im * k }
    }
}

impl Add for Complex {
    type Output = Complex;
    #[inline]
    fn add(self, o: Complex) -> Complex {
        Complex::new(self.re + o.re, self.im + o.im)
    }
}
impl Sub for Complex {
    type Output = Complex;
    #[inline]
    fn sub(self, o: Complex) -> Complex {
        Complex::new(self.re - o.re, self.im - o.im)
    }
}
impl Mul for Complex {
    type Output = Complex;
    #[inline]
    fn mul(self, o: Complex) -> Complex {
        Complex::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
}
impl Mul<f32> for Complex {
    type Output = Complex;
    #[inline]
    fn mul(self, k: f32) -> Complex {
        self.scale(k)
    }
}
impl Div<f32> for Complex {
    type Output = Complex;
    #[inline]
    fn div(self, k: f32) -> Complex {
        self.scale(1.0 / k)
    }
}
impl Neg for Complex {
    type Output = Complex;
    #[inline]
    fn neg(self) -> Complex {
        Complex::new(-self.re, -self.im)
    }
}
impl AddAssign for Complex {
    #[inline]
    fn add_assign(&mut self, o: Complex) {
        self.re += o.re;
        self.im += o.im;
    }
}
impl SubAssign for Complex {
    #[inline]
    fn sub_assign(&mut self, o: Complex) {
        self.re -= o.re;
        self.im -= o.im;
    }
}
impl MulAssign for Complex {
    #[inline]
    fn mul_assign(&mut self, o: Complex) {
        *self = *self * o;
    }
}

/// Wrap a phase to `[-pi, pi)`.
#[inline]
pub fn wrap_phase(mut p: f32) -> f32 {
    while p >= PI {
        p -= 2.0 * PI;
    }
    while p < -PI {
        p += 2.0 * PI;
    }
    p
}

/// Numerically controlled oscillator with a 32-bit phase accumulator (one full turn = 2^32).
#[derive(Debug, Clone, Copy)]
pub struct Nco {
    phase: u32,
    step: u32,
}

impl Nco {
    pub fn new(freq_hz: f32, sample_rate: f32) -> Self {
        let mut n = Self { phase: 0, step: 0 };
        n.set_freq(freq_hz, sample_rate);
        n
    }
    pub fn set_freq(&mut self, freq_hz: f32, sample_rate: f32) {
        let turns = (freq_hz as f64 / sample_rate as f64).rem_euclid(1.0);
        self.step = (turns * 4_294_967_296.0).round() as u64 as u32;
    }
    /// Current phase in radians, `[0, 2pi)`.
    #[inline]
    pub fn phase(&self) -> f32 {
        (self.phase as f64 * (2.0 * std::f64::consts::PI / 4_294_967_296.0)) as f32
    }
    pub fn set_phase(&mut self, radians: f32) {
        let turns = (radians as f64 / (2.0 * std::f64::consts::PI)).rem_euclid(1.0);
        self.phase = (turns * 4_294_967_296.0) as u64 as u32;
    }
    /// Advance the phase by one sample.
    #[inline]
    pub fn advance(&mut self) {
        self.phase = self.phase.wrapping_add(self.step);
    }
    /// Return `e^{j phase}` and advance by one sample.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Complex {
        let c = Complex::expj(self.phase());
        self.advance();
        c
    }
    /// Return `sin(phase)` and advance by one sample.
    #[inline]
    pub fn next_sin(&mut self) -> f32 {
        let s = self.phase().sin();
        self.advance();
        s
    }
}

/// Root-raised-cosine pulse with unit energy, `t` in symbol periods, roll-off `beta`.
/// The pulse convolved with itself is a raised-cosine (Nyquist) pulse of peak 1.
pub fn rrc(t: f64, beta: f64) -> f64 {
    use std::f64::consts::PI;
    let at = t.abs();
    if at < 1e-9 {
        return 1.0 - beta + 4.0 * beta / PI;
    }
    if beta > 0.0 && (at - 1.0 / (4.0 * beta)).abs() < 1e-7 {
        return beta / 2f64.sqrt()
            * ((1.0 + 2.0 / PI) * (PI / (4.0 * beta)).sin() + (1.0 - 2.0 / PI) * (PI / (4.0 * beta)).cos());
    }
    let num = (PI * t * (1.0 - beta)).sin() + 4.0 * beta * t * (PI * t * (1.0 + beta)).cos();
    let den = PI * t * (1.0 - (4.0 * beta * t) * (4.0 * beta * t));
    num / den
}

/// Blackman window value for index `i` of `n`.
pub fn blackman(i: usize, n: usize) -> f64 {
    use std::f64::consts::PI;
    if n <= 1 {
        return 1.0;
    }
    let x = i as f64 / (n - 1) as f64;
    0.42 - 0.5 * (2.0 * PI * x).cos() + 0.08 * (4.0 * PI * x).cos()
}

/// Design a windowed-sinc (Blackman) low-pass FIR with unity DC gain.
/// `cutoff_hz` is the -6 dB point.
pub fn lowpass_fir(taps: usize, cutoff_hz: f32, sample_rate: f32) -> Vec<f32> {
    use std::f64::consts::PI;
    let fc = cutoff_hz as f64 / sample_rate as f64;
    let mid = (taps as f64 - 1.0) / 2.0;
    let mut h: Vec<f64> = (0..taps)
        .map(|i| {
            let x = i as f64 - mid;
            let s = if x.abs() < 1e-12 { 2.0 * fc } else { (2.0 * PI * fc * x).sin() / (PI * x) };
            s * blackman(i, taps)
        })
        .collect();
    let sum: f64 = h.iter().sum();
    for v in &mut h {
        *v /= sum;
    }
    h.into_iter().map(|v| v as f32).collect()
}

/// FIR filter with real coefficients over complex samples (circular double buffer).
#[derive(Debug, Clone)]
pub struct ComplexFir {
    taps: Vec<f32>,
    buf: Vec<Complex>,
    pos: usize,
}

impl ComplexFir {
    pub fn new(taps: Vec<f32>) -> Self {
        let n = taps.len();
        Self { taps, buf: vec![Complex::ZERO; 2 * n], pos: 0 }
    }
    pub fn reset(&mut self) {
        self.buf.iter_mut().for_each(|c| *c = Complex::ZERO);
        self.pos = 0;
    }
    /// Push one sample and return the filter output.
    #[inline]
    pub fn process(&mut self, x: Complex) -> Complex {
        let n = self.taps.len();
        self.buf[self.pos] = x;
        self.buf[self.pos + n] = x;
        // buf[pos..pos+n] holds samples, newest at pos, oldest at pos+n-1 (after decrement)
        let window = &self.buf[self.pos..self.pos + n];
        let mut acc = Complex::ZERO;
        for (s, &h) in window.iter().zip(self.taps.iter()) {
            acc.re += s.re * h;
            acc.im += s.im * h;
        }
        self.pos = if self.pos == 0 { n - 1 } else { self.pos - 1 };
        acc
    }
}

/// FIR filter with real coefficients over real samples.
#[derive(Debug, Clone)]
pub struct RealFir {
    taps: Vec<f32>,
    buf: Vec<f32>,
    pos: usize,
}

impl RealFir {
    pub fn new(taps: Vec<f32>) -> Self {
        let n = taps.len();
        Self { taps, buf: vec![0.0; 2 * n], pos: 0 }
    }
    pub fn reset(&mut self) {
        self.buf.iter_mut().for_each(|c| *c = 0.0);
        self.pos = 0;
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let n = self.taps.len();
        self.buf[self.pos] = x;
        self.buf[self.pos + n] = x;
        let acc: f32 = self.buf[self.pos..self.pos + n].iter().zip(self.taps.iter()).map(|(a, b)| a * b).sum();
        self.pos = if self.pos == 0 { n - 1 } else { self.pos - 1 };
        acc
    }
}

/// Second-order IIR section (direct form I), coefficients from the RBJ audio EQ cookbook.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Biquad {
    fn from_raw(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }
    fn params(f: f32, q: f32, fs: f32) -> (f64, f64) {
        let w0 = 2.0 * std::f64::consts::PI * f as f64 / fs as f64;
        (w0, w0.sin() / (2.0 * q as f64))
    }
    pub fn lowpass(f: f32, q: f32, fs: f32) -> Self {
        let (w0, al) = Self::params(f, q, fs);
        let c = w0.cos();
        Self::from_raw((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al)
    }
    pub fn highpass(f: f32, q: f32, fs: f32) -> Self {
        let (w0, al) = Self::params(f, q, fs);
        let c = w0.cos();
        Self::from_raw((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al)
    }
    /// Band-pass with 0 dB peak gain.
    pub fn bandpass(f: f32, q: f32, fs: f32) -> Self {
        let (w0, al) = Self::params(f, q, fs);
        let c = w0.cos();
        Self::from_raw(al, 0.0, -al, 1.0 + al, -2.0 * c, 1.0 - al)
    }
    pub fn allpass(f: f32, q: f32, fs: f32) -> Self {
        let (w0, al) = Self::params(f, q, fs);
        let c = w0.cos();
        Self::from_raw(1.0 - al, -2.0 * c, 1.0 + al, 1.0 + al, -2.0 * c, 1.0 - al)
    }
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y as f32
    }
}

/// Goertzel single-bin DFT power estimator.
#[derive(Debug, Clone, Copy)]
pub struct Goertzel {
    coeff: f32,
    s1: f32,
    s2: f32,
    n: usize,
}

impl Goertzel {
    pub fn new(freq_hz: f32, sample_rate: f32) -> Self {
        Self { coeff: 2.0 * (2.0 * PI * freq_hz / sample_rate).cos(), s1: 0.0, s2: 0.0, n: 0 }
    }
    #[inline]
    pub fn push(&mut self, x: f32) {
        let s = x + self.coeff * self.s1 - self.s2;
        self.s2 = self.s1;
        self.s1 = s;
        self.n += 1;
    }
    /// Squared magnitude of the DFT bin, `|X|^2`. For a sine of amplitude `A` exactly on the
    /// bin this is `(A * N / 2)^2`.
    pub fn power(&self) -> f32 {
        self.s1 * self.s1 + self.s2 * self.s2 - self.coeff * self.s1 * self.s2
    }
    /// Number of samples pushed since the last reset.
    pub fn len(&self) -> usize {
        self.n
    }
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }
    pub fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
        self.n = 0;
    }
}

/// Small deterministic PRNG (SplitMix64), used by the simulator and tests. Not cryptographic.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
    spare: Option<f64>,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed ^ 0x9E37_79B9_7F4A_7C15, spare: None }
    }
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn next_bool(&mut self) -> bool {
        self.next_u64() >> 63 == 1
    }
    /// Uniform in `[0, 1)`.
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
    /// Uniform integer in `[lo, hi)`.
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        if hi <= lo {
            return lo;
        }
        lo + self.next_u64() % (hi - lo)
    }
    /// Standard normal deviate (Box-Muller).
    pub fn gaussian(&mut self) -> f64 {
        if let Some(s) = self.spare.take() {
            return s;
        }
        let u1 = self.uniform().max(1e-300);
        let u2 = self.uniform();
        let r = (-2.0 * u1.ln()).sqrt();
        let t = 2.0 * std::f64::consts::PI * u2;
        self.spare = Some(r * t.sin());
        r * t.cos()
    }
    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next_u64() as u8).collect()
    }
    pub fn bits(&mut self, n: usize) -> Vec<bool> {
        (0..n).map(|_| self.next_bool()).collect()
    }
}

/// A telephone line simulator for tests: gain, band limiting, frequency offset, sample clock
/// offset, additive white Gaussian noise, leading silence and G.711 companding.
pub mod sim {
    use super::*;
    use crate::g711;

    /// G.711 companding applied at the end of the channel.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum Codec {
        #[default]
        Linear,
        ALaw,
        ULaw,
    }

    /// Channel impairments, applied in this order: gain, telephone band filter, frequency
    /// offset, sample clock offset, leading/trailing silence, AWGN, G.711.
    #[derive(Debug, Clone)]
    pub struct Channel {
        pub gain_db: f32,
        pub telephone_filter: bool,
        pub freq_offset_hz: f32,
        pub clock_ppm: f32,
        /// Signal-to-noise ratio in dB, relative to the mean power of the (non-silent) signal
        /// over the 0..4 kHz band.
        pub snr_db: Option<f32>,
        /// Absolute noise level in dBm0 (used if `snr_db` is `None`).
        pub noise_dbm0: Option<f32>,
        /// Leading silence, chosen uniformly in `[min, max]` milliseconds.
        pub leading_silence_ms: (u32, u32),
        pub trailing_silence_ms: u32,
        pub codec: Codec,
        pub seed: u64,
    }

    impl Default for Channel {
        fn default() -> Self {
            Self::new(1)
        }
    }

    impl Channel {
        /// An ideal channel (no impairments).
        pub fn new(seed: u64) -> Self {
            Self {
                gain_db: 0.0,
                telephone_filter: false,
                freq_offset_hz: 0.0,
                clock_ppm: 0.0,
                snr_db: None,
                noise_dbm0: None,
                leading_silence_ms: (0, 0),
                trailing_silence_ms: 0,
                codec: Codec::Linear,
                seed,
            }
        }
        pub fn gain_db(mut self, g: f32) -> Self {
            self.gain_db = g;
            self
        }
        pub fn telephone_filter(mut self, on: bool) -> Self {
            self.telephone_filter = on;
            self
        }
        pub fn freq_offset(mut self, hz: f32) -> Self {
            self.freq_offset_hz = hz;
            self
        }
        pub fn clock_ppm(mut self, ppm: f32) -> Self {
            self.clock_ppm = ppm;
            self
        }
        pub fn snr_db(mut self, snr: f32) -> Self {
            self.snr_db = Some(snr);
            self
        }
        pub fn noise_dbm0(mut self, l: f32) -> Self {
            self.noise_dbm0 = Some(l);
            self
        }
        pub fn leading_silence_ms(mut self, min: u32, max: u32) -> Self {
            self.leading_silence_ms = (min, max.max(min));
            self
        }
        pub fn trailing_silence_ms(mut self, ms: u32) -> Self {
            self.trailing_silence_ms = ms;
            self
        }
        pub fn codec(mut self, c: Codec) -> Self {
            self.codec = c;
            self
        }

        /// Pass a complete signal through the channel.
        pub fn apply(&self, input: &[i16]) -> Vec<i16> {
            let mut rng = Rng::new(self.seed);
            let g = 10f64.powf(self.gain_db as f64 / 20.0);
            let mut x: Vec<f64> = input.iter().map(|&s| s as f64 * g).collect();
            if self.telephone_filter {
                x = telephone_filter(&x);
            }
            if self.freq_offset_hz != 0.0 {
                x = frequency_shift(&x, self.freq_offset_hz as f64);
            }
            if self.clock_ppm != 0.0 {
                x = resample(&x, 1.0 + self.clock_ppm as f64 * 1e-6);
            }
            // signal power over the non-silent region
            let sig_power = {
                let first = x.iter().position(|v| v.abs() > 1.0);
                let last = x.iter().rposition(|v| v.abs() > 1.0);
                match (first, last) {
                    (Some(a), Some(b)) if b > a => x[a..=b].iter().map(|v| v * v).sum::<f64>() / (b - a + 1) as f64,
                    _ => 0.0,
                }
            };
            let lead_ms = rng.range(self.leading_silence_ms.0 as u64, self.leading_silence_ms.1 as u64 + 1);
            let lead = (lead_ms * 8) as usize;
            let trail = self.trailing_silence_ms as usize * 8;
            let mut y = vec![0.0f64; lead];
            y.extend_from_slice(&x);
            y.resize(y.len() + trail, 0.0);
            let noise_power = match (self.snr_db, self.noise_dbm0) {
                (Some(snr), _) => sig_power / 10f64.powf(snr as f64 / 10.0),
                (None, Some(l)) => dbm0_to_power(l) as f64,
                _ => 0.0,
            };
            if noise_power > 0.0 {
                let sd = noise_power.sqrt();
                for v in &mut y {
                    *v += rng.gaussian() * sd;
                }
            }
            let out: Vec<i16> = y.iter().map(|&v| sat16(v as f32)).collect();
            match self.codec {
                Codec::Linear => out,
                Codec::ALaw => out.iter().map(|&s| g711::alaw_to_linear(g711::linear_to_alaw(s))).collect(),
                Codec::ULaw => out.iter().map(|&s| g711::ulaw_to_linear(g711::linear_to_ulaw(s))).collect(),
            }
        }
    }

    /// A simple telephone channel: 4th-order high-pass at 300 Hz, 4th-order low-pass at
    /// 3400 Hz and an all-pass section adding group-delay distortion.
    pub fn telephone_filter(x: &[f64]) -> Vec<f64> {
        let fs = 8000.0;
        let mut st = [
            Biquad::highpass(300.0, 0.5412, fs),
            Biquad::highpass(300.0, 1.3066, fs),
            Biquad::lowpass(3400.0, 0.5412, fs),
            Biquad::lowpass(3400.0, 1.3066, fs),
            Biquad::allpass(900.0, 0.7, fs),
        ];
        x.iter()
            .map(|&v| {
                let mut s = v as f32;
                for b in st.iter_mut() {
                    s = b.process(s);
                }
                s as f64
            })
            .collect()
    }

    /// Shift all frequencies by `df` Hz (single-sideband modulation via a Hilbert transformer).
    pub fn frequency_shift(x: &[f64], df: f64) -> Vec<f64> {
        use std::f64::consts::PI;
        const N: usize = 129;
        let mid = (N / 2) as isize;
        let h: Vec<f64> = (0..N)
            .map(|i| {
                let k = i as isize - mid;
                if k % 2 == 0 { 0.0 } else { 2.0 / (PI * k as f64) * blackman(i, N) }
            })
            .collect();
        let n = x.len();
        let get = |i: isize| if i >= 0 && (i as usize) < n { x[i as usize] } else { 0.0 };
        (0..n)
            .map(|i| {
                let i = i as isize;
                let mut q = 0.0;
                for (j, &hj) in h.iter().enumerate() {
                    if hj != 0.0 {
                        q += hj * get(i - (j as isize - mid));
                    }
                }
                let ph = 2.0 * PI * df * i as f64 / 8000.0;
                x[i as usize] * ph.cos() - q * ph.sin()
            })
            .collect()
    }

    /// Resample: output sample `m` is the input evaluated at time `m * ratio`
    /// (windowed-sinc interpolation). `ratio > 1` means the far-end clock is fast.
    pub fn resample(x: &[f64], ratio: f64) -> Vec<f64> {
        use std::f64::consts::PI;
        const HALF: isize = 16;
        let n_out = ((x.len() as f64) / ratio).floor() as usize;
        let n = x.len() as isize;
        (0..n_out)
            .map(|m| {
                let t = m as f64 * ratio;
                let base = t.floor() as isize;
                let mut acc = 0.0;
                for k in (base - HALF + 1)..=(base + HALF) {
                    if k < 0 || k >= n {
                        continue;
                    }
                    let d = t - k as f64;
                    let s = if d.abs() < 1e-12 { 1.0 } else { (PI * d * 0.95).sin() / (PI * d) };
                    let w = 0.42 + 0.5 * (PI * d / HALF as f64).cos() + 0.08 * (2.0 * PI * d / HALF as f64).cos();
                    acc += x[k as usize] * s * w;
                }
                acc
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert!((dbm0_to_amplitude(FULL_SCALE_DBM0) - 32768.0).abs() < 1.0);
        assert!((power_to_dbm0(dbm0_to_power(-13.0)) + 13.0).abs() < 1e-3);
    }

    #[test]
    fn rrc_energy_and_nyquist() {
        for &beta in &[0.5, 0.9] {
            // energy ~ 1
            let step = 1.0 / 64.0;
            let e: f64 = (-640..=640).map(|i| rrc(i as f64 * step, beta).powi(2)).sum::<f64>() * step;
            assert!((e - 1.0).abs() < 0.01, "beta {beta} energy {e}");
            // RRC * RRC at integer offsets ~ delta
            for k in 0..4 {
                let c: f64 =
                    (-640..=640).map(|i| rrc(i as f64 * step, beta) * rrc(i as f64 * step - k as f64, beta)).sum::<f64>()
                        * step;
                let want = if k == 0 { 1.0 } else { 0.0 };
                assert!((c - want).abs() < 0.01, "beta {beta} k {k} c {c}");
            }
        }
    }

    #[test]
    fn goertzel_tone() {
        let mut g = Goertzel::new(1000.0, 8000.0);
        for n in 0..160 {
            g.push((2.0 * PI * 1000.0 * n as f32 / 8000.0).sin() * 100.0);
        }
        let want = (100.0 * 160.0 / 2.0f32).powi(2);
        assert!((g.power() / want - 1.0).abs() < 0.01);
    }

    #[test]
    fn channel_snr() {
        let x: Vec<i16> = (0..8000).map(|n| (5000.0 * (n as f32 * 0.7).sin()) as i16).collect();
        let ch = sim::Channel::new(3).snr_db(10.0);
        let y = ch.apply(&x);
        let noise: f64 = x.iter().zip(&y).map(|(&a, &b)| ((b - a) as f64).powi(2)).sum::<f64>() / 8000.0;
        let sig: f64 = x.iter().map(|&a| (a as f64).powi(2)).sum::<f64>() / 8000.0;
        let snr = 10.0 * (sig / noise).log10();
        assert!((snr - 10.0).abs() < 0.3, "snr {snr}");
    }

    #[test]
    fn freq_shift() {
        let x: Vec<f64> = (0..4000).map(|n| (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / 8000.0).sin()).collect();
        let y = sim::frequency_shift(&x, 10.0);
        let mut g = Goertzel::new(1010.0, 8000.0);
        let mut g0 = Goertzel::new(1000.0, 8000.0);
        for &v in &y[200..3800] {
            g.push(v as f32);
            g0.push(v as f32);
        }
        assert!(g.power() > 10.0 * g0.power());
    }
}
