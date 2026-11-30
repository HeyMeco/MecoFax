//! G.711 audio front-end: executes [`crate::Command`]s with fax modems and produces
//! [`crate::Event`]s from received audio.
//!
//! The modems come from a [`ModemFactory`] (default: [`DspModemFactory`] →
//! `mecofax_dsp::new_tx/new_rx`). HDLC framing and CNG/CED tones are implemented here
//! ([`hdlc`], [`tones`]).
//!
//! Behaviour:
//! * V.21 HDLC: 1 s flag preamble, frames separated by one flag, two closing flags.
//! * TCF: 1.5 s of zeros with the fast modem.
//! * ECM frames: HDLC over the fast modem with 200 ms of flags after the training.
//! * Receive: in every non-idle mode V.21 is demodulated (HDLC frames, carrier events);
//!   in `Tcf`/`Image`/`EcmImage` the fast demodulator runs in parallel. Tones are detected
//!   in `Hdlc` mode. Image data is reported in chunks once per `process` call.
//! * Any block length works; no allocation per sample.
use std::collections::VecDeque;

use mecofax_dsp::bits::ByteBitSource;
use mecofax_dsp::{BitSink, BitSource, Modulation, RxModem, RxStatus, Training, TxModem};

use crate::{Command, Event, RxMode};

pub mod hdlc;
pub mod tones;

use hdlc::{HdlcDecoder, HdlcEncoder};
use tones::{ToneDetector, ToneGenerator};

/// V.21 preamble before the first frame: 1 s at 300 bit/s.
pub const V21_PREAMBLE_FLAGS: usize = 38;
/// Duration of TCF in ms.
pub const TCF_MS: u32 = 1500;
/// Flags after training before ECM frames, in ms.
pub const ECM_PREAMBLE_MS: u32 = 200;

/// Creates modulators and demodulators (injectable for tests).
pub trait ModemFactory: Send {
    fn new_tx(&self, m: Modulation, training: Training) -> Box<dyn TxModem>;
    fn new_rx(&self, m: Modulation, training: Training) -> Box<dyn RxModem>;
}

/// The real modems from `mecofax-dsp`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DspModemFactory;

impl ModemFactory for DspModemFactory {
    fn new_tx(&self, m: Modulation, training: Training) -> Box<dyn TxModem> {
        mecofax_dsp::new_tx(m, training)
    }
    fn new_rx(&self, m: Modulation, training: Training) -> Box<dyn RxModem> {
        mecofax_dsp::new_rx(m, training)
    }
}

/// Bits for a modem transmission.
enum TxSource {
    Hdlc(HdlcEncoder),
    Zeros(usize),
    Bytes(ByteBitSource),
}

impl BitSource for TxSource {
    fn next_bit(&mut self) -> Option<bool> {
        match self {
            TxSource::Hdlc(h) => h.next_bit(),
            TxSource::Zeros(n) => {
                if *n == 0 {
                    None
                } else {
                    *n -= 1;
                    Some(false)
                }
            }
            TxSource::Bytes(b) => b.next_bit(),
        }
    }
}

enum TxJob {
    Silence(usize),
    Tone(ToneGenerator),
    Modem(Box<dyn TxModem>, TxSource),
}

impl TxJob {
    /// Fill `out`; returns (samples written, done).
    fn fill(&mut self, out: &mut [i16]) -> (usize, bool) {
        match self {
            TxJob::Silence(left) => {
                let n = (*left).min(out.len());
                out[..n].fill(0);
                *left -= n;
                (n, *left == 0)
            }
            TxJob::Tone(g) => {
                let n = g.fill(out);
                (n, g.is_done())
            }
            TxJob::Modem(m, src) => {
                let n = m.generate(src, out);
                (n, n < out.len() || m.is_done())
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FastKind {
    Tcf,
    Image,
    Ecm,
}

/// State of the fast receive path.
struct FastRx {
    kind: FastKind,
    carrier: bool,
    trained: bool,
    total_bits: usize,
    zero_run: usize,
    longest_zero_run: usize,
    cur: u8,
    nbits: u8,
    image: Vec<u8>,
    hdlc: HdlcDecoder,
}

impl FastRx {
    fn new() -> Self {
        Self {
            kind: FastKind::Tcf,
            carrier: false,
            trained: false,
            total_bits: 0,
            zero_run: 0,
            longest_zero_run: 0,
            cur: 0,
            nbits: 0,
            image: Vec::with_capacity(4096),
            hdlc: HdlcDecoder::new(),
        }
    }
    fn restart(&mut self, kind: FastKind) {
        self.kind = kind;
        self.carrier = false;
        self.trained = false;
        self.total_bits = 0;
        self.zero_run = 0;
        self.longest_zero_run = 0;
        self.cur = 0;
        self.nbits = 0;
        self.image.clear();
        self.hdlc.reset();
    }
}

struct FastSink<'a> {
    st: &'a mut FastRx,
    events: &'a mut Vec<Event>,
}

impl BitSink for FastSink<'_> {
    fn put_bit(&mut self, bit: bool) {
        let st = &mut *self.st;
        if !st.trained {
            return;
        }
        match st.kind {
            FastKind::Tcf => {
                st.total_bits += 1;
                if bit {
                    st.zero_run = 0;
                } else {
                    st.zero_run += 1;
                    st.longest_zero_run = st.longest_zero_run.max(st.zero_run);
                }
            }
            FastKind::Image => {
                if bit {
                    st.cur |= 1 << st.nbits;
                }
                st.nbits += 1;
                if st.nbits == 8 {
                    st.image.push(st.cur);
                    st.cur = 0;
                    st.nbits = 0;
                }
            }
            FastKind::Ecm => {
                if let Some((data, crc_ok)) = st.hdlc.put_bit(bit) {
                    self.events.push(Event::HdlcFrame { data, crc_ok, fast: true });
                }
            }
        }
    }

    fn status(&mut self, status: RxStatus) {
        let st = &mut *self.st;
        match status {
            RxStatus::CarrierUp => {
                if !st.carrier {
                    st.carrier = true;
                    self.events.push(Event::CarrierUp { fast: true });
                }
            }
            RxStatus::TrainingSucceeded => {
                st.trained = true;
                st.total_bits = 0;
                st.zero_run = 0;
                st.longest_zero_run = 0;
                st.hdlc.reset();
                self.events.push(Event::TrainingSucceeded);
            }
            RxStatus::TrainingFailed => {
                st.trained = false;
                self.events.push(Event::TrainingFailed);
            }
            RxStatus::CarrierDown => {
                if !st.carrier && !st.trained {
                    return;
                }
                if !st.trained {
                    // Energy without a recognised training sequence (e.g. the tail of the
                    // V.21 signal, or a failed training already reported): no data to deliver.
                    st.carrier = false;
                    st.hdlc.reset();
                    st.image.clear();
                    self.events.push(Event::CarrierDown { fast: true });
                    return;
                }
                match st.kind {
                    FastKind::Tcf => self.events.push(Event::TcfResult {
                        total_bytes: st.total_bits / 8,
                        longest_zero_run_bytes: st.longest_zero_run / 8,
                    }),
                    FastKind::Image => {
                        if !st.image.is_empty() {
                            self.events.push(Event::ImageData(std::mem::take(&mut st.image)));
                        }
                    }
                    FastKind::Ecm => {}
                }
                st.carrier = false;
                st.trained = false;
                st.hdlc.reset();
                self.events.push(Event::CarrierDown { fast: true });
            }
        }
    }
}

struct V21Sink<'a> {
    hdlc: &'a mut HdlcDecoder,
    carrier: &'a mut bool,
    events: &'a mut Vec<Event>,
}

impl BitSink for V21Sink<'_> {
    fn put_bit(&mut self, bit: bool) {
        if let Some((data, crc_ok)) = self.hdlc.put_bit(bit) {
            self.events.push(Event::HdlcFrame { data, crc_ok, fast: false });
        }
    }
    fn status(&mut self, status: RxStatus) {
        match status {
            RxStatus::CarrierUp => {
                if !*self.carrier {
                    *self.carrier = true;
                    self.events.push(Event::CarrierUp { fast: false });
                }
            }
            RxStatus::CarrierDown => {
                self.hdlc.reset();
                if *self.carrier {
                    *self.carrier = false;
                    self.events.push(Event::CarrierDown { fast: false });
                }
            }
            RxStatus::TrainingSucceeded | RxStatus::TrainingFailed => {}
        }
    }
}

/// Audio front-end. Driven in real time by the caller in 20 ms (160 sample) steps:
/// ```ignore
/// fe.execute(cmd);                 // for every command from the session
/// let events = fe.process(&rx_samples, &mut tx_samples); // every 20 ms
/// ```
pub struct AudioFrontEnd {
    factory: Box<dyn ModemFactory>,
    queue: VecDeque<Command>,
    job: Option<TxJob>,
    /// CNG plays while no transmit command is active.
    cng: Option<ToneGenerator>,
    mode: RxMode,
    v21_rx: Option<Box<dyn RxModem>>,
    v21_hdlc: HdlcDecoder,
    v21_carrier: bool,
    fast_rx: Option<(Modulation, Box<dyn RxModem>)>,
    fast: FastRx,
    tones: ToneDetector,
    finished: bool,
}

impl AudioFrontEnd {
    pub fn new() -> Self {
        Self::with_modem_factory(Box::new(DspModemFactory))
    }

    pub fn with_modem_factory(factory: Box<dyn ModemFactory>) -> Self {
        Self {
            factory,
            queue: VecDeque::new(),
            job: None,
            cng: None,
            mode: RxMode::Idle,
            v21_rx: None,
            v21_hdlc: HdlcDecoder::new(),
            v21_carrier: false,
            fast_rx: None,
            fast: FastRx::new(),
            tones: ToneDetector::new(),
            finished: false,
        }
    }

    /// Queue a command from the session.
    pub fn execute(&mut self, cmd: Command) {
        if self.finished {
            return;
        }
        self.queue.push_back(cmd);
        self.pump();
    }

    /// Current receive mode.
    pub fn rx_mode(&self) -> RxMode {
        self.mode
    }

    /// Whether a transmit command is in progress (CNG excluded).
    pub fn is_transmitting(&self) -> bool {
        self.job.is_some()
    }

    /// Start queued commands while no transmission is active.
    fn pump(&mut self) {
        while self.job.is_none() {
            let Some(cmd) = self.queue.pop_front() else { return };
            match cmd {
                Command::Receive(mode) => self.set_mode(mode),
                Command::Finished => {
                    self.queue.clear();
                    self.cng = None;
                    self.set_mode(RxMode::Idle);
                    self.finished = true;
                    return;
                }
                Command::SendTone(crate::Tone::Cng) => self.cng = Some(ToneGenerator::cng()),
                Command::SendTone(t) => self.start(TxJob::Tone(ToneGenerator::for_tone(t))),
                Command::Silence { ms } => self.start(TxJob::Silence(ms as usize * 8)),
                Command::SendHdlc { frames } => {
                    let enc = HdlcEncoder::new(frames, V21_PREAMBLE_FLAGS, 2);
                    let m = self.factory.new_tx(Modulation::V21, Training::Long);
                    self.start(TxJob::Modem(m, TxSource::Hdlc(enc)));
                }
                Command::SendTcf { modulation, training } => {
                    let bits = (modulation.bit_rate() * TCF_MS / 1000) as usize;
                    let m = self.factory.new_tx(modulation, training);
                    self.start(TxJob::Modem(m, TxSource::Zeros(bits)));
                }
                Command::SendImage { modulation, training, data } => {
                    let m = self.factory.new_tx(modulation, training);
                    self.start(TxJob::Modem(m, TxSource::Bytes(ByteBitSource::new(data))));
                }
                Command::SendEcmFrames { modulation, training, frames } => {
                    let flags = (modulation.bit_rate() * ECM_PREAMBLE_MS / 1000 / 8) as usize;
                    let enc = HdlcEncoder::new(frames, flags, 2);
                    let m = self.factory.new_tx(modulation, training);
                    self.start(TxJob::Modem(m, TxSource::Hdlc(enc)));
                }
            }
        }
    }

    fn start(&mut self, job: TxJob) {
        self.cng = None;
        self.job = Some(job);
    }

    fn set_mode(&mut self, mode: RxMode) {
        let fast = match mode {
            RxMode::Tcf { modulation, training } => Some((modulation, training, FastKind::Tcf)),
            RxMode::Image { modulation, training } => Some((modulation, training, FastKind::Image)),
            RxMode::EcmImage { modulation, training } => {
                Some((modulation, training, FastKind::Ecm))
            }
            RxMode::Idle | RxMode::Hdlc => None,
        };
        if let Some((m, training, kind)) = fast {
            match &mut self.fast_rx {
                // Short training continues with the equaliser of the previous carrier.
                Some((cur, rx)) if *cur == m && training == Training::Short => rx.reset(),
                _ => self.fast_rx = Some((m, self.factory.new_rx(m, training))),
            }
            self.fast.restart(kind);
        }
        if mode != RxMode::Idle && self.v21_rx.is_none() {
            self.v21_rx = Some(self.factory.new_rx(Modulation::V21, Training::Long));
        }
        if mode == RxMode::Hdlc && self.mode != RxMode::Hdlc {
            self.tones.reset();
        }
        self.mode = mode;
    }

    /// Process one block of received audio and generate the same number of transmit
    /// samples (`tx.len() == rx.len()`). Returns the events that occurred.
    pub fn process(&mut self, rx: &[i16], tx: &mut [i16]) -> Vec<Event> {
        let mut events = Vec::new();
        // ---- transmit
        let mut pos = 0;
        while pos < tx.len() {
            if let Some(job) = self.job.as_mut() {
                let (n, done) = job.fill(&mut tx[pos..]);
                pos += n;
                if done {
                    self.job = None;
                    events.push(Event::TxDone);
                    self.pump();
                } else if n == 0 {
                    break;
                }
            } else if let Some(cng) = self.cng.as_mut() {
                pos += cng.fill(&mut tx[pos..]);
            } else {
                break;
            }
        }
        tx[pos..].fill(0);
        // ---- receive
        if self.mode != RxMode::Idle && !self.finished {
            if let Some(v21) = self.v21_rx.as_mut() {
                let mut sink = V21Sink {
                    hdlc: &mut self.v21_hdlc,
                    carrier: &mut self.v21_carrier,
                    events: &mut events,
                };
                v21.process(rx, &mut sink);
            }
            let fast_mode = matches!(
                self.mode,
                RxMode::Tcf { .. } | RxMode::Image { .. } | RxMode::EcmImage { .. }
            );
            if fast_mode {
                if let Some((_, fast)) = self.fast_rx.as_mut() {
                    let mut sink = FastSink { st: &mut self.fast, events: &mut events };
                    fast.process(rx, &mut sink);
                }
                if self.fast.kind == FastKind::Image && !self.fast.image.is_empty() {
                    events.push(Event::ImageData(std::mem::take(&mut self.fast.image)));
                }
            }
            if self.mode == RxMode::Hdlc {
                self.tones.process(rx, |t| events.push(Event::ToneDetected(t)));
            }
        }
        events
    }
}

impl Default for AudioFrontEnd {
    fn default() -> Self {
        Self::new()
    }
}
