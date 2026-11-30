//! Shared helpers for the `basic_*` integration tests: run modems, collect bits/status and
//! measure bit errors. The channel simulator itself lives in `mecofax_dsp::common::sim`.
#![allow(dead_code)]

pub use mecofax_dsp::common::Rng;
pub use mecofax_dsp::common::sim::{Channel, Codec};
use mecofax_dsp::{BitSink, BitSource, RxModem, RxStatus, TxModem};

/// Bit source over a vector of bits.
pub struct VecSource {
    pub bits: Vec<bool>,
    pub pos: usize,
}

impl VecSource {
    pub fn new(bits: Vec<bool>) -> Self {
        Self { bits, pos: 0 }
    }
}

impl BitSource for VecSource {
    fn next_bit(&mut self) -> Option<bool> {
        let b = self.bits.get(self.pos).copied();
        self.pos += 1;
        b
    }
}

/// Records bits and status changes (with the bit count at which they occurred).
#[derive(Default, Debug)]
pub struct Recorder {
    pub bits: Vec<bool>,
    pub statuses: Vec<(usize, RxStatus)>,
}

impl BitSink for Recorder {
    fn put_bit(&mut self, bit: bool) {
        self.bits.push(bit);
    }
    fn status(&mut self, status: RxStatus) {
        self.statuses.push((self.bits.len(), status));
    }
}

impl Recorder {
    pub fn status_list(&self) -> Vec<RxStatus> {
        self.statuses.iter().map(|s| s.1).collect()
    }
    pub fn count(&self, s: RxStatus) -> usize {
        self.statuses.iter().filter(|x| x.1 == s).count()
    }
}

/// Run a modulator to completion.
pub fn modulate(tx: &mut dyn TxModem, src: &mut dyn BitSource) -> Vec<i16> {
    let mut out = Vec::new();
    let mut buf = [0i16; 160];
    loop {
        let n = tx.generate(src, &mut buf);
        out.extend_from_slice(&buf[..n]);
        if n < buf.len() {
            break;
        }
        assert!(out.len() < 8000 * 600, "modulator never finished");
    }
    assert!(tx.is_done());
    out
}

/// Feed audio to a demodulator in 160-sample (20 ms) blocks.
pub fn demodulate(rx: &mut dyn RxModem, audio: &[i16], sink: &mut dyn BitSink) {
    for c in audio.chunks(160) {
        rx.process(c, sink);
    }
}

/// Find `want` in `got` (searching the first `search` offsets using the first 64 bits) and
/// count bit errors. Returns `(offset, errors)`; errors = want.len() if not found.
pub fn align_errors(got: &[bool], want: &[bool], search: usize) -> (Option<usize>, usize) {
    let probe = want.len().min(64);
    if got.len() < probe {
        return (None, want.len());
    }
    for o in 0..search.min(got.len().saturating_sub(probe) + 1) {
        let mism = (0..probe).filter(|&i| got[o + i] != want[i]).count();
        if mism <= probe / 8 {
            let n = want.len().min(got.len() - o);
            let errs = (0..n).filter(|&i| got[o + i] != want[i]).count() + (want.len() - n);
            return (Some(o), errs);
        }
    }
    (None, want.len())
}

pub fn random_bits(seed: u64, n: usize) -> Vec<bool> {
    Rng::new(seed).bits(n)
}

pub fn silence(ms: usize) -> Vec<i16> {
    vec![0; ms * 8]
}
