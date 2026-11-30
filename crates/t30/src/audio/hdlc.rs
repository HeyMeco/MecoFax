//! Minimal HDLC framing for the audio front-end: flags, bit stuffing and the 16-bit FCS
//! (ITU-T V.42/X.25 CRC, transmitted low octet first). Bits are LSB first per octet.
use mecofax_dsp::BitSource;

const FLAG: u8 = 0x7E;
/// Maximum accepted frame length (octets incl. FCS).
const MAX_FRAME: usize = 600;
/// Good-FCS residue of the CRC register (before complement).
const RESIDUE: u16 = 0xF0B8;

/// CRC register update (reflected polynomial 0x8408, init 0xFFFF).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc = crc16_byte(crc, b);
    }
    crc
}

fn crc16_byte(mut crc: u16, b: u8) -> u16 {
    crc ^= b as u16;
    for _ in 0..8 {
        crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
    }
    crc
}

/// The FCS to append to `data` (low octet first).
pub fn fcs(data: &[u8]) -> [u8; 2] {
    let f = !crc16(data);
    [f as u8, (f >> 8) as u8]
}

#[derive(Debug, Clone, Copy)]
enum Seg {
    Flags(usize),
    Frame(usize),
}

/// HDLC transmitter as a [`BitSource`]: `preamble` flags, the frames (FCS appended,
/// bit-stuffed) separated by one flag, then `closing` flags.
#[derive(Debug, Clone)]
pub struct HdlcEncoder {
    frames: Vec<Vec<u8>>,
    segs: Vec<Seg>,
    seg: usize,
    /// Position inside the current segment (flags: bit index over all flags; frame: bit
    /// index over the frame).
    pos: usize,
    ones: u8,
}

impl HdlcEncoder {
    pub fn new(frames: Vec<Vec<u8>>, preamble: usize, closing: usize) -> Self {
        let frames: Vec<Vec<u8>> = frames
            .into_iter()
            .map(|mut f| {
                let c = fcs(&f);
                f.extend_from_slice(&c);
                f
            })
            .collect();
        let mut segs = vec![Seg::Flags(preamble.max(1))];
        for i in 0..frames.len() {
            if i > 0 {
                segs.push(Seg::Flags(1));
            }
            segs.push(Seg::Frame(i));
        }
        segs.push(Seg::Flags(closing.max(1)));
        Self { frames, segs, seg: 0, pos: 0, ones: 0 }
    }
}

impl BitSource for HdlcEncoder {
    fn next_bit(&mut self) -> Option<bool> {
        loop {
            match *self.segs.get(self.seg)? {
                Seg::Flags(n) => {
                    if self.pos < n * 8 {
                        let b = (FLAG >> (self.pos % 8)) & 1 == 1;
                        self.pos += 1;
                        self.ones = 0;
                        return Some(b);
                    }
                }
                Seg::Frame(i) => {
                    let f = &self.frames[i];
                    if self.ones == 5 {
                        self.ones = 0;
                        return Some(false);
                    }
                    if self.pos < f.len() * 8 {
                        let b = (f[self.pos / 8] >> (self.pos % 8)) & 1 == 1;
                        self.pos += 1;
                        self.ones = if b { self.ones + 1 } else { 0 };
                        return Some(b);
                    }
                }
            }
            self.seg += 1;
            self.pos = 0;
        }
    }
}

/// HDLC receiver: feed bits, get frames (FCS stripped) with their FCS status.
#[derive(Debug, Clone)]
pub struct HdlcDecoder {
    buf: Vec<u8>,
    cur: u8,
    nbits: u8,
    ones: u8,
    synced: bool,
}

impl Default for HdlcDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl HdlcDecoder {
    pub fn new() -> Self {
        Self { buf: Vec::with_capacity(MAX_FRAME + 8), cur: 0, nbits: 0, ones: 0, synced: false }
    }

    /// Forget any partial frame and wait for a flag.
    pub fn reset(&mut self) {
        self.clear();
        self.ones = 0;
        self.synced = false;
    }

    fn clear(&mut self) {
        self.buf.clear();
        self.cur = 0;
        self.nbits = 0;
    }

    fn push(&mut self, b: bool) {
        if b {
            self.cur |= 1 << self.nbits;
        }
        self.nbits += 1;
        if self.nbits == 8 {
            self.buf.push(self.cur);
            self.cur = 0;
            self.nbits = 0;
            if self.buf.len() > MAX_FRAME {
                self.reset();
            }
        }
    }

    fn pop(&mut self) {
        if self.nbits > 0 {
            self.nbits -= 1;
            self.cur &= !(1 << self.nbits);
        } else if let Some(b) = self.buf.pop() {
            self.cur = b & 0x7F;
            self.nbits = 7;
        }
    }

    /// Process one received bit. Returns `(frame, crc_ok)` when a frame ends.
    pub fn put_bit(&mut self, bit: bool) -> Option<(Vec<u8>, bool)> {
        if bit {
            self.ones += 1;
            if self.ones >= 7 {
                // Abort / idle: drop the partial frame.
                self.reset();
                self.ones = 7;
            }
            return None;
        }
        let ones = self.ones;
        self.ones = 0;
        if ones == 6 {
            let out = if self.synced { self.end_frame() } else { None };
            self.clear();
            self.synced = true;
            return out;
        }
        if ones >= 7 || !self.synced {
            return None;
        }
        for _ in 0..ones {
            self.push(true);
        }
        if ones < 5 && self.synced {
            self.push(false);
        }
        None
    }

    fn end_frame(&mut self) -> Option<(Vec<u8>, bool)> {
        // The flag's leading zero was taken as data.
        self.pop();
        let len = self.buf.len();
        if len < 5 {
            return None;
        }
        let ok = self.nbits == 0 && crc16(&self.buf) == RESIDUE;
        Some((self.buf[..len - 2].to_vec(), ok))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(enc: &mut HdlcEncoder, dec: &mut HdlcDecoder) -> Vec<(Vec<u8>, bool)> {
        let mut out = Vec::new();
        while let Some(b) = enc.next_bit() {
            if let Some(f) = dec.put_bit(b) {
                out.push(f);
            }
        }
        out
    }

    #[test]
    fn crc_vector() {
        assert_eq!(!crc16(b"123456789"), 0x906E);
        let mut d = b"123456789".to_vec();
        d.extend_from_slice(&fcs(b"123456789"));
        assert_eq!(crc16(&d), RESIDUE);
    }

    #[test]
    fn round_trip_with_stuffing() {
        let frames = vec![
            vec![0xFF, 0x13, 0x80, 0x00, 0xEE, 0xF8],
            vec![0xFF, 0x03, 0x7E, 0x7E, 0xFF, 0xFF, 0x1F, 0xF8],
            (0..=255u8).collect::<Vec<u8>>(),
            vec![0xFF, 0x13, 0xFA],
        ];
        let mut enc = HdlcEncoder::new(frames.clone(), 10, 2);
        let mut dec = HdlcDecoder::new();
        let got = run(&mut enc, &mut dec);
        assert_eq!(got.len(), frames.len());
        for (g, f) in got.iter().zip(&frames) {
            assert!(g.1);
            assert_eq!(&g.0, f);
        }
    }

    #[test]
    fn corrupted_frame_reported() {
        let mut enc = HdlcEncoder::new(vec![vec![0xFF, 0x13, 0x84, 1, 2, 3]], 3, 1);
        let mut bits = Vec::new();
        while let Some(b) = enc.next_bit() {
            bits.push(b);
        }
        bits[3 * 8 + 12] = !bits[3 * 8 + 12];
        let mut dec = HdlcDecoder::new();
        let frames: Vec<_> = bits.into_iter().filter_map(|b| dec.put_bit(b)).collect();
        assert_eq!(frames.len(), 1);
        assert!(!frames[0].1);
    }

    #[test]
    fn noise_and_resync() {
        let mut dec = HdlcDecoder::new();
        // Random-ish garbage, then a valid frame.
        let mut x = 12345u32;
        for _ in 0..5000 {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            let _ = dec.put_bit(x & 0x10000 != 0);
        }
        let mut enc = HdlcEncoder::new(vec![vec![0xFF, 0x13, 0x8C]], 2, 1);
        let got = run(&mut enc, &mut dec);
        assert_eq!(got.last().unwrap(), &(vec![0xFF, 0x13, 0x8C], true));
    }
}
