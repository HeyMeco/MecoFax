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
use mecofax_dsp::v34::{
    MphMessage, ProbeAnalyzer, ProbeGenerator, ScramblerPoly, SymbolRate, V34ControlRx,
    V34ControlTx, V34Params, V34Rx, V34Tx,
};
use mecofax_dsp::v8::{AnswerTone, V8Menu, V8Rx, V8RxEvent, V8Tx};
use mecofax_dsp::{
    BitSink, BitSource, DEFAULT_TX_LEVEL_DBM0, Modulation, RxModem, RxStatus, Training, TxModem,
};

use crate::{Command, Event, Role, RxMode, Tone};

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
/// V.34 control channel preamble flags (~60 ms at 1200 bit/s).
const V34_CTRL_PREAMBLE_FLAGS: usize = 9;
/// V.34 primary channel preamble before ECM frames, in ms.
const V34_PRIMARY_PREAMBLE_MS: u32 = 60;
/// Internal HDLC marker prefix for V.34 control-channel rate-change MPh updates.
const V34_MPH_MARKER: [u8; 3] = [0xFF, 0x03, 0xFE];
/// Handshake timeout in samples (6 seconds at 8 kHz).
const V34_HANDSHAKE_TIMEOUT_SAMPLES: usize = 48_000;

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
    V8(V8Tx),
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
            TxJob::V8(v) => {
                let n = v.generate(out);
                (n, v.is_done())
            }
            TxJob::Modem(m, src) => {
                let n = m.generate(src, out);
                (n, n < out.len() || m.is_done())
            }
        }
    }
}

/// Byte collector `BitSink` used during V.34 Phase 2 `MPh` exchange.
struct MphSink {
    cur: u8,
    nbits: u8,
    bytes: Vec<u8>,
    carrier: bool,
    trained: bool,
}

impl MphSink {
    fn new() -> Self {
        Self { cur: 0, nbits: 0, bytes: Vec::new(), carrier: false, trained: false }
    }

    fn take_mph(&mut self, want_ack: bool) -> Option<MphMessage> {
        self.bytes
            .windows(6)
            .find_map(MphMessage::decode)
            .filter(|m| m.ack == want_ack)
    }
}

impl BitSink for MphSink {
    fn put_bit(&mut self, bit: bool) {
        if !self.trained {
            return;
        }
        if bit {
            self.cur |= 1 << self.nbits;
        }
        self.nbits += 1;
        if self.nbits == 8 {
            self.bytes.push(self.cur);
            self.cur = 0;
            self.nbits = 0;
        }
    }

    fn status(&mut self, status: RxStatus) {
        match status {
            RxStatus::CarrierUp => self.carrier = true,
            RxStatus::TrainingSucceeded => {
                self.trained = true;
                self.cur = 0;
                self.nbits = 0;
            }
            RxStatus::TrainingFailed | RxStatus::CarrierDown => {
                self.carrier = false;
                self.trained = false;
            }
        }
    }
}

/// Audio-path V.34 Phase 2 line probing (`L1`/`L2`) and `MPh` parameter negotiation.
struct V34Handshake {
    role: Role,
    max_bit_rate: u32,
    elapsed: usize,
    tx_queue: VecDeque<HandTx>,
    rx_ctrl: V34ControlRx,
    rx_sink: MphSink,
    probe: ProbeAnalyzer,
    probe_started: bool,
    probe_done: bool,
    probe_samples: usize,
    /// Answerer sets this once confirming `MPh` is queued for TX.
    agreed: Option<V34Params>,
}

enum HandTx {
    Silence(usize),
    Probe(ProbeGenerator),
    Mph(Box<V34ControlTx>, ByteBitSource),
}

impl HandTx {
    fn fill(&mut self, out: &mut [i16]) -> (usize, bool) {
        match self {
            HandTx::Silence(left) => {
                let n = (*left).min(out.len());
                out[..n].fill(0);
                *left -= n;
                (n, *left == 0)
            }
            HandTx::Probe(p) => {
                let n = p.generate(out);
                (n, p.is_done())
            }
            HandTx::Mph(tx, src) => {
                let n = tx.generate(src, out);
                (n, n < out.len() || tx.is_done())
            }
        }
    }
}

fn mph_payload(m: MphMessage) -> Vec<u8> {
    let raw = m.encode();
    let mut out = Vec::with_capacity(24);
    out.extend_from_slice(&[0xFF, 0xFF]);
    for _ in 0..3 {
        out.extend_from_slice(&raw);
    }
    out.extend_from_slice(&[0xFF, 0xFF]);
    out
}

fn params_from_mph(mph: MphMessage, cap_bps: u32) -> V34Params {
    let rate = mph.max_bit_rate.min(cap_bps).clamp(2400, 33600);
    let rate = (rate / 2400).max(1) * 2400;
    let (low, high) = mph.symbol_rate.carriers_hz();
    let fc = if mph.high_carrier { high } else { low };
    V34Params::new(rate, mph.symbol_rate, fc)
        .unwrap_or_else(|| V34Params::for_modulation(Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_2400)))
}

impl V34Handshake {
    fn new(role: Role, max_bit_rate: u32) -> Self {
        let mut tx_queue = VecDeque::new();
        if role == Role::Sender {
            let mph = MphMessage {
                max_bit_rate,
                control_rate: 1200,
                symbol_rate: SymbolRate::S3429,
                high_carrier: true,
                ack: false,
            };
            // Wait 160 ms so any V.8 CJ tail clears and receiver is ready in Phase 2, then
            // send 260 ms L1/L2 probing comb, 60 ms silence, then caller MPh on 1200 Hz.
            tx_queue.push_back(HandTx::Silence(1280));
            tx_queue.push_back(HandTx::Probe(ProbeGenerator::new(260)));
            tx_queue.push_back(HandTx::Silence(480));
            tx_queue.push_back(HandTx::Mph(
                Box::new(V34ControlTx::new(true)),
                ByteBitSource::new(mph_payload(mph)),
            ));
        }
        Self {
            role,
            max_bit_rate,
            elapsed: 0,
            tx_queue,
            // Caller listens on answerer's 2400 Hz control channel; answerer on caller's 1200 Hz.
            rx_ctrl: V34ControlRx::new(role == Role::Receiver),
            rx_sink: MphSink::new(),
            probe: ProbeAnalyzer::new(),
            probe_started: false,
            probe_done: false,
            probe_samples: 0,
            agreed: None,
        }
    }

    /// Drive one audio block; returns `Some(Ok(params))` when ready, `Some(Err(()))` on timeout.
    fn step(&mut self, rx: &[i16], tx: &mut [i16]) -> Option<Result<V34Params, ()>> {
        self.elapsed += rx.len();
        // ---- TX
        let mut pos = 0;
        while pos < tx.len() {
            if let Some(front) = self.tx_queue.front_mut() {
                let (n, done) = front.fill(&mut tx[pos..]);
                pos += n;
                if done {
                    self.tx_queue.pop_front();
                } else if n == 0 {
                    break;
                }
            } else {
                break;
            }
        }
        tx[pos..].fill(0);

        // ---- RX
        // Skip the first 80 ms (640 samples) so any V.8 CJ tail has drained before probing.
        if self.role == Role::Receiver
            && self.elapsed > 640
            && !self.probe_done
            && !self.rx_sink.carrier
        {
            let mean_sq: f64 =
                rx.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / rx.len().max(1) as f64;
            if mean_sq > 2000.0 {
                self.probe_started = true;
                self.probe.push(rx);
                self.probe_samples += rx.len();
                if self.probe_samples >= 1920 {
                    self.probe_done = true;
                }
            } else if self.probe_started && self.probe_samples >= 480 {
                self.probe_done = true;
            }
        }
        self.rx_ctrl.process(rx, &mut self.rx_sink);

        match self.role {
            Role::Sender => {
                if let Some(mph) = self.rx_sink.take_mph(true) {
                    let params = params_from_mph(mph, self.max_bit_rate);
                    return Some(Ok(params));
                }
            }
            Role::Receiver => {
                if self.agreed.is_none()
                    && let Some(caller_mph) = self.rx_sink.take_mph(false)
                {
                    let cap = self.max_bit_rate.min(caller_mph.max_bit_rate).clamp(2400, 33600);
                    let rec = if self.probe_samples >= 480 {
                        self.probe.finish().recommend(cap)
                    } else {
                        let rate = (cap / 2400).max(1) * 2400;
                        V34Params::for_modulation(
                            Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_14400),
                        )
                    };
                    let reply = MphMessage {
                        max_bit_rate: rec.bit_rate,
                        control_rate: 1200,
                        symbol_rate: rec.symbol_rate,
                        high_carrier: true,
                        ack: true,
                    };
                    self.tx_queue.push_back(HandTx::Silence(480));
                    self.tx_queue.push_back(HandTx::Mph(
                        Box::new(V34ControlTx::new(false)),
                        ByteBitSource::new(mph_payload(reply)),
                    ));
                    self.tx_queue.push_back(HandTx::Silence(320));
                    self.agreed = Some(rec);
                }
                if let Some(params) = self.agreed
                    && self.tx_queue.is_empty()
                {
                    return Some(Ok(params));
                }
            }
        }
        if self.elapsed >= V34_HANDSHAKE_TIMEOUT_SAMPLES {
            return Some(Err(()));
        }
        None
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

struct V34CtrlSink<'a> {
    hdlc: &'a mut HdlcDecoder,
    carrier: &'a mut bool,
    trained: &'a mut bool,
    events: &'a mut Vec<Event>,
    rate_update: &'a mut Option<MphMessage>,
}

impl BitSink for V34CtrlSink<'_> {
    fn put_bit(&mut self, bit: bool) {
        if !*self.trained {
            return;
        }
        if let Some((data, crc_ok)) = self.hdlc.put_bit(bit) {
            if crc_ok
                && data.len() == 9
                && data[..3] == V34_MPH_MARKER
                && let Some(mph) = MphMessage::decode(&data[3..9])
            {
                *self.rate_update = Some(mph);
                return;
            }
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
            RxStatus::TrainingSucceeded => {
                *self.trained = true;
                self.hdlc.reset();
            }
            RxStatus::TrainingFailed => {
                *self.trained = false;
                self.hdlc.reset();
            }
            RxStatus::CarrierDown => {
                *self.trained = false;
                self.hdlc.reset();
                if *self.carrier {
                    *self.carrier = false;
                    self.events.push(Event::CarrierDown { fast: false });
                }
            }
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
    // ---- V.8 / V.34 state
    v8_rx: V8Rx,
    v8_seen_cm: bool,
    v8_seen_jm: bool,
    v8_seen_cj: bool,
    v34_handshake: Option<V34Handshake>,
    v34_is_caller: bool,
    v34_params: Option<V34Params>,
    v34_ctrl_rx: Option<V34ControlRx>,
    v34_ctrl_hdlc: HdlcDecoder,
    v34_ctrl_carrier: bool,
    v34_ctrl_trained: bool,
    v34_pri_rx: Option<V34Rx>,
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
            v8_rx: V8Rx::new(),
            v8_seen_cm: false,
            v8_seen_jm: false,
            v8_seen_cj: false,
            v34_handshake: None,
            v34_is_caller: false,
            v34_params: None,
            v34_ctrl_rx: None,
            v34_ctrl_hdlc: HdlcDecoder::new(),
            v34_ctrl_carrier: false,
            v34_ctrl_trained: false,
            v34_pri_rx: None,
            finished: false,
        }
    }

    /// Queue a command from the session.
    pub fn execute(&mut self, cmd: Command) {
        if self.finished {
            return;
        }
        // V.8 full-duplex transitions interrupt in-flight ANSam / V.8 menus without emitting
        // a stale TxDone for the cancelled job.
        match &cmd {
            Command::SendV8Menu { .. } => {
                if matches!(self.job, Some(TxJob::Tone(_) | TxJob::Silence(_) | TxJob::V8(_))) {
                    self.job = None;
                }
                self.queue.retain(|c| {
                    !matches!(c, Command::SendTone(Tone::Ansam) | Command::Silence { .. })
                });
            }
            Command::SendV8Cj => {
                if matches!(self.job, Some(TxJob::V8(_))) {
                    self.job = None;
                }
            }
            Command::StartV34 { role: Role::Receiver, .. } => {
                if matches!(self.job, Some(TxJob::V8(_) | TxJob::Tone(_))) {
                    self.job = None;
                }
            }
            _ => {}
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
        self.job.is_some() || self.v34_handshake.is_some()
    }

    /// Start queued commands while no transmission is active.
    fn pump(&mut self) {
        while self.job.is_none() && self.v34_handshake.is_none() {
            let Some(cmd) = self.queue.pop_front() else { return };
            match cmd {
                Command::Receive(mode) => self.set_mode(mode),
                Command::Finished => {
                    self.queue.clear();
                    self.cng = None;
                    self.v34_handshake = None;
                    self.set_mode(RxMode::Idle);
                    self.finished = true;
                    return;
                }
                Command::SendTone(Tone::Cng) => self.cng = Some(ToneGenerator::cng()),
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
                Command::SendV8Menu { is_jm, v34_hdx } => {
                    let menu = if v34_hdx { V8Menu::fax_v34_hdx() } else { V8Menu::fax_no_v34() };
                    self.start(TxJob::V8(V8Tx::menu(is_jm, &menu, 8)));
                }
                Command::SendV8Cj => {
                    self.start(TxJob::V8(V8Tx::cj()));
                }
                Command::StartV34 { role, max_bit_rate } => {
                    self.cng = None;
                    self.v34_is_caller = role == Role::Sender;
                    self.v34_handshake = Some(V34Handshake::new(role, max_bit_rate));
                }
                Command::SendV34Control { frames } => {
                    let enc = HdlcEncoder::new(frames, V34_CTRL_PREAMBLE_FLAGS, 2);
                    let tx = V34ControlTx::new(self.v34_is_caller);
                    self.start(TxJob::Modem(Box::new(tx), TxSource::Hdlc(enc)));
                }
                Command::SendV34Primary { frames } => {
                    let params = self
                        .v34_params
                        .unwrap_or_else(|| V34Params::for_modulation(Modulation::V34_14400));
                    let flags =
                        ((params.bit_rate * V34_PRIMARY_PREAMBLE_MS / 1000 / 8) as usize).max(8);
                    let enc = HdlcEncoder::new(frames, flags, 2);
                    let poly =
                        if self.v34_is_caller { ScramblerPoly::Gpc } else { ScramblerPoly::Gpa };
                    let tx = V34Tx::with_params(params, poly, DEFAULT_TX_LEVEL_DBM0);
                    self.start(TxJob::Modem(Box::new(tx), TxSource::Hdlc(enc)));
                }
                Command::V34RateStepDown { max_bit_rate } => {
                    let rate = (max_bit_rate / 2400).clamp(1, 14) * 2400;
                    let new_params = match self.v34_params {
                        Some(cur) if rate <= cur.symbol_rate.max_bit_rate() => {
                            V34Params::new(rate, cur.symbol_rate, cur.carrier_hz).unwrap_or_else(
                                || {
                                    V34Params::for_modulation(
                                        Modulation::v34_from_rate(rate)
                                            .unwrap_or(Modulation::V34_2400),
                                    )
                                },
                            )
                        }
                        _ => V34Params::for_modulation(
                            Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_2400),
                        ),
                    };
                    self.apply_v34_params(new_params);
                    let mph = MphMessage {
                        max_bit_rate: new_params.bit_rate,
                        control_rate: 1200,
                        symbol_rate: new_params.symbol_rate,
                        high_carrier: true,
                        ack: true,
                    };
                    let mut frame = Vec::with_capacity(9);
                    frame.extend_from_slice(&V34_MPH_MARKER);
                    frame.extend_from_slice(&mph.encode());
                    let enc = HdlcEncoder::new(vec![frame], V34_CTRL_PREAMBLE_FLAGS, 2);
                    let tx = V34ControlTx::new(self.v34_is_caller);
                    self.start(TxJob::Modem(Box::new(tx), TxSource::Hdlc(enc)));
                }
            }
        }
    }

    fn apply_v34_params(&mut self, params: V34Params) {
        self.v34_params = Some(params);
        let peer_poly = if self.v34_is_caller { ScramblerPoly::Gpa } else { ScramblerPoly::Gpc };
        self.v34_pri_rx = Some(V34Rx::with_params(params, peer_poly));
        if self.v34_ctrl_rx.is_none() {
            // Peer's control channel direction is opposite to ours.
            self.v34_ctrl_rx = Some(V34ControlRx::new(!self.v34_is_caller));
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
            RxMode::Idle | RxMode::Hdlc | RxMode::V8 | RxMode::V34Control | RxMode::V34Primary => {
                None
            }
        };
        if let Some((m, training, kind)) = fast {
            match &mut self.fast_rx {
                // Short training continues with the equaliser of the previous carrier.
                Some((cur, rx)) if *cur == m && training == Training::Short => rx.reset(),
                _ => self.fast_rx = Some((m, self.factory.new_rx(m, training))),
            }
            self.fast.restart(kind);
        }
        if mode == RxMode::V34Primary {
            if let Some(rx) = self.v34_pri_rx.as_mut() {
                rx.reset();
            }
            self.fast.restart(FastKind::Ecm);
        }
        if matches!(mode, RxMode::V34Control | RxMode::V34Primary) {
            if let Some(rx) = self.v34_ctrl_rx.as_mut() {
                rx.reset();
            }
            self.v34_ctrl_hdlc.reset();
            self.v34_ctrl_carrier = false;
            self.v34_ctrl_trained = false;
        }
        if mode == RxMode::V8 && self.mode != RxMode::V8 {
            self.v8_rx.reset();
            self.v8_seen_cm = false;
            self.v8_seen_jm = false;
            self.v8_seen_cj = false;
            self.tones.reset();
        }
        if !matches!(mode, RxMode::Idle | RxMode::V34Control | RxMode::V34Primary)
            && self.v21_rx.is_none()
        {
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
        if self.finished {
            tx.fill(0);
            return events;
        }
        // ---- V.34 Phase 2 audio handshake (probing + MPh)
        if let Some(mut hs) = self.v34_handshake.take() {
            match hs.step(rx, tx) {
                Some(Ok(params)) => {
                    self.apply_v34_params(params);
                    events.push(Event::V34Ready {
                        modulation: params.modulation,
                        control_rate: 1200,
                    });
                    self.pump();
                }
                Some(Err(())) => {
                    events.push(Event::V34Failed);
                    self.pump();
                }
                None => {
                    self.v34_handshake = Some(hs);
                }
            }
            return events;
        }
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
                    if self.v34_handshake.is_some() {
                        break;
                    }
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
            match self.mode {
                RxMode::V34Control | RxMode::V34Primary => {
                    let mut rate_update = None;
                    if let Some(ctrl) = self.v34_ctrl_rx.as_mut() {
                        let mut sink = V34CtrlSink {
                            hdlc: &mut self.v34_ctrl_hdlc,
                            carrier: &mut self.v34_ctrl_carrier,
                            trained: &mut self.v34_ctrl_trained,
                            events: &mut events,
                            rate_update: &mut rate_update,
                        };
                        ctrl.process(rx, &mut sink);
                    }
                    if let Some(mph) = rate_update {
                        let params = params_from_mph(mph, 33600);
                        self.apply_v34_params(params);
                        events.push(Event::V34RateChanged { modulation: params.modulation });
                    }
                    if self.mode == RxMode::V34Primary
                        && let Some(pri) = self.v34_pri_rx.as_mut()
                    {
                        let mut sink = FastSink { st: &mut self.fast, events: &mut events };
                        pri.process(rx, &mut sink);
                    }
                }
                RxMode::V8 => {
                    for ev in self.v8_rx.process(rx) {
                        match ev {
                            V8RxEvent::AnswerTone(AnswerTone::Ansam) => {
                                events.push(Event::ToneDetected(Tone::Ansam));
                            }
                            V8RxEvent::AnswerTone(AnswerTone::Ced) => {
                                events.push(Event::ToneDetected(Tone::Ced));
                            }
                            V8RxEvent::Menu { is_jm, menu } => {
                                let flag =
                                    if is_jm { &mut self.v8_seen_jm } else { &mut self.v8_seen_cm };
                                if !*flag {
                                    *flag = true;
                                    events.push(Event::V8MenuReceived {
                                        is_jm,
                                        v34_hdx: menu.v34_hdx,
                                    });
                                }
                            }
                            V8RxEvent::Cj => {
                                if !self.v8_seen_cj {
                                    self.v8_seen_cj = true;
                                    events.push(Event::V8CjReceived);
                                }
                            }
                        }
                    }
                    // Also run V.21 HDLC + CNG detector in parallel for seamless legacy fallback.
                    if let Some(v21) = self.v21_rx.as_mut() {
                        let mut sink = V21Sink {
                            hdlc: &mut self.v21_hdlc,
                            carrier: &mut self.v21_carrier,
                            events: &mut events,
                        };
                        v21.process(rx, &mut sink);
                    }
                    self.tones.process(rx, |t| {
                        if t == Tone::Cng {
                            events.push(Event::ToneDetected(t));
                        }
                    });
                }
                _ => {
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
