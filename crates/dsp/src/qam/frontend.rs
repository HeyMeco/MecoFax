//! Receiver front end: carrier detection, AGC, demodulation to complex baseband at the
//! nominal carrier, matched filtering and symbol timing recovery.
//!
//! Timing recovery is a Gardner detector on the matched filter output at two samples per
//! symbol. The matched filter and the fractional-delay interpolator are one polyphase
//! filter evaluated at arbitrary times, so the sampling instants can move freely (this also
//! absorbs sample clock offsets of the far end; a second-order loop removes the steady
//! state error from a ±100 ppm clock difference).

use super::complex::Cf;
use super::filters::{CarrierTable, FS, MatchedFilter};

const BUF: usize = 128;
const PHASES: usize = 128;
/// Nominal T/2 step in input samples (8000 / 4800).
const HALF_STEP: f64 = FS / 4800.0;

/// Output of the front end for one symbol: the half-symbol sample preceding the symbol
/// and the on-time sample.
#[derive(Debug, Clone, Copy, Default)]
pub struct SymPair {
    pub mid: Cf,
    pub on: Cf,
}

#[derive(Debug, Clone)]
pub struct FrontEnd {
    carrier: CarrierTable,
    mf: MatchedFilter,
    buf: [Cf; BUF],
    /// Number of samples written to `buf`.
    n: u64,
    /// Time (in input samples) of the next T/2 output.
    t_next: f64,
    on_next: bool,
    mid: Cf,
    prev_on: Cf,
    /// AGC gain applied to input samples.
    pub gain: f32,
    /// Proportional timing gain (samples per unit Gardner error).
    pub kp: f32,
    /// Integral timing gain.
    pub ki: f32,
    integ: f32,
    /// Last Gardner error (diagnostics).
    pub last_err: f32,
}

impl FrontEnd {
    pub fn new(carrier_hz: u32) -> Self {
        FrontEnd {
            carrier: CarrierTable::new(carrier_hz),
            mf: MatchedFilter::new(PHASES),
            buf: [Cf::ZERO; BUF],
            n: 0,
            t_next: 0.0,
            on_next: false,
            mid: Cf::ZERO,
            prev_on: Cf::ZERO,
            gain: 1.0,
            kp: 0.0,
            ki: 0.0,
            integ: 0.0,
            last_err: 0.0,
        }
    }

    /// Restart timing recovery (keeps the carrier phase continuous).
    pub fn restart_timing(&mut self) {
        self.t_next = self.n as f64 + 1.0;
        self.on_next = false;
        self.mid = Cf::ZERO;
        self.prev_on = Cf::ZERO;
        self.integ = 0.0;
    }

    /// Shift the symbol timing by half a symbol (Gardner hang-up escape).
    pub fn swap_half(&mut self) {
        self.on_next = !self.on_next;
    }

    /// Push one input sample; returns a symbol pair when an on-time sample was produced.
    #[inline]
    pub fn push(&mut self, s: f32) -> Option<SymPair> {
        let c = self.carrier.next_phasor();
        let v = s * self.gain;
        self.buf[(self.n as usize) & (BUF - 1)] = Cf::new(v * c.re, -v * c.im);
        self.n += 1;
        let newest = (self.n - 1) as f64;
        let half = self.mf.half as f64;
        let mut res = None;
        while self.t_next + half + 1.0 <= newest {
            let y = self.interp(self.t_next);
            if self.on_next {
                // Gardner: e = Re{ mid^* (on - prev_on) }; e > 0 means sampling late.
                let e = (self.mid.conj() * (y - self.prev_on)).re.clamp(-2.0, 2.0);
                self.last_err = e;
                res = Some(SymPair { mid: self.mid, on: y });
                self.prev_on = y;
                self.integ = (self.integ + self.ki * e).clamp(-0.05, 0.05);
                let corr = (self.kp * e + self.integ).clamp(-0.3, 0.3);
                self.t_next -= corr as f64;
            } else {
                self.mid = y;
            }
            self.on_next = !self.on_next;
            self.t_next += HALF_STEP;
        }
        res
    }

    #[inline]
    fn interp(&self, t: f64) -> Cf {
        let mut n0 = t.floor();
        let f = t - n0;
        let mut p = (f * PHASES as f64).round() as usize;
        if p >= PHASES {
            p = 0;
            n0 += 1.0;
        }
        let n0 = n0 as i64;
        let len = self.mf.len;
        let half = self.mf.half as i64;
        let taps = &self.mf.taps[p * len..(p + 1) * len];
        let mut acc = Cf::ZERO;
        // y = sum_j x[n0 - j] h(j + f), j = -half..=half
        for (i, &h) in taps.iter().enumerate() {
            let j = i as i64 - half;
            let x = self.buf[((n0 - j) as usize) & (BUF - 1)];
            acc.re += x.re * h;
            acc.im += x.im * h;
        }
        acc
    }
}

/// Carrier (energy) detector with hysteresis, per V.17 §3.7 (ON above -43 dBm0, OFF
/// below -48 dBm0).
#[derive(Debug, Clone)]
pub struct CarrierDetect {
    pub power: f32,
    on_thresh: f32,
    off_thresh: f32,
    count: u32,
    pub on: bool,
}

/// Carrier detector transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdEvent {
    Up,
    Down,
}

impl CarrierDetect {
    pub fn new() -> Self {
        let on = super::filters::dbm0_to_rms(-43.0);
        let off = super::filters::dbm0_to_rms(-48.0);
        CarrierDetect { power: 0.0, on_thresh: on * on, off_thresh: off * off, count: 0, on: false }
    }

    #[inline]
    pub fn push(&mut self, s: f32) -> Option<CdEvent> {
        // ~4 ms time constant.
        self.power += (s * s - self.power) * (1.0 / 32.0);
        if !self.on {
            if self.power > self.on_thresh {
                self.count += 1;
                // 5 ms above threshold.
                if self.count >= 40 {
                    self.on = true;
                    self.count = 0;
                    return Some(CdEvent::Up);
                }
            } else {
                self.count = 0;
            }
        } else if self.power < self.off_thresh {
            self.count += 1;
            // 12 ms below threshold.
            if self.count >= 96 {
                self.on = false;
                self.count = 0;
                return Some(CdEvent::Down);
            }
        } else {
            self.count = 0;
        }
        None
    }
}

impl Default for CarrierDetect {
    fn default() -> Self {
        Self::new()
    }
}
