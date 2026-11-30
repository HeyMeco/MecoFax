//! RTP (RFC 3550) for G.711 audio: packet coding, an adaptive jitter buffer and the
//! [`AudioStream`] given to the engine.

use crate::Codec;
use crate::g711;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;
use tracing::{debug, trace};

pub const FRAME: usize = 160;

impl Codec {
    /// Static RTP payload type.
    pub fn payload_type(self) -> u8 {
        match self {
            Codec::Pcmu => 0,
            Codec::Pcma => 8,
        }
    }
    pub fn from_payload_type(pt: u8) -> Option<Codec> {
        match pt {
            0 => Some(Codec::Pcmu),
            8 => Some(Codec::Pcma),
            _ => None,
        }
    }
    pub fn encoding_name(self) -> &'static str {
        match self {
            Codec::Pcmu => "PCMU",
            Codec::Pcma => "PCMA",
        }
    }
    pub(crate) fn encode(self, s: i16) -> u8 {
        match self {
            Codec::Pcma => g711::linear_to_alaw(s),
            Codec::Pcmu => g711::linear_to_ulaw(s),
        }
    }
    pub(crate) fn decode(self, b: u8) -> i16 {
        let t = g711::tables();
        match self {
            Codec::Pcma => t.alaw[b as usize],
            Codec::Pcmu => t.ulaw[b as usize],
        }
    }
}

/// A parsed RTP packet (payload borrowed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtpPacket<'a> {
    pub marker: bool,
    pub payload_type: u8,
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    pub payload: &'a [u8],
}

impl<'a> RtpPacket<'a> {
    pub fn parse(b: &'a [u8]) -> Option<RtpPacket<'a>> {
        if b.len() < 12 || b[0] >> 6 != 2 {
            return None;
        }
        let cc = (b[0] & 0x0F) as usize;
        let mut off = 12 + 4 * cc;
        if b[0] & 0x10 != 0 {
            let ext = b.get(off + 2..off + 4)?;
            off += 4 + 4 * u16::from_be_bytes([ext[0], ext[1]]) as usize;
        }
        let mut end = b.len();
        if b[0] & 0x20 != 0 {
            let pad = *b.last()? as usize;
            end = end.checked_sub(pad)?;
        }
        if off > end {
            return None;
        }
        Some(RtpPacket {
            marker: b[1] & 0x80 != 0,
            payload_type: b[1] & 0x7F,
            seq: u16::from_be_bytes([b[2], b[3]]),
            timestamp: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            ssrc: u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
            payload: &b[off..end],
        })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        out.push(0x80);
        out.push(((self.marker as u8) << 7) | (self.payload_type & 0x7F));
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.timestamp.to_be_bytes());
        out.extend_from_slice(&self.ssrc.to_be_bytes());
        out.extend_from_slice(self.payload);
    }
}

/// Receive statistics of an audio stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioStats {
    pub packets_received: u64,
    pub packets_late: u64,
    /// Frames for which no audio was available while the stream was running.
    pub frames_concealed: u64,
    /// Frames played out before the jitter buffer had started.
    pub frames_waiting: u64,
    /// Samples dropped to bound the delay.
    pub samples_dropped: u64,
    /// Current playout delay target in ms.
    pub target_ms: u32,
}

const MIN_TARGET: u64 = 320; // 40 ms
const MAX_TARGET: u64 = 960; // 120 ms
const EXT_OFFSET: u64 = 1 << 32;

/// Sample-based adaptive jitter buffer (8 kHz, decoded samples keyed by RTP timestamp).
pub struct JitterBuffer {
    packets: BTreeMap<u64, Vec<i16>>,
    ssrc: Option<u32>,
    last_raw: u32,
    last_ext: u64,
    newest_end: u64,
    play: Option<u64>,
    target: u64,
    jitter: f64,
    transit: Option<f64>,
    last_good: [i16; FRAME],
    conceal_run: u32,
    stats: AudioStats,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterBuffer {
    pub fn new() -> Self {
        Self {
            packets: BTreeMap::new(),
            ssrc: None,
            last_raw: 0,
            last_ext: 0,
            newest_end: 0,
            play: None,
            target: MIN_TARGET,
            jitter: 0.0,
            transit: None,
            last_good: [0; FRAME],
            conceal_run: 0,
            stats: AudioStats::default(),
        }
    }

    fn reset(&mut self) {
        self.packets.clear();
        self.ssrc = None;
        self.play = None;
        self.transit = None;
    }

    pub fn stats(&self) -> AudioStats {
        AudioStats {
            target_ms: (self.target / 8) as u32,
            ..self.stats
        }
    }

    /// Add a packet. `arrival_ms`: local receive time.
    pub fn push(&mut self, arrival_ms: u64, ssrc: u32, ts: u32, samples: Vec<i16>) {
        if samples.is_empty() {
            return;
        }
        let ext = match self.ssrc {
            Some(s) if s == ssrc => {
                let d = ts.wrapping_sub(self.last_raw) as i32;
                if d.unsigned_abs() > 8000 * 5 {
                    debug!(d, "RTP timestamp jump, resetting jitter buffer");
                    self.reset();
                    return self.push(arrival_ms, ssrc, ts, samples);
                }
                let e = (self.last_ext as i64 + d as i64) as u64;
                if d > 0 {
                    self.last_raw = ts;
                    self.last_ext = e;
                }
                e
            }
            _ => {
                if self.ssrc.is_some() {
                    debug!(ssrc, "RTP SSRC changed, resetting jitter buffer");
                }
                self.reset();
                self.ssrc = Some(ssrc);
                self.last_raw = ts;
                self.last_ext = EXT_OFFSET + ts as u64;
                self.newest_end = 0;
                self.last_ext
            }
        };
        self.stats.packets_received += 1;
        // RFC 3550 interarrival jitter (in samples)
        let transit = arrival_ms as f64 * 8.0 - ext as f64;
        if let Some(prev) = self.transit {
            let d = (transit - prev).abs();
            self.jitter += (d - self.jitter) / 16.0;
        }
        self.transit = Some(transit);
        let want = (MIN_TARGET as f64 + 2.0 * self.jitter)
            .clamp(MIN_TARGET as f64, MAX_TARGET as f64) as u64;
        if want > self.target {
            self.target = want;
        } else if want + 80 < self.target {
            self.target -= 8; // shrink slowly
        }
        if let Some(p) = self.play
            && ext + samples.len() as u64 <= p
        {
            self.stats.packets_late += 1;
            return;
        }
        self.newest_end = self.newest_end.max(ext + samples.len() as u64);
        self.packets.entry(ext).or_insert(samples);
    }

    /// Next 20 ms frame. Never blocks; conceals missing audio.
    pub fn pop(&mut self) -> [i16; FRAME] {
        let Some(play) = self.play.or_else(|| {
            let first = *self.packets.keys().next()?;
            (self.newest_end >= first + self.target).then_some(first)
        }) else {
            self.stats.frames_waiting += 1;
            return [0; FRAME];
        };
        self.play = Some(play);
        // bound the delay
        let max_depth = self.target + 640;
        let mut play = play;
        if self.newest_end > play + max_depth {
            let skip = self.newest_end - self.target - play;
            self.stats.samples_dropped += skip;
            trace!(skip, "jitter buffer overflow, skipping");
            play += skip;
        }
        let end = play + FRAME as u64;
        let mut out = [0i16; FRAME];
        let mut filled = 0usize;
        for (&ts, s) in self.packets.range(play.saturating_sub(4000)..end) {
            let pend = ts + s.len() as u64;
            if pend <= play {
                continue;
            }
            let from = ts.max(play);
            let to = pend.min(end);
            for t in from..to {
                out[(t - play) as usize] = s[(t - ts) as usize];
                filled += 1;
            }
        }
        if filled == 0 {
            self.stats.frames_concealed += 1;
            if self.newest_end <= play {
                // Underrun: the sender is behind; wait (do not advance) and grow the target.
                self.target = (self.target + 80).min(MAX_TARGET);
                self.play = Some(play);
                return self.conceal();
            }
            let f = self.conceal();
            self.advance(end);
            return f;
        }
        self.conceal_run = 0;
        self.last_good = out;
        self.advance(end);
        out
    }

    fn conceal(&mut self) -> [i16; FRAME] {
        self.conceal_run += 1;
        if self.conceal_run == 1 {
            let mut f = self.last_good;
            for s in f.iter_mut() {
                *s /= 2;
            }
            f
        } else {
            [0; FRAME]
        }
    }

    fn advance(&mut self, end: u64) {
        self.play = Some(end);
        while let Some((&ts, s)) = self.packets.iter().next() {
            if ts + s.len() as u64 <= end {
                self.packets.remove(&ts);
            } else {
                break;
            }
        }
    }
}

/// G.711 audio of an established call; 8 kHz linear PCM, 20 ms frames.
pub struct AudioStream {
    socket: Arc<UdpSocket>,
    remote: Arc<Mutex<SocketAddr>>,
    codec: Codec,
    seq: u16,
    ts: u32,
    ssrc: u32,
    first: bool,
    jb: Arc<Mutex<JitterBuffer>>,
    task: tokio::task::JoinHandle<()>,
    buf: Vec<u8>,
}

impl Drop for AudioStream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl AudioStream {
    pub(crate) fn start(
        socket: Arc<UdpSocket>,
        remote: Arc<Mutex<SocketAddr>>,
        codec: Codec,
    ) -> AudioStream {
        let jb = Arc::new(Mutex::new(JitterBuffer::new()));
        let task = {
            let socket = socket.clone();
            let remote = remote.clone();
            let jb = jb.clone();
            tokio::spawn(async move {
                let t0 = tokio::time::Instant::now();
                let mut buf = vec![0u8; 2048];
                let mut latched = false;
                loop {
                    let (n, src) = match socket.recv_from(&mut buf).await {
                        Ok(v) => v,
                        Err(e) => {
                            trace!(error = %e, "RTP recv error");
                            continue;
                        }
                    };
                    let Some(p) = RtpPacket::parse(&buf[..n]) else {
                        continue;
                    };
                    let Some(c) = Codec::from_payload_type(p.payload_type) else {
                        continue; // telephone-event, CN, ...
                    };
                    {
                        let mut r = remote.lock().expect("remote lock");
                        if *r != src {
                            if !latched {
                                debug!(from = %*r, to = %src, "symmetric RTP: latching remote address");
                            }
                            *r = src;
                        }
                    }
                    latched = true;
                    let samples: Vec<i16> = p.payload.iter().map(|&b| c.decode(b)).collect();
                    let now = t0.elapsed().as_millis() as u64;
                    jb.lock()
                        .expect("jb lock")
                        .push(now, p.ssrc, p.timestamp, samples);
                }
            })
        };
        AudioStream {
            socket,
            remote,
            codec,
            seq: rand::random(),
            ts: rand::random(),
            ssrc: rand::random(),
            first: true,
            jb,
            task,
            buf: Vec::with_capacity(200),
        }
    }

    /// Pop the next 20 ms frame from the jitter buffer. Returns silence (and counts a
    /// gap) if no packet arrived in time. Call exactly once per 20 ms tick.
    pub fn recv_frame(&mut self) -> [i16; 160] {
        self.jb.lock().expect("jb lock").pop()
    }

    /// Send a 20 ms frame (RTP timestamps/sequence handled internally).
    pub fn send_frame(&mut self, frame: &[i16; 160]) {
        let payload: Vec<u8> = frame.iter().map(|&s| self.codec.encode(s)).collect();
        self.buf.clear();
        RtpPacket {
            marker: self.first,
            payload_type: self.codec.payload_type(),
            seq: self.seq,
            timestamp: self.ts,
            ssrc: self.ssrc,
            payload: &payload,
        }
        .write(&mut self.buf);
        self.first = false;
        self.seq = self.seq.wrapping_add(1);
        self.ts = self.ts.wrapping_add(FRAME as u32);
        let dst = *self.remote.lock().expect("remote lock");
        if let Err(e) = self.socket.try_send_to(&self.buf, dst) {
            trace!(error = %e, "RTP send failed");
        }
    }

    /// The negotiated codec.
    pub fn codec(&self) -> Codec {
        self.codec
    }

    /// Current remote RTP address (after symmetric-RTP latching).
    pub fn remote_addr(&self) -> SocketAddr {
        *self.remote.lock().expect("remote lock")
    }

    /// Local RTP port.
    pub fn local_port(&self) -> u16 {
        self.socket.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    pub fn stats(&self) -> AudioStats {
        self.jb.lock().expect("jb lock").stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtp_roundtrip() {
        let payload = [1u8, 2, 3];
        let p = RtpPacket {
            marker: true,
            payload_type: 8,
            seq: 0xBEEF,
            timestamp: 0x01020304,
            ssrc: 0xAABBCCDD,
            payload: &payload,
        };
        let mut b = Vec::new();
        p.write(&mut b);
        assert_eq!(&b[..4], &[0x80, 0x88, 0xBE, 0xEF]);
        assert_eq!(RtpPacket::parse(&b).unwrap(), p);
        // with CSRC, extension and padding
        let raw = [
            0xB1, 0x00, 0, 1, 0, 0, 0, 160, 0, 0, 0, 9, // V=2 P X CC=1
            0, 0, 0, 7, // CSRC
            0xBE, 0xDE, 0, 1, 1, 2, 3, 4, // extension, 1 word
            0x55, 0x55, 0, 2, // payload 2 bytes + 2 padding
        ];
        let p = RtpPacket::parse(&raw).unwrap();
        assert_eq!(p.payload, &[0x55, 0x55]);
        assert_eq!(p.ssrc, 9);
        assert!(RtpPacket::parse(&raw[..10]).is_none());
    }

    fn frame(n: u32) -> Vec<i16> {
        (0..160).map(|i| (n * 200 + i) as i16).collect()
    }

    #[test]
    fn jitter_buffer_reorders_and_conceals() {
        let mut jb = JitterBuffer::new();
        // one arrival per 20 ms tick; 1 and 2 swapped, 4 lost
        let arrivals = [0u32, 2, 1, 3, 5, 6, 7, 8, 9, 10, 11, 12];
        let mut got = Vec::new();
        for (i, &n) in arrivals.iter().enumerate() {
            jb.push(i as u64 * 20, 7, 1000 + n * 160, frame(n));
            got.push(jb.pop());
        }
        assert_eq!(got[0], [0; FRAME]); // waiting for the playout delay
        assert_eq!(&got[1][..], &frame(0)[..]);
        assert_eq!(&got[2][..], &frame(1)[..]);
        assert_eq!(&got[3][..], &frame(2)[..]);
        assert_eq!(&got[4][..], &frame(3)[..]);
        // frame 4 concealed (attenuated repeat of 3)
        assert_eq!(got[5][10], frame(3)[10] / 2);
        assert_eq!(&got[6][..], &frame(5)[..]);
        assert_eq!(&got[11][..], &frame(10)[..]);
        assert_eq!(jb.stats().frames_concealed, 1);
        assert_eq!(jb.stats().samples_dropped, 0);
    }

    #[test]
    fn jitter_buffer_waits_for_target_then_handles_underrun() {
        let mut jb = JitterBuffer::new();
        jb.push(0, 1, 0, frame(0));
        assert_eq!(jb.pop(), [0; FRAME]); // waiting (only 20 ms buffered)
        jb.push(20, 1, 160, frame(1));
        jb.push(40, 1, 320, frame(2));
        assert_eq!(&jb.pop()[..], &frame(0)[..]);
        assert_eq!(&jb.pop()[..], &frame(1)[..]);
        assert_eq!(&jb.pop()[..], &frame(2)[..]);
        // underrun: concealment, then the late-but-in-order frame 3 still plays
        let _ = jb.pop();
        jb.push(100, 1, 480, frame(3));
        assert_eq!(&jb.pop()[..], &frame(3)[..]);
    }

    #[test]
    fn jitter_buffer_bounds_delay_and_wraps() {
        let mut jb = JitterBuffer::new();
        let start = u32::MAX - 160 * 3;
        for n in 0..40u32 {
            jb.push(n as u64, 5, start.wrapping_add(n * 160), frame(n));
        }
        let f = jb.pop();
        // 800 ms buffered: the buffer skipped ahead to keep the delay bounded
        assert!(jb.stats().samples_dropped > 0);
        assert_ne!(&f[..], &frame(0)[..]);
        let mut last = f[0];
        for _ in 0..3 {
            let f = jb.pop();
            assert_eq!(f[0] as i32 - last as i32, 200);
            last = f[0];
        }
    }
}
