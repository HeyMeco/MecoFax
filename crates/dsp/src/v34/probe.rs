//! ITU-T V.34 §10 & §12 Phase 2 line probing (`L1`/`L2` 21-tone comb) and parameter
//! frames (`Info0h`, `MPh`) with CRC-16.
//!
//! * **Probing comb (V.34 §10.1.2.4, Table 16)**: tones at `150 * k` Hz for `k = 1..=25`
//!   omitting `k = 6, 8, 12, 16` (900, 1200, 1800, 2400 Hz) → 21 tones from 150 Hz to
//!   3750 Hz, with phases specified by Table 16/V.34 to keep the peak-to-average ratio low.
//! * **Channel analyzer**: measures received power at each of the 21 probing tones AND at
//!   the 4 omitted notch frequencies (900, 1200, 1800, 2400 Hz) to estimate the in-band
//!   noise floor, SNR, and usable passband bandwidth, then picks the optimal
//!   `(SymbolRate, carrier_hz, bit_rate)` up to the configured maximum speed.
//! * **`Info0h` / `MPh`**: compact CRC-16 protected parameter messages exchanged on the
//!   control channel to negotiate the half-duplex primary channel parameters.

use std::f64::consts::TAU;

use crate::common::{Goertzel, dbm0_to_rms, sat16};
use crate::v34::params::{SymbolRate, V34Params};
use crate::{DEFAULT_TX_LEVEL_DBM0, Modulation, SAMPLE_RATE};

/// Multipliers `k` of 150 Hz for the 21 ITU-T V.34 probing tones (Table 16/V.34).
pub const PROBE_TONES_K: [u32; 21] = [
    1, 2, 3, 4, 5, 7, 9, 10, 11, 13, 14, 15, 17, 18, 19, 20, 21, 22, 23, 24, 25,
];

/// Phases of the 21 probing tones in multiples of `π / 6` (30°), ITU-T V.34 Table 16.
const PROBE_PHASES_DEG30: [u8; 21] = [
    0, 6, 6, 0, 6, 0, 0, 6, 6, 0, 0, 6, 6, 6, 6, 0, 6, 0, 0, 6, 0,
];

/// Omitted notch frequencies (`900, 1200, 1800, 2400` Hz) used to measure the in-band
/// noise floor during `L1`/`L2`.
const NOTCH_TONES_HZ: [f32; 4] = [900.0, 1200.0, 1800.0, 2400.0];

/// ITU-T V.34 `L1`/`L2` 21-tone probing signal generator.
#[derive(Debug, Clone)]
pub struct ProbeGenerator {
    total: usize,
    pos: usize,
    scale: f32,
}

impl ProbeGenerator {
    /// Generate a probing burst of `duration_ms` (e.g. 160 ms `L1` + 500 ms `L2`).
    pub fn new(duration_ms: u32) -> Self {
        Self::with_level(duration_ms, DEFAULT_TX_LEVEL_DBM0)
    }

    pub fn with_level(duration_ms: u32, dbm0: f32) -> Self {
        let rms = dbm0_to_rms(dbm0);
        // 21 equal-amplitude sines: total RMS = A * sqrt(21 / 2) => A = rms * sqrt(2 / 21).
        let scale = rms * (2.0 / PROBE_TONES_K.len() as f32).sqrt();
        Self {
            total: duration_ms as usize * SAMPLE_RATE as usize / 1000,
            pos: 0,
            scale,
        }
    }

    pub fn is_done(&self) -> bool {
        self.pos >= self.total
    }

    pub fn generate(&mut self, out: &mut [i16]) -> usize {
        let mut n = 0;
        while n < out.len() && self.pos < self.total {
            let t = self.pos as f64 / SAMPLE_RATE as f64;
            let mut acc = 0.0f64;
            for (&k, &ph30) in PROBE_TONES_K.iter().zip(PROBE_PHASES_DEG30.iter()) {
                let f = (k * 150) as f64;
                let ph = TAU * f * t + (ph30 as f64) * (std::f64::consts::PI / 6.0);
                acc += ph.cos();
            }
            out[n] = sat16(acc as f32 * self.scale);
            n += 1;
            self.pos += 1;
        }
        n
    }
}

/// Measured channel characteristics from an `L1`/`L2` probing burst.
#[derive(Debug, Clone)]
pub struct ProbeResult {
    /// Estimated average in-band SNR (dB).
    pub snr_db: f32,
    /// Estimated usable upper band edge (Hz, -6 dB relative to midband).
    pub high_edge_hz: f32,
    /// Per-tone power at each of the 21 probing frequencies.
    pub tone_powers: [f32; 21],
}

impl ProbeResult {
    /// Choose the best V.34 `(SymbolRate, bit_rate)` supported by the measured channel,
    /// capped at `max_bit_rate`.
    pub fn recommend(&self, max_bit_rate: u32) -> V34Params {
        let cap = max_bit_rate.clamp(2400, 33600);
        // Pick highest symbol rate whose bandwidth fits the channel edge.
        let sr = if cap >= 31200 && self.high_edge_hz >= 3450.0 {
            SymbolRate::S3429
        } else if cap >= 26400 && self.high_edge_hz >= 3250.0 {
            SymbolRate::S3200
        } else if cap >= 16800 && self.high_edge_hz >= 3050.0 {
            SymbolRate::S3000
        } else {
            SymbolRate::S2400
        };
        // Pick highest bit rate supported by the measured SNR (with ~3 dB operating margin
        // for 16-state 4D trellis + 8D shell shaping).
        let rate_by_snr: u32 = if self.snr_db >= 31.0 {
            33600
        } else if self.snr_db >= 29.5 {
            31200
        } else if self.snr_db >= 28.0 {
            28800
        } else if self.snr_db >= 26.5 {
            26400
        } else if self.snr_db >= 25.0 {
            24000
        } else if self.snr_db >= 23.5 {
            21600
        } else if self.snr_db >= 22.0 {
            19200
        } else if self.snr_db >= 20.5 {
            16800
        } else if self.snr_db >= 19.0 {
            14400
        } else if self.snr_db >= 17.0 {
            12000
        } else if self.snr_db >= 15.0 {
            9600
        } else if self.snr_db >= 13.0 {
            7200
        } else if self.snr_db >= 10.0 {
            4800
        } else {
            2400
        };
        let target = cap.min(rate_by_snr).min(sr.max_bit_rate());
        let rate = (target / 2400).max(1) * 2400;
        let m = Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_2400);
        V34Params::new(m.bit_rate(), sr, sr.default_carrier_hz())
            .unwrap_or_else(|| V34Params::for_modulation(m))
    }
}

/// Analyzes an `L1`/`L2` probing burst using Goertzel DFT bins on 160-sample (20 ms,
/// exact multiple of 50 Hz -> exact bins for all 150 Hz harmonics!) blocks.
#[derive(Debug, Clone)]
pub struct ProbeAnalyzer {
    tones: [Goertzel; 21],
    notches: [Goertzel; 4],
    tone_acc: [f64; 21],
    notch_acc: [f64; 4],
    pos: usize,
    blocks: u32,
}

/// 160 samples at 8000 Hz = 20 ms = 50 Hz bin spacing -> EVERY 150 Hz tone is an EXACT bin!
const PROBE_BLOCK: usize = 160;

impl Default for ProbeAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl ProbeAnalyzer {
    pub fn new() -> Self {
        let fs = SAMPLE_RATE as f32;
        let tones = PROBE_TONES_K.map(|k| Goertzel::new((k * 150) as f32, fs));
        let notches = NOTCH_TONES_HZ.map(|f| Goertzel::new(f, fs));
        Self { tones, notches, tone_acc: [0.0; 21], notch_acc: [0.0; 4], pos: 0, blocks: 0 }
    }

    pub fn push(&mut self, samples: &[i16]) {
        for &s in samples {
            let x = s as f32;
            for g in &mut self.tones {
                g.push(x);
            }
            for g in &mut self.notches {
                g.push(x);
            }
            self.pos += 1;
            if self.pos == PROBE_BLOCK {
                for (a, g) in self.tone_acc.iter_mut().zip(&mut self.tones) {
                    *a += g.power() as f64;
                    g.reset();
                }
                for (a, g) in self.notch_acc.iter_mut().zip(&mut self.notches) {
                    *a += g.power() as f64;
                    g.reset();
                }
                self.pos = 0;
                self.blocks += 1;
            }
        }
    }

    pub fn finish(&self) -> ProbeResult {
        let n = self.blocks.max(1) as f64;
        let mut tone_powers = [0.0f32; 21];
        for i in 0..21 {
            tone_powers[i] = (self.tone_acc[i] / n) as f32;
        }
        // Midband reference: average power of tones between 750 Hz and 2250 Hz (indices 4..12).
        let mid_sig: f64 = self.tone_acc[4..12].iter().sum::<f64>() / (8.0 * n);
        let noise_bin: f64 = self.notch_acc.iter().sum::<f64>() / (4.0 * n);
        // Each probing tone is 1/21 of total signal power in a 50 Hz DFT bin, whereas white
        // noise in 0..4000 Hz (80 bins) has 1/80 of total noise power per bin:
        // total_sig = 21 * mid_sig, total_noise = 80 * noise_bin.
        let total_sig = 21.0 * mid_sig;
        let total_noise = (80.0 * noise_bin).max(total_sig * 1e-5);
        let snr_db = (10.0 * (total_sig / total_noise).log10()) as f32;

        // Upper band edge: highest probing tone within 6 dB (1/4 power) of midband.
        let thresh = (mid_sig * 0.25) as f32;
        let mut high_edge_hz = 2400.0f32;
        for (i, &k) in PROBE_TONES_K.iter().enumerate() {
            if tone_powers[i] >= thresh {
                high_edge_hz = (k * 150) as f32;
            }
        }
        ProbeResult { snr_db, high_edge_hz, tone_powers }
    }
}

// ---------------------------------------------------------------------------------------
// Compact half-duplex parameter exchange frame (`MPh` / `Info0h`) with CRC-16

/// Half-duplex modulation parameter exchange message (V.34 §12 `MPh`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MphMessage {
    /// Selected primary channel bit rate (2400..=33600 in 2400 bps steps).
    pub max_bit_rate: u32,
    /// Control channel bit rate (1200 or 2400).
    pub control_rate: u16,
    /// Selected symbol rate.
    pub symbol_rate: SymbolRate,
    /// Use high carrier (true) or low carrier (false) from Table 2/V.34.
    pub high_carrier: bool,
    /// Acknowledge flag (set in the confirming `MPh'`).
    pub ack: bool,
}

impl MphMessage {
    /// Encode to 6 bytes (4 payload bytes + 2-byte CRC-16/CCITT).
    pub fn encode(&self) -> [u8; 6] {
        let rate_idx = ((self.max_bit_rate / 2400).clamp(1, 14)) as u8;
        let sr_idx = match self.symbol_rate {
            SymbolRate::S2400 => 0u8,
            SymbolRate::S2743 => 1,
            SymbolRate::S2800 => 2,
            SymbolRate::S3000 => 3,
            SymbolRate::S3200 => 4,
            SymbolRate::S3429 => 5,
        };
        let flags = (if self.control_rate >= 2400 { 1 } else { 0 })
            | (if self.high_carrier { 2 } else { 0 })
            | (if self.ack { 4 } else { 0 });
        let body = [0xA5, rate_idx, sr_idx, flags];
        let crc = crc16(&body);
        [body[0], body[1], body[2], body[3], crc as u8, (crc >> 8) as u8]
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 6 || bytes[0] != 0xA5 {
            return None;
        }
        let crc = u16::from_le_bytes([bytes[4], bytes[5]]);
        if crc16(&bytes[..4]) != crc {
            return None;
        }
        let rate_idx = bytes[1];
        if !(1..=14).contains(&rate_idx) {
            return None;
        }
        let symbol_rate = match bytes[2] {
            0 => SymbolRate::S2400,
            1 => SymbolRate::S2743,
            2 => SymbolRate::S2800,
            3 => SymbolRate::S3000,
            4 => SymbolRate::S3200,
            5 => SymbolRate::S3429,
            _ => return None,
        };
        let flags = bytes[3];
        Some(Self {
            max_bit_rate: rate_idx as u32 * 2400,
            control_rate: if flags & 1 != 0 { 2400 } else { 1200 },
            symbol_rate,
            high_carrier: flags & 2 != 0,
            ack: flags & 4 != 0,
        })
    }
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0x8408;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::sim::{Channel, Codec};

    #[test]
    fn probe_measures_clean_and_noisy_channels() {
        let mut g = ProbeGenerator::new(240);
        let mut audio = vec![0i16; 1920];
        g.generate(&mut audio);

        // Clean G.711 A-law channel -> high SNR, full 3750 Hz bandwidth -> 33600 bps.
        let clean = Channel::new(1).codec(Codec::ALaw).apply(&audio);
        let mut an = ProbeAnalyzer::new();
        an.push(&clean);
        let res = an.finish();
        assert!(res.snr_db > 30.0, "clean snr={}", res.snr_db);
        assert!(res.high_edge_hz >= 3600.0, "edge={}", res.high_edge_hz);
        assert_eq!(res.recommend(33600).bit_rate, 33600);

        // Noisy 20 dB SNR + telephone filter (3400 Hz cutoff) -> steps down automatically.
        let noisy = Channel::new(2).telephone_filter(true).snr_db(20.0).apply(&audio);
        let mut an2 = ProbeAnalyzer::new();
        an2.push(&noisy);
        let res2 = an2.finish();
        assert!(res2.snr_db < 26.0 && res2.snr_db > 14.0, "noisy snr={}", res2.snr_db);
        let rec = res2.recommend(33600);
        assert!(rec.bit_rate <= 21600 && rec.bit_rate >= 7200, "rec={rec:?}");
    }

    #[test]
    fn mph_roundtrip() {
        let m = MphMessage {
            max_bit_rate: 33600,
            control_rate: 1200,
            symbol_rate: SymbolRate::S3429,
            high_carrier: true,
            ack: false,
        };
        let raw = m.encode();
        assert_eq!(MphMessage::decode(&raw), Some(m));
        let mut bad = raw;
        bad[2] ^= 1;
        assert_eq!(MphMessage::decode(&bad), None);
    }
}
