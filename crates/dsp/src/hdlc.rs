//! HDLC framing as used by T.30 (ITU-T T.30 § 5.3, ISO/IEC 3309 / 13239).
//!
//! * Frames are delimited by flags `0x7E` (`01111110`).
//! * Inside a frame a `0` is inserted after every five consecutive `1`s (zero-bit insertion).
//! * Seven or more consecutive `1`s abort a frame.
//! * The frame check sequence is the 16-bit ITU-T CRC (polynomial x^16 + x^12 + x^5 + 1,
//!   register preset to all ones, ones-complemented result), transmitted low-order byte first.
//! * All octets, including the FCS, are transmitted least significant bit first.
//!
//! T.30 § 5.3.1 requires a preamble of flags lasting 1 s ± 15 % before the first frame of a
//! V.21 transmission ([`V21_PREAMBLE_FLAGS`]).

use std::collections::VecDeque;

use crate::{BitSink, BitSource, RxStatus};

/// Flag octet.
pub const FLAG: u8 = 0x7E;
/// Number of flags in 1 s at 300 bit/s (T.30 § 5.3.1 preamble).
pub const V21_PREAMBLE_FLAGS: usize = 38;
/// Residue of the CRC register after processing a frame including a correct FCS.
pub const CRC16_GOOD_RESIDUE: u16 = 0xF0B8;
/// Minimum frame length (address + control + FCF, excluding FCS) delivered by the decoder.
pub const MIN_FRAME_LEN: usize = 3;
/// Default maximum frame length (excluding FCS) accepted by the decoder.
pub const DEFAULT_MAX_FRAME_LEN: usize = 4096;

const fn build_crc_table() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u16;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0x8408 } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC_TABLE: [u16; 256] = build_crc_table();

/// Update a (reflected) CRC-16/ITU register with `data`. Start with `0xFFFF`.
pub fn crc16_update(mut crc: u16, data: &[u8]) -> u16 {
    for &b in data {
        crc = (crc >> 8) ^ CRC_TABLE[((crc ^ b as u16) & 0xFF) as usize];
    }
    crc
}

/// The HDLC frame check sequence of `data` (already ones-complemented). Transmit
/// `fcs as u8` first, then `(fcs >> 8) as u8`.
pub fn fcs16(data: &[u8]) -> u16 {
    !crc16_update(0xFFFF, data)
}

/// Append the FCS to a frame.
pub fn append_fcs(frame: &mut Vec<u8>) {
    let f = fcs16(frame);
    frame.push(f as u8);
    frame.push((f >> 8) as u8);
}

/// Check a frame that includes its two FCS octets.
pub fn check_fcs(frame_with_fcs: &[u8]) -> bool {
    frame_with_fcs.len() >= 2 && crc16_update(0xFFFF, frame_with_fcs) == CRC16_GOOD_RESIDUE
}

/// HDLC transmitter: a [`BitSource`] producing preamble flags, frames (with FCS and zero-bit
/// insertion) separated by flags, and closing flags.
///
/// Two modes of use:
/// * **Batch**: [`HdlcEncoder::with_frames`] — all frames known up front; the source returns
///   `None` after the closing flags.
/// * **Streaming**: [`HdlcEncoder::new`], then [`push_frame`](Self::push_frame) at any time.
///   While no frame is queued the encoder sends idle flags. Call [`finish`](Self::finish) when
///   no more frames will follow; the encoder then drains the queue, sends the closing flags and
///   returns `None`.
#[derive(Debug, Clone)]
pub struct HdlcEncoder {
    preamble_left: usize,
    closing_flags: usize,
    flags_since_frame: usize,
    frames: VecDeque<Vec<u8>>,
    finished: bool,
    done: bool,
    bits: VecDeque<bool>,
    frames_sent: usize,
}

impl HdlcEncoder {
    /// Streaming encoder: `preamble_flags` flags first, then queued frames (idle flags while the
    /// queue is empty). Two closing flags by default.
    pub fn new(preamble_flags: usize) -> Self {
        Self {
            preamble_left: preamble_flags,
            closing_flags: 2,
            flags_since_frame: 0,
            frames: VecDeque::new(),
            finished: false,
            done: false,
            bits: VecDeque::with_capacity(64),
            frames_sent: 0,
        }
    }

    /// Batch encoder for the given frames (FCS is appended by the encoder).
    pub fn with_frames<I, F>(preamble_flags: usize, frames: I) -> Self
    where
        I: IntoIterator<Item = F>,
        F: AsRef<[u8]>,
    {
        let mut e = Self::new(preamble_flags);
        for f in frames {
            e.push_frame(f.as_ref());
        }
        e.finish();
        e
    }

    /// Number of flags sent after the last frame before the source ends (minimum 1; the flag
    /// that terminates the last frame counts).
    pub fn set_closing_flags(&mut self, n: usize) {
        self.closing_flags = n.max(1);
    }

    /// Builder form of [`set_closing_flags`](Self::set_closing_flags).
    pub fn closing_flags(mut self, n: usize) -> Self {
        self.set_closing_flags(n);
        self
    }

    /// Queue a frame (without FCS). Ignored after [`finish`](Self::finish).
    pub fn push_frame(&mut self, frame: &[u8]) {
        if self.finished {
            return;
        }
        let mut f = Vec::with_capacity(frame.len() + 2);
        f.extend_from_slice(frame);
        append_fcs(&mut f);
        self.frames.push_back(f);
    }

    /// Queue a frame whose FCS (or deliberately bad FCS) is already appended.
    pub fn push_raw_frame(&mut self, frame_with_fcs: &[u8]) {
        if !self.finished {
            self.frames.push_back(frame_with_fcs.to_vec());
        }
    }

    /// No more frames will be queued.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// The bit source has returned `None`.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Frames queued but not yet started.
    pub fn queued_frames(&self) -> usize {
        self.frames.len()
    }

    /// Frames whose transmission has started.
    pub fn frames_sent(&self) -> usize {
        self.frames_sent
    }

    /// True while the encoder is only sending preamble or idle flags with nothing queued.
    pub fn is_idle(&self) -> bool {
        self.frames.is_empty() && self.bits.len() <= 8
    }

    fn push_flag(&mut self) {
        for i in 0..8 {
            self.bits.push_back((FLAG >> i) & 1 == 1);
        }
    }

    fn push_frame_bits(&mut self, f: &[u8]) {
        let mut ones = 0;
        for &byte in f {
            for i in 0..8 {
                let b = (byte >> i) & 1 == 1;
                self.bits.push_back(b);
                if b {
                    ones += 1;
                    if ones == 5 {
                        self.bits.push_back(false);
                        ones = 0;
                    }
                } else {
                    ones = 0;
                }
            }
        }
    }

    fn refill(&mut self) -> bool {
        if self.done {
            return false;
        }
        if self.preamble_left > 0 {
            self.preamble_left -= 1;
            self.push_flag();
            self.flags_since_frame += 1;
            return true;
        }
        if let Some(f) = self.frames.pop_front() {
            if self.frames_sent == 0 && self.flags_since_frame == 0 {
                // a frame must be preceded by at least one opening flag
                self.push_flag();
            }
            self.push_frame_bits(&f);
            self.push_flag();
            self.flags_since_frame = 1;
            self.frames_sent += 1;
            return true;
        }
        if !self.finished {
            self.push_flag();
            self.flags_since_frame += 1;
            return true;
        }
        if self.frames_sent > 0 && self.flags_since_frame < self.closing_flags {
            self.push_flag();
            self.flags_since_frame += 1;
            return true;
        }
        self.done = true;
        false
    }
}

impl BitSource for HdlcEncoder {
    fn next_bit(&mut self) -> Option<bool> {
        loop {
            if let Some(b) = self.bits.pop_front() {
                return Some(b);
            }
            if !self.refill() {
                return None;
            }
        }
    }
}

/// Events produced by the HDLC decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HdlcEvent {
    /// Flag synchronisation acquired (a run of consecutive flags, e.g. the T.30 preamble).
    /// Reported once per sync acquisition.
    FlagSync,
    /// A frame (FCS removed). `crc_ok` is false if the FCS check failed.
    Frame { data: Vec<u8>, crc_ok: bool },
    /// A frame in progress was aborted by seven or more consecutive ones.
    Abort,
    /// Demodulator status forwarded by [`HdlcBitSink`].
    Status(RxStatus),
}

/// HDLC receiver: flag detection, zero-bit deletion, abort detection and FCS checking.
#[derive(Debug, Clone)]
pub struct HdlcDecoder {
    ones: u32,
    /// A flag has been seen and we are collecting frame bits.
    in_frame: bool,
    buf: Vec<u8>,
    cur: u8,
    nbits: usize,
    overflow: bool,
    consecutive_flags: u32,
    synced: bool,
    sync_flags: u32,
    max_len: usize,
    /// Statistics.
    pub frames_ok: u64,
    pub frames_bad: u64,
}

impl Default for HdlcDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl HdlcDecoder {
    pub fn new() -> Self {
        Self {
            ones: 0,
            in_frame: false,
            buf: Vec::with_capacity(512),
            cur: 0,
            nbits: 0,
            overflow: false,
            consecutive_flags: 0,
            synced: false,
            sync_flags: 2,
            max_len: DEFAULT_MAX_FRAME_LEN,
            frames_ok: 0,
            frames_bad: 0,
        }
    }

    /// Number of consecutive flags required before [`HdlcEvent::FlagSync`] (default 2).
    pub fn set_sync_flags(&mut self, n: u32) {
        self.sync_flags = n.max(1);
    }

    /// Maximum frame length (excluding FCS); longer frames are discarded.
    pub fn set_max_frame_len(&mut self, n: usize) {
        self.max_len = n;
    }

    /// True while flag synchronisation is established.
    pub fn is_synced(&self) -> bool {
        self.synced
    }

    /// Return to the hunt state (e.g. on carrier loss). Partial frames are discarded.
    pub fn reset(&mut self) {
        self.ones = 0;
        self.in_frame = false;
        self.start_frame();
        self.consecutive_flags = 0;
        self.synced = false;
    }

    fn start_frame(&mut self) {
        self.buf.clear();
        self.cur = 0;
        self.nbits = 0;
        self.overflow = false;
    }

    #[inline]
    fn push_data_bit(&mut self, b: bool) {
        if self.overflow {
            return;
        }
        if b {
            self.cur |= 1 << (self.nbits & 7);
        }
        self.nbits += 1;
        if self.nbits & 7 == 0 {
            self.buf.push(self.cur);
            self.cur = 0;
            if self.buf.len() > self.max_len + 2 + 1 {
                self.overflow = true;
            }
        }
    }

    fn on_flag(&mut self) -> Option<HdlcEvent> {
        let mut ev = None;
        if self.in_frame && !self.overflow {
            // The flag's leading zero and its six ones were collected as data: drop them.
            let bits = self.nbits.saturating_sub(7);
            if bits == 0 {
                // back-to-back flags
            } else if bits.is_multiple_of(8) && bits / 8 >= MIN_FRAME_LEN + 2 {
                let n = bits / 8;
                let frame = &self.buf[..n];
                let crc_ok = check_fcs(frame);
                if crc_ok {
                    self.frames_ok += 1;
                } else {
                    self.frames_bad += 1;
                }
                ev = Some(HdlcEvent::Frame { data: frame[..n - 2].to_vec(), crc_ok });
            } else if bits >= 8 {
                // misaligned or too-short frame: dropped
                self.frames_bad += 1;
            }
        }
        let data_between = self.in_frame && self.nbits > 7;
        if data_between {
            self.consecutive_flags = 1;
        } else {
            self.consecutive_flags += 1;
        }
        self.in_frame = true;
        self.start_frame();
        if ev.is_none() && !self.synced && self.consecutive_flags >= self.sync_flags {
            self.synced = true;
            return Some(HdlcEvent::FlagSync);
        }
        if ev.is_some() {
            // a frame between flags implies we are synchronised
            self.synced = true;
        }
        ev
    }

    /// Feed one received bit. Returns an event if one completed.
    pub fn push_bit(&mut self, bit: bool) -> Option<HdlcEvent> {
        if bit {
            self.ones += 1;
            if self.ones == 7 {
                // abort / idle
                let was_frame = self.in_frame && self.nbits > 7;
                self.in_frame = false;
                self.start_frame();
                self.consecutive_flags = 0;
                self.synced = false;
                return if was_frame { Some(HdlcEvent::Abort) } else { None };
            }
            if self.ones < 7 && self.in_frame {
                self.push_data_bit(true);
            }
            None
        } else {
            let ones = self.ones;
            self.ones = 0;
            match ones {
                6 => self.on_flag(),
                5 => None, // stuffed zero
                n if n >= 7 => None,
                _ => {
                    if self.in_frame {
                        self.push_data_bit(false);
                    }
                    None
                }
            }
        }
    }

    /// Feed a sequence of bits, collecting events.
    pub fn push_bits(&mut self, bits: impl IntoIterator<Item = bool>) -> Vec<HdlcEvent> {
        bits.into_iter().filter_map(|b| self.push_bit(b)).collect()
    }
}

/// [`BitSink`] adaptor around [`HdlcDecoder`] collecting events. Carrier status changes are
/// forwarded as [`HdlcEvent::Status`] and reset the decoder.
#[derive(Debug, Clone, Default)]
pub struct HdlcBitSink {
    pub decoder: HdlcDecoder,
    pub events: Vec<HdlcEvent>,
}

impl HdlcBitSink {
    pub fn new() -> Self {
        Self::default()
    }
    /// Take the collected events.
    pub fn take_events(&mut self) -> Vec<HdlcEvent> {
        std::mem::take(&mut self.events)
    }
    /// The frames among the collected events (data, crc_ok), without draining.
    pub fn frames(&self) -> Vec<(Vec<u8>, bool)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                HdlcEvent::Frame { data, crc_ok } => Some((data.clone(), *crc_ok)),
                _ => None,
            })
            .collect()
    }
}

impl BitSink for HdlcBitSink {
    fn put_bit(&mut self, bit: bool) {
        if let Some(e) = self.decoder.push_bit(bit) {
            self.events.push(e);
        }
    }
    fn status(&mut self, status: RxStatus) {
        if matches!(status, RxStatus::CarrierUp | RxStatus::CarrierDown) {
            self.decoder.reset();
        }
        self.events.push(HdlcEvent::Status(status));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Rng;

    fn encode_all(e: &mut HdlcEncoder) -> Vec<bool> {
        let mut v = Vec::new();
        while let Some(b) = e.next_bit() {
            v.push(b);
            assert!(v.len() < 10_000_000);
        }
        v
    }

    fn frames_of(ev: &[HdlcEvent]) -> Vec<(Vec<u8>, bool)> {
        ev.iter()
            .filter_map(|e| match e {
                HdlcEvent::Frame { data, crc_ok } => Some((data.clone(), *crc_ok)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn crc_known_value() {
        // CRC-16/X-25 check value for "123456789"
        assert_eq!(fcs16(b"123456789"), 0x906E);
        let mut f = b"123456789".to_vec();
        append_fcs(&mut f);
        assert_eq!(&f[9..], &[0x6E, 0x90]);
        assert!(check_fcs(&f));
        f[3] ^= 1;
        assert!(!check_fcs(&f));
    }

    #[test]
    fn flag_bits_lsb_first() {
        let mut e = HdlcEncoder::with_frames(1, Vec::<Vec<u8>>::new());
        let bits = encode_all(&mut e);
        assert_eq!(bits, vec![false, true, true, true, true, true, true, false]);
    }

    #[test]
    fn single_frame_roundtrip_and_layout() {
        let frame = vec![0xFF, 0x13, 0x80, 0x00, 0xEE];
        let mut e = HdlcEncoder::with_frames(3, [&frame]);
        let bits = encode_all(&mut e);
        // 3 preamble flags, frame, closing flags
        let mut d = HdlcDecoder::new();
        let ev = d.push_bits(bits.iter().copied());
        assert_eq!(ev[0], HdlcEvent::FlagSync);
        assert_eq!(frames_of(&ev), vec![(frame.clone(), true)]);
        // the 0xFF address needs stuffing: 1111 1 0 111...
        assert_eq!(&bits[24..30], &[true, true, true, true, true, false]);
    }

    #[test]
    fn random_frames_with_long_runs_of_ones() {
        let mut rng = Rng::new(42);
        for round in 0..200 {
            let n_frames = 1 + rng.range(0, 5) as usize;
            let frames: Vec<Vec<u8>> = (0..n_frames)
                .map(|_| {
                    let len = 3 + rng.range(0, 300) as usize;
                    (0..len)
                        .map(|_| match rng.range(0, 4) {
                            0 => 0xFF,
                            1 => 0x7E,
                            2 => 0xFE,
                            _ => rng.next_u64() as u8,
                        })
                        .collect()
                })
                .collect();
            let mut e = HdlcEncoder::with_frames(1 + round % 3, &frames);
            let bits = encode_all(&mut e);
            // no flag pattern or 7 ones may appear inside frames: decode must be exact
            let mut d = HdlcDecoder::new();
            let ev = d.push_bits(bits);
            let got = frames_of(&ev);
            assert_eq!(got.len(), frames.len());
            for (g, f) in got.iter().zip(&frames) {
                assert_eq!(&g.0, f);
                assert!(g.1);
            }
        }
    }

    #[test]
    fn streaming_mode_idles_with_flags() {
        let mut e = HdlcEncoder::new(2);
        let mut bits = Vec::new();
        for _ in 0..40 {
            bits.push(e.next_bit().unwrap());
        }
        e.push_frame(&[1, 2, 3, 4]);
        for _ in 0..200 {
            bits.push(e.next_bit().unwrap());
        }
        e.push_frame(&[5, 6, 7]);
        e.push_frame(&[8, 9, 10, 11, 12]);
        e.finish();
        bits.extend(encode_all(&mut e));
        let mut d = HdlcDecoder::new();
        let f = frames_of(&d.push_bits(bits));
        assert_eq!(f, vec![(vec![1, 2, 3, 4], true), (vec![5, 6, 7], true), (vec![8, 9, 10, 11, 12], true)]);
        assert!(e.is_done());
        assert_eq!(e.next_bit(), None);
    }

    #[test]
    fn bit_errors_give_bad_crc() {
        let mut rng = Rng::new(7);
        let mut bad = 0;
        let mut total = 0;
        for _ in 0..300 {
            let frame = rng.bytes(20);
            let mut e = HdlcEncoder::with_frames(2, [&frame]);
            let mut bits = encode_all(&mut e);
            // flip one bit inside the frame body (after the preamble+opening flag)
            let pos = 24 + rng.range(0, 150) as usize;
            bits[pos] = !bits[pos];
            let mut d = HdlcDecoder::new();
            for f in frames_of(&d.push_bits(bits)) {
                total += 1;
                assert!(!(f.1 && f.0 != frame), "corrupted frame passed CRC");
                if !f.1 {
                    bad += 1;
                }
            }
        }
        assert!(bad > 200, "bad {bad} of {total}");
    }

    #[test]
    fn abort_and_short_frames() {
        let mut d = HdlcDecoder::new();
        let mut bits: Vec<bool> = Vec::new();
        let flag = |v: &mut Vec<bool>| (0..8).for_each(|i| v.push((FLAG >> i) & 1 == 1));
        flag(&mut bits);
        flag(&mut bits);
        // some data then abort (8 ones)
        for i in 0..20 {
            bits.push(i % 3 == 0);
        }
        bits.extend([true; 8]);
        // short frame (2 bytes + FCS)
        flag(&mut bits);
        let mut short = vec![0x12, 0x34];
        append_fcs(&mut short);
        let mut e = HdlcEncoder::new(0);
        e.push_raw_frame(&short);
        e.finish();
        let fb = encode_all(&mut e);
        bits.extend(fb);
        let ev = d.push_bits(bits);
        assert!(ev.contains(&HdlcEvent::Abort));
        assert!(frames_of(&ev).is_empty());
    }

    #[test]
    fn shared_zero_flags() {
        // 0111111011111101111110 : flags sharing zeros, then a frame
        let mut bits = vec![false];
        for _ in 0..3 {
            bits.extend([true; 6]);
            bits.push(false);
        }
        let mut e = HdlcEncoder::with_frames(0, [[0xAAu8, 0x55, 0x01]]);
        bits.extend(encode_all(&mut e).into_iter().skip(1)); // share the zero of the opening flag
        let mut d = HdlcDecoder::new();
        let ev = d.push_bits(bits);
        assert_eq!(ev[0], HdlcEvent::FlagSync);
        assert_eq!(frames_of(&ev), vec![(vec![0xAA, 0x55, 0x01], true)]);
    }

    #[test]
    fn closing_flags_count() {
        let mut e = HdlcEncoder::with_frames(0, [[1u8, 2, 3]]).closing_flags(3);
        let bits = encode_all(&mut e);
        let flag: Vec<bool> = (0..8).map(|i| (FLAG >> i) & 1 == 1).collect();
        assert_eq!(&bits[..8], &flag[..]);
        for k in 1..=3 {
            assert_eq!(&bits[bits.len() - 8 * k..bits.len() - 8 * (k - 1)], &flag[..]);
        }
        // the 4th-last octet position is frame data, not a flag
        let mut d = HdlcDecoder::new();
        assert_eq!(frames_of(&d.push_bits(bits)), vec![(vec![1, 2, 3], true)]);
    }

    #[test]
    fn bitsink_adaptor() {
        let mut s = HdlcBitSink::new();
        let mut e = HdlcEncoder::with_frames(4, [[0xFFu8, 0x03, 0x10, 0x20]]);
        s.status(RxStatus::CarrierUp);
        while let Some(b) = e.next_bit() {
            s.put_bit(b);
        }
        s.status(RxStatus::CarrierDown);
        assert_eq!(s.frames(), vec![(vec![0xFF, 0x03, 0x10, 0x20], true)]);
        let ev = s.take_events();
        assert_eq!(ev.first(), Some(&HdlcEvent::Status(RxStatus::CarrierUp)));
        assert_eq!(ev.last(), Some(&HdlcEvent::Status(RxStatus::CarrierDown)));
    }
}
