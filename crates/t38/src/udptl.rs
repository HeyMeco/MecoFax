//! UDPTL framing (T.38 clause 9.1, Annex A), with error recovery by redundancy or parity
//! FEC.
//!
//! ```text
//! UDPTLPacket ::= SEQUENCE {
//!     seq-number          INTEGER (0..65535),
//!     primary-ifp-packet  TYPE-IDENTIFIER.&Type(IFPPacket),     -- open type
//!     error-recovery      CHOICE {
//!         secondary-ifp-packets SEQUENCE OF TYPE-IDENTIFIER.&Type(IFPPacket),
//!         fec-info SEQUENCE { fec-npackets INTEGER, fec-data SEQUENCE OF OCTET STRING } } }
//! ```
//!
//! Redundancy: packet `n` carries the IFPs of packets `n-1, n-2, ...` (most recent first).
//! Parity FEC with span `S` and `E` entries: entry `m` (0-based) of packet `n` is the XOR
//! (zero padded to the longest) of the IFPs of packets `n + m - k*E` for `k = 1..=S`, so
//! together the entries protect the previous `S*E` packets, interleaved.

use crate::ErrorCorrection;
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UdptlError {
    #[error("UDPTL packet truncated")]
    Truncated,
    #[error("invalid UDPTL packet: {0}")]
    Invalid(&'static str),
}

/// Error recovery part of a decoded UDPTL packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    /// Secondary IFP packets, `[0]` = seq-1, `[1]` = seq-2, ...
    Redundancy(Vec<Vec<u8>>),
    /// Parity FEC: `span` (fec-npackets) and the XOR entries.
    Fec { span: u32, entries: Vec<Vec<u8>> },
}

/// A decoded UDPTL packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UdptlPacket {
    pub seq: u16,
    pub primary: Vec<u8>,
    pub recovery: Recovery,
}

impl UdptlPacket {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.primary.len() + 8);
        out.extend_from_slice(&self.seq.to_be_bytes());
        put_len(&mut out, self.primary.len());
        out.extend_from_slice(&self.primary);
        match &self.recovery {
            Recovery::Redundancy(sec) => {
                out.push(0x00);
                put_len(&mut out, sec.len());
                for s in sec {
                    put_len(&mut out, s.len());
                    out.extend_from_slice(s);
                }
            }
            Recovery::Fec { span, entries } => {
                out.push(0x80);
                // fec-npackets: unconstrained INTEGER (length + two's complement octets)
                let bytes = span.to_be_bytes();
                let mut start = bytes.iter().position(|&b| b != 0).unwrap_or(3);
                if bytes[start] & 0x80 != 0 {
                    start -= 1; // keep it positive
                }
                put_len(&mut out, 4 - start);
                out.extend_from_slice(&bytes[start..]);
                put_len(&mut out, entries.len());
                for e in entries {
                    put_len(&mut out, e.len());
                    out.extend_from_slice(e);
                }
            }
        }
        out
    }

    pub fn decode(buf: &[u8]) -> Result<UdptlPacket, UdptlError> {
        let mut p = 0usize;
        let seq = u16::from_be_bytes([
            *buf.first().ok_or(UdptlError::Truncated)?,
            *buf.get(1).ok_or(UdptlError::Truncated)?,
        ]);
        p += 2;
        let primary = get_octets(buf, &mut p)?.to_vec();
        if p >= buf.len() {
            // Some implementations omit the error-recovery part entirely; be lenient.
            return Ok(UdptlPacket {
                seq,
                primary,
                recovery: Recovery::Redundancy(Vec::new()),
            });
        }
        let choice = buf[p];
        p += 1;
        let recovery = if choice & 0x80 == 0 {
            let n = get_len(buf, &mut p)?;
            if n > 64 {
                return Err(UdptlError::Invalid("too many secondary packets"));
            }
            let mut sec = Vec::with_capacity(n);
            for _ in 0..n {
                sec.push(get_octets(buf, &mut p)?.to_vec());
            }
            Recovery::Redundancy(sec)
        } else {
            let n = get_len(buf, &mut p)?;
            if n == 0 || n > 4 {
                return Err(UdptlError::Invalid("fec-npackets"));
            }
            let mut span: u32 = 0;
            for _ in 0..n {
                span = (span << 8) | *buf.get(p).ok_or(UdptlError::Truncated)? as u32;
                p += 1;
            }
            let ne = get_len(buf, &mut p)?;
            if ne > 64 || span > 64 {
                return Err(UdptlError::Invalid("FEC parameters"));
            }
            let mut entries = Vec::with_capacity(ne);
            for _ in 0..ne {
                entries.push(get_octets(buf, &mut p)?.to_vec());
            }
            Recovery::Fec { span, entries }
        };
        Ok(UdptlPacket {
            seq,
            primary,
            recovery,
        })
    }
}

fn put_len(out: &mut Vec<u8>, n: usize) {
    if n < 128 {
        out.push(n as u8);
    } else {
        let n = n.min(16383);
        out.push(0x80 | (n >> 8) as u8);
        out.push(n as u8);
    }
}

fn get_len(buf: &[u8], p: &mut usize) -> Result<usize, UdptlError> {
    let b = *buf.get(*p).ok_or(UdptlError::Truncated)?;
    *p += 1;
    if b & 0x80 == 0 {
        Ok(b as usize)
    } else if b & 0x40 == 0 {
        let b2 = *buf.get(*p).ok_or(UdptlError::Truncated)?;
        *p += 1;
        Ok((((b & 0x3f) as usize) << 8) | b2 as usize)
    } else {
        Err(UdptlError::Invalid("fragmented length"))
    }
}

fn get_octets<'a>(buf: &'a [u8], p: &mut usize) -> Result<&'a [u8], UdptlError> {
    let n = get_len(buf, p)?;
    let s = buf.get(*p..*p + n).ok_or(UdptlError::Truncated)?;
    *p += n;
    Ok(s)
}

fn xor_into(acc: &mut Vec<u8>, data: &[u8]) {
    if acc.len() < data.len() {
        acc.resize(data.len(), 0);
    }
    for (a, b) in acc.iter_mut().zip(data) {
        *a ^= *b;
    }
}

/// Builds UDPTL packets from IFP packets.
#[derive(Debug, Clone)]
pub struct UdptlEncoder {
    ec: ErrorCorrection,
    seq: u16,
    /// Previously sent IFPs, most recent first.
    history: VecDeque<Vec<u8>>,
    max_datagram: usize,
}

impl UdptlEncoder {
    /// `max_datagram`: the largest UDPTL datagram the remote accepts
    /// (`T38FaxMaxDatagram`); redundancy is reduced to stay below it.
    pub fn new(ec: ErrorCorrection, max_datagram: usize) -> Self {
        Self {
            ec,
            seq: 0,
            history: VecDeque::new(),
            max_datagram: max_datagram.max(32),
        }
    }

    /// The sequence number of the next packet.
    pub fn next_seq(&self) -> u16 {
        self.seq
    }

    /// Maximum IFP size so that at least the primary fits into a datagram.
    pub fn max_ifp_len(&self) -> usize {
        self.max_datagram.saturating_sub(8)
    }

    /// Wrap one IFP packet. Returns the datagram to send.
    pub fn encode(&mut self, ifp: &[u8]) -> Vec<u8> {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let base = 2 + 2 + ifp.len() + 2;
        let recovery = match self.ec {
            ErrorCorrection::None => Recovery::Redundancy(Vec::new()),
            ErrorCorrection::Redundancy(n) => {
                let mut sec = Vec::new();
                let mut size = base;
                for h in self.history.iter().take(n as usize) {
                    let add = h.len() + if h.len() < 128 { 1 } else { 2 };
                    if size + add > self.max_datagram {
                        break;
                    }
                    size += add;
                    sec.push(h.clone());
                }
                Recovery::Redundancy(sec)
            }
            ErrorCorrection::Fec { span, entries } => {
                let span = span.max(1) as usize;
                let mut entries = entries.max(1) as usize;
                let avail = self.history.len();
                if avail < span * entries {
                    entries = avail / span;
                }
                let span_out = if entries == 0 { 0 } else { span };
                let mut out = Vec::with_capacity(entries);
                for m in 0..entries {
                    let mut acc = Vec::new();
                    for k in 1..=span {
                        // packet seq + m - k*entries == history index (k*entries - m - 1)
                        let j = k * entries - m;
                        xor_into(&mut acc, &self.history[j - 1]);
                    }
                    out.push(acc);
                }
                Recovery::Fec {
                    span: span_out as u32,
                    entries: out,
                }
            }
        };
        self.history.push_front(ifp.to_vec());
        let keep = match self.ec {
            ErrorCorrection::None => 0,
            ErrorCorrection::Redundancy(n) => n as usize,
            ErrorCorrection::Fec { span, entries } => {
                span.max(1) as usize * entries.max(1) as usize
            }
        };
        self.history.truncate(keep);
        UdptlPacket {
            seq,
            primary: ifp.to_vec(),
            recovery,
        }
        .encode()
    }
}

/// An IFP packet delivered by the [`UdptlDecoder`], in sequence order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivered {
    pub seq: u16,
    pub ifp: Vec<u8>,
    /// Number of packets immediately before this one that were lost for good.
    pub lost_before: u16,
}

/// Decoder statistics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UdptlStats {
    pub received: u64,
    pub duplicates: u64,
    pub recovered: u64,
    pub lost: u64,
    pub errors: u64,
}

struct FecEntry {
    covers: Vec<u16>,
    data: Vec<u8>,
}

/// Receives UDPTL datagrams; suppresses duplicates, reorders, recovers lost packets from
/// redundancy/FEC and delivers IFP packets strictly in sequence order.
pub struct UdptlDecoder {
    next: Option<u16>,
    /// Known IFPs not yet delivered (offset from `next` → (seq, ifp)).
    pending: BTreeMap<u16, Vec<u8>>,
    /// Recently delivered IFPs (for FEC recovery).
    recent: VecDeque<(u16, Vec<u8>)>,
    fec: Vec<FecEntry>,
    /// Hold out-of-order packets for at most this many sequence numbers past a gap.
    reorder_window: u16,
    stats: UdptlStats,
}

impl Default for UdptlDecoder {
    fn default() -> Self {
        Self::new()
    }
}

const RECENT_KEEP: usize = 128;
const RESYNC_DISTANCE: i32 = 2000;

impl UdptlDecoder {
    pub fn new() -> Self {
        Self {
            next: None,
            pending: BTreeMap::new(),
            recent: VecDeque::new(),
            fec: Vec::new(),
            reorder_window: 6,
            stats: UdptlStats::default(),
        }
    }

    /// Change how many sequence numbers past a gap are buffered before the gap is
    /// declared lost (default 6).
    pub fn set_reorder_window(&mut self, n: u16) {
        self.reorder_window = n.max(1);
    }

    pub fn stats(&self) -> UdptlStats {
        self.stats
    }

    /// True if packets are held back waiting for a missing one.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn diff(&self, seq: u16) -> i32 {
        match self.next {
            Some(n) => seq.wrapping_sub(n) as i16 as i32,
            None => 0,
        }
    }

    fn known(&self, seq: u16) -> bool {
        self.diff(seq) < 0
            || self
                .pending
                .contains_key(&seq.wrapping_sub(self.next.unwrap_or(0)))
            || self.recent.iter().any(|(s, _)| *s == seq)
    }

    fn lookup(&self, seq: u16) -> Option<&[u8]> {
        if let Some(n) = self.next
            && let Some(v) = self.pending.get(&seq.wrapping_sub(n))
        {
            return Some(v);
        }
        self.recent
            .iter()
            .find(|(s, _)| *s == seq)
            .map(|(_, v)| v.as_slice())
    }

    /// Insert an IFP; returns true if it was new.
    fn insert(&mut self, seq: u16, ifp: Vec<u8>) -> bool {
        let Some(n) = self.next else { return false };
        let d = self.diff(seq);
        if !(0..0x8000).contains(&d) {
            return false;
        }
        let off = seq.wrapping_sub(n);
        if self.pending.contains_key(&off) {
            return false;
        }
        self.pending.insert(off, ifp);
        true
    }

    /// Process one datagram. Returns the IFP packets that became deliverable, in order.
    pub fn push(&mut self, datagram: &[u8]) -> Result<Vec<Delivered>, UdptlError> {
        let pkt = match UdptlPacket::decode(datagram) {
            Ok(p) => p,
            Err(e) => {
                self.stats.errors += 1;
                return Err(e);
            }
        };
        self.stats.received += 1;
        let seq = pkt.seq;
        let mut out = Vec::new();
        match self.next {
            None => {
                let back = match &pkt.recovery {
                    Recovery::Redundancy(s) => s.len() as u16,
                    Recovery::Fec { .. } => 0,
                };
                self.next = Some(seq.wrapping_sub(back));
            }
            Some(_) => {
                let d = self.diff(seq);
                if !(-RESYNC_DISTANCE..=RESYNC_DISTANCE).contains(&d) {
                    // The remote restarted its sequence numbers (or a huge loss): resync.
                    tracing::debug!(seq, next = ?self.next, "UDPTL sequence resync");
                    out.extend(self.flush());
                    self.pending.clear();
                    self.fec.clear();
                    self.next = Some(seq);
                }
            }
        }
        let new_primary = self.insert(seq, pkt.primary.clone());
        if !new_primary {
            self.stats.duplicates += 1;
        }
        match pkt.recovery {
            Recovery::Redundancy(sec) => {
                for (i, ifp) in sec.into_iter().enumerate() {
                    let s = seq.wrapping_sub(i as u16 + 1);
                    if self.insert(s, ifp) {
                        self.stats.recovered += 1;
                    }
                }
            }
            Recovery::Fec { span, entries } => {
                let e = entries.len();
                for (m, data) in entries.into_iter().enumerate() {
                    let covers = (1..=span as usize)
                        .map(|k| seq.wrapping_add(m as u16).wrapping_sub((k * e) as u16))
                        .collect::<Vec<_>>();
                    if covers
                        .iter()
                        .all(|s| self.diff(*s) < 0 && self.lookup(*s).is_none())
                    {
                        continue; // too old to matter
                    }
                    self.fec.push(FecEntry { covers, data });
                }
                self.try_fec();
            }
        }
        self.deliver(&mut out);
        Ok(out)
    }

    fn try_fec(&mut self) {
        loop {
            let mut progress = false;
            let mut i = 0;
            while i < self.fec.len() {
                let missing: Vec<u16> = self.fec[i]
                    .covers
                    .iter()
                    .copied()
                    .filter(|s| self.lookup(*s).is_none())
                    .collect();
                let useless = missing.iter().all(|s| self.diff(*s) < 0);
                if missing.is_empty() || useless {
                    self.fec.swap_remove(i);
                    continue;
                }
                if missing.len() == 1 {
                    let target = missing[0];
                    let mut acc = self.fec[i].data.clone();
                    for s in &self.fec[i].covers {
                        if *s != target
                            && let Some(d) = self.lookup(*s)
                        {
                            let d = d.to_vec();
                            xor_into(&mut acc, &d);
                        }
                    }
                    self.fec.swap_remove(i);
                    if self.insert(target, acc) {
                        self.stats.recovered += 1;
                        progress = true;
                    }
                    continue;
                }
                i += 1;
            }
            if !progress {
                break;
            }
        }
        if self.fec.len() > 256 {
            let drop = self.fec.len() - 256;
            self.fec.drain(..drop);
        }
    }

    fn pop_next(&mut self, lost_before: u16, out: &mut Vec<Delivered>) {
        let n = self.next.expect("next set");
        let ifp = self.pending.remove(&0).expect("pending at 0");
        // Shift offsets by one.
        let rest = std::mem::take(&mut self.pending);
        self.pending = rest.into_iter().map(|(k, v)| (k - 1, v)).collect();
        self.recent.push_back((n, ifp.clone()));
        if self.recent.len() > RECENT_KEEP {
            self.recent.pop_front();
        }
        out.push(Delivered {
            seq: n,
            ifp,
            lost_before,
        });
        self.next = Some(n.wrapping_add(1));
    }

    fn deliver(&mut self, out: &mut Vec<Delivered>) {
        loop {
            while self.pending.contains_key(&0) {
                self.pop_next(0, out);
            }
            let Some((&max_off, _)) = self.pending.iter().next_back() else {
                break;
            };
            if max_off < self.reorder_window {
                break;
            }
            // Give up on the gap.
            self.skip_gap(out);
        }
    }

    fn skip_gap(&mut self, out: &mut Vec<Delivered>) {
        let Some((&first, _)) = self.pending.iter().next() else {
            return;
        };
        if first == 0 {
            return;
        }
        let n = self.next.expect("next set");
        self.stats.lost += first as u64;
        tracing::trace!(from = n, count = first, "UDPTL packets lost");
        let rest = std::mem::take(&mut self.pending);
        self.pending = rest.into_iter().map(|(k, v)| (k - first, v)).collect();
        self.next = Some(n.wrapping_add(first));
        self.pop_next(first, out);
    }

    /// Deliver everything held back, declaring the gaps lost (call when no packet has
    /// arrived for a while).
    pub fn flush(&mut self) -> Vec<Delivered> {
        let mut out = Vec::new();
        while !self.pending.is_empty() {
            if self.pending.contains_key(&0) {
                self.pop_next(0, &mut out);
            } else {
                self.skip_gap(&mut out);
            }
        }
        out
    }

    /// Whether `seq` has been seen (delivered or pending).
    pub fn is_known(&self, seq: u16) -> bool {
        self.known(seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_vectors() {
        // seq 5, primary [0x04] (CED), redundancy with [0x02], [0x00]
        let p = UdptlPacket {
            seq: 5,
            primary: vec![0x04],
            recovery: Recovery::Redundancy(vec![vec![0x02], vec![0x00]]),
        };
        let b = p.encode();
        assert_eq!(
            b,
            [0x00, 0x05, 0x01, 0x04, 0x00, 0x02, 0x01, 0x02, 0x01, 0x00]
        );
        assert_eq!(UdptlPacket::decode(&b).unwrap(), p);

        let p = UdptlPacket {
            seq: 0x1234,
            primary: vec![0x06],
            recovery: Recovery::Fec {
                span: 3,
                entries: vec![vec![1, 2], vec![3]],
            },
        };
        let b = p.encode();
        assert_eq!(
            b,
            [
                0x12, 0x34, 0x01, 0x06, 0x80, 0x01, 0x03, 0x02, 0x02, 1, 2, 0x01, 3
            ]
        );
        assert_eq!(UdptlPacket::decode(&b).unwrap(), p);

        // long primary: two-octet length
        let long = vec![7u8; 300];
        let p = UdptlPacket {
            seq: 1,
            primary: long,
            recovery: Recovery::Redundancy(vec![]),
        };
        let b = p.encode();
        assert_eq!(&b[2..4], &[0x81, 0x2C]);
        assert_eq!(UdptlPacket::decode(&b).unwrap(), p);
        assert!(UdptlPacket::decode(&b[..100]).is_err());
    }

    fn ifps(n: usize) -> Vec<Vec<u8>> {
        (0..n).map(|i| vec![i as u8; 1 + (i * 7) % 23]).collect()
    }

    fn run(
        ec: ErrorCorrection,
        drop: impl Fn(usize) -> bool,
        n: usize,
    ) -> (Vec<Delivered>, UdptlStats) {
        let mut enc = UdptlEncoder::new(ec, 1400);
        let mut dec = UdptlDecoder::new();
        let mut out = Vec::new();
        for (i, ifp) in ifps(n).iter().enumerate() {
            let d = enc.encode(ifp);
            if !drop(i) {
                out.extend(dec.push(&d).unwrap());
            }
        }
        out.extend(dec.flush());
        (out, dec.stats())
    }

    #[test]
    fn redundancy_recovers_losses() {
        let (out, st) = run(
            ErrorCorrection::Redundancy(2),
            |i| i % 3 == 1 || i == 10 || i == 11,
            60,
        );
        let expect = ifps(60);
        assert_eq!(out.len(), 60);
        for (i, d) in out.iter().enumerate() {
            assert_eq!(d.seq as usize, i);
            assert_eq!(d.ifp, expect[i]);
            assert_eq!(d.lost_before, 0);
        }
        assert!(st.recovered > 0);
    }

    #[test]
    fn unrecoverable_loss_is_reported() {
        let (out, st) = run(
            ErrorCorrection::Redundancy(1),
            |i| (20..23).contains(&i),
            40,
        );
        // 20 and 21 are lost for good (22 is recovered from 23's redundancy)
        assert_eq!(out.len(), 38);
        let d22 = out.iter().find(|d| d.seq == 22).unwrap();
        assert_eq!(d22.lost_before, 2);
        assert_eq!(st.lost, 2);
    }

    #[test]
    fn fec_recovers_losses() {
        let ec = ErrorCorrection::Fec {
            span: 3,
            entries: 3,
        };
        let (out, st) = run(ec, |i| i == 15 || i == 30 || i == 31, 60);
        let expect = ifps(60);
        assert_eq!(out.len(), 60, "{st:?}");
        for (i, d) in out.iter().enumerate() {
            assert_eq!(d.seq as usize, i);
            // recovered packets may carry trailing zero padding
            assert_eq!(&d.ifp[..expect[i].len()], &expect[i][..]);
            assert!(d.ifp[expect[i].len()..].iter().all(|&b| b == 0));
        }
        assert!(st.recovered >= 3);
    }

    #[test]
    fn reorder_and_duplicates() {
        let mut enc = UdptlEncoder::new(ErrorCorrection::None, 1400);
        let dgs: Vec<_> = ifps(10).iter().map(|i| enc.encode(i)).collect();
        let mut dec = UdptlDecoder::new();
        let order = [0, 2, 1, 1, 3, 5, 4, 4, 0, 6, 7, 9, 8];
        let mut out = Vec::new();
        for &i in &order {
            out.extend(dec.push(&dgs[i]).unwrap());
        }
        let seqs: Vec<u16> = out.iter().map(|d| d.seq).collect();
        assert_eq!(seqs, (0..10).collect::<Vec<_>>());
        assert_eq!(dec.stats().duplicates, 3);
    }

    #[test]
    fn sequence_wraparound_and_first_packet_recovery() {
        let mut enc = UdptlEncoder::new(ErrorCorrection::Redundancy(3), 1400);
        enc.seq = 65530;
        let data = ifps(20);
        let dgs: Vec<_> = data.iter().map(|i| enc.encode(i)).collect();
        let mut dec = UdptlDecoder::new();
        let mut out = Vec::new();
        // first two lost, then everything arrives
        for d in &dgs[2..] {
            out.extend(dec.push(d).unwrap());
        }
        assert_eq!(out.len(), 20);
        assert_eq!(out[0].seq, 65530);
        assert_eq!(out[19].seq, 65530u16.wrapping_add(19));
        for (o, d) in out.iter().zip(&data) {
            assert_eq!(&o.ifp, d);
        }
    }

    #[test]
    fn redundancy_respects_max_datagram() {
        let mut enc = UdptlEncoder::new(ErrorCorrection::Redundancy(4), 120);
        for _ in 0..5 {
            let d = enc.encode(&[0x55; 50]);
            assert!(d.len() <= 120, "{}", d.len());
        }
    }
}
