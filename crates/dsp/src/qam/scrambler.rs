//! Self-synchronising scrambler/descrambler with generator polynomial `1 + x^-18 + x^-23`.
//!
//! Used by V.29 (§9 and Appendix II) and V.17 (§4). The transmitter divides the message by
//! the generator polynomial: `Ds(n) = Di(n) ^ Ds(n-18) ^ Ds(n-23)`; the receiver multiplies:
//! `Do(n) = Ds(n) ^ Ds(n-18) ^ Ds(n-23)`.
//!
//! The register holds the last 23 *scrambled* bits; bit `k` is `Ds(n-1-k)`.

const MASK: u32 = (1 << 23) - 1;

/// Scrambler (transmit side).
#[derive(Debug, Clone, Copy, Default)]
pub struct Scrambler {
    /// Bit `k` = scrambled bit sent `k+1` bit times ago.
    pub reg: u32,
}

impl Scrambler {
    pub fn new(reg: u32) -> Self {
        Scrambler { reg: reg & MASK }
    }

    /// Scramble one bit.
    #[inline]
    pub fn scramble(&mut self, bit: bool) -> bool {
        let out = (bit as u32) ^ ((self.reg >> 17) & 1) ^ ((self.reg >> 22) & 1);
        self.reg = ((self.reg << 1) | out) & MASK;
        out != 0
    }
}

/// Descrambler (receive side).
#[derive(Debug, Clone, Copy, Default)]
pub struct Descrambler {
    pub reg: u32,
}

impl Descrambler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Descramble one received bit.
    #[inline]
    pub fn descramble(&mut self, bit: bool) -> bool {
        let inb = bit as u32;
        let out = inb ^ ((self.reg >> 17) & 1) ^ ((self.reg >> 22) & 1);
        self.reg = ((self.reg << 1) | inb) & MASK;
        out != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_selfsync() {
        let mut s = Scrambler::new(0x12345);
        let mut d = Descrambler::new();
        let mut x = 0x9e3779b9u32;
        for i in 0..2000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let b = x & 1 == 1;
            let r = d.descramble(s.scramble(b));
            if i >= 23 {
                assert_eq!(r, b);
            }
        }
    }
}
