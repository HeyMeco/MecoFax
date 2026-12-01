//! CNG/CED/ANSam tone generation and detection (Goertzel) for the audio front-end.
use mecofax_dsp::v8::AnsamGenerator;

use crate::Tone;

const SR: f32 = 8000.0;
/// Tone amplitude: about -10 dBm0 for G.711 (0 dBm0 sine peak ≈ 22780).
pub const TONE_AMPLITUDE: f32 = 7200.0;

/// Sine or V.8 ANSam tone generator with an optional on/off cadence.
#[derive(Debug, Clone)]
pub struct ToneGenerator {
    phase: f32,
    step: f32,
    amp: f32,
    on: usize,
    period: usize,
    pos: usize,
    /// Total samples to generate (`None` = forever).
    total: Option<usize>,
    emitted: usize,
    ansam: Option<AnsamGenerator>,
}

impl ToneGenerator {
    /// CNG: 1100 Hz, 0.5 s on / 3 s off, repeating forever.
    pub fn cng() -> Self {
        Self::new(1100.0, 4000, 4000 + 24000, None)
    }
    /// CED: 2100 Hz for 3 s.
    pub fn ced() -> Self {
        Self::new(2100.0, 24000, 24000, Some(24000))
    }
    /// V.8 ANSam: 2100 Hz with 15 Hz AM and 450 ms phase reversals for 3 s.
    pub fn ansam() -> Self {
        Self {
            phase: 0.0,
            step: 0.0,
            amp: 0.0,
            on: 24000,
            period: 24000,
            pos: 0,
            total: Some(24000),
            emitted: 0,
            ansam: Some(AnsamGenerator::new(3000)),
        }
    }
    pub fn for_tone(t: Tone) -> Self {
        match t {
            Tone::Cng => Self::cng(),
            Tone::Ced => Self::ced(),
            Tone::Ansam => Self::ansam(),
        }
    }
    pub fn new(freq: f32, on: usize, period: usize, total: Option<usize>) -> Self {
        Self {
            phase: 0.0,
            step: std::f32::consts::TAU * freq / SR,
            amp: TONE_AMPLITUDE,
            on,
            period: period.max(1),
            pos: 0,
            total,
            emitted: 0,
            ansam: None,
        }
    }

    pub fn is_done(&self) -> bool {
        if let Some(a) = &self.ansam {
            return a.is_done();
        }
        self.total.is_some_and(|t| self.emitted >= t)
    }

    /// Fill `out`; returns the number of samples written (less than `out.len()` when the
    /// tone ends).
    pub fn fill(&mut self, out: &mut [i16]) -> usize {
        if let Some(a) = &mut self.ansam {
            return a.generate(out);
        }
        let mut n = 0;
        for s in out.iter_mut() {
            if self.is_done() {
                break;
            }
            *s = if self.pos < self.on {
                let v = self.phase.sin() * self.amp;
                self.phase += self.step;
                if self.phase > std::f32::consts::TAU {
                    self.phase -= std::f32::consts::TAU;
                }
                v as i16
            } else {
                0
            };
            self.pos = (self.pos + 1) % self.period;
            self.emitted += 1;
            n += 1;
        }
        n
    }
}

/// Goertzel filter for one frequency over fixed windows.
#[derive(Debug, Clone)]
struct Goertzel {
    coeff: f32,
    s1: f32,
    s2: f32,
}

impl Goertzel {
    fn new(freq: f32, n: usize) -> Self {
        let k = (n as f32 * freq / SR).round();
        Self { coeff: 2.0 * (std::f32::consts::TAU * k / n as f32).cos(), s1: 0.0, s2: 0.0 }
    }
    fn push(&mut self, x: f32) {
        let s = x + self.coeff * self.s1 - self.s2;
        self.s2 = self.s1;
        self.s1 = s;
    }
    fn power(&mut self) -> f32 {
        let p = self.s1 * self.s1 + self.s2 * self.s2 - self.coeff * self.s1 * self.s2;
        self.s1 = 0.0;
        self.s2 = 0.0;
        p
    }
}

const WINDOW: usize = 160;
/// Consecutive windows (20 ms each) a tone must be present.
const MIN_WINDOWS: u32 = 10;
/// Minimum mean power per sample (≈ -43 dBm0 sine).
const MIN_POWER: f32 = 2000.0;

/// Detects CNG (1100 Hz) and CED (2100 Hz). Reports each tone once per burst after
/// 200 ms of presence. Accepts any block length.
#[derive(Debug, Clone)]
pub struct ToneDetector {
    g1100: Goertzel,
    g2100: Goertzel,
    energy: f32,
    n: usize,
    cng_count: u32,
    ced_count: u32,
}

impl Default for ToneDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl ToneDetector {
    pub fn new() -> Self {
        Self {
            g1100: Goertzel::new(1100.0, WINDOW),
            g2100: Goertzel::new(2100.0, WINDOW),
            energy: 0.0,
            n: 0,
            cng_count: 0,
            ced_count: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Process samples; calls `found` for each newly detected tone.
    pub fn process(&mut self, samples: &[i16], mut found: impl FnMut(Tone)) {
        for &s in samples {
            let x = s as f32;
            self.g1100.push(x);
            self.g2100.push(x);
            self.energy += x * x;
            self.n += 1;
            if self.n == WINDOW {
                let e = self.energy;
                let p1 = self.g1100.power();
                let p2 = self.g2100.power();
                self.energy = 0.0;
                self.n = 0;
                let loud = e / WINDOW as f32 > MIN_POWER;
                // For a pure tone, power ≈ e * N / 2.
                let full = e * WINDOW as f32 / 2.0;
                let cng = loud && p1 > 0.6 * full;
                let ced = loud && p2 > 0.6 * full;
                self.cng_count = if cng { self.cng_count + 1 } else { 0 };
                self.ced_count = if ced { self.ced_count + 1 } else { 0 };
                if self.cng_count == MIN_WINDOWS {
                    found(Tone::Cng);
                }
                if self.ced_count == MIN_WINDOWS {
                    found(Tone::Ced);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(samples: &[i16], block: usize) -> Vec<Tone> {
        let mut d = ToneDetector::new();
        let mut out = Vec::new();
        for c in samples.chunks(block) {
            d.process(c, |t| out.push(t));
        }
        out
    }

    #[test]
    fn ced_generated_and_detected() {
        let mut g = ToneGenerator::ced();
        let mut buf = vec![0i16; 30000];
        let n = g.fill(&mut buf);
        assert_eq!(n, 24000);
        assert!(g.is_done());
        assert_eq!(detect(&buf, 77), vec![Tone::Ced]);
    }

    #[test]
    fn cng_cadence() {
        let mut g = ToneGenerator::cng();
        let mut buf = vec![0i16; 8000 * 8];
        assert_eq!(g.fill(&mut buf), buf.len());
        // 0.5 s on, 3 s off: bursts at 0 s, 3.5 s, 7 s.
        assert!(buf[4100..27900].iter().all(|&s| s == 0));
        assert_eq!(detect(&buf, 160), vec![Tone::Cng, Tone::Cng, Tone::Cng]);
    }

    #[test]
    fn no_false_detection() {
        // Silence, white-ish noise and a 1800 Hz tone are not CNG/CED.
        let mut x = 1u32;
        let noise: Vec<i16> = (0..16000)
            .map(|_| {
                x = x.wrapping_mul(1103515245).wrapping_add(12345);
                ((x >> 16) as i16) / 4
            })
            .collect();
        assert!(detect(&noise, 160).is_empty());
        assert!(detect(&[0; 16000], 160).is_empty());
        let mut g = ToneGenerator::new(1800.0, 16000, 16000, Some(16000));
        let mut buf = vec![0i16; 16000];
        g.fill(&mut buf);
        assert!(detect(&buf, 160).is_empty());
    }
}
