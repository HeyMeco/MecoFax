//! Telephone channel simulator and loopback helpers for testing the modems.
//!
//! The simulator applies, in this order: level change (relative to the modems' nominal
//! transmit level), a telephone channel filter (300–3400 Hz band-pass with group delay
//! distortion), a carrier frequency offset and random carrier phase (via an analytic signal),
//! a sample clock offset (windowed-sinc interpolating resampler), random leading silence,
//! additive white Gaussian noise at a given SNR (signal power measured over the active part,
//! noise over the full 0–4 kHz band), and G.711 A-law or µ-law quantisation.
//!
//! It contains its own small G.711 codec and PRNG so it does not depend on other modules.

use crate::{BitSink, BitSource, DEFAULT_TX_LEVEL_DBM0, RxModem, RxStatus, TxModem};
use std::f64::consts::PI;

/// G.711 companding law used by the channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Law {
    /// No companding (16-bit linear).
    Linear,
    #[default]
    ALaw,
    MuLaw,
}

/// G.711 A-law encoder (16-bit linear input).
pub fn alaw_encode(pcm: i16) -> u8 {
    let mut x = (pcm as i32) >> 3;
    let sign = if x >= 0 {
        0x80
    } else {
        x = -x - 1;
        0
    };
    let x = x.min(4095);
    let code = if x < 32 {
        x >> 1
    } else {
        let mut seg = 1;
        while x >= (32 << seg) {
            seg += 1;
        }
        (seg << 4) | ((x >> seg) & 0x0f)
    };
    ((sign | code) ^ 0x55) as u8
}

/// G.711 A-law decoder (16-bit linear output).
pub fn alaw_decode(a: u8) -> i16 {
    let c = (a ^ 0x55) as i32;
    let seg = (c >> 4) & 7;
    let mant = c & 0x0f;
    let mag = if seg == 0 { (mant << 1) + 1 } else { ((mant | 16) << seg) + (1 << (seg - 1)) };
    let v = mag << 3;
    if c & 0x80 != 0 { v as i16 } else { (-v) as i16 }
}

/// G.711 µ-law encoder (16-bit linear input).
pub fn ulaw_encode(pcm: i16) -> u8 {
    let mut x = (pcm as i32) >> 2;
    let sign = if x < 0 {
        x = -x;
        0x80
    } else {
        0
    };
    let mag = x.min(8158) + 33;
    let mut seg = 0;
    while mag >= (64 << seg) {
        seg += 1;
    }
    let mant = (mag >> (seg + 1)) & 0x0f;
    !((sign | (seg << 4) | mant) as u8)
}

/// G.711 µ-law decoder (16-bit linear output).
pub fn ulaw_decode(u: u8) -> i16 {
    let c = !u as i32;
    let seg = (c >> 4) & 7;
    let mant = c & 0x0f;
    let mag = ((((mant << 1) + 33) << seg) - 33) << 2;
    if c & 0x80 != 0 { (-mag) as i16 } else { mag as i16 }
}

/// Small deterministic PRNG (SplitMix64) with Gaussian samples.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn gauss(&mut self) -> f64 {
        let u1 = self.uniform().max(1e-300);
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
    }
    pub fn bit(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }
    pub fn bits(&mut self, n: usize) -> Vec<bool> {
        (0..n).map(|_| self.bit()).collect()
    }
}

/// Channel impairments.
#[derive(Debug, Clone)]
pub struct ChannelConfig {
    pub law: Law,
    /// Received signal level in dBm0 (the modems transmit at
    /// [`DEFAULT_TX_LEVEL_DBM0`]).
    pub level_dbm0: f32,
    /// Signal-to-noise ratio in dB (full band), `None` for no added noise.
    pub snr_db: Option<f32>,
    pub freq_offset_hz: f64,
    /// Transmitter sample clock offset in ppm.
    pub clock_ppm: f64,
    /// Apply the telephone channel filter.
    pub telephone: bool,
    /// Up to this many samples of random leading silence.
    pub max_leading_silence: usize,
    /// Trailing silence appended (samples).
    pub trailing_silence: usize,
    /// Random initial carrier phase.
    pub random_phase: bool,
    pub seed: u64,
}

impl Default for ChannelConfig {
    fn default() -> Self {
        ChannelConfig {
            law: Law::ALaw,
            level_dbm0: DEFAULT_TX_LEVEL_DBM0,
            snr_db: None,
            freq_offset_hz: 0.0,
            clock_ppm: 0.0,
            telephone: false,
            max_leading_silence: 800,
            trailing_silence: 1600,
            random_phase: true,
            seed: 1,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a0: f64, a1: f64, a2: f64) -> Self {
        Biquad { b: [b[0] / a0, b[1] / a0, b[2] / a0], a: [a1 / a0, a2 / a0], z: [0.0; 2] }
    }
    fn params(f0: f64, q: f64) -> (f64, f64) {
        let w0 = 2.0 * PI * f0 / 8000.0;
        (w0.cos(), w0.sin() / (2.0 * q))
    }
    fn highpass(f0: f64, q: f64) -> Self {
        let (c, al) = Self::params(f0, q);
        Self::new([(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0], 1.0 + al, -2.0 * c, 1.0 - al)
    }
    fn lowpass(f0: f64, q: f64) -> Self {
        let (c, al) = Self::params(f0, q);
        Self::new([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], 1.0 + al, -2.0 * c, 1.0 - al)
    }
    fn allpass(f0: f64, q: f64) -> Self {
        let (c, al) = Self::params(f0, q);
        Self::new([1.0 - al, -2.0 * c, 1.0 + al], 1.0 + al, -2.0 * c, 1.0 - al)
    }
    fn run(&mut self, x: f64) -> f64 {
        // Transposed direct form II.
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The telephone channel filter: 4th-order Butterworth high-pass at 300 Hz and low-pass at
/// 3400 Hz, plus all-pass sections adding group delay towards both band edges.
pub fn telephone_filter() -> Vec<impl FnMut(f64) -> f64> {
    let sections = vec![
        Biquad::highpass(300.0, 0.5412),
        Biquad::highpass(300.0, 1.3066),
        Biquad::lowpass(3400.0, 0.5412),
        Biquad::lowpass(3400.0, 1.3066),
        Biquad::allpass(500.0, 0.8),
        Biquad::allpass(3200.0, 0.8),
    ];
    sections.into_iter().map(|mut b| move |x| b.run(x)).collect()
}

/// Group delay (ms) of the telephone filter at `f` Hz, measured numerically.
pub fn telephone_group_delay_ms(f: f64) -> f64 {
    let phase = |f: f64| {
        let n = 8000;
        let mut filt = telephone_filter();
        let mut re = 0.0;
        let mut im = 0.0;
        for k in 0..n {
            let x = (2.0 * PI * f * k as f64 / 8000.0).cos();
            let mut y = x;
            for s in filt.iter_mut() {
                y = s(y);
            }
            if k >= n / 2 {
                let w = 2.0 * PI * f * k as f64 / 8000.0;
                re += y * w.cos();
                im += y * w.sin();
            }
        }
        (-im).atan2(re)
    };
    let df = 2.0;
    let mut d = phase(f + df) - phase(f - df);
    while d > PI {
        d -= 2.0 * PI;
    }
    while d < -PI {
        d += 2.0 * PI;
    }
    -d / (2.0 * PI * 2.0 * df) * 1000.0
}

fn hilbert_taps(half: usize) -> Vec<f64> {
    let mut h = vec![0.0; 2 * half + 1];
    for n in -(half as i64)..=(half as i64) {
        if n % 2 != 0 {
            let w = 0.5 + 0.5 * (PI * n as f64 / (half as f64 + 1.0)).cos();
            h[(n + half as i64) as usize] = 2.0 / (PI * n as f64) * w;
        }
    }
    h
}

fn sinc_interp(x: &[f64], t: f64) -> f64 {
    const HALF: i64 = 24;
    let n0 = t.floor() as i64;
    let mut acc = 0.0;
    for k in (n0 - HALF + 1)..=(n0 + HALF) {
        if k < 0 || k as usize >= x.len() {
            continue;
        }
        let d = t - k as f64;
        let s = if d.abs() < 1e-12 { 1.0 } else { (PI * d).sin() / (PI * d) };
        let w = 0.42 + 0.5 * (PI * d / HALF as f64).cos() + 0.08 * (2.0 * PI * d / HALF as f64).cos();
        acc += x[k as usize] * s * w;
    }
    acc
}

/// Pass `input` through the simulated channel.
pub fn channel(cfg: &ChannelConfig, input: &[i16]) -> Vec<i16> {
    let mut rng = Rng::new(cfg.seed);
    let gain = 10f64.powf((cfg.level_dbm0 - DEFAULT_TX_LEVEL_DBM0) as f64 / 20.0);
    let mut x: Vec<f64> = input.iter().map(|&v| v as f64 * gain).collect();
    x.extend(std::iter::repeat_n(0.0, cfg.trailing_silence));
    if cfg.telephone {
        let mut f = telephone_filter();
        for v in x.iter_mut() {
            let mut y = *v;
            for s in f.iter_mut() {
                y = s(y);
            }
            *v = y;
        }
    }
    if cfg.freq_offset_hz != 0.0 || cfg.random_phase {
        let phase0 = if cfg.random_phase { rng.uniform() * 2.0 * PI } else { 0.0 };
        let half = 63usize;
        let h = hilbert_taps(half);
        let mut y = vec![0.0; x.len()];
        for n in 0..x.len() {
            let mut q = 0.0;
            for (i, &hv) in h.iter().enumerate() {
                if hv == 0.0 {
                    continue;
                }
                let k = n as i64 + half as i64 - i as i64;
                if k >= 0 && (k as usize) < x.len() {
                    q += hv * x[k as usize];
                }
            }
            let ph = phase0 + 2.0 * PI * cfg.freq_offset_hz * n as f64 / 8000.0;
            y[n] = x[n] * ph.cos() - q * ph.sin();
        }
        x = y;
    }
    if cfg.clock_ppm != 0.0 {
        let r = 1.0 + cfg.clock_ppm * 1e-6;
        let n_out = ((x.len() as f64 - 1.0) / r).floor() as usize;
        x = (0..n_out).map(|n| sinc_interp(&x, n as f64 * r)).collect();
    }
    let lead = if cfg.max_leading_silence > 0 {
        (rng.next_u64() % cfg.max_leading_silence as u64) as usize
    } else {
        0
    };
    let mut y = vec![0.0; lead];
    y.extend_from_slice(&x);
    if let Some(snr) = cfg.snr_db {
        let first = y.iter().position(|v| v.abs() > 1.0).unwrap_or(0);
        let last = y.iter().rposition(|v| v.abs() > 1.0).unwrap_or(y.len() - 1);
        let p = y[first..=last].iter().map(|v| v * v).sum::<f64>() / (last - first + 1) as f64;
        let sigma = (p / 10f64.powf(snr as f64 / 10.0)).sqrt();
        for v in y.iter_mut() {
            *v += sigma * rng.gauss();
        }
    }
    y.into_iter()
        .map(|v| {
            let s = v.round().clamp(-32768.0, 32767.0) as i16;
            match cfg.law {
                Law::Linear => s,
                Law::ALaw => alaw_decode(alaw_encode(s)),
                Law::MuLaw => ulaw_decode(ulaw_encode(s)),
            }
        })
        .collect()
}

/// A [`BitSource`] over a vector of bits.
#[derive(Debug, Clone, Default)]
pub struct VecBitSource {
    pub bits: Vec<bool>,
    pub pos: usize,
}

impl VecBitSource {
    pub fn new(bits: Vec<bool>) -> Self {
        VecBitSource { bits, pos: 0 }
    }
}

impl BitSource for VecBitSource {
    fn next_bit(&mut self) -> Option<bool> {
        let b = self.bits.get(self.pos).copied();
        self.pos += 1;
        b
    }
}

/// A [`BitSink`] recording bits and status events (with the bit count at the time).
#[derive(Debug, Clone, Default)]
pub struct CollectSink {
    pub bits: Vec<bool>,
    pub events: Vec<(usize, RxStatus)>,
}

impl BitSink for CollectSink {
    fn put_bit(&mut self, bit: bool) {
        self.bits.push(bit);
    }
    fn status(&mut self, status: RxStatus) {
        self.events.push((self.bits.len(), status));
    }
}

impl CollectSink {
    pub fn count(&self, s: RxStatus) -> usize {
        self.events.iter().filter(|e| e.1 == s).count()
    }
}

/// Run a transmitter to completion in 20 ms blocks.
pub fn transmit(tx: &mut dyn TxModem, bits: &[bool]) -> Vec<i16> {
    let mut src = VecBitSource::new(bits.to_vec());
    let mut out = Vec::new();
    let mut buf = [0i16; crate::FRAME_SAMPLES];
    loop {
        let n = tx.generate(&mut src, &mut buf);
        out.extend_from_slice(&buf[..n]);
        if n < buf.len() {
            break;
        }
        assert!(out.len() < 8000 * 600, "transmitter does not terminate");
    }
    assert!(tx.is_done());
    out
}

/// Feed audio to a receiver in 20 ms blocks.
pub fn receive(rx: &mut dyn RxModem, audio: &[i16], sink: &mut CollectSink) {
    for chunk in audio.chunks(crate::FRAME_SAMPLES) {
        rx.process(chunk, sink);
    }
}

/// Locate `sent` in `received` (searching for its first 64 bits) and count bit errors over
/// its whole length (missing bits count as errors). `None` if the start was not found.
pub fn count_errors(sent: &[bool], received: &[bool]) -> Option<(usize, usize)> {
    let key = sent.len().min(64);
    if received.len() < key {
        return None;
    }
    let start = (0..=received.len() - key).find(|&i| received[i..i + key] == sent[..key])?;
    let got = &received[start..];
    let mut errs = sent.len().saturating_sub(got.len());
    errs += sent.iter().zip(got.iter()).filter(|(a, b)| a != b).count();
    Some((start, errs))
}

/// Result of a [`loopback`] run.
#[derive(Debug, Clone)]
pub struct Loopback {
    pub events: Vec<(usize, RxStatus)>,
    /// `(offset of the data in the received bits, bit errors)`; `None` if the data was
    /// not found.
    pub errors: Option<(usize, usize)>,
    pub received_bits: usize,
    pub quality: Option<f32>,
    pub audio_samples: usize,
}

impl Loopback {
    pub fn trained(&self) -> bool {
        self.events.iter().filter(|e| e.1 == RxStatus::TrainingSucceeded).count() == 1
    }
    /// Trained exactly once and received all data without errors.
    pub fn perfect(&self) -> bool {
        self.trained() && matches!(self.errors, Some((_, 0)))
    }
}

/// Transmit `bits` with `tx`, pass through the channel and receive with `rx`.
pub fn loopback(
    tx: &mut dyn TxModem,
    rx: &mut dyn RxModem,
    cfg: &ChannelConfig,
    bits: &[bool],
) -> Loopback {
    let audio = transmit(tx, bits);
    let line = channel(cfg, &audio);
    let mut sink = CollectSink::default();
    receive(rx, &line, &mut sink);
    Loopback {
        errors: count_errors(bits, &sink.bits),
        received_bits: sink.bits.len(),
        events: sink.events,
        quality: rx.signal_quality(),
        audio_samples: line.len(),
    }
}

/// A sine tone at `dbm0`.
pub fn tone(freq: f64, dbm0: f32, samples: usize) -> Vec<i16> {
    let a = crate::qam::filters::dbm0_to_rms(dbm0) as f64 * std::f64::consts::SQRT_2;
    (0..samples).map(|n| (a * (2.0 * PI * freq * n as f64 / 8000.0).sin()).round() as i16).collect()
}

/// White Gaussian noise at `dbm0`.
pub fn noise(dbm0: f32, samples: usize, seed: u64) -> Vec<i16> {
    let mut rng = Rng::new(seed);
    let s = crate::qam::filters::dbm0_to_rms(dbm0) as f64;
    (0..samples).map(|_| (s * rng.gauss()).round().clamp(-32768.0, 32767.0) as i16).collect()
}

/// V.21 channel 2 FSK (300 bit/s, mark 1650 Hz, space 1850 Hz, continuous phase), as used
/// for T.30 control messages.
pub fn v21_fsk(bits: &[bool], dbm0: f32) -> Vec<i16> {
    let a = crate::qam::filters::dbm0_to_rms(dbm0) as f64 * std::f64::consts::SQRT_2;
    let mut ph = 0.0f64;
    let mut out = Vec::with_capacity(bits.len() * 80 / 3 + 1);
    let mut t = 0.0f64;
    let mut i = 0usize;
    while i < bits.len() {
        let f = if bits[i] { 1650.0 } else { 1850.0 };
        ph += 2.0 * PI * f / 8000.0;
        out.push((a * ph.sin()).round() as i16);
        t += 300.0 / 8000.0;
        if t >= 1.0 {
            t -= 1.0;
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g711_roundtrip() {
        for v in [-32768i32, -20000, -1000, -33, -1, 0, 1, 7, 100, 1000, 5000, 32767] {
            let v = v as i16;
            let a = alaw_decode(alaw_encode(v)) as i32;
            let u = ulaw_decode(ulaw_encode(v)) as i32;
            let tol = (v as i32).abs() / 16 + 20;
            assert!((a - v as i32).abs() <= tol, "alaw {v} {a}");
            assert!((u - v as i32).abs() <= tol, "ulaw {v} {u}");
        }
        for c in 0..=255u8 {
            assert_eq!(alaw_encode(alaw_decode(c)), c);
            let d = ulaw_decode(c);
            assert_eq!(ulaw_decode(ulaw_encode(d)), d);
        }
    }
}
