//! Adaptive fractionally spaced (T/2) complex equalizer, normalised LMS.

use super::complex::Cf;

/// Equalizer delay in symbols: the output for the newest input corresponds to the symbol
/// `DELAY` symbols ago (the centre tap).
pub const DELAY: usize = 8;
/// Number of T/2 taps.
pub const TAPS: usize = 4 * DELAY + 1;
const CENTER: usize = 2 * DELAY;

#[derive(Debug, Clone)]
pub struct Equalizer {
    pub taps: [Cf; TAPS],
    /// Doubled delay line, newest sample at `line[pos]` (and `line[pos + TAPS]`).
    line: [Cf; 2 * TAPS],
    pos: usize,
}

impl Default for Equalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Equalizer {
    pub fn new() -> Self {
        let mut e = Equalizer { taps: [Cf::ZERO; TAPS], line: [Cf::ZERO; 2 * TAPS], pos: 0 };
        e.taps[CENTER] = Cf::new(1.0, 0.0);
        e
    }

    /// Reset taps to a single centre tap of value `c`.
    pub fn init_center(&mut self, c: Cf) {
        self.taps = [Cf::ZERO; TAPS];
        self.taps[CENTER] = c;
    }

    pub fn clear_line(&mut self) {
        self.line = [Cf::ZERO; 2 * TAPS];
        self.pos = 0;
    }

    pub fn scale(&mut self, k: Cf) {
        for t in self.taps.iter_mut() {
            *t *= k;
        }
    }

    /// Push one symbol pair (the half-symbol sample, then the on-time sample).
    #[inline]
    pub fn push_pair(&mut self, mid: Cf, on: Cf) {
        self.push(mid);
        self.push(on);
    }

    #[inline]
    fn push(&mut self, x: Cf) {
        self.pos = if self.pos == 0 { TAPS - 1 } else { self.pos - 1 };
        self.line[self.pos] = x;
        self.line[self.pos + TAPS] = x;
    }

    #[inline]
    pub fn output(&self) -> Cf {
        let l = &self.line[self.pos..self.pos + TAPS];
        let mut re = 0.0;
        let mut im = 0.0;
        for (t, x) in self.taps.iter().zip(l.iter()) {
            re += t.re * x.re - t.im * x.im;
            im += t.re * x.im + t.im * x.re;
        }
        Cf::new(re, im)
    }

    /// NLMS update with error `err` (desired minus output, in the equalizer's own frame).
    #[inline]
    pub fn update(&mut self, err: Cf, mu: f32, leak: f32) {
        let l = &self.line[self.pos..self.pos + TAPS];
        let p: f32 = l.iter().map(|x| x.norm_sqr()).sum();
        let k = mu / (p + 1e-3);
        let g = err * k;
        let keep = 1.0 - leak;
        for (t, x) in self.taps.iter_mut().zip(l.iter()) {
            // t += g * conj(x)
            t.re = t.re * keep + g.re * x.re + g.im * x.im;
            t.im = t.im * keep + g.im * x.re - g.re * x.im;
        }
    }
}
