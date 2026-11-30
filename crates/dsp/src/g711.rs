//! ITU-T G.711 A-law and µ-law companding.
//!
//! The conversions implement the segment encoding of G.711 §§ 2–3 (Tables 1a/1b and 2a/2b):
//! A-law works on 13-bit magnitudes (16-bit input >> 3) with 8 segments and even-bit inversion
//! (XOR 0x55); µ-law works on 14-bit magnitudes (16-bit input >> 2) with a bias of 33 and full
//! bit inversion. Linear values are 16-bit, i.e. the G.711 decoder output scaled by 8 (A-law)
//! or 4 (µ-law).
//!
//! All conversions are table driven; the tables are computed at compile time by `const fn`.

/// Companding law.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Law {
    ALaw,
    ULaw,
}

impl Law {
    #[inline]
    pub fn encode(self, s: i16) -> u8 {
        match self {
            Law::ALaw => linear_to_alaw(s),
            Law::ULaw => linear_to_ulaw(s),
        }
    }
    #[inline]
    pub fn decode(self, c: u8) -> i16 {
        match self {
            Law::ALaw => alaw_to_linear(c),
            Law::ULaw => ulaw_to_linear(c),
        }
    }
    /// Encode `input` into `out` (lengths must match).
    pub fn encode_slice(self, input: &[i16], out: &mut [u8]) {
        assert_eq!(input.len(), out.len());
        match self {
            Law::ALaw => input.iter().zip(out.iter_mut()).for_each(|(s, o)| *o = linear_to_alaw(*s)),
            Law::ULaw => input.iter().zip(out.iter_mut()).for_each(|(s, o)| *o = linear_to_ulaw(*s)),
        }
    }
    /// Decode `input` into `out` (lengths must match).
    pub fn decode_slice(self, input: &[u8], out: &mut [i16]) {
        assert_eq!(input.len(), out.len());
        let t = match self {
            Law::ALaw => &ALAW_DECODE,
            Law::ULaw => &ULAW_DECODE,
        };
        input.iter().zip(out.iter_mut()).for_each(|(c, o)| *o = t[*c as usize]);
    }
    pub fn encode_vec(self, input: &[i16]) -> Vec<u8> {
        let mut v = vec![0u8; input.len()];
        self.encode_slice(input, &mut v);
        v
    }
    pub fn decode_vec(self, input: &[u8]) -> Vec<i16> {
        let mut v = vec![0i16; input.len()];
        self.decode_slice(input, &mut v);
        v
    }
    /// The code for silence (linear 0).
    pub fn silence(self) -> u8 {
        self.encode(0)
    }
}

const fn alaw_encode_slow(pcm: i16) -> u8 {
    let mut v = (pcm as i32) >> 3; // 13-bit
    let mask: u8;
    if v >= 0 {
        mask = 0xD5;
    } else {
        mask = 0x55;
        v = -v - 1;
    }
    // segment end points (13-bit magnitude)
    let ends: [i32; 8] = [0x1F, 0x3F, 0x7F, 0xFF, 0x1FF, 0x3FF, 0x7FF, 0xFFF];
    let mut seg = 0;
    while seg < 8 && v > ends[seg] {
        seg += 1;
    }
    if seg >= 8 {
        return 0x7F ^ mask;
    }
    let mant = if seg < 2 { (v >> 1) & 0x0F } else { (v >> seg) & 0x0F };
    (((seg as i32) << 4) | mant) as u8 ^ mask
}

const fn alaw_decode_slow(code: u8) -> i16 {
    let a = code ^ 0x55;
    let mut t = ((a & 0x0F) as i32) << 4;
    let seg = ((a & 0x70) >> 4) as i32;
    if seg == 0 {
        t += 8;
    } else {
        t += 0x108;
        t <<= seg - 1;
    }
    if a & 0x80 != 0 { t as i16 } else { -t as i16 }
}

const ULAW_BIAS: i32 = 0x84;

const fn ulaw_encode_slow(pcm: i16) -> u8 {
    let mut v = (pcm as i32) >> 2; // 14-bit
    let mask: u8;
    if v < 0 {
        v = -v;
        mask = 0x7F;
    } else {
        mask = 0xFF;
    }
    if v > 8159 {
        v = 8159;
    }
    v += ULAW_BIAS >> 2;
    let ends: [i32; 8] = [0x3F, 0x7F, 0xFF, 0x1FF, 0x3FF, 0x7FF, 0xFFF, 0x1FFF];
    let mut seg = 0;
    while seg < 8 && v > ends[seg] {
        seg += 1;
    }
    if seg >= 8 {
        return 0x7F ^ mask;
    }
    ((((seg as i32) << 4) | ((v >> (seg + 1)) & 0x0F)) as u8) ^ mask
}

const fn ulaw_decode_slow(code: u8) -> i16 {
    let u = !code;
    let mut t = (((u & 0x0F) as i32) << 3) + ULAW_BIAS;
    t <<= ((u & 0x70) >> 4) as i32;
    if u & 0x80 != 0 { (ULAW_BIAS - t) as i16 } else { (t - ULAW_BIAS) as i16 }
}

const fn build_alaw_decode() -> [i16; 256] {
    let mut t = [0i16; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = alaw_decode_slow(i as u8);
        i += 1;
    }
    t
}

const fn build_ulaw_decode() -> [i16; 256] {
    let mut t = [0i16; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = ulaw_decode_slow(i as u8);
        i += 1;
    }
    t
}

/// A-law encode table indexed by `(pcm >> 3) + 4096`.
const fn build_alaw_encode() -> [u8; 8192] {
    let mut t = [0u8; 8192];
    let mut i = 0;
    while i < 8192 {
        t[i] = alaw_encode_slow(((i as i32 - 4096) << 3) as i16);
        i += 1;
    }
    t
}

/// µ-law encode table indexed by `(pcm >> 2) + 8192`.
const fn build_ulaw_encode() -> [u8; 16384] {
    let mut t = [0u8; 16384];
    let mut i = 0;
    while i < 16384 {
        t[i] = ulaw_encode_slow(((i as i32 - 8192) << 2) as i16);
        i += 1;
    }
    t
}

static ALAW_DECODE: [i16; 256] = build_alaw_decode();
static ULAW_DECODE: [i16; 256] = build_ulaw_decode();
static ALAW_ENCODE: [u8; 8192] = build_alaw_encode();
static ULAW_ENCODE: [u8; 16384] = build_ulaw_encode();

/// Encode one 16-bit linear sample to A-law.
#[inline]
pub fn linear_to_alaw(s: i16) -> u8 {
    ALAW_ENCODE[((s >> 3) as i32 + 4096) as usize]
}

/// Decode one A-law code to 16-bit linear.
#[inline]
pub fn alaw_to_linear(c: u8) -> i16 {
    ALAW_DECODE[c as usize]
}

/// Encode one 16-bit linear sample to µ-law.
#[inline]
pub fn linear_to_ulaw(s: i16) -> u8 {
    ULAW_ENCODE[((s >> 2) as i32 + 8192) as usize]
}

/// Decode one µ-law code to 16-bit linear.
#[inline]
pub fn ulaw_to_linear(c: u8) -> i16 {
    ULAW_DECODE[c as usize]
}

pub fn alaw_encode_slice(input: &[i16], out: &mut [u8]) {
    Law::ALaw.encode_slice(input, out)
}
pub fn alaw_decode_slice(input: &[u8], out: &mut [i16]) {
    Law::ALaw.decode_slice(input, out)
}
pub fn ulaw_encode_slice(input: &[i16], out: &mut [u8]) {
    Law::ULaw.encode_slice(input, out)
}
pub fn ulaw_decode_slice(input: &[u8], out: &mut [i16]) {
    Law::ULaw.decode_slice(input, out)
}

/// Transcode A-law to µ-law (via linear).
pub fn alaw_to_ulaw(c: u8) -> u8 {
    linear_to_ulaw(alaw_to_linear(c))
}
/// Transcode µ-law to A-law (via linear).
pub fn ulaw_to_alaw(c: u8) -> u8 {
    linear_to_alaw(ulaw_to_linear(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alaw_known_values() {
        assert_eq!(linear_to_alaw(0), 0xD5);
        assert_eq!(linear_to_alaw(-1), 0x55);
        assert_eq!(alaw_to_linear(0xD5), 8);
        assert_eq!(alaw_to_linear(0x55), -8);
        assert_eq!(alaw_to_linear(0xAA), 32256);
        assert_eq!(alaw_to_linear(0x2A), -32256);
        assert_eq!(linear_to_alaw(32767), 0xAA);
        assert_eq!(linear_to_alaw(-32768), 0x2A);
        // the A-law "digital milliwatt" sequence (G.711 Table 5) decodes to a 1 kHz sine at 0 dBm0
        let dmw = [0x34u8, 0x21, 0x21, 0x34, 0xB4, 0xA1, 0xA1, 0xB4];
        let p: f64 = dmw.iter().map(|&c| (alaw_to_linear(c) as f64).powi(2)).sum::<f64>() / 8.0;
        let l = crate::common::power_to_dbm0(p as f32);
        assert!(l.abs() < 0.1, "A-law digital milliwatt level {l}");
    }

    #[test]
    fn ulaw_known_values() {
        assert_eq!(linear_to_ulaw(0), 0xFF);
        assert_eq!(ulaw_to_linear(0xFF), 0);
        assert_eq!(ulaw_to_linear(0x7F), 0);
        assert_eq!(ulaw_to_linear(0x00), -32124);
        assert_eq!(ulaw_to_linear(0x80), 32124);
        assert_eq!(linear_to_ulaw(32767), 0x80);
        assert_eq!(linear_to_ulaw(-32768), 0x00);
        // µ-law digital milliwatt (G.711 Table 6)
        let dmw = [0x1Eu8, 0x0B, 0x0B, 0x1E, 0x9E, 0x8B, 0x8B, 0x9E];
        let p: f64 = dmw.iter().map(|&c| (ulaw_to_linear(c) as f64).powi(2)).sum::<f64>() / 8.0;
        let l = crate::common::power_to_dbm0(p as f32);
        assert!(l.abs() < 0.2, "µ-law digital milliwatt level {l}");
    }

    #[test]
    fn decode_encode_identity() {
        for c in 0..=255u8 {
            assert_eq!(linear_to_alaw(alaw_to_linear(c)), c, "A-law code {c:#x}");
            let l = ulaw_to_linear(c);
            let c2 = linear_to_ulaw(l);
            // 0x7F and 0xFF both decode to 0 (negative/positive zero)
            if c != 0x7F {
                assert_eq!(c2, c, "µ-law code {c:#x}");
            }
        }
    }

    #[test]
    fn monotonic_and_error_bound() {
        let mut prev_a = i16::MIN;
        let mut prev_u = i16::MIN;
        for s in (-32768i32..=32767).step_by(7) {
            let s = s as i16;
            let a = alaw_to_linear(linear_to_alaw(s));
            let u = ulaw_to_linear(linear_to_ulaw(s));
            assert!(a >= prev_a && u >= prev_u);
            prev_a = a;
            prev_u = u;
            let ea = (a as i32 - s as i32).abs();
            let eu = (u as i32 - s as i32).abs();
            // quantization error never exceeds half a step (step <= 1024 in the top segment)
            assert!(ea <= 1024.max(s.unsigned_abs() as i32 / 16), "A {s} -> {a}");
            assert!(eu <= 1024.max(s.unsigned_abs() as i32 / 16), "u {s} -> {u}");
        }
    }

    #[test]
    fn slices() {
        let x: Vec<i16> = (0..100).map(|i| (i * 300 - 15000) as i16).collect();
        for law in [Law::ALaw, Law::ULaw] {
            let e = law.encode_vec(&x);
            let d = law.decode_vec(&e);
            for (a, b) in x.iter().zip(&d) {
                assert!((*a as i32 - *b as i32).abs() < 600);
            }
        }
    }
}
