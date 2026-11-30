//! LSB-first bit packing: the first transmitted bit is bit 0 of byte 0.

use crate::tables::Code;

pub(crate) struct BitWriter {
    pub out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            acc: 0,
            n: 0,
        }
    }

    /// Total number of bits written so far.
    #[inline]
    pub fn bit_len(&self) -> u64 {
        self.out.len() as u64 * 8 + self.n as u64
    }

    #[inline]
    pub fn put(&mut self, code: Code) {
        let Code(bits, len) = code;
        let len = len as u32;
        let rev = (bits as u32).reverse_bits() >> (32 - len);
        self.acc |= (rev as u64) << self.n;
        self.n += len;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    #[inline]
    pub fn put_bit(&mut self, one: bool) {
        self.put(Code(one as u16, 1));
    }

    /// Write `count` zero bits.
    pub fn put_zeros(&mut self, mut count: u64) {
        while count > 0 && self.n != 0 {
            self.put(Code(0, 1));
            count -= 1;
        }
        while count >= 8 {
            self.out.push(0);
            count -= 8;
        }
        for _ in 0..count {
            self.put(Code(0, 1));
        }
    }

    /// Pad with zero bits to a byte boundary.
    pub fn align(&mut self) {
        if self.n > 0 {
            self.out.push(self.acc as u8);
            self.acc = 0;
            self.n = 0;
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.align();
        self.out
    }
}

/// Bit reader. Past the end of data it returns zero bits; [`BitReader::overrun`] tells
/// whether bits beyond the end were consumed.
#[derive(Clone)]
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// Next byte to load into the accumulator.
    pos: usize,
    acc: u64,
    /// Valid bits in `acc` (bits beyond the end of data are zero).
    n: u32,
    /// Total bits consumed.
    consumed: u64,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut r = Self {
            data,
            pos: 0,
            acc: 0,
            n: 0,
            consumed: 0,
        };
        r.refill();
        r
    }

    #[inline]
    fn refill(&mut self) {
        while self.n <= 56 {
            if self.pos < self.data.len() {
                self.acc |= (self.data[self.pos] as u64) << self.n;
                self.pos += 1;
            }
            self.n += 8;
        }
    }

    /// Peek the next `n` (<= 56) bits, first bit in the LSB.
    #[inline]
    pub fn peek(&self, n: u32) -> u32 {
        (self.acc & ((1u64 << n) - 1)) as u32
    }

    #[inline]
    pub fn consume(&mut self, n: u32) {
        debug_assert!(n <= self.n);
        self.acc >>= n;
        self.n -= n;
        self.consumed += n as u64;
        self.refill();
    }

    #[inline]
    pub fn read_bit(&mut self) -> bool {
        let b = self.acc & 1 != 0;
        self.consume(1);
        b
    }

    /// Number of real bits still available.
    #[inline]
    pub fn remaining(&self) -> u64 {
        (self.data.len() as u64 * 8).saturating_sub(self.consumed)
    }

    /// True if more bits were consumed than the data holds.
    #[inline]
    pub fn overrun(&self) -> bool {
        self.consumed > self.data.len() as u64 * 8
    }

    /// Skip to the next byte boundary (relative to the start of the data).
    pub fn align(&mut self) {
        let r = (self.consumed % 8) as u32;
        if r != 0 {
            self.consume(8 - r);
        }
    }

    /// True if all remaining real bits are zero.
    pub fn rest_is_zero(&self) -> bool {
        self.acc == 0 && self.data[self.pos..].iter().all(|&b| b == 0)
    }

    /// Skip zero bits until a one bit; consumes the one bit. Returns the number of zeros
    /// skipped, or `None` if the data ended first.
    pub fn skip_zeros_and_one(&mut self) -> Option<u64> {
        let mut zeros = 0u64;
        loop {
            let avail = self.remaining().min(56) as u32;
            if avail == 0 {
                return None;
            }
            let bits = self.acc & ((1u64 << avail) - 1);
            if bits == 0 {
                zeros += avail as u64;
                self.consume(avail);
            } else {
                let tz = bits.trailing_zeros();
                zeros += tz as u64;
                self.consume(tz + 1);
                return Some(zeros);
            }
        }
    }

    /// Search for the next EOL (at least 11 zeros followed by a one) and position the
    /// reader just after it. Returns false if the data ended.
    pub fn find_eol(&mut self) -> bool {
        loop {
            match self.skip_zeros_and_one() {
                None => return false,
                Some(z) if z >= 11 => return true,
                Some(_) => {}
            }
        }
    }

    /// If the next bits are an EOL (>= 11 zeros, then a one), consume them and return true;
    /// otherwise leave the reader unchanged.
    pub fn try_eol(&mut self) -> bool {
        if self.remaining() < 12 || self.peek(11) != 0 {
            return false;
        }
        if self.peek(12) == 0x800 {
            self.consume(12);
            return true;
        }
        let save = self.clone();
        match self.skip_zeros_and_one() {
            Some(z) if z >= 11 => true,
            _ => {
                *self = save;
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_packs_lsb_first() {
        let mut w = BitWriter::with_capacity(4);
        w.put(Code(0b1, 1));
        w.put(Code(0b011, 3));
        let out = w.finish();
        // Transmission order 1,0,1,1 -> bits 0..3 = 1,0,1,1.
        assert_eq!(out, vec![0b0000_1101]);
    }

    #[test]
    fn reader_finds_eol() {
        let mut w = BitWriter::with_capacity(8);
        w.put(Code(0b101, 3));
        w.put_zeros(20);
        w.put(Code(1, 1));
        w.put(Code(0b11, 2));
        let data = w.finish();
        let mut r = BitReader::new(&data);
        assert!(r.find_eol());
        assert!(r.read_bit());
        assert!(r.read_bit());
        assert!(!r.find_eol());
    }
}
