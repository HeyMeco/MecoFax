//! Helpers to convert between bytes and bit streams (LSB first per byte, the fax convention).

/// A [`crate::BitSource`] over bytes, LSB first.
#[derive(Debug, Clone, Default)]
pub struct ByteBitSource {
    data: Vec<u8>,
    pos: usize,
}

impl ByteBitSource {
    pub fn new(data: Vec<u8>) -> Self {
        Self { data, pos: 0 }
    }
    pub fn remaining_bits(&self) -> usize {
        self.data.len() * 8 - self.pos
    }
}

impl crate::BitSource for ByteBitSource {
    fn next_bit(&mut self) -> Option<bool> {
        let byte = *self.data.get(self.pos / 8)?;
        let bit = (byte >> (self.pos % 8)) & 1 == 1;
        self.pos += 1;
        Some(bit)
    }
}

/// Collects bits into bytes (LSB first) and records status events.
#[derive(Debug, Clone, Default)]
pub struct ByteBitSink {
    pub bytes: Vec<u8>,
    cur: u8,
    n: u8,
    pub statuses: Vec<crate::RxStatus>,
}

impl ByteBitSink {
    pub fn new() -> Self {
        Self::default()
    }
}

impl crate::BitSink for ByteBitSink {
    fn put_bit(&mut self, bit: bool) {
        if bit {
            self.cur |= 1 << self.n;
        }
        self.n += 1;
        if self.n == 8 {
            self.bytes.push(self.cur);
            self.cur = 0;
            self.n = 0;
        }
    }
    fn status(&mut self, status: crate::RxStatus) {
        self.statuses.push(status);
    }
}
