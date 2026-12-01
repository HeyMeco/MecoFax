//! ITU-T V.34 symbol rates, carrier frequencies (Table 2), and framing parameters
//! (Tables 3–8) for all 14 half-duplex facsimile bit rates (2400 to 33600 bit/s).

use crate::Modulation;

/// ITU-T V.34 symbol rates (Table 1 & Table 7/V.34).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolRate {
    S2400,
    S2743,
    S2800,
    S3000,
    S3200,
    S3429,
}

impl SymbolRate {
    /// Exact rational symbol rate `(num, den)` in symbols/second.
    pub const fn exact_hz(self) -> (u32, u32) {
        match self {
            SymbolRate::S2400 => (2400, 1),
            SymbolRate::S2743 => (19200, 7),
            SymbolRate::S2800 => (2800, 1),
            SymbolRate::S3000 => (3000, 1),
            SymbolRate::S3200 => (3200, 1),
            SymbolRate::S3429 => (24000, 7),
        }
    }

    /// Symbol rate in Hz as `f64`.
    pub fn hz(self) -> f64 {
        let (n, d) = self.exact_hz();
        n as f64 / d as f64
    }

    /// Low and high carrier frequencies in Hz (ITU-T V.34 Table 2: `f = (d/e) * S`).
    pub fn carriers_hz(self) -> (f64, f64) {
        let s = self.hz();
        match self {
            SymbolRate::S2400 => (s * 2.0 / 3.0, s * 3.0 / 4.0),   // 1600, 1800
            SymbolRate::S2743 => (s * 3.0 / 5.0, s * 2.0 / 3.0),   // 1645.7, 1828.6
            SymbolRate::S2800 => (s * 3.0 / 5.0, s * 2.0 / 3.0),   // 1680, 1866.7
            SymbolRate::S3000 => (s * 3.0 / 5.0, s * 2.0 / 3.0),   // 1800, 2000
            SymbolRate::S3200 => (s * 4.0 / 7.0, s * 3.0 / 5.0),   // 1828.6, 1920
            SymbolRate::S3429 => (s * 6.0 / 11.0, s * 4.0 / 7.0),  // 1854.5, 1959.2
        }
    }

    /// Recommended carrier frequency in Hz for clean passband fit in 8 kHz G.711 (avoiding
    /// negative-frequency image overlap at 0 Hz and Nyquist aliasing at 4000 Hz).
    pub fn default_carrier_hz(self) -> f64 {
        let (_low, high) = self.carriers_hz();
        // High carrier keeps the lower edge well above DC across all 6 symbol rates:
        // 1800, 1829, 1867, 2000, 1920, 1959 Hz.
        high
    }

    /// `(J, P)` from ITU-T V.34 Table 7:
    /// * `J`: number of data frames per 280 ms superframe (7 or 8)
    /// * `P`: number of 8-symbol mapping frames per data frame (12, 14, 15, or 16)
    pub const fn framing_jp(self) -> (usize, usize) {
        match self {
            SymbolRate::S2400 => (7, 12),
            SymbolRate::S2743 => (8, 12),
            SymbolRate::S2800 => (7, 14),
            SymbolRate::S3000 => (7, 15),
            SymbolRate::S3200 => (7, 16),
            SymbolRate::S3429 => (8, 15),
        }
    }

    /// Maximum supported bit rate for this symbol rate (ITU-T V.34 Tables 3–8).
    pub const fn max_bit_rate(self) -> u32 {
        match self {
            SymbolRate::S2400 => 21600,
            SymbolRate::S2743 => 26400,
            SymbolRate::S2800 => 26400,
            SymbolRate::S3000 => 28800,
            SymbolRate::S3200 => 31200,
            SymbolRate::S3429 => 33600,
        }
    }

    /// SRRC roll-off factor `beta` chosen so `fc + (1 + beta) * S/2 < 3950 Hz`
    /// and `fc - (1 + beta) * S/2 > 30 Hz`.
    pub const fn rolloff(self) -> f64 {
        match self {
            SymbolRate::S2400 => 0.25,
            SymbolRate::S2743 | SymbolRate::S2800 => 0.20,
            SymbolRate::S3000 => 0.16,
            SymbolRate::S3200 => 0.14,
            SymbolRate::S3429 => 0.12,
        }
    }
}

/// Complete framing and constellation parameters for a V.34 `(SymbolRate, bit_rate)` pair.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct V34Params {
    pub modulation: Modulation,
    pub bit_rate: u32,
    pub symbol_rate: SymbolRate,
    pub carrier_hz: f64,
    /// Data frames per 280 ms superframe (7 or 8).
    pub j: usize,
    /// Mapping frames per data frame (each mapping frame = 8 two-dimensional symbols).
    pub p: usize,
    /// Bits per data frame (`R * 280 / (1000 * J)`).
    pub n: usize,
    /// Maximum bits in one mapping frame (`ceil(N / P)`).
    pub b: usize,
    /// Number of high-rate (`b` bits) mapping frames per data frame (remainder `N % P`, or `P` if `N % P == 0`).
    pub r_high: usize,
    /// Shell-mapping bits per mapping frame (0..=31).
    pub k: usize,
    /// Number of 2D rings per subset (1..=16).
    pub m: usize,
    /// Uncoded bits per 2D symbol (0..=5).
    pub q: usize,
    /// Whether this rate uses the low-rate mode (`b < 12`, 4-QAM without shell mapping).
    pub low_rate: bool,
    /// Total number of 2D constellation points (`4 * m * 2^q`).
    pub constellation_size: usize,
    /// Switching pattern mask across `P` mapping frames (bit `i` = 1 means `b` bits, 0 means `b - 1` bits).
    pub swp: u16,
}

impl V34Params {
    /// Compute exact V.34 framing parameters for a given `(bit_rate, symbol_rate, carrier_hz)`.
    pub fn new(bit_rate: u32, symbol_rate: SymbolRate, carrier_hz: f64) -> Option<Self> {
        let modulation = Modulation::v34_from_rate(bit_rate)?;
        if bit_rate > symbol_rate.max_bit_rate() {
            return None;
        }
        let (j, p) = symbol_rate.framing_jp();
        // Exact bits per data frame: R * 280 / (1000 * J).
        let n = (bit_rate as usize * 280) / (1000 * j);
        let b = n.div_ceil(p);
        let rem = n % p;
        let r_high = if rem == 0 { p } else { rem };

        // Spread the `r_high` high-rate mapping frames evenly across `0..p` (Bresenham / V.34 SWP).
        let mut swp = 0u16;
        if rem == 0 {
            swp = ((1u32 << p) - 1) as u16;
        } else {
            let mut acc = 0usize;
            for i in 0..p {
                acc += r_high;
                if acc >= p {
                    acc -= p;
                    swp |= 1u16 << i;
                }
            }
        }

        if b < 12 {
            // Very low rate (e.g. 2400 bps at 2400 baud: b = 8, 1 bit/symbol -> 4-QAM).
            return Some(Self {
                modulation,
                bit_rate,
                symbol_rate,
                carrier_hz,
                j,
                p,
                n,
                b,
                r_high,
                k: 0,
                m: 1,
                q: 0,
                low_rate: true,
                constellation_size: 4,
                swp,
            });
        }

        // b = K + 8*q + 12 (12 coded bits for the 4 four-dimensional trellis symbols).
        // Choose smallest q >= 0 such that K = b - 12 - 8*q <= 31 and a valid M <= 16 exists
        // with z8_total(M) >= 2^K (from shell::min_rings_for_k).
        let mut chosen_q = 0usize;
        let mut chosen_k = 0usize;
        let mut chosen_m = 1usize;
        for q in 0..=6usize {
            let need = 12 + 8 * q;
            if b < need {
                break;
            }
            let k = b - need;
            if k <= 31
                && let Some(m) = super::shell::min_rings_for_k(k)
            {
                chosen_q = q;
                chosen_k = k;
                chosen_m = m;
                break;
            }
        }
        let constellation_size = 4 * chosen_m * (1usize << chosen_q);
        Some(Self {
            modulation,
            bit_rate,
            symbol_rate,
            carrier_hz,
            j,
            p,
            n,
            b,
            r_high,
            k: chosen_k,
            m: chosen_m,
            q: chosen_q,
            low_rate: false,
            constellation_size,
            swp,
        })
    }

    /// Default symbol rate & carrier for a V.34 modulation (2400..=33600 bit/s).
    pub fn for_modulation(m: Modulation) -> Self {
        let rate = m.bit_rate();
        let sr = match rate {
            2400..=14400 => SymbolRate::S2400,
            16800..=24000 => SymbolRate::S3000,
            26400..=28800 => SymbolRate::S3200,
            _ => SymbolRate::S3429,
        };
        Self::new(rate, sr, sr.default_carrier_hz()).expect("valid V.34 modulation")
    }

    /// Number of bits carried by mapping frame `idx` (`0..self.p`).
    #[inline]
    pub fn mapping_frame_bits(&self, idx: usize) -> usize {
        if (self.swp >> idx) & 1 != 0 {
            self.b
        } else {
            self.b - 1
        }
    }

    /// Number of shell-mapping bits for mapping frame `idx` (`0..self.p`).
    #[inline]
    pub fn mapping_frame_k(&self, idx: usize) -> usize {
        if self.low_rate {
            0
        } else if (self.swp >> idx) & 1 != 0 {
            self.k
        } else {
            self.k.saturating_sub(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_14_rates_have_exact_superframe_bit_counts() {
        for &m in Modulation::V34_RATES {
            let p = V34Params::for_modulation(m);
            let sum_frame: usize = (0..p.p).map(|i| p.mapping_frame_bits(i)).sum();
            assert_eq!(sum_frame, p.n, "rate {}", p.bit_rate);
            // Superframe is exactly 280 ms -> bits per superframe = bit_rate * 280 / 1000.
            assert_eq!(p.n * p.j, p.bit_rate as usize * 280 / 1000, "superframe rate {}", p.bit_rate);
            // Total symbols per superframe = symbol_rate * 0.28.
            let syms = (p.j * p.p * 8) as f64;
            let expected_syms = p.symbol_rate.hz() * 0.28;
            assert!((syms - expected_syms).abs() < 1e-6, "syms for {:?}", p.symbol_rate);
            // Verify K + 8*q + 12 == b (except low_rate).
            if !p.low_rate {
                assert_eq!(p.k + 8 * p.q + 12, p.b, "rate {}", p.bit_rate);
            }
        }
        // Check 33600 bps uses 3429 baud and <= 1664-QAM.
        let p336 = V34Params::for_modulation(Modulation::V34_33600);
        assert_eq!(p336.symbol_rate, SymbolRate::S3429);
        assert!(p336.constellation_size <= 1664, "L={}", p336.constellation_size);
    }
}
