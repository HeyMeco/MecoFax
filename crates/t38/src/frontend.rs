//! Sans-IO T.38 terminal front-end for the T.30 engine.
//!
//! Command semantics (shared with the audio front-end contract in `mecofax_t30`):
//! * Transmit commands (`SendTone`, `Silence`, `SendHdlc`, `SendTcf`, `SendImage`,
//!   `SendEcmFrames`) are queued and executed strictly in order, paced in real time; each
//!   completes with [`Event::TxDone`] after the time the signal takes on an analogue line.
//!   `SendTone(Cng)` has no natural end: it is stopped (without `TxDone`) by the next
//!   transmit command or `Finished`.
//! * `Receive(mode)` takes effect immediately (it does not wait for queued transmissions)
//!   and only filters what is reported: `Idle` reports nothing, `Hdlc` reports tones and
//!   V.21, the fast modes additionally report fast-modem carriers and data (and V.21 in
//!   parallel). Fast-modem signals that arrive while not in a fast mode are held and
//!   reported when the matching `Receive` arrives while the carrier is still up.
//! * `Finished` stops transmission (sends `no-signal` if a signal was on).
//!
//! Transmission details: indicators are sent `indicator_repeats` times (default 3) when
//! UDPTL has no error correction, and once with redundancy/FEC (those already repeat them in
//! the following packets; repeated indicators with their own sequence numbers are not what
//! spandsp or a FRITZ!Box send).
//! V.21 HDLC: `v21-preamble`, 1 s of (virtual) flags, then the frame octets paced at
//! 300 bit/s in `hdlc-data` chunks, each frame closed by `hdlc-fcs-OK`, the last one by
//! `hdlc-fcs-OK-sig-end` (the FCS itself is not transmitted in T.38). Fast modems: the
//! training indicator, the training time, then data paced at the bit rate in 20 ms
//! chunks (`t4-non-ecm-data` … `t4-non-ecm-sig-end`, or HDLC fields for ECM), limited by
//! the remote's `T38FaxMaxDatagram`. TCF with `transferredTCF` is sent as 1.5 s of zero
//! octets; with `localTCF` only the training indicator and, 1.5 s later, the sig-end.

use crate::ifp::{
    DataField, DataType, FieldType, IfpPacket, Indicator, MsgType, decode_v34_rate,
    encode_v34_rate,
};
use crate::udptl::{UdptlDecoder, UdptlEncoder};
use crate::{ErrorCorrection, RateManagement, T38Params};
use mecofax_dsp::v8::V8Menu;
use mecofax_dsp::{Modulation, Training};
use mecofax_t30::{Command, Event, Role, RxMode, Tone};
use std::collections::VecDeque;
use tracing::{debug, trace, warn};

/// Timing knobs of the front-end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontEndConfig {
    /// How often each indicator packet is sent.
    pub indicator_repeats: u8,
    /// Duration of the V.21 flag preamble before the first HDLC frame.
    pub v21_preamble_ms: u32,
    /// Duration of CED.
    pub ced_ms: u32,
    /// Packetisation interval for V.21 data.
    pub v21_slice_ms: u32,
    /// Packetisation interval for fast-modem data.
    pub fast_slice_ms: u32,
    /// After a data signal (HDLC frames, TCF, image data), `no-signal` is sent this long
    /// after the signal's nominal end. The receiving gateway still has to play out what
    /// it buffered (and, for HDLC, append FCS and closing flag), so a `no-signal` exactly
    /// at the nominal end can cut the signal short. An AVM FRITZ!Box truncates the DCS
    /// that way and the call fails. `TxDone` is still reported at the nominal end.
    pub signal_tail_ms: u32,
    /// A V.21 carrier is considered down if nothing arrives for this long after a
    /// complete frame (gateways that omit `sig-end`).
    pub v21_idle_timeout_ms: u32,
    /// ... and for this long while a frame or the preamble is in progress.
    pub v21_busy_timeout_ms: u32,
    /// A fast-modem carrier is considered down after this long without packets.
    pub fast_timeout_ms: u32,
    /// Packets held back by the UDPTL decoder waiting for a lost one are released after
    /// this long.
    pub reorder_hold_ms: u32,
}

impl Default for FrontEndConfig {
    fn default() -> Self {
        Self {
            indicator_repeats: 3,
            v21_preamble_ms: 1000,
            ced_ms: 3000,
            // ~1 octet per packet at 300 bit/s, as spandsp and the FRITZ!Box send V.21
            v21_slice_ms: 20,
            fast_slice_ms: 20,
            signal_tail_ms: 200,
            v21_idle_timeout_ms: 1000,
            v21_busy_timeout_ms: 3000,
            fast_timeout_ms: 3000,
            reorder_hold_ms: 150,
        }
    }
}

/// Approximate training duration of a fast modem (only used for pacing).
pub fn training_ms(m: Modulation, t: Training) -> u32 {
    match (m, t) {
        (Modulation::V21, _) => 0,
        (Modulation::V27ter2400, _) => 943,
        (Modulation::V27ter4800, _) => 708,
        (Modulation::V29_7200 | Modulation::V29_9600, _) => 234,
        (_, Training::Long) => 1393,
        (_, Training::Short) => 273,
    }
}

fn data_type_modulation(d: DataType) -> Option<Modulation> {
    Some(match d {
        DataType::V21 => Modulation::V21,
        DataType::V27_2400 => Modulation::V27ter2400,
        DataType::V27_4800 => Modulation::V27ter4800,
        DataType::V29_7200 => Modulation::V29_7200,
        DataType::V29_9600 => Modulation::V29_9600,
        DataType::V17_7200 => Modulation::V17_7200,
        DataType::V17_9600 => Modulation::V17_9600,
        DataType::V17_12000 => Modulation::V17_12000,
        DataType::V17_14400 => Modulation::V17_14400,
        _ => return None,
    })
}

#[derive(Debug)]
enum Step {
    Ifp(IfpPacket),
    /// Emit a local event (e.g. virtual V.8 CJ completion after sending T.38 JM).
    Emit(Event),
    /// Report `TxDone`; the job continues (signal tail).
    TxDone,
    /// End of the job; reports `TxDone` unless already reported.
    Done,
    /// End of the job without emitting `TxDone` (e.g. `StartV34`).
    FinishSilent,
}

#[derive(Debug)]
struct TxJob {
    steps: VecDeque<(u64, Step)>,
    /// CNG: runs until preempted.
    endless: bool,
    /// `TxDone` was already reported (the job is in its signal tail).
    reported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Unit {
    Byte(u8),
    /// End of an HDLC frame: FCS (16 bits) + closing flag (8 bits).
    FrameEnd,
}

#[derive(Debug, Default)]
struct V21Rx {
    hdlc: Vec<u8>,
    corrupt: bool,
    last_ms: u64,
    /// Data seen since the preamble / last complete frame (a frame is in progress).
    busy: bool,
}

#[derive(Debug, Default)]
struct FastRx {
    modulation: Option<Modulation>,
    hdlc: Vec<u8>,
    corrupt: bool,
    last_ms: u64,
    /// CarrierUp/TrainingSucceeded have been reported to the engine.
    reported: bool,
    any_data: bool,
    tcf_total: usize,
    tcf_run: usize,
    tcf_longest: usize,
    /// Non-ECM data received while not in a fast receive mode.
    unclaimed: Vec<u8>,
    /// Fast HDLC frames received while not in a fast receive mode.
    deferred_frames: Vec<Event>,
}

/// Sans-IO T.38 terminal front-end for the T.30 engine.
pub struct T38FrontEnd {
    params: T38Params,
    cfg: FrontEndConfig,
    enc: UdptlEncoder,
    dec: UdptlDecoder,
    version: u8,
    // transmit side
    queue: VecDeque<Command>,
    job: Option<TxJob>,
    last_end: u64,
    signal_on: bool,
    send_no_signal: bool,
    // receive side
    mode: RxMode,
    v21: Option<V21Rx>,
    fast: Option<FastRx>,
    last_indicator: Option<Indicator>,
    hold_since: Option<u64>,
    /// Packets were lost right before the current packet (taints a carrier started now).
    loss_pending: bool,
    // V.8 / V.34 (T.38 v3) state
    v34_local_max: Option<u32>,
    v34_remote_rate: Option<u32>,
    v34_negotiated: Option<Modulation>,
    v34_ready_sent: bool,
    v34_wait_deadline: Option<u64>,
    events: Vec<Event>,
}

impl T38FrontEnd {
    pub fn new(params: T38Params) -> Self {
        Self::with_config(params, FrontEndConfig::default())
    }

    /// Create with explicit timing configuration.
    pub fn with_config(params: T38Params, cfg: FrontEndConfig) -> Self {
        let enc = UdptlEncoder::new(params.error_correction, params.max_datagram as usize);
        Self {
            version: params.version.min(3),
            params,
            cfg,
            enc,
            dec: UdptlDecoder::new(),
            queue: VecDeque::new(),
            job: None,
            last_end: 0,
            signal_on: false,
            send_no_signal: false,
            mode: RxMode::Idle,
            v21: None,
            fast: None,
            last_indicator: None,
            hold_since: None,
            loss_pending: false,
            v34_local_max: None,
            v34_remote_rate: None,
            v34_negotiated: None,
            v34_ready_sent: false,
            v34_wait_deadline: None,
            events: Vec::new(),
        }
    }

    pub fn params(&self) -> &T38Params {
        &self.params
    }

    /// UDPTL receive statistics.
    pub fn udptl_stats(&self) -> crate::udptl::UdptlStats {
        self.dec.stats()
    }

    /// True while a transmission is in progress or queued.
    pub fn is_transmitting(&self) -> bool {
        self.job.is_some() || !self.queue.is_empty()
    }

    /// Queue a command from the T.30 session.
    pub fn execute(&mut self, now_ms: u64, cmd: Command) {
        debug!(?cmd, "T.38 execute");
        match cmd {
            Command::Receive(mode) => self.set_mode(mode),
            Command::Finished => {
                self.queue.clear();
                // A job in its signal tail still sends its `no-signal` on time.
                if !self.job.as_ref().is_some_and(|j| j.reported) {
                    self.job = None;
                }
                if self.signal_on && self.job.is_none() {
                    self.send_no_signal = true;
                }
            }
            cmd => {
                // V.8 full-duplex transitions interrupt in-flight ANSam / V.8 menu without TxDone.
                match &cmd {
                    Command::SendV8Menu { .. } | Command::SendV8Cj => {
                        self.job = None;
                        self.last_end = now_ms;
                        self.queue.retain(|c| {
                            !matches!(
                                c,
                                Command::SendTone(Tone::Ansam)
                                    | Command::Silence { .. }
                                    | Command::SendV8Menu { .. }
                            )
                        });
                    }
                    Command::StartV34 { role, max_bit_rate } => {
                        if *role == Role::Receiver {
                            self.job = None;
                            self.last_end = now_ms;
                        }
                        let local = ((*max_bit_rate).min(self.params.max_bit_rate) / 2400)
                            .clamp(1, 14)
                            * 2400;
                        self.v34_local_max = Some(local);
                        self.v34_wait_deadline = Some(now_ms + 400);
                    }
                    Command::V34RateStepDown { max_bit_rate } => {
                        let rate = ((*max_bit_rate).min(self.params.max_bit_rate) / 2400)
                            .clamp(1, 14)
                            * 2400;
                        self.v34_negotiated = Modulation::v34_from_rate(rate);
                    }
                    _ => {
                        if self.job.as_ref().is_some_and(|j| j.endless) {
                            self.job = None;
                            self.last_end = now_ms;
                        }
                    }
                }
                self.queue.push_back(cmd);
                self.start_next(now_ms);
            }
        }
    }

    /// Handle a received UDPTL datagram.
    pub fn handle_datagram(&mut self, now_ms: u64, datagram: &[u8]) -> Vec<Event> {
        let mut out = std::mem::take(&mut self.events);
        match self.dec.push(datagram) {
            Ok(delivered) => {
                for d in delivered {
                    self.process_ifp(now_ms, &d.ifp, d.lost_before, &mut out);
                }
            }
            Err(e) => debug!(error = %e, len = datagram.len(), "bad UDPTL datagram"),
        }
        if self.dec.has_pending() {
            self.hold_since.get_or_insert(now_ms);
        } else {
            self.hold_since = None;
        }
        out
    }

    /// Called periodically (at least every 10 ms or at `next_timeout`). Returns events
    /// (e.g. TxDone when a timed transmission like a tone or TCF finished) and fills
    /// `out` with UDPTL datagrams to send.
    pub fn poll(&mut self, now_ms: u64, out: &mut Vec<Vec<u8>>) -> Vec<Event> {
        let mut ev = std::mem::take(&mut self.events);
        if self.send_no_signal {
            self.send_no_signal = false;
            self.send_indicator(Indicator::NoSignal, out);
        }
        // transmit
        loop {
            self.start_next(now_ms);
            let Some(job) = self.job.as_mut() else { break };
            let Some(&(at, _)) = job.steps.front() else {
                if job.endless {
                    break;
                }
                self.job = None;
                continue;
            };
            if at > now_ms {
                break;
            }
            let (at, step) = job.steps.pop_front().expect("step");
            match step {
                Step::Ifp(p) => self.send_ifp(&p, out),
                Step::Emit(e) => ev.push(e),
                Step::TxDone => {
                    job.reported = true;
                    ev.push(Event::TxDone);
                }
                Step::Done => {
                    let reported = job.reported;
                    self.job = None;
                    self.last_end = at;
                    if !reported {
                        ev.push(Event::TxDone);
                    }
                }
                Step::FinishSilent => {
                    self.job = None;
                    self.last_end = at;
                    self.try_emit_v34_ready(&mut ev);
                }
            }
        }
        // V.34 startup fallback timeout (if peer omitted v34-pri-rate)
        if let Some(deadline) = self.v34_wait_deadline
            && now_ms >= deadline
            && !self.v34_ready_sent
            && self.v34_local_max.is_some()
        {
            self.v34_wait_deadline = None;
            let rate = self.v34_local_max.unwrap();
            let m = Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_14400);
            self.v34_negotiated = Some(m);
            self.v34_ready_sent = true;
            ev.push(Event::V34Ready { modulation: m, control_rate: 1200 });
        }
        // receive timeouts
        if let Some(since) = self.hold_since
            && now_ms >= since + self.cfg.reorder_hold_ms as u64
        {
            self.hold_since = None;
            for d in self.dec.flush() {
                self.process_ifp(now_ms, &d.ifp, d.lost_before, &mut ev);
            }
        }
        if let Some(deadline) = self.v21_deadline()
            && now_ms >= deadline
        {
            debug!("V.21 carrier timeout (no sig-end)");
            self.v21_down(&mut ev);
        }
        if let Some(deadline) = self.fast_deadline()
            && now_ms >= deadline
        {
            debug!("fast carrier timeout (no sig-end)");
            self.fast_down(&mut ev);
        }
        ev
    }

    pub fn next_timeout(&self) -> Option<u64> {
        let mut t: Option<u64> = None;
        let mut upd = |v: Option<u64>| {
            if let Some(v) = v {
                t = Some(t.map_or(v, |t| t.min(v)));
            }
        };
        if self.send_no_signal || !self.events.is_empty() {
            upd(Some(0));
        }
        if let Some(job) = &self.job {
            upd(job.steps.front().map(|(at, _)| *at));
        } else if !self.queue.is_empty() {
            upd(Some(self.last_end));
        }
        upd(self.hold_since.map(|s| s + self.cfg.reorder_hold_ms as u64));
        if !self.v34_ready_sent {
            upd(self.v34_wait_deadline);
        }
        upd(self.v21_deadline());
        upd(self.fast_deadline());
        t
    }

    fn try_emit_v34_ready(&mut self, out: &mut Vec<Event>) {
        if self.v34_ready_sent {
            return;
        }
        if let (Some(local), Some(remote)) = (self.v34_local_max, self.v34_remote_rate) {
            let rate = (local.min(remote) / 2400).clamp(1, 14) * 2400;
            let m = Modulation::v34_from_rate(rate).unwrap_or(Modulation::V34_14400);
            self.v34_negotiated = Some(m);
            self.v34_ready_sent = true;
            self.v34_wait_deadline = None;
            out.push(Event::V34Ready { modulation: m, control_rate: 1200 });
        }
    }

    // -------------------------------------------------------------------------------
    // transmit

    fn ifp_budget(&self) -> usize {
        let copies = match self.params.error_correction {
            ErrorCorrection::None => 1,
            ErrorCorrection::Redundancy(n) => 1 + n.min(4) as usize,
            ErrorCorrection::Fec { entries, .. } => 1 + entries.min(4) as usize,
        };
        let max = self.enc.max_ifp_len();
        (max / copies).saturating_sub(2).max(24).min(max.max(24))
    }

    fn send_ifp(&mut self, p: &IfpPacket, out: &mut Vec<Vec<u8>>) {
        match p.msg {
            MsgType::Indicator(Indicator::NoSignal) => self.signal_on = false,
            MsgType::Indicator(_) => self.signal_on = true,
            MsgType::Data(_) => {
                if p.fields.iter().any(|f| {
                    matches!(
                        f.field_type,
                        FieldType::HdlcSigEnd
                            | FieldType::HdlcFcsOkSigEnd
                            | FieldType::HdlcFcsBadSigEnd
                            | FieldType::T4NonEcmSigEnd
                    )
                }) {
                    self.signal_on = false;
                }
            }
        }
        match p.encode(self.version) {
            Ok(b) => {
                trace!(seq = self.enc.next_seq(), ifp = ?p, "T.38 tx");
                out.push(self.enc.encode(&b));
            }
            Err(e) => warn!(error = %e, "cannot encode IFP packet"),
        }
    }

    /// How often an indicator packet is sent: `indicator_repeats` without UDPTL error
    /// correction, once with redundancy/FEC.
    fn indicator_repeats(&self) -> u8 {
        match self.params.error_correction {
            ErrorCorrection::None => self.cfg.indicator_repeats.max(1),
            _ => 1,
        }
    }

    fn send_indicator(&mut self, i: Indicator, out: &mut Vec<Vec<u8>>) {
        for _ in 0..self.indicator_repeats() {
            self.send_ifp(&IfpPacket::indicator(i), out);
        }
    }

    fn start_next(&mut self, now_ms: u64) {
        if self.job.is_some() {
            return;
        }
        let Some(cmd) = self.queue.pop_front() else {
            return;
        };
        let t0 = now_ms.max(self.last_end);
        let job = self.build_job(cmd, t0);
        self.job = Some(job);
    }

    fn indicator_steps(&self, i: Indicator, at: u64, steps: &mut VecDeque<(u64, Step)>) {
        for _ in 0..self.indicator_repeats() {
            steps.push_back((at, Step::Ifp(IfpPacket::indicator(i))));
        }
    }

    fn build_job(&self, cmd: Command, t0: u64) -> TxJob {
        let mut steps = VecDeque::new();
        let mut endless = false;
        match cmd {
            Command::SendTone(Tone::Cng) => {
                self.indicator_steps(Indicator::Cng, t0, &mut steps);
                endless = true;
            }
            Command::SendTone(Tone::Ced) => {
                self.indicator_steps(Indicator::Ced, t0, &mut steps);
                steps.push_back((t0 + self.cfg.ced_ms as u64, Step::Done));
            }
            Command::SendTone(Tone::Ansam) => {
                let ind = if self.version >= 3 { Indicator::V8Ansam } else { Indicator::Ced };
                self.indicator_steps(ind, t0, &mut steps);
                steps.push_back((t0 + self.cfg.ced_ms as u64, Step::Done));
            }
            Command::Silence { ms } => {
                if self.signal_on {
                    self.indicator_steps(Indicator::NoSignal, t0, &mut steps);
                }
                steps.push_back((t0 + ms as u64, Step::Done));
            }
            Command::SendHdlc { frames } => {
                self.indicator_steps(Indicator::V21Preamble, t0, &mut steps);
                let start = t0 + self.cfg.v21_preamble_ms as u64;
                let units = hdlc_units(&frames);
                let end = self.packetize(&units, DataType::V21, true, start, &mut steps);
                self.trailer(end, &mut steps);
            }
            Command::SendTcf {
                modulation,
                training,
            } => {
                let start = self.training_steps(modulation, training, t0, &mut steps);
                let dt = DataType::from_modulation(modulation);
                match self.params.rate_management {
                    RateManagement::TransferredTcf => {
                        let n = (modulation.bit_rate() as usize * 3 / 2) / 8;
                        let units = vec![Unit::Byte(0); n];
                        let end = self.packetize(&units, dt, false, start, &mut steps);
                        self.trailer(end, &mut steps);
                    }
                    RateManagement::LocalTcf => {
                        let end = start + 1500;
                        steps.push_back((
                            end,
                            Step::Ifp(IfpPacket::data(
                                dt,
                                vec![DataField::empty(FieldType::T4NonEcmSigEnd)],
                            )),
                        ));
                        self.trailer(end, &mut steps);
                    }
                }
            }
            Command::SendImage {
                modulation,
                training,
                data,
            } => {
                let start = self.training_steps(modulation, training, t0, &mut steps);
                let units: Vec<Unit> = data.iter().map(|&b| Unit::Byte(b)).collect();
                let dt = DataType::from_modulation(modulation);
                let end = self.packetize(&units, dt, false, start, &mut steps);
                self.trailer(end, &mut steps);
            }
            Command::SendEcmFrames {
                modulation,
                training,
                frames,
            } => {
                let start = self.training_steps(modulation, training, t0, &mut steps);
                let units = hdlc_units(&frames);
                let dt = DataType::from_modulation(modulation);
                let end = self.packetize(&units, dt, true, start, &mut steps);
                self.trailer(end, &mut steps);
            }
            Command::SendV8Menu { is_jm, v34_hdx } => {
                let menu = if v34_hdx { V8Menu::fax_v34_hdx() } else { V8Menu::fax_no_v34() };
                let ft = if is_jm { FieldType::JmMessage } else { FieldType::CmMessage };
                self.indicator_steps(Indicator::V8Signal, t0, &mut steps);
                steps.push_back((
                    t0 + 20,
                    Step::Ifp(IfpPacket::data(
                        DataType::V8,
                        vec![DataField::new(ft, menu.encode_octets())],
                    )),
                ));
                if is_jm {
                    // ITU-T T.38 v3 §D.2.3.1: CJ is not sent over IP; transition after JM.
                    steps.push_back((t0 + 40, Step::Emit(Event::V8CjReceived)));
                    steps.push_back((t0 + 40, Step::Done));
                } else {
                    steps.push_back((t0 + 1500, Step::Done));
                }
            }
            Command::SendV8Cj => {
                // T.38 v3 does not send V.8 CJ over IP; complete immediately.
                steps.push_back((t0, Step::Done));
            }
            Command::StartV34 { max_bit_rate, .. } => {
                let rate =
                    (max_bit_rate.min(self.params.max_bit_rate) / 2400).clamp(1, 14) * 2400;
                self.indicator_steps(Indicator::V34CntlChannel1200, t0, &mut steps);
                steps.push_back((
                    t0 + 20,
                    Step::Ifp(IfpPacket::data(
                        DataType::V34PriRate,
                        vec![DataField::new(FieldType::V34Rate, encode_v34_rate(rate))],
                    )),
                ));
                steps.push_back((t0 + 40, Step::FinishSilent));
            }
            Command::SendV34Control { frames } => {
                self.indicator_steps(Indicator::V34CntlChannel1200, t0, &mut steps);
                let units = hdlc_units(&frames);
                let end = self.packetize(&units, DataType::V34Cc1200, true, t0 + 40, &mut steps);
                self.trailer(end, &mut steps);
            }
            Command::SendV34Primary { frames } => {
                self.indicator_steps(Indicator::V34PriChannel, t0, &mut steps);
                let units = hdlc_units(&frames);
                let end = self.packetize(&units, DataType::V34PriCh, true, t0 + 120, &mut steps);
                self.trailer(end, &mut steps);
            }
            Command::V34RateStepDown { max_bit_rate } => {
                let rate =
                    (max_bit_rate.min(self.params.max_bit_rate) / 2400).clamp(1, 14) * 2400;
                self.indicator_steps(Indicator::V34CcRetrain, t0, &mut steps);
                steps.push_back((
                    t0 + 40,
                    Step::Ifp(IfpPacket::data(
                        DataType::V34PriRate,
                        vec![DataField::new(FieldType::V34Rate, encode_v34_rate(rate))],
                    )),
                ));
                self.indicator_steps(Indicator::V34CntlChannel1200, t0 + 60, &mut steps);
                steps.push_back((t0 + 80, Step::Done));
            }
            Command::Receive(_) | Command::Finished => {
                steps.push_back((t0, Step::Done));
            }
        }
        TxJob {
            steps,
            endless,
            reported: false,
        }
    }

    /// End of a data burst: TxDone at the nominal end, then after `signal_tail_ms` the
    /// `no-signal` indicators (they also carry the redundancy that protects the burst's
    /// last packets). The next transmission starts after the tail.
    fn trailer(&self, end: u64, steps: &mut VecDeque<(u64, Step)>) {
        steps.push_back((end, Step::TxDone));
        let off = end + self.cfg.signal_tail_ms as u64;
        self.indicator_steps(Indicator::NoSignal, off, steps);
        steps.push_back((off, Step::Done));
    }

    fn training_steps(
        &self,
        m: Modulation,
        t: Training,
        t0: u64,
        steps: &mut VecDeque<(u64, Step)>,
    ) -> u64 {
        match Indicator::training(m, t) {
            Some(i) => {
                self.indicator_steps(i, t0, steps);
                t0 + training_ms(m, t) as u64
            }
            None => {
                self.indicator_steps(Indicator::V21Preamble, t0, steps);
                t0 + self.cfg.v21_preamble_ms as u64
            }
        }
    }

    /// Schedule data units as paced IFP packets. Returns the end time of the signal.
    fn packetize(
        &self,
        units: &[Unit],
        dt: DataType,
        hdlc: bool,
        start: u64,
        steps: &mut VecDeque<(u64, Step)>,
    ) -> u64 {
        let rate = match dt {
            DataType::V34Cc1200 => 1200u64,
            DataType::V34PriCh => {
                self.v34_negotiated.map_or(self.params.max_bit_rate, |m| m.bit_rate()) as u64
            }
            _ => data_type_modulation(dt).map_or(300, |m| m.bit_rate()) as u64,
        };
        let slice = if dt == DataType::V21 {
            self.cfg.v21_slice_ms
        } else {
            self.cfg.fast_slice_ms
        }
        .max(1) as u64;
        let budget = self.ifp_budget();
        let data_ft = if hdlc {
            FieldType::HdlcData
        } else {
            FieldType::T4NonEcmData
        };

        // Group units into slices by their start time. HDLC end markers (`fcs-OK`, which
        // becomes `fcs-OK-sig-end` for the last frame) go into a packet of their own, sent
        // when the frame's data is done, as spandsp and the FRITZ!Box do. A FRITZ!Box
        // drops the data of a packet that also carries `fcs-OK-sig-end`: it sent the
        // remote a DCS without its last octet, and the call failed.
        let mut slices: Vec<(u64, Vec<DataField>)> = Vec::new();
        let mut bit_pos: u64 = 0;
        for u in units {
            let t_off = bit_pos * 1000 / rate;
            // keep packet times monotonic
            let not_before = slices.last().map_or(start, |(t, _)| *t);
            match *u {
                Unit::Byte(b) => {
                    let at = (start + t_off / slice * slice).max(not_before);
                    let new_slice = match slices.last() {
                        Some((t, fields)) => {
                            *t != at || fields.last().is_some_and(|f| f.field_type != data_ft)
                        }
                        None => true,
                    };
                    if new_slice {
                        slices.push((at, Vec::new()));
                    }
                    let fields = &mut slices.last_mut().expect("slice").1;
                    // T.38 carries octets in transmission order, first bit = MSB
                    // (our internal convention is LSB-first).
                    let b = b.reverse_bits();
                    match fields.last_mut() {
                        Some(f) if f.field_type == data_ft => f.data.push(b),
                        _ => fields.push(DataField::new(data_ft, vec![b])),
                    }
                    bit_pos += 8;
                }
                Unit::FrameEnd => {
                    let at = (start + t_off).max(not_before);
                    slices.push((at, vec![DataField::empty(FieldType::HdlcFcsOk)]));
                    bit_pos += 24;
                }
            }
        }
        let end = start + (bit_pos * 1000).div_ceil(rate);
        // Mark the end of the signal.
        match slices.last_mut() {
            Some((_, fields)) => {
                let last = fields.last_mut().expect("non-empty slice");
                match last.field_type {
                    FieldType::HdlcFcsOk => last.field_type = FieldType::HdlcFcsOkSigEnd,
                    FieldType::T4NonEcmData => last.field_type = FieldType::T4NonEcmSigEnd,
                    _ => fields.push(DataField::empty(if hdlc {
                        FieldType::HdlcSigEnd
                    } else {
                        FieldType::T4NonEcmSigEnd
                    })),
                }
            }
            None => slices.push((
                start,
                vec![DataField::empty(if hdlc {
                    FieldType::HdlcSigEnd
                } else {
                    FieldType::T4NonEcmSigEnd
                })],
            )),
        }
        // Split into IFP packets within the size budget.
        for (at, fields) in slices {
            let mut cur: Vec<DataField> = Vec::new();
            let mut size = 2usize;
            for mut f in fields {
                loop {
                    let room = budget.saturating_sub(size + 4);
                    if !f.data.is_empty() && f.data.len() > room {
                        if room >= 4 {
                            // split the field; the remainder keeps the (sig-end) type
                            let rest = f.data.split_off(room);
                            let head = DataField::new(data_ft, std::mem::take(&mut f.data));
                            cur.push(head);
                            f.data = rest;
                        }
                        if !cur.is_empty() {
                            steps.push_back((
                                at,
                                Step::Ifp(IfpPacket::data(dt, std::mem::take(&mut cur))),
                            ));
                        }
                        size = 2;
                        continue;
                    }
                    size += 4 + f.data.len();
                    cur.push(f);
                    break;
                }
            }
            if !cur.is_empty() {
                steps.push_back((at, Step::Ifp(IfpPacket::data(dt, cur))));
            }
        }
        end
    }

    // -------------------------------------------------------------------------------
    // receive

    fn set_mode(&mut self, mode: RxMode) {
        self.mode = mode;
        if !is_fast_mode(mode) {
            return;
        }
        let Some(f) = self.fast.as_mut() else { return };
        if !f.reported {
            f.reported = true;
            self.events.push(Event::CarrierUp { fast: true });
            self.events.push(Event::TrainingSucceeded);
        }
        let frames = std::mem::take(&mut f.deferred_frames);
        self.events.extend(frames);
        let data = std::mem::take(&mut f.unclaimed);
        if !data.is_empty() {
            let mut ev = Vec::new();
            self.fast_data(&data, &mut ev);
            self.events.extend(ev);
        }
    }

    fn emit(&self, ev: Event, out: &mut Vec<Event>) {
        let always = matches!(
            ev,
            Event::V34Ready { .. } | Event::V34RateChanged { .. } | Event::V34Failed
        );
        let ok = always
            || match self.mode {
                RxMode::Idle => false,
                RxMode::Hdlc => match &ev {
                    Event::CarrierUp { fast } | Event::CarrierDown { fast } => !fast,
                    Event::HdlcFrame { fast, .. } => !fast,
                    Event::ToneDetected(_) => true,
                    _ => false,
                },
                RxMode::V8 => match &ev {
                    Event::CarrierUp { fast } | Event::CarrierDown { fast } => !fast,
                    Event::HdlcFrame { fast, .. } => !fast,
                    Event::ToneDetected(_)
                    | Event::V8MenuReceived { .. }
                    | Event::V8CjReceived => true,
                    _ => false,
                },
                RxMode::V34Control => match &ev {
                    Event::CarrierUp { fast } | Event::CarrierDown { fast } => !fast,
                    Event::HdlcFrame { fast, .. } => !fast,
                    _ => false,
                },
                _ => true,
            };
        if ok {
            out.push(ev);
        } else {
            trace!(?ev, mode = ?self.mode, "event filtered");
        }
    }

    fn v21_deadline(&self) -> Option<u64> {
        self.v21.as_ref().map(|v| {
            v.last_ms
                + if v.busy || !v.hdlc.is_empty() {
                    self.cfg.v21_busy_timeout_ms
                } else {
                    self.cfg.v21_idle_timeout_ms
                } as u64
        })
    }

    fn fast_deadline(&self) -> Option<u64> {
        self.fast
            .as_ref()
            .map(|f| f.last_ms + self.cfg.fast_timeout_ms as u64)
    }

    fn v21_up(&mut self, now: u64, out: &mut Vec<Event>) {
        if self.v21.is_none() {
            self.v21 = Some(V21Rx {
                last_ms: now,
                busy: true,
                corrupt: self.loss_pending,
                ..Default::default()
            });
            self.emit(Event::CarrierUp { fast: false }, out);
        }
    }

    fn v21_down(&mut self, out: &mut Vec<Event>) {
        if let Some(v) = self.v21.take() {
            if !v.hdlc.is_empty() {
                debug!(len = v.hdlc.len(), "discarding incomplete V.21 HDLC frame");
            }
            self.emit(Event::CarrierDown { fast: false }, out);
        }
    }

    fn fast_up(&mut self, now: u64, m: Option<Modulation>, out: &mut Vec<Event>) {
        if self.fast.is_some() {
            return;
        }
        let reported = is_fast_mode(self.mode);
        self.fast = Some(FastRx {
            modulation: m,
            last_ms: now,
            reported,
            corrupt: self.loss_pending,
            ..Default::default()
        });
        if let (
            Some(m),
            RxMode::Tcf { modulation, .. }
            | RxMode::Image { modulation, .. }
            | RxMode::EcmImage { modulation, .. },
        ) = (m, self.mode)
            && m != modulation
        {
            debug!(?m, expected = ?modulation, "fast modulation differs from the expected one");
        }
        self.emit(Event::CarrierUp { fast: true }, out);
        self.emit(Event::TrainingSucceeded, out);
    }

    fn fast_down(&mut self, out: &mut Vec<Event>) {
        let Some(f) = self.fast.take() else { return };
        if !f.reported {
            if !f.unclaimed.is_empty() || !f.deferred_frames.is_empty() {
                debug!(
                    bytes = f.unclaimed.len(),
                    "fast-modem data received outside a fast receive mode, dropped"
                );
            }
            return;
        }
        if let RxMode::Tcf { .. } = self.mode {
            let ev = if !f.any_data && self.params.rate_management == RateManagement::LocalTcf {
                // The gateways check TCF locally; report a perfect result.
                let n = f.modulation.map_or(14400, |m| m.bit_rate()) as usize * 3 / 16;
                Event::TcfResult {
                    total_bytes: n,
                    longest_zero_run_bytes: n,
                }
            } else {
                Event::TcfResult {
                    total_bytes: f.tcf_total,
                    longest_zero_run_bytes: f.tcf_longest,
                }
            };
            self.emit(ev, out);
        }
        if !f.hdlc.is_empty() {
            debug!(len = f.hdlc.len(), "discarding incomplete fast HDLC frame");
        }
        self.emit(Event::CarrierDown { fast: true }, out);
    }

    fn fast_data(&mut self, data: &[u8], out: &mut Vec<Event>) {
        let mode = self.mode;
        let Some(f) = self.fast.as_mut() else { return };
        f.any_data = true;
        match mode {
            RxMode::Tcf { .. } => {
                for &b in data {
                    f.tcf_total += 1;
                    if b == 0 {
                        f.tcf_run += 1;
                        f.tcf_longest = f.tcf_longest.max(f.tcf_run);
                    } else {
                        f.tcf_run = 0;
                    }
                }
            }
            RxMode::Image { .. } => out.push(Event::ImageData(data.to_vec())),
            RxMode::EcmImage { .. } | RxMode::V34Primary => {
                trace!(len = data.len(), "non-ECM data in ECM mode ignored");
            }
            RxMode::Idle | RxMode::Hdlc | RxMode::V8 | RxMode::V34Control => {
                f.unclaimed.extend_from_slice(data);
            }
        }
    }

    fn hdlc_frame(&mut self, fast: bool, crc_ok: bool, out: &mut Vec<Event>) {
        if fast {
            let mode_fast = is_fast_mode(self.mode);
            let Some(f) = self.fast.as_mut() else { return };
            let data = std::mem::take(&mut f.hdlc);
            let ok = crc_ok && !f.corrupt;
            f.corrupt = false;
            if data.is_empty() {
                return;
            }
            let ev = Event::HdlcFrame {
                data,
                crc_ok: ok,
                fast: true,
            };
            if mode_fast {
                out.push(ev);
            } else {
                f.deferred_frames.push(ev);
            }
        } else {
            let Some(v) = self.v21.as_mut() else { return };
            let data = std::mem::take(&mut v.hdlc);
            let ok = crc_ok && !v.corrupt;
            v.corrupt = false;
            v.busy = false;
            if data.is_empty() {
                return;
            }
            self.emit(
                Event::HdlcFrame {
                    data,
                    crc_ok: ok,
                    fast: false,
                },
                out,
            );
        }
    }

    fn process_ifp(&mut self, now: u64, raw: &[u8], lost_before: u16, out: &mut Vec<Event>) {
        let pkt = match IfpPacket::decode(raw, self.version) {
            Ok(p) => p,
            Err(e) => {
                // Be lenient about version mismatches.
                let alt = if self.version == 0 { 2 } else { 0 };
                match IfpPacket::decode(raw, alt) {
                    Ok(p) => p,
                    Err(_) => {
                        debug!(error = %e, "undecodable IFP packet");
                        return;
                    }
                }
            }
        };
        trace!(ifp = ?pkt, lost_before, "T.38 rx");
        if lost_before > 0 {
            // Whatever was lost may have been (part of) the current or the next frame.
            if let Some(v) = self.v21.as_mut() {
                v.corrupt = true;
            }
            if let Some(f) = self.fast.as_mut() {
                f.corrupt = true;
                f.tcf_run = 0;
            }
            self.loss_pending = true;
        }
        match pkt.msg {
            MsgType::Indicator(i) => {
                // A loss before an indicator does not affect the signal it starts.
                self.loss_pending = false;
                if self.last_indicator == Some(i) {
                    // repeated indicator
                    if let Some(v) = self.v21.as_mut() {
                        v.last_ms = now;
                    }
                    if let Some(f) = self.fast.as_mut() {
                        f.last_ms = now;
                    }
                    self.loss_pending = false;
                    return;
                }
                self.last_indicator = Some(i);
                match i {
                    Indicator::NoSignal => {
                        self.v21_down(out);
                        self.fast_down(out);
                    }
                    Indicator::Cng | Indicator::Ced | Indicator::V8Ansam => {
                        self.v21_down(out);
                        self.fast_down(out);
                        let tone = match i {
                            Indicator::Cng => Tone::Cng,
                            Indicator::V8Ansam if self.mode == RxMode::V8 => Tone::Ansam,
                            _ => Tone::Ced,
                        };
                        self.emit(Event::ToneDetected(tone), out);
                    }
                    Indicator::V8Signal => {}
                    Indicator::V34CcRetrain => {
                        self.fast_down(out);
                        self.v21_down(out);
                    }
                    Indicator::V21Preamble | Indicator::V34CntlChannel1200 => {
                        self.fast_down(out);
                        if let Some(v) = self.v21.as_mut() {
                            v.last_ms = now;
                            v.busy = true;
                        }
                        self.v21_up(now, out);
                    }
                    Indicator::V34PriChannel => {
                        self.v21_down(out);
                        self.fast_down(out);
                        self.fast_up(now, self.v34_negotiated, out);
                    }
                    _ => {
                        self.v21_down(out);
                        self.fast_down(out);
                        self.fast_up(now, i.modulation(), out);
                    }
                }
            }
            MsgType::Data(DataType::V8) => {
                self.last_indicator = None;
                // V.8 CM/JM octets are NOT bit-reversed in T.38.
                for f in pkt.fields {
                    match f.field_type {
                        FieldType::CmMessage | FieldType::JmMessage => {
                            let is_jm = f.field_type == FieldType::JmMessage;
                            if let Some(menu) = V8Menu::decode_octets(&f.data) {
                                self.emit(
                                    Event::V8MenuReceived { is_jm, v34_hdx: menu.v34_hdx },
                                    out,
                                );
                            }
                        }
                        _ => trace!(field = ?f, "ignored V.8 field"),
                    }
                }
            }
            MsgType::Data(DataType::V34PriRate) => {
                self.last_indicator = None;
                // V.34 rate octets (e.g. b"336") are NOT bit-reversed in T.38.
                for f in pkt.fields {
                    if f.field_type == FieldType::V34Rate
                        && let Some(rate) = decode_v34_rate(&f.data)
                    {
                        self.v34_remote_rate = Some(rate);
                        if !self.v34_ready_sent {
                            self.try_emit_v34_ready(out);
                        } else if let Some(m) = Modulation::v34_from_rate(rate) {
                            self.v34_negotiated = Some(m);
                            out.push(Event::V34RateChanged { modulation: m });
                        }
                    }
                }
            }
            MsgType::Data(dt) => {
                self.last_indicator = None;
                let fast = !matches!(dt, DataType::V21 | DataType::V34Cc1200);
                if fast {
                    if self.v21.is_some() {
                        self.v21_down(out);
                    }
                    let m = if dt == DataType::V34PriCh {
                        self.v34_negotiated
                    } else {
                        data_type_modulation(dt)
                    };
                    self.fast_up(now, m, out);
                    if let Some(f) = self.fast.as_mut() {
                        f.last_ms = now;
                    }
                } else {
                    if self.fast.is_some() {
                        self.fast_down(out);
                    }
                    self.v21_up(now, out);
                    if let Some(v) = self.v21.as_mut() {
                        v.last_ms = now;
                    }
                }
                for f in pkt.fields {
                    self.process_field(fast, f, out);
                }
            }
        }
        self.loss_pending = false;
    }

    fn process_field(&mut self, fast: bool, mut f: DataField, out: &mut Vec<Event>) {
        // T.38 HDLC / T.4 octets are MSB-first in transmission order; convert to LSB-first.
        // V.8 and V.34 rate fields are NOT bit-reversed.
        if matches!(
            f.field_type,
            FieldType::HdlcData
                | FieldType::HdlcFcsOk
                | FieldType::HdlcFcsBad
                | FieldType::HdlcFcsOkSigEnd
                | FieldType::HdlcFcsBadSigEnd
                | FieldType::T4NonEcmData
                | FieldType::T4NonEcmSigEnd
        ) {
            for b in &mut f.data {
                *b = b.reverse_bits();
            }
        }
        match f.field_type {
            FieldType::HdlcData => {
                if fast {
                    if let Some(r) = self.fast.as_mut() {
                        r.any_data = true;
                        r.hdlc.extend_from_slice(&f.data);
                    }
                } else if let Some(v) = self.v21.as_mut() {
                    v.busy = true;
                    v.hdlc.extend_from_slice(&f.data);
                }
            }
            FieldType::HdlcFcsOk | FieldType::HdlcFcsBad => {
                self.append_hdlc(fast, &f.data);
                self.hdlc_frame(fast, f.field_type == FieldType::HdlcFcsOk, out);
            }
            FieldType::HdlcFcsOkSigEnd | FieldType::HdlcFcsBadSigEnd => {
                self.append_hdlc(fast, &f.data);
                self.hdlc_frame(fast, f.field_type == FieldType::HdlcFcsOkSigEnd, out);
                self.carrier_end(fast, out);
            }
            FieldType::HdlcSigEnd => self.carrier_end(fast, out),
            FieldType::T4NonEcmData => {
                if fast {
                    self.fast_data(&f.data, out);
                }
            }
            FieldType::T4NonEcmSigEnd => {
                if fast {
                    if !f.data.is_empty() {
                        self.fast_data(&f.data, out);
                    }
                    self.carrier_end(true, out);
                }
            }
            _ => trace!(field = ?f, "ignored field"),
        }
    }

    fn append_hdlc(&mut self, fast: bool, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if fast {
            if let Some(r) = self.fast.as_mut() {
                r.hdlc.extend_from_slice(data);
            }
        } else if let Some(v) = self.v21.as_mut() {
            v.hdlc.extend_from_slice(data);
        }
    }

    fn carrier_end(&mut self, fast: bool, out: &mut Vec<Event>) {
        if fast {
            self.fast_down(out);
        } else {
            self.v21_down(out);
        }
    }
}

fn is_fast_mode(m: RxMode) -> bool {
    matches!(
        m,
        RxMode::Tcf { .. } | RxMode::Image { .. } | RxMode::EcmImage { .. } | RxMode::V34Primary
    )
}

fn hdlc_units(frames: &[Vec<u8>]) -> Vec<Unit> {
    let mut u = Vec::new();
    for f in frames {
        u.extend(f.iter().map(|&b| Unit::Byte(b)));
        u.push(Unit::FrameEnd);
    }
    u
}
