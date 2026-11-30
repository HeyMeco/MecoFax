//! Call-establishment tones (ITU-T T.30 § 4.3 / § 5.2), tone detection and energy detection.
//!
//! * **CNG** (calling tone): 1100 Hz ± 38 Hz, 0.5 s on / 3 s off, repeated (T.30 § 4.3.1).
//! * **CED** (called station identification): 2100 Hz ± 15 Hz for 2.6 s to 4.0 s
//!   (T.30 § 4.3.2). T.30 requires at least 0.2 s of silence after answering before CED and
//!   75 ms ± 20 ms after it; those gaps are the caller's responsibility.
//!
//! The detector uses Goertzel filters on 12.5 ms blocks and compares the energy in the tone bin
//! with the total block energy, so a tone is only accepted when it dominates the signal
//! (speech, V.21 FSK and the fast modems spread their energy over a wide band).

use crate::common::{Goertzel, Nco, dbm0_to_amplitude, dbm0_to_power};
use crate::{DEFAULT_TX_LEVEL_DBM0, SAMPLE_RATE};

/// CNG frequency (Hz).
pub const CNG_HZ: f32 = 1100.0;
/// CED frequency (Hz).
pub const CED_HZ: f32 = 2100.0;
/// CNG on time (ms).
pub const CNG_ON_MS: u32 = 500;
/// CNG off time (ms).
pub const CNG_OFF_MS: u32 = 3000;
/// CED duration used by [`ToneGenerator::ced`] (ms); T.30 allows 2.6–4.0 s.
pub const CED_MS: u32 = 3000;

const RAMP: usize = 16; // 2 ms raised-cosine on/off ramps

/// Sine generator with optional on/off cadence and optional finite duration.
#[derive(Debug, Clone)]
pub struct ToneGenerator {
    nco: Nco,
    amp: f32,
    on: usize,
    /// Zero: continuous (no cadence).
    off: usize,
    /// Remaining number of on-periods (None = infinite).
    cycles_left: Option<u32>,
    pos: usize,
    done: bool,
}

impl ToneGenerator {
    /// Continuous tone of `duration_ms` (None = endless).
    pub fn new(freq_hz: f32, level_dbm0: f32, duration_ms: Option<u32>) -> Self {
        match duration_ms {
            Some(ms) => Self::with_cadence(freq_hz, level_dbm0, ms, 0, Some(1)),
            None => Self {
                nco: Nco::new(freq_hz, SAMPLE_RATE as f32),
                amp: dbm0_to_amplitude(level_dbm0),
                on: usize::MAX,
                off: 0,
                cycles_left: None,
                pos: 0,
                done: false,
            },
        }
    }

    /// Tone switched on for `on_ms` and off for `off_ms`, repeated `cycles` times
    /// (None = forever). With `cycles = Some(n)` the generator ends after the n-th on period
    /// (the final off period is not generated).
    pub fn with_cadence(freq_hz: f32, level_dbm0: f32, on_ms: u32, off_ms: u32, cycles: Option<u32>) -> Self {
        Self {
            nco: Nco::new(freq_hz, SAMPLE_RATE as f32),
            amp: dbm0_to_amplitude(level_dbm0),
            on: (on_ms as usize * SAMPLE_RATE as usize / 1000).max(1),
            off: off_ms as usize * SAMPLE_RATE as usize / 1000,
            cycles_left: cycles,
            pos: 0,
            done: cycles == Some(0),
        }
    }

    /// CNG: 1100 Hz, 0.5 s on / 3 s off, repeating forever, at the default level.
    pub fn cng() -> Self {
        Self::with_cadence(CNG_HZ, DEFAULT_TX_LEVEL_DBM0, CNG_ON_MS, CNG_OFF_MS, None)
    }

    /// CED: 2100 Hz for 3 s at the default level.
    pub fn ced() -> Self {
        Self::new(CED_HZ, DEFAULT_TX_LEVEL_DBM0, Some(CED_MS))
    }

    /// Change the output level.
    pub fn set_level(&mut self, dbm0: f32) {
        self.amp = dbm0_to_amplitude(dbm0);
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Fill `out`; returns the number of samples written. Fewer than `out.len()` means a
    /// finite tone has ended (the rest of `out` is untouched).
    pub fn generate(&mut self, out: &mut [i16]) -> usize {
        let mut n = 0;
        while n < out.len() && !self.done {
            let v = if self.pos < self.on {
                let env = if self.on == usize::MAX {
                    if self.pos < RAMP { ramp(self.pos) } else { 1.0 }
                } else if self.pos < RAMP {
                    ramp(self.pos)
                } else if self.on - self.pos <= RAMP {
                    ramp(self.on - self.pos - 1)
                } else {
                    1.0
                };
                self.nco.next_sin() * self.amp * env
            } else {
                0.0
            };
            out[n] = crate::common::sat16(v);
            n += 1;
            if self.on != usize::MAX {
                self.pos += 1;
                if self.pos == self.on {
                    if let Some(c) = self.cycles_left.as_mut() {
                        *c = c.saturating_sub(1);
                        if *c == 0 {
                            self.done = true;
                        }
                    }
                    if self.off == 0 {
                        self.pos = 0;
                    }
                } else if self.pos >= self.on + self.off {
                    self.pos = 0;
                }
            } else if self.pos < RAMP {
                self.pos += 1;
            }
        }
        n
    }
}

fn ramp(i: usize) -> f32 {
    0.5 - 0.5 * (core::f32::consts::PI * (i as f32 + 0.5) / RAMP as f32).cos()
}

/// A tone reported by [`ToneDetector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetectedTone {
    /// 1100 Hz calling tone.
    Cng,
    /// 2100 Hz answer tone (also matches ANSam).
    Ced,
    /// A tone of a detector created with [`ToneDetector::with_frequency`].
    Frequency(u32),
}

/// Detection block length: 12.5 ms (80 Hz bin width).
const BLOCK: usize = 100;

#[derive(Debug, Clone)]
struct Target {
    kind: DetectedTone,
    bins: Vec<Goertzel>,
    min_blocks: u32,
    run: u32,
    misses: u32,
    reported: bool,
}

/// Goertzel tone detector. Reports each tone once per onset, after it has been present for
/// the minimum duration.
#[derive(Debug, Clone)]
pub struct ToneDetector {
    targets: Vec<Target>,
    pos: usize,
    energy: f32,
    min_power: f32,
    ratio: f32,
}

impl Default for ToneDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl ToneDetector {
    /// Detects CNG (min 400 ms) and CED (min 500 ms).
    pub fn new() -> Self {
        let mut d = Self::empty();
        d.add(DetectedTone::Cng, CNG_HZ, 25.0, 400);
        d.add(DetectedTone::Ced, CED_HZ, 15.0, 500);
        d
    }

    /// Detector for CNG only.
    pub fn cng() -> Self {
        let mut d = Self::empty();
        d.add(DetectedTone::Cng, CNG_HZ, 25.0, 400);
        d
    }

    /// Detector for CED only.
    pub fn ced() -> Self {
        let mut d = Self::empty();
        d.add(DetectedTone::Ced, CED_HZ, 15.0, 500);
        d
    }

    /// Detector for a single arbitrary frequency, reported as [`DetectedTone::Frequency`].
    pub fn with_frequency(freq_hz: f32, min_duration_ms: u32) -> Self {
        let mut d = Self::empty();
        d.add(DetectedTone::Frequency(freq_hz.round() as u32), freq_hz, 25.0, min_duration_ms);
        d
    }

    fn empty() -> Self {
        Self { targets: Vec::new(), pos: 0, energy: 0.0, min_power: dbm0_to_power(-43.0), ratio: 0.6 }
    }

    fn add(&mut self, kind: DetectedTone, f: f32, spread: f32, min_ms: u32) {
        let fs = SAMPLE_RATE as f32;
        let bins = vec![Goertzel::new(f - spread, fs), Goertzel::new(f, fs), Goertzel::new(f + spread, fs)];
        let block_ms = BLOCK as f32 * 1000.0 / fs;
        let min_blocks = ((min_ms as f32 / block_ms).ceil() as u32).max(1);
        self.targets.push(Target { kind, bins, min_blocks, run: 0, misses: 0, reported: false });
    }

    /// Minimum tone level (default -43 dBm0).
    pub fn set_min_level_dbm0(&mut self, dbm0: f32) {
        self.min_power = dbm0_to_power(dbm0);
    }

    /// Fraction of the block energy that must be in the tone bin (default 0.6).
    pub fn set_purity(&mut self, ratio: f32) {
        self.ratio = ratio;
    }

    pub fn reset(&mut self) {
        self.pos = 0;
        self.energy = 0.0;
        for t in &mut self.targets {
            t.bins.iter_mut().for_each(|g| g.reset());
            t.run = 0;
            t.misses = 0;
            t.reported = false;
        }
    }

    /// True while a tone of `kind` is currently being received (after it was reported).
    pub fn is_present(&self, kind: DetectedTone) -> bool {
        self.targets.iter().any(|t| t.kind == kind && t.reported)
    }

    /// Process audio; returns tones whose onset was confirmed during this call.
    pub fn process(&mut self, samples: &[i16]) -> Vec<DetectedTone> {
        let mut out = Vec::new();
        for &s in samples {
            let x = s as f32;
            self.energy += x * x;
            for t in &mut self.targets {
                for g in &mut t.bins {
                    g.push(x);
                }
            }
            self.pos += 1;
            if self.pos == BLOCK {
                self.end_block(&mut out);
            }
        }
        out
    }

    fn end_block(&mut self, out: &mut Vec<DetectedTone>) {
        let mean_power = self.energy / BLOCK as f32;
        let loud = mean_power >= self.min_power;
        // |X|^2 for a pure on-bin tone of power P is P * N^2 / 2 -> normalise to [0, 1]
        let norm = self.energy * BLOCK as f32 / 2.0;
        for t in &mut self.targets {
            let best = t.bins.iter().map(|g| g.power()).fold(0.0f32, f32::max);
            let hit = loud && norm > 0.0 && best / norm >= self.ratio;
            t.bins.iter_mut().for_each(|g| g.reset());
            if hit {
                t.run += 1;
                t.misses = 0;
                if !t.reported && t.run >= t.min_blocks {
                    t.reported = true;
                    out.push(t.kind);
                }
            } else {
                t.misses += 1;
                // tolerate a single dropped block inside a tone
                if t.misses >= 2 {
                    t.run = 0;
                    t.reported = false;
                }
            }
        }
        self.energy = 0.0;
        self.pos = 0;
    }
}

/// Block energy detector with hysteresis (e.g. for silence detection in a front-end).
#[derive(Debug, Clone)]
pub struct EnergyDetector {
    block: usize,
    pos: usize,
    acc: f64,
    on_power: f32,
    off_power: f32,
    off_blocks: u32,
    below: u32,
    active: bool,
    level: f32,
}

impl Default for EnergyDetector {
    fn default() -> Self {
        Self::new(-43.0, -48.0)
    }
}

impl EnergyDetector {
    /// Detector on 10 ms blocks: becomes active when a block exceeds `on_dbm0`, inactive after
    /// two consecutive blocks below `off_dbm0`.
    pub fn new(on_dbm0: f32, off_dbm0: f32) -> Self {
        Self {
            block: 80,
            pos: 0,
            acc: 0.0,
            on_power: dbm0_to_power(on_dbm0),
            off_power: dbm0_to_power(off_dbm0),
            off_blocks: 2,
            below: 0,
            active: false,
            level: -100.0,
        }
    }

    /// Number of consecutive quiet blocks needed to declare silence.
    pub fn set_off_blocks(&mut self, n: u32) {
        self.off_blocks = n.max(1);
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Level of the last complete block in dBm0.
    pub fn level_dbm0(&self) -> f32 {
        self.level
    }

    pub fn reset(&mut self) {
        self.pos = 0;
        self.acc = 0.0;
        self.below = 0;
        self.active = false;
        self.level = -100.0;
    }

    /// Process samples. Returns `Some(new_state)` if the state changed during this call
    /// (the last change if there were several).
    pub fn process(&mut self, samples: &[i16]) -> Option<bool> {
        let mut change = None;
        for &s in samples {
            self.acc += (s as f64) * (s as f64);
            self.pos += 1;
            if self.pos == self.block {
                let p = (self.acc / self.block as f64) as f32;
                self.level = crate::common::power_to_dbm0(p);
                self.acc = 0.0;
                self.pos = 0;
                if self.active {
                    if p < self.off_power {
                        self.below += 1;
                        if self.below >= self.off_blocks {
                            self.active = false;
                            change = Some(false);
                        }
                    } else {
                        self.below = 0;
                    }
                } else if p >= self.on_power {
                    self.active = true;
                    self.below = 0;
                    change = Some(true);
                }
            }
        }
        change
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{Rng, level_dbm0};

    fn gen_tone(g: &mut ToneGenerator, n: usize) -> Vec<i16> {
        let mut v = vec![0i16; n];
        let k = g.generate(&mut v);
        v.truncate(k);
        v
    }

    #[test]
    fn cng_cadence_and_level() {
        let mut g = ToneGenerator::cng();
        let v = gen_tone(&mut g, 8000 * 7);
        assert_eq!(v.len(), 8000 * 7);
        let on = &v[100..3900];
        assert!((level_dbm0(on) - DEFAULT_TX_LEVEL_DBM0).abs() < 0.2, "{}", level_dbm0(on));
        assert!(v[4000..4000 + 24000].iter().all(|&s| s == 0));
        assert!(level_dbm0(&v[28000..32000]) > -11.0);
    }

    #[test]
    fn ced_finite() {
        let mut g = ToneGenerator::ced();
        let v = gen_tone(&mut g, 8000 * 5);
        assert_eq!(v.len(), 24000);
        assert!(g.is_done());
        let mut out = [0i16; 10];
        assert_eq!(g.generate(&mut out), 0);
    }

    #[test]
    fn detects_cng_and_ced_once_per_onset() {
        let mut d = ToneDetector::new();
        let mut g = ToneGenerator::cng();
        let v = gen_tone(&mut g, 8000 * 8); // bursts at 0, 3.5 and 7.0 s
        let mut det = Vec::new();
        for c in v.chunks(160) {
            det.extend(d.process(c));
        }
        assert_eq!(det, vec![DetectedTone::Cng; 3]);
        let mut d = ToneDetector::new();
        let v = gen_tone(&mut ToneGenerator::ced(), 8000 * 4);
        assert_eq!(d.process(&v), vec![DetectedTone::Ced]);
    }

    #[test]
    fn detects_offset_tones_in_noise() {
        for &(f, kind) in &[(1062.0f32, DetectedTone::Cng), (1138.0, DetectedTone::Cng), (2085.0, DetectedTone::Ced), (2115.0, DetectedTone::Ced)] {
            let mut g = ToneGenerator::new(f, -35.0, Some(1000));
            let v = gen_tone(&mut g, 8000);
            let v = crate::common::sim::Channel::new(5).snr_db(15.0).codec(crate::common::sim::Codec::ALaw).apply(&v);
            let mut d = ToneDetector::new();
            assert_eq!(d.process(&v), vec![kind], "f {f}");
        }
    }

    #[test]
    fn short_tone_not_detected() {
        let mut d = ToneDetector::new();
        let v = gen_tone(&mut ToneGenerator::new(1100.0, -10.0, Some(300)), 4000);
        assert!(d.process(&v).is_empty());
    }

    #[test]
    fn no_detection_on_noise_or_wrong_tone() {
        let mut rng = Rng::new(9);
        let noise: Vec<i16> = (0..32000).map(|_| (rng.gaussian() * 3000.0) as i16).collect();
        let mut d = ToneDetector::new();
        assert!(d.process(&noise).is_empty());
        let v = gen_tone(&mut ToneGenerator::new(1300.0, -10.0, Some(2000)), 16000);
        assert!(d.process(&v).is_empty());
        let v = gen_tone(&mut ToneGenerator::new(1800.0, -10.0, Some(2000)), 16000);
        assert!(d.process(&v).is_empty());
        // two equal tones (e.g. 1100 + 1650) — not a pure tone
        let mut a = ToneGenerator::new(1100.0, -13.0, Some(1000));
        let mut b = ToneGenerator::new(1650.0, -13.0, Some(1000));
        let va = gen_tone(&mut a, 8000);
        let vb = gen_tone(&mut b, 8000);
        let mix: Vec<i16> = va.iter().zip(&vb).map(|(x, y)| x + y).collect();
        assert!(d.process(&mix).is_empty());
    }

    #[test]
    fn generic_frequency() {
        let mut d = ToneDetector::with_frequency(1650.0, 100);
        let v = gen_tone(&mut ToneGenerator::new(1650.0, -20.0, Some(300)), 2400);
        assert_eq!(d.process(&v), vec![DetectedTone::Frequency(1650)]);
    }

    #[test]
    fn energy_detector() {
        let mut e = EnergyDetector::default();
        assert_eq!(e.process(&[0; 800]), None);
        let v = gen_tone(&mut ToneGenerator::new(1000.0, -40.0, Some(100)), 800);
        assert_eq!(e.process(&v[..400]), Some(true));
        assert!((e.level_dbm0() + 40.0).abs() < 0.5, "{}", e.level_dbm0());
        assert_eq!(e.process(&v[400..]), None);
        let v = gen_tone(&mut ToneGenerator::new(1000.0, -46.0, Some(100)), 800);
        assert_eq!(e.process(&v), None); // hysteresis
        assert_eq!(e.process(&[0; 800]), Some(false));
    }
}
