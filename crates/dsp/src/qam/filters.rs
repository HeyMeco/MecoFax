//! Pulse shaping (square-root raised cosine), carrier tables and the QAM pulse shaper used
//! by the transmitters.
//!
//! Both V.29 (§11) and V.17 (§2.4) only constrain the transmitted spectrum at the Nyquist
//! frequencies `fc ± 1200 Hz` (4.5 ± 2.5 dB down). A square-root raised cosine pulse is 3 dB
//! down there for any roll-off; we use [`ROLLOFF`] and the matched filter in the receiver.

use super::complex::Cf;
use std::f64::consts::PI;

/// Excess bandwidth of the square-root raised cosine pulse.
pub const ROLLOFF: f64 = 0.4;
/// One-sided span of the transmit pulse, in symbols.
pub const TX_SPAN: usize = 6;
/// One-sided span of the receive matched filter, in symbols.
pub const RX_SPAN: usize = 5;
/// Symbol rate of V.29 and V.17.
pub const BAUD: f64 = 2400.0;
/// Sample rate.
pub const FS: f64 = 8000.0;

/// Square-root raised cosine impulse response, `t` in symbol periods, unit energy per
/// symbol period (`∫h² dt = 1` with `t` in symbols).
pub fn srrc(t: f64, beta: f64) -> f64 {
    let eps = 1e-9;
    if t.abs() < eps {
        return 1.0 - beta + 4.0 * beta / PI;
    }
    let edge = 1.0 / (4.0 * beta);
    if (t.abs() - edge).abs() < eps {
        return beta / 2f64.sqrt()
            * ((1.0 + 2.0 / PI) * (PI / (4.0 * beta)).sin()
                + (1.0 - 2.0 / PI) * (PI / (4.0 * beta)).cos());
    }
    let num = (PI * t * (1.0 - beta)).sin() + 4.0 * beta * t * (PI * t * (1.0 + beta)).cos();
    let den = PI * t * (1.0 - (4.0 * beta * t).powi(2));
    num / den
}

/// Hann taper over `|t| <= span` (symbols).
fn taper(t: f64, span: f64) -> f64 {
    if t.abs() >= span {
        0.0
    } else {
        0.5 + 0.5 * (PI * t / span).cos()
    }
}

/// Windowed SRRC, `t` in symbols.
pub fn shaped(t: f64, span: usize) -> f64 {
    srrc(t, ROLLOFF) * taper(t, span as f64)
}

/// Carrier phasor table for a carrier that is an exact rational fraction of the sample
/// rate, so the oscillator never drifts.
#[derive(Debug, Clone)]
pub struct CarrierTable {
    tab: Vec<Cf>,
    idx: usize,
}

impl CarrierTable {
    pub fn new(freq_hz: u32) -> Self {
        let fs = FS as u32;
        let g = gcd(freq_hz, fs);
        let len = (fs / g) as usize;
        let tab = (0..len)
            .map(|k| {
                let ph = 2.0 * PI * freq_hz as f64 * k as f64 / FS;
                Cf::new(ph.cos() as f32, ph.sin() as f32)
            })
            .collect();
        CarrierTable { tab, idx: 0 }
    }

    /// Next `e^{jωn}`.
    #[inline]
    pub fn next_phasor(&mut self) -> Cf {
        let c = self.tab[self.idx];
        self.idx += 1;
        if self.idx == self.tab.len() {
            self.idx = 0;
        }
        c
    }

    pub fn reset(&mut self) {
        self.idx = 0;
    }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// Converts a level in dBm0 to the RMS value of 16-bit linear samples
/// (0 dBm0 ≙ a sine 3.14 dB below digital full scale, G.711).
pub fn dbm0_to_rms(dbm0: f32) -> f32 {
    #[allow(clippy::approx_constant)]
    const OVERLOAD_DBM0: f32 = 3.14;
    32768.0 * 10f32.powf((dbm0 - OVERLOAD_DBM0) / 20.0) / std::f32::consts::SQRT_2
}

/// Transmit pulse shaper + modulator: complex symbols at 2400 baud in, real 8 kHz samples
/// out. Uses a polyphase SRRC evaluated on a 24 kHz grid (8 kHz × 3 = 2400 × 10).
#[derive(Debug, Clone)]
pub struct QamShaper {
    /// `h24[d + 10*TX_SPAN]` = pulse at `d/24000 s`.
    h24: Vec<f32>,
    syms: [Cf; 16],
    /// Number of symbols pushed so far.
    nsym: u64,
    /// Number of output samples produced so far.
    nsamp: u64,
    carrier: CarrierTable,
    gain: f32,
}

impl QamShaper {
    /// `gain` scales unit-average-energy symbols to output sample units.
    pub fn new(carrier_hz: u32, rms: f32) -> Self {
        let n = 10 * TX_SPAN as i64;
        let mut h24: Vec<f64> = (-n..=n).map(|d| shaped(d as f64 / 10.0, TX_SPAN)).collect();
        // Normalise so that sum over the 8 kHz phases of h^2 equals 10/3 samples/symbol,
        // i.e. unit-energy symbols give unit baseband power.
        let e: f64 = h24.iter().map(|v| v * v).sum::<f64>() / 3.0;
        let k = (10.0 / 3.0 / e).sqrt();
        for v in h24.iter_mut() {
            *v *= k;
        }
        QamShaper {
            h24: h24.into_iter().map(|v| v as f32).collect(),
            syms: [Cf::ZERO; 16],
            nsym: 0,
            nsamp: 0,
            carrier: CarrierTable::new(carrier_hz),
            // Passband RMS of Re{b e^{jωt}} with E|b|^2 = 1 is 1/√2.
            gain: rms * std::f32::consts::SQRT_2,
        }
    }

    /// True if another symbol must be pushed before the next sample can be produced.
    #[inline]
    pub fn needs_symbol(&self) -> bool {
        // Output sample k needs symbols m with 3k - 10m >= -10*TX_SPAN.
        let k = self.nsamp as i64;
        let m_max = (3 * k + 10 * TX_SPAN as i64).div_euclid(10);
        (self.nsym as i64) <= m_max
    }

    #[inline]
    pub fn push_symbol(&mut self, s: Cf) {
        self.syms[(self.nsym & 15) as usize] = s;
        self.nsym += 1;
    }

    /// Produce the next output sample (call only when `!needs_symbol()`).
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let k = self.nsamp as i64;
        let span = 10 * TX_SPAN as i64;
        let m_lo = (3 * k - span + 9).div_euclid(10).max(0);
        let m_hi = (3 * k + span).div_euclid(10).min(self.nsym as i64 - 1);
        let mut acc = Cf::ZERO;
        let mut m = m_lo;
        while m <= m_hi {
            let d = 3 * k - 10 * m + span;
            let h = self.h24[d as usize];
            acc += self.syms[(m & 15) as usize] * h;
            m += 1;
        }
        self.nsamp += 1;
        let c = self.carrier.next_phasor();
        (acc.re * c.re - acc.im * c.im) * self.gain
    }

    /// Number of symbols pushed so far.
    pub fn symbols(&self) -> u64 {
        self.nsym
    }

    /// True while the next sample is still influenced by symbol number `last`.
    pub fn tail_pending(&self, last: u64) -> bool {
        let k = self.nsamp as i64;
        let span = 10 * TX_SPAN as i64;
        3 * k - 10 * last as i64 <= span
    }
}

/// Matched filter (SRRC) polyphase table for the receiver, normalised so that a unit
/// symbol through the transmit pulse and this filter peaks at 1.
#[derive(Debug, Clone)]
pub struct MatchedFilter {
    /// `taps[p * len + (j + half)]` = h((j + p/P) samples).
    pub taps: Vec<f32>,
    pub half: usize,
    pub len: usize,
    pub phases: usize,
}

impl MatchedFilter {
    pub fn new(phases: usize) -> Self {
        let half = ((RX_SPAN as f64) * FS / BAUD).ceil() as usize;
        let len = 2 * half + 1;
        let mut taps = vec![0f32; phases * len];
        // Sum over 8 kHz samples of h^2 ≈ 10/3 for unit-energy pulses; normalise by 0.3.
        let mut e = 0.0;
        for j in -(half as i64)..=(half as i64) {
            let v = shaped(j as f64 * BAUD / FS, RX_SPAN);
            e += v * v;
        }
        let k = 1.0 / e;
        for p in 0..phases {
            for j in -(half as i64)..=(half as i64) {
                let t = (j as f64 + p as f64 / phases as f64) * BAUD / FS;
                taps[p * len + (j + half as i64) as usize] = (shaped(t, RX_SPAN) * k) as f32;
            }
        }
        MatchedFilter { taps, half, len, phases }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srrc_energy() {
        let mut e = 0.0;
        let n = 2000;
        for i in -n * 10..=n * 10 {
            let t = i as f64 / n as f64;
            e += srrc(t, 0.4).powi(2) / n as f64;
        }
        assert!((e - 1.0).abs() < 0.01, "{e}");
    }
}
