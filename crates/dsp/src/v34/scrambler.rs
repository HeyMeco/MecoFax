//! ITU-T V.34 §7 self-synchronising scrambler and descrambler.
//!
//! * Call modem (GPC): `1 + x^-18 + x^-23`
//! * Answer modem (GPA): `1 + x^-5 + x^-23`

const MASK: u32 = (1 << 23) - 1;

/// Which V.34 scrambler polynomial to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScramblerPoly {
    /// Call modem (`1 + x^-18 + x^-23`), V.34 §7.
    #[default]
    Gpc,
    /// Answer modem (`1 + x^-5 + x^-23`), V.34 §7.
    Gpa,
}

impl ScramblerPoly {
    #[inline]
    const fn tap1_shift(self) -> u32 {
        match self {
            ScramblerPoly::Gpc => 17, // x^-18
            ScramblerPoly::Gpa => 4,  // x^-5
        }
    }
}

/// V.34 scrambler (transmit side).
#[derive(Debug, Clone, Copy)]
pub struct V34Scrambler {
    poly: ScramblerPoly,
    pub reg: u32,
}

impl V34Scrambler {
    pub fn new(poly: ScramblerPoly, init: u32) -> Self {
        Self { poly, reg: init & MASK }
    }

    #[inline]
    pub fn scramble(&mut self, bit: bool) -> bool {
        let t1 = (self.reg >> self.poly.tap1_shift()) & 1;
        let t2 = (self.reg >> 22) & 1;
        let out = (bit as u32) ^ t1 ^ t2;
        self.reg = ((self.reg << 1) | out) & MASK;
        out != 0
    }
}

/// V.34 descrambler (receive side).
#[derive(Debug, Clone, Copy)]
pub struct V34Descrambler {
    poly: ScramblerPoly,
    pub reg: u32,
}

impl V34Descrambler {
    pub fn new(poly: ScramblerPoly) -> Self {
        Self { poly, reg: 0 }
    }

    #[inline]
    pub fn descramble(&mut self, bit: bool) -> bool {
        let inb = bit as u32;
        let t1 = (self.reg >> self.poly.tap1_shift()) & 1;
        let t2 = (self.reg >> 22) & 1;
        let out = inb ^ t1 ^ t2;
        self.reg = ((self.reg << 1) | inb) & MASK;
        out != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpc_and_gpa_roundtrip() {
        for poly in [ScramblerPoly::Gpc, ScramblerPoly::Gpa] {
            let mut s = V34Scrambler::new(poly, 0x5A_3C1F);
            let mut d = V34Descrambler::new(poly);
            let mut x = 0x1234_5678u32;
            for i in 0..1000 {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                let b = (x >> 31) != 0;
                let r = d.descramble(s.scramble(b));
                if i >= 23 {
                    assert_eq!(r, b, "poly {poly:?} i {i}");
                }
            }
        }
    }
}
