//! The T.30 state machine (sans-IO), both roles, with ECM (T.30 Annex A).
//!
//! # Overview
//! * **Sender** (calling terminal): `Receive(Hdlc)` + CNG → DIS (+CSI/NSF) → negotiate →
//!   TSI+DCS, TCF → CFR/FTT (fallback) → page(s) → MPS/EOP → MCF/RTP/RTN → DCN. With ECM
//!   each page is cut into 256 (or 64) octet FCD frames, grouped in partial pages ("blocks")
//!   of up to 256 frames, each followed by three RCP frames and PPS-NULL/MPS/EOP;
//!   PPR → selective retransmission (after 4 PPRs for a block: CTC with the next lower
//!   speed, or give up), RNR → RR polling (T5).
//! * **Receiver** (called terminal): 200 ms silence, CED, 75 ms, CSI+DIS (repeated every T4
//!   until DCS or T1) → TCF check → CFR/FTT → page → MCF/RTP/RTN or PPR/MCF → DCN.
//!
//! # Policies (documented decisions)
//! * Retries: a command without (valid) response is sent at most [`MAX_TRIES`] times.
//! * Training: on FTT the next lower common speed is used; at the lowest speed the TCF is
//!   tried up to 3 times, then the call fails with `TrainingFailed`.
//! * V.17 training: long for TCF and after CTC, short for image data after CFR/MCF/PPR.
//! * Resolution and width are chosen once per document from the first page (pages with
//!   other resolutions/widths are converted). UltraFine is never sent (converted).
//! * RTN/PIN: retrain one speed lower (if possible) and resend the page once; a second
//!   RTN for the same page ends the call with `PageRejected`.
//! * Non-ECM receive quality: bad rows ≤ 3 % → MCF, ≤ 10 % → RTP (page kept), otherwise or
//!   on a decode error → RTN (the page is not delivered unless the call ends without a
//!   better copy, in which case the last rejected copy is delivered at the end).
//! * ECM receive: missing frames → PPR; EOR → ERR and the page is delivered with missing
//!   frames zero-filled. ECM pages that fail to decode are dropped and reported as
//!   `DecodeFailure` in the outcome.
//! * HDLC frames that arrive while we are transmitting are ignored (half duplex), except
//!   DCN.
use std::collections::VecDeque;

use mecofax_dsp::Training;
use mecofax_t4::EncodeOptions;
use tracing::{debug, info, warn};

/// Log a protocol line (tracing, prefixed with the session tag) and record it as a
/// [`Notification::Log`] for the application's per-call protocol log.
macro_rules! tlog {
    ($self:ident, info, $($arg:tt)*) => {{
        let text = format!($($arg)*);
        info!("{} {}", $self.tag(), text);
        $self.note(Notification::Log { warn: false, text });
    }};
    ($self:ident, warn, $($arg:tt)*) => {{
        let text = format!($($arg)*);
        warn!("{} {}", $self.tag(), text);
        $self.note(Notification::Log { warn: true, text });
    }};
}

use crate::frames::{
    self, Dcs, Dis, Fcf, Frame, LengthCaps, PageLength, PageWidth, PostCmd, Pps, WidthCaps,
    FALLBACK_ORDER,
};
use crate::*;

/// T2: waiting for a command (receiver).
pub const T2_MS: u64 = 6_000;
/// T4: waiting for a response (sender) / DIS repetition (receiver).
pub const T4_MS: u64 = 3_000;
/// T5: ECM receiver-not-ready polling.
pub const T5_MS: u64 = 60_000;
/// How many times a command is sent before giving up.
pub const MAX_TRIES: u32 = 3;
/// Line turnaround delay between signals (T.30: 75 ± 20 ms).
pub const TURNAROUND_MS: u32 = 75;
/// Number of PPRs for the same block after which CTC/EOR is used.
pub const MAX_PPR: u32 = 4;
/// TCF check: required contiguous zero run, in tenths of a second.
const TCF_MIN_ZERO_TENTHS: usize = 9;
/// While a fast carrier is active, give up if no data arrives for this long.
const DATA_STALL_MS: u64 = 30_000;
/// Finish even if the front-end never confirms the final DCN.
const DISCONNECT_WATCHDOG_MS: u64 = 15_000;

/// The T.30 session (sans-IO). Usage:
/// ```ignore
/// let mut s = Session::new(cfg, Some(Box::new(doc)));
/// s.start(now_ms);
/// loop {
///     while let Some(cmd) = s.poll_command() { frontend.execute(cmd) }
///     while let Some(n) = s.poll_notification() { app.notify(n) }
///     if let Some(o) = s.outcome() { break }
///     // wait for a front-end event or until s.next_timeout()
///     s.handle_event(now_ms, ev)  /  s.handle_timeout(now_ms)
/// }
/// ```
pub struct Session {
    cfg: Config,
    doc: Option<Box<dyn Document>>,
    /// X bit for our frames (set by the station that received DIS, i.e. the sender).
    x: bool,
    cmds: VecDeque<Command>,
    notes: VecDeque<Notification>,
    outcome: Option<Outcome>,
    state: St,
    after_tx: St,
    tx_pending: u32,
    deadline: Option<u64>,
    t1_deadline: u64,
    started: bool,
    remote_id: Option<String>,
    negotiated: Option<Negotiated>,
    error: Option<FaxError>,
    /// True once V.8 + V.34 startup has completed (T.30 Annex F mode).
    v34_mode: bool,
    /// Currently negotiated V.34 primary channel modulation.
    v34_mod: Option<Modulation>,
    s: SenderCtx,
    r: ReceiverCtx,
}

pub trait SessionApi {
    fn start(&mut self, now_ms: u64);
    fn handle_event(&mut self, now_ms: u64, ev: Event);
    /// Call when `now_ms >= next_timeout()`.
    fn handle_timeout(&mut self, now_ms: u64);
    fn next_timeout(&self) -> Option<u64>;
    fn poll_command(&mut self) -> Option<Command>;
    fn poll_notification(&mut self) -> Option<Notification>;
    /// Abort: sends DCN if possible and finishes with FaxError::Cancelled.
    fn cancel(&mut self, now_ms: u64);
    fn outcome(&self) -> Option<&Outcome>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum St {
    #[default]
    Init,
    /// Waiting for our transmit commands to complete, then `after_tx` is entered.
    Tx,
    // ---- V.8 / V.34 startup
    /// Sender sent V.8 CM after ANSam, waiting for JM (or legacy DIS).
    SWaitV8Jm,
    /// Receiver is transmitting answer silence / ANSam while listening for V.8 CM.
    RWaitV8Cm,
    /// Receiver sent V.8 JM, waiting for CJ.
    RWaitV8Cj,
    /// Both sides started V.34 Phase 2/3, waiting for `Event::V34Ready`.
    WaitV34Ready,
    /// Pseudo state: after `V34RateStepDown` completes, resend missing ECM frames.
    V34ResendBlock,
    // ---- sender
    WaitDis,
    WaitTrainResp,
    WaitPostResp,
    WaitEcmResp,
    WaitCtr,
    // ---- receiver
    WaitDcs,
    WaitTcf,
    /// Listening for page data (non-ECM image or ECM frames) and post-message commands.
    RxPage,
    /// Waiting for a command (after FTT/RTN/RTP).
    WaitCmd,
    WaitDcn,
    /// Pseudo state: send DIS again (after EOM) and wait for DCS.
    PhaseB,
    Done,
}

#[derive(Default)]
struct SenderCtx {
    mods: Vec<Modulation>,
    mod_idx: usize,
    dcs: Option<Dcs>,
    page: u32,
    confirmed: u32,
    started_page: Option<u32>,
    /// Cached encoded page: (page, bit rate or 0 for ECM, data).
    encoded: Option<(u32, u32, Vec<u8>)>,
    training: Training,
    tries: u32,
    ftt_lowest: u32,
    rtn: u32,
    last_hdlc: Vec<Vec<u8>>,
    // ECM
    chunks: Vec<Vec<u8>>,
    block: usize,
    block_post: Option<PostCmd>,
    ppr: u32,
    ctc_resend: Vec<u8>,
    t5: Option<u64>,
}

#[derive(Default)]
struct ReceiverCtx {
    dcs: Option<Dcs>,
    training: Training,
    tcf_failed: bool,
    fast_carrier: bool,
    image: Vec<u8>,
    page_started: bool,
    pages: u32,
    pending_bad: Option<(Bitmap, u32)>,
    last_resp: Vec<Vec<u8>>,
    last_then: St,
    last_post: Option<PostCmd>,
    slots: Vec<Option<Vec<u8>>>,
    ecm_page: Vec<u8>,
    last_confirmed: Option<(u8, u8)>,
    last_pps_frames: u16,
    got_eop: bool,
    bad_in_burst: bool,
    cmd_in_burst: bool,
    decode_failed: bool,
    /// Consecutive T2 expiries without any command (the sender may still be retrying).
    t2_expiries: u32,
}

fn max_speed_index(m: MaxSpeed) -> usize {
    match m {
        MaxSpeed::V34_33600
        | MaxSpeed::V34_31200
        | MaxSpeed::V34_28800
        | MaxSpeed::V34_26400
        | MaxSpeed::V34_24000
        | MaxSpeed::V34_21600
        | MaxSpeed::V34_19200
        | MaxSpeed::V34_16800
        | MaxSpeed::V34_14400
        | MaxSpeed::V17_14400 => 0,
        MaxSpeed::V17_12000 => 1,
        MaxSpeed::V29_9600 => 4,
        MaxSpeed::V29_7200 => 5,
        MaxSpeed::V27ter4800 => 6,
        MaxSpeed::V27ter2400 => 7,
    }
}

fn v34_fallback_from(start: Modulation) -> Vec<Modulation> {
    let mut mods = vec![start];
    let mut cur = start;
    while let Some(next) = cur.v34_step_down() {
        mods.push(next);
        cur = next;
    }
    mods
}

fn fallback_index(m: Modulation) -> usize {
    FALLBACK_ORDER.iter().position(|&x| x == m).unwrap_or(FALLBACK_ORDER.len())
}

impl Session {
    /// `document` is required for `Role::Sender`, ignored for `Role::Receiver`.
    pub fn new(cfg: Config, document: Option<Box<dyn Document>>) -> Self {
        let x = cfg.role == Role::Sender;
        Self {
            cfg,
            doc: document,
            x,
            cmds: VecDeque::new(),
            notes: VecDeque::new(),
            outcome: None,
            state: St::Init,
            after_tx: St::Init,
            tx_pending: 0,
            deadline: None,
            t1_deadline: 0,
            started: false,
            remote_id: None,
            negotiated: None,
            error: None,
            v34_mode: false,
            v34_mod: None,
            s: SenderCtx::default(),
            r: ReceiverCtx { slots: vec![None; 256], ..Default::default() },
        }
    }

    pub fn role(&self) -> Role {
        self.cfg.role
    }

    /// Receiver: the sender's EOP was acknowledged with MCF, i.e. the whole document was
    /// received and only the final DCN is outstanding. If the call drops now, the
    /// reception is complete.
    pub fn document_complete(&self) -> bool {
        self.cfg.role == Role::Receiver && self.r.got_eop
    }

    fn tag(&self) -> &'static str {
        match self.cfg.role {
            Role::Sender => "t30[tx]",
            Role::Receiver => "t30[rx]",
        }
    }

    // ------------------------------------------------------------------ plumbing

    fn frame(&self, fcf: Fcf, last: bool, fif: Vec<u8>) -> Vec<u8> {
        Frame::new(fcf, self.x, last, fif).to_bytes()
    }

    fn simple(&self, fcf: Fcf) -> Vec<u8> {
        Frame::simple(fcf, self.x).to_bytes()
    }

    /// Queue a sequence of commands; `then` is entered when all transmit commands are done.
    fn transmit(&mut self, cmds: Vec<Command>, then: St) {
        for c in cmds {
            match &c {
                Command::Receive(_) | Command::Finished | Command::SendTone(Tone::Cng) => {}
                _ => self.tx_pending += 1,
            }
            if let Command::SendHdlc { frames } | Command::SendV34Control { frames } = &c {
                for f in frames {
                    debug!("{} >> {}", self.tag(), frames::describe(f));
                }
            }
            self.cmds.push_back(c);
        }
        self.state = St::Tx;
        self.after_tx = then;
        self.deadline = None;
        if self.tx_pending == 0 {
            // Nothing to wait for (cannot happen with the sequences used here).
            self.state = then;
        }
    }

    fn ctrl_cmd(&self, frames: Vec<Vec<u8>>) -> Command {
        if self.v34_mode {
            Command::SendV34Control { frames }
        } else {
            Command::SendHdlc { frames }
        }
    }

    fn ctrl_rx_mode(&self) -> RxMode {
        if self.v34_mode { RxMode::V34Control } else { RxMode::Hdlc }
    }

    fn silence() -> Command {
        Command::Silence { ms: TURNAROUND_MS }
    }

    fn listen(&mut self, mode: RxMode) {
        self.cmds.push_back(Command::Receive(mode));
    }

    fn note(&mut self, n: Notification) {
        self.notes.push_back(n);
    }

    fn set_remote_id(&mut self, f: &Frame) {
        let id = frames::decode_id(&f.fif);
        if self.remote_id.as_deref() != Some(id.as_str()) {
            tlog!(self, info, "remote id \"{}\"", id);
            self.remote_id = Some(id.clone());
            self.note(Notification::RemoteId(id));
        }
    }

    fn set_negotiated(&mut self, dcs: &Dcs) {
        let n = Negotiated {
            modulation: dcs.modulation,
            ecm: dcs.ecm,
            compression: dcs.compression,
            resolution: dcs.resolution,
            width: dcs.width_pels(),
        };
        if self.negotiated.as_ref() != Some(&n) {
            tlog!(self, info, "negotiated {}", dcs);
            self.negotiated = Some(n.clone());
            self.note(Notification::Negotiated(n));
        }
    }

    fn enter(&mut self, now: u64, st: St) {
        self.state = st;
        match st {
            St::Init
            | St::Tx
            | St::SWaitV8Jm
            | St::RWaitV8Cm
            | St::RWaitV8Cj
            | St::WaitV34Ready => {}
            St::Done => self.finish(),
            St::WaitDis => {
                if self.v34_mode {
                    self.listen(RxMode::V34Control);
                }
                self.deadline = Some(self.t1_deadline);
            }
            St::WaitTrainResp | St::WaitPostResp | St::WaitEcmResp | St::WaitCtr => {
                self.listen(self.ctrl_rx_mode());
                self.deadline = Some(now + T4_MS);
            }
            St::WaitDcs => {
                self.listen(self.ctrl_rx_mode());
                self.deadline = Some((now + T4_MS).min(self.t1_deadline.max(now)));
            }
            St::WaitTcf => {
                let m = self.r.dcs.as_ref().map(|d| d.modulation).unwrap_or(Modulation::V27ter2400);
                self.r.tcf_failed = false;
                self.listen(RxMode::Tcf { modulation: m, training: Training::Long });
                self.deadline = Some(now + T2_MS);
            }
            St::RxPage => {
                if self.v34_mode {
                    self.listen(RxMode::V34Primary);
                } else {
                    let (m, ecm) = match &self.r.dcs {
                        Some(d) => (d.modulation, d.ecm),
                        None => (Modulation::V27ter2400, false),
                    };
                    let training = self.r.training;
                    self.listen(if ecm {
                        RxMode::EcmImage { modulation: m, training }
                    } else {
                        RxMode::Image { modulation: m, training }
                    });
                }
                self.deadline = Some(now + T2_MS);
            }
            St::WaitCmd | St::WaitDcn => {
                self.listen(self.ctrl_rx_mode());
                self.deadline = Some(now + T2_MS);
            }
            St::PhaseB => {
                self.t1_deadline = now + self.cfg.t1_ms;
                self.r_send_dis(true);
            }
            St::V34ResendBlock => {
                if let Some(dcs) = self.s.dcs.clone() {
                    self.set_negotiated(&dcs);
                }
                let resend = std::mem::take(&mut self.s.ctc_resend);
                self.s_send_block(Some(resend));
            }
        }
    }

    fn finish(&mut self) {
        if self.outcome.is_some() {
            return;
        }
        let role = self.cfg.role;
        if role == Role::Receiver
            && let Some((image, bad_rows)) = self.r.pending_bad.take() {
                let page = self.r.pages;
                tlog!(self, warn, "delivering rejected page {} ({} bad rows)", page, bad_rows);
                self.note(Notification::PageReceived { page, image, bad_rows });
                self.note(Notification::PageDone { page });
                self.r.pages += 1;
            }
        let (pages, mut success) = match role {
            Role::Sender => {
                let total = self.doc.as_ref().map(|d| d.page_count()).unwrap_or(0);
                (self.s.confirmed, self.s.confirmed == total && total > 0)
            }
            Role::Receiver => (self.r.pages, self.r.got_eop),
        };
        if self.error.is_some() {
            success = false;
        }
        if success && role == Role::Receiver && self.r.decode_failed {
            success = false;
            self.error = Some(FaxError::DecodeFailure);
        }
        if !success && self.error.is_none() {
            self.error = Some(FaxError::Protocol("session ended before completion".into()));
        }
        tlog!(self, info, "finished: success={} pages={} error={:?}",
            success,
            pages,
            self.error
        );
        self.outcome = Some(Outcome {
            success,
            pages,
            remote_id: self.remote_id.clone(),
            negotiated: self.negotiated.clone(),
            error: self.error.clone(),
        });
        self.cmds.push_back(Command::Finished);
        self.state = St::Done;
        self.deadline = None;
    }

    fn fail_now(&mut self, err: FaxError) {
        if self.error.is_none() {
            self.error = Some(err);
        }
        self.finish();
    }

    /// Send DCN and finish (with `err`, or successfully if `None` and nothing failed).
    fn disconnect(&mut self, now: u64, err: Option<FaxError>) {
        if let Some(e) = err
            && self.error.is_none() {
                self.error = Some(e);
            }
        let dcn = self.simple(Fcf::Dcn);
        let cmd = self.ctrl_cmd(vec![dcn]);
        self.transmit(vec![Self::silence(), cmd], St::Done);
        self.deadline = Some(now + DISCONNECT_WATCHDOG_MS);
    }

    fn on_remote_dcn(&mut self) {
        tlog!(self, info, "<< DCN");
        match self.cfg.role {
            Role::Sender => {
                let total = self.doc.as_ref().map(|d| d.page_count()).unwrap_or(0);
                if self.s.confirmed < total {
                    self.fail_now(FaxError::RemoteDisconnect);
                } else {
                    self.finish();
                }
            }
            Role::Receiver => {
                if self.r.got_eop {
                    self.finish();
                } else {
                    self.fail_now(FaxError::RemoteDisconnect);
                }
            }
        }
    }

    // ------------------------------------------------------------------ sender

    fn s_start(&mut self, now: u64) {
        let pages = self.doc.as_ref().map(|d| d.page_count()).unwrap_or(0);
        if pages == 0 {
            self.fail_now(FaxError::Protocol("no pages to send".into()));
            return;
        }
        self.listen(if self.cfg.v34_allowed() { RxMode::V8 } else { RxMode::Hdlc });
        if self.cfg.send_cng {
            self.cmds.push_back(Command::SendTone(Tone::Cng));
        }
        self.state = St::WaitDis;
        self.deadline = Some(self.t1_deadline.max(now));
    }

    fn s_event(&mut self, now: u64, ev: Event) {
        match ev {
            Event::HdlcFrame { data, crc_ok: true, fast: false } => match Frame::parse(&data) {
                Ok(f) => {
                    debug!("{} << {}", self.tag(), f);
                    self.s_frame(now, f);
                }
                Err(e) => debug!("{} << unparsable frame: {}", self.tag(), e),
            },
            Event::HdlcFrame { crc_ok: false, fast: false, .. } => {
                debug!("{} << frame with bad FCS", self.tag());
            }
            Event::CarrierUp { fast: false } => {
                // A response is arriving: give it time to complete.
                if matches!(
                    self.state,
                    St::WaitTrainResp | St::WaitPostResp | St::WaitEcmResp | St::WaitCtr
                ) {
                    self.deadline = Some(self.deadline.unwrap_or(now).max(now + T4_MS));
                }
            }
            Event::ToneDetected(Tone::Ansam) => {
                if self.state == St::WaitDis && self.cfg.v34_allowed() && !self.v34_mode {
                    tlog!(self, info, "<< ANSam, starting V.8 CM");
                    self.tx_pending = 1;
                    self.cmds.push_back(Command::SendV8Menu { is_jm: false, v34_hdx: true });
                    self.state = St::SWaitV8Jm;
                    self.deadline = Some(now + 5_000);
                }
            }
            Event::V8MenuReceived { is_jm: true, v34_hdx } => {
                if self.state == St::SWaitV8Jm {
                    if v34_hdx {
                        tlog!(self, info, "<< V.8 JM (V.34 HDX), sending CJ + StartV34");
                        self.tx_pending = 2;
                        self.cmds.push_back(Command::SendV8Cj);
                        self.cmds.push_back(Command::StartV34 {
                            role: Role::Sender,
                            max_bit_rate: self.cfg.max_speed.max_bit_rate(),
                        });
                        self.state = St::WaitV34Ready;
                        self.deadline = Some(now + 10_000);
                    } else {
                        tlog!(self, info, "<< V.8 JM without V.34 HDX, falling back to V.21");
                        self.tx_pending = 0;
                        self.listen(RxMode::Hdlc);
                        self.enter(now, St::WaitDis);
                    }
                }
            }
            Event::V34Ready { modulation, control_rate } => {
                if self.state == St::WaitV34Ready {
                    tlog!(self, info, "V.34 ready: {} (control {} bps)",
                        frames::modulation_name(modulation),
                        control_rate
                    );
                    self.v34_mode = true;
                    self.v34_mod = Some(modulation);
                    self.tx_pending = 0;
                    self.enter(now, St::WaitDis);
                }
            }
            Event::V34Failed => {
                if self.state == St::WaitV34Ready {
                    self.fail_now(FaxError::TrainingFailed);
                }
            }
            Event::ToneDetected(t) => debug!("{} tone {:?} detected", self.tag(), t),
            _ => {}
        }
    }

    fn s_frame(&mut self, now: u64, f: Frame) {
        if f.fcf == Fcf::Dcn {
            self.on_remote_dcn();
            return;
        }
        if matches!(f.fcf, Fcf::Csi) {
            self.set_remote_id(&f);
            return;
        }
        match self.state {
            St::WaitDis | St::SWaitV8Jm => {
                if f.fcf == Fcf::Dis {
                    self.tx_pending = 0;
                    self.s_on_dis(now, &f);
                }
            }
            St::WaitTrainResp => match f.fcf {
                Fcf::Cfr => {
                    self.s.tries = 0;
                    self.s.ftt_lowest = 0;
                    self.s.training = Training::Short;
                    let dcs = self.s.dcs.clone().expect("dcs");
                    self.set_negotiated(&dcs);
                    self.s_start_page(now);
                }
                Fcf::Ftt => self.s_on_ftt(now),
                Fcf::Dis | Fcf::Crp => self.s_retry_training(now),
                _ => {}
            },
            St::WaitPostResp => match f.fcf {
                Fcf::Mcf | Fcf::Rtp | Fcf::Pip => {
                    let retrain = f.fcf != Fcf::Mcf;
                    self.s_page_confirmed(now, retrain);
                }
                Fcf::Rtn | Fcf::Pin => self.s_on_rtn(now),
                Fcf::Crp => self.s_repeat_last(now, St::WaitPostResp),
                _ => {}
            },
            St::WaitEcmResp => match f.fcf {
                Fcf::Mcf => self.s_ecm_mcf(now),
                Fcf::Ppr => self.s_ecm_ppr(now, &f.fif),
                Fcf::Rnr => self.s_ecm_rnr(now),
                Fcf::Crp => self.s_repeat_last(now, St::WaitEcmResp),
                Fcf::Rtn | Fcf::Pin => self.disconnect(now, Some(FaxError::PageRejected)),
                _ => {}
            },
            St::WaitCtr => match f.fcf {
                Fcf::Ctr => {
                    self.s.tries = 0;
                    self.s.ppr = 0;
                    self.s.training = Training::Long;
                    let dcs = self.s.dcs.clone().expect("dcs");
                    self.set_negotiated(&dcs);
                    let resend = std::mem::take(&mut self.s.ctc_resend);
                    self.s_send_block(Some(resend));
                }
                Fcf::Crp => self.s_repeat_last(now, St::WaitCtr),
                _ => {}
            },
            _ => {}
        }
    }

    fn s_on_dis(&mut self, now: u64, f: &Frame) {
        let dis = Dis::from_fif(&f.fif);
        tlog!(self, info, "<< DIS {}", dis);
        self.note(Notification::RemoteDis(dis.clone()));
        if !dis.ready_to_receive {
            tlog!(self, warn, "remote is not ready to receive");
            self.disconnect(now, Some(FaxError::Incompatible));
            return;
        }
        let mods: Vec<Modulation> = if self.v34_mode {
            v34_fallback_from(self.v34_mod.unwrap_or(Modulation::V34_14400))
        } else {
            let max = max_speed_index(self.cfg.max_speed);
            dis.modulations().into_iter().filter(|&m| fallback_index(m) >= max).collect()
        };
        if mods.is_empty() {
            self.disconnect(now, Some(FaxError::Incompatible));
            return;
        }
        let ecm = if self.v34_mode { true } else { self.cfg.ecm && dis.ecm };
        let compression = self
            .cfg
            .compressions
            .iter()
            .copied()
            .find(|c| match c {
                Compression::MMR => ecm && dis.mmr,
                Compression::MR => dis.mr,
                Compression::MH => true,
            })
            .unwrap_or(Compression::MH);
        let page0 = self.doc.as_ref().expect("document").page(0);
        let mut resolution = match page0.resolution {
            Resolution::UltraFine => Resolution::SuperFine,
            r => r,
        };
        while !dis.supports_resolution(resolution) {
            resolution = match resolution {
                Resolution::SuperFine | Resolution::UltraFine => Resolution::Fine,
                _ => Resolution::Standard,
            };
        }
        let src_w = if page0.resolution == Resolution::UltraFine { page0.width / 2 } else { page0.width };
        let widths: &[PageWidth] = match dis.width {
            WidthCaps::A4 => &[PageWidth::A4],
            WidthCaps::A4B4 => &[PageWidth::A4, PageWidth::B4],
            WidthCaps::A4B4A3 => &[PageWidth::A4, PageWidth::B4, PageWidth::A3],
        };
        let width = widths
            .iter()
            .copied()
            .find(|w| w.pels(Resolution::Fine) >= src_w)
            .unwrap_or(*widths.last().unwrap());
        let length = match dis.length {
            LengthCaps::Unlimited => PageLength::Unlimited,
            LengthCaps::A4B4 => PageLength::B4,
            LengthCaps::A4 => PageLength::A4,
        };
        let min_scan_ms =
            if ecm { 0 } else { frames::encodable_scan_ms(dis.min_scan_ms_for(resolution)) };
        self.s.mods = mods;
        self.s.mod_idx = 0;
        self.s.dcs = Some(Dcs {
            receive: true,
            modulation: self.s.mods[0],
            resolution,
            compression,
            ecm,
            frame_size: 256,
            width,
            length,
            min_scan_ms,
        });
        self.s.tries = 0;
        self.s_send_training(now);
    }

    fn s_send_training(&mut self, _now: u64) {
        self.s.tries += 1;
        let dcs = self.s.dcs.clone().expect("dcs");
        let tsi = self.frame(Fcf::Tsi, false, frames::encode_id(&self.cfg.local_id));
        let dcs_frame = self.frame(Fcf::Dcs, true, dcs.to_fif());
        tlog!(self, info, ">> DCS {} (try {})", dcs, self.s.tries);
        if self.v34_mode {
            // ITU-T T.30 Annex F §F.3.2.1: no TCF in V.34; receiver responds directly with CFR.
            let ctrl = self.ctrl_cmd(vec![tsi, dcs_frame]);
            self.transmit(vec![Self::silence(), ctrl], St::WaitTrainResp);
        } else {
            let ctrl = self.ctrl_cmd(vec![tsi, dcs_frame]);
            self.transmit(
                vec![
                    Self::silence(),
                    ctrl,
                    Self::silence(),
                    Command::SendTcf { modulation: dcs.modulation, training: Training::Long },
                ],
                St::WaitTrainResp,
            );
        }
    }

    fn s_retry_training(&mut self, now: u64) {
        if self.s.tries >= MAX_TRIES {
            self.disconnect(now, Some(FaxError::NoResponse));
        } else {
            self.s_send_training(now);
        }
    }

    /// Step down one speed. Returns false if already at the lowest common speed.
    fn s_fallback(&mut self) -> bool {
        if self.s.mod_idx + 1 >= self.s.mods.len() {
            return false;
        }
        self.s.mod_idx += 1;
        let m = self.s.mods[self.s.mod_idx];
        if let Some(d) = self.s.dcs.as_mut() {
            d.modulation = m;
        }
        tlog!(self, info, "falling back to {}", frames::modulation_name(m));
        self.note(Notification::Fallback { to: m });
        true
    }

    fn s_on_ftt(&mut self, now: u64) {
        self.s.tries = 0;
        if !self.s_fallback() {
            self.s.ftt_lowest += 1;
            if self.s.ftt_lowest >= MAX_TRIES {
                self.disconnect(now, Some(FaxError::TrainingFailed));
                return;
            }
        }
        self.s_send_training(now);
    }

    fn s_repeat_last(&mut self, now: u64, then: St) {
        if self.s.tries >= MAX_TRIES {
            self.disconnect(now, Some(FaxError::NoResponse));
            return;
        }
        self.s.tries += 1;
        let frames = self.s.last_hdlc.clone();
        let ctrl = self.ctrl_cmd(frames);
        self.transmit(vec![ctrl], then);
    }

    fn s_page_count(&self) -> u32 {
        self.doc.as_ref().map(|d| d.page_count()).unwrap_or(0)
    }

    /// Prepare (convert) and encode the current page; cached.
    fn s_encoded_page(&mut self) -> Vec<u8> {
        let dcs = self.s.dcs.clone().expect("dcs");
        let rate = if dcs.ecm { 0 } else { dcs.modulation.bit_rate() };
        if let Some((p, r, data)) = &self.s.encoded
            && *p == self.s.page && *r == rate {
                return data.clone();
            }
        let src = self.doc.as_ref().expect("document").page(self.s.page);
        let bitmap = prepare_page(src, &dcs);
        let min_bits_per_row = if dcs.ecm {
            0
        } else {
            (dcs.min_scan_ms as u32 * dcs.modulation.bit_rate()).div_ceil(1000)
        };
        let opts = EncodeOptions { compression: dcs.compression, min_bits_per_row, end_of_page: true };
        let data = self.cfg.codec.encode(&bitmap, &opts);
        debug!(
            "{} page {} encoded: {}x{} -> {} octets",
            self.tag(),
            self.s.page,
            bitmap.width,
            bitmap.height,
            data.len()
        );
        self.s.encoded = Some((self.s.page, rate, data.clone()));
        data
    }

    fn s_post_cmd(&self) -> PostCmd {
        if self.s.page + 1 < self.s_page_count() { PostCmd::Mps } else { PostCmd::Eop }
    }

    fn s_start_page(&mut self, now: u64) {
        let _ = now;
        if self.s.started_page != Some(self.s.page) {
            self.s.started_page = Some(self.s.page);
            self.note(Notification::PageStarted { page: self.s.page });
        }
        self.s.tries = 1;
        let dcs = self.s.dcs.clone().expect("dcs");
        let data = self.s_encoded_page();
        if dcs.ecm {
            self.s.chunks = data.chunks(dcs.frame_size.max(1)).map(|c| c.to_vec()).collect();
            if self.s.chunks.is_empty() {
                self.s.chunks.push(Vec::new());
            }
            self.s.block = 0;
            self.s.ppr = 0;
            self.s_send_block(None);
            return;
        }
        let post = self.s_post_cmd();
        let fcf = match post {
            PostCmd::Mps => Fcf::Mps,
            _ => Fcf::Eop,
        };
        let post_frame = self.simple(fcf);
        self.s.last_hdlc = vec![post_frame.clone()];
        tlog!(self, info, ">> page {} ({} octets, {})",
            self.s.page,
            data.len(),
            frames::modulation_name(dcs.modulation)
        );
        let post_cmd = self.ctrl_cmd(vec![post_frame]);
        self.transmit(
            vec![
                Self::silence(),
                Command::SendImage { modulation: dcs.modulation, training: self.s.training, data },
                Self::silence(),
                post_cmd,
            ],
            St::WaitPostResp,
        );
    }

    fn s_page_confirmed(&mut self, now: u64, retrain: bool) {
        let page = self.s.page;
        tlog!(self, info, "page {} confirmed{}", page, if retrain { " (retrain)" } else { "" });
        self.s.confirmed += 1;
        self.s.rtn = 0;
        self.s.t5 = None;
        self.note(Notification::PageDone { page });
        self.s.page += 1;
        if self.s.page >= self.s_page_count() {
            self.disconnect(now, None);
        } else if retrain {
            self.s.tries = 0;
            self.s_send_training(now);
        } else {
            self.s.training = Training::Short;
            self.s_start_page(now);
        }
    }

    fn s_on_rtn(&mut self, now: u64) {
        self.s.rtn += 1;
        tlog!(self, warn, "page {} rejected (RTN #{})", self.s.page, self.s.rtn);
        if self.s.rtn > 1 {
            self.disconnect(now, Some(FaxError::PageRejected));
            return;
        }
        self.s_fallback();
        self.s.tries = 0;
        self.s_send_training(now);
    }

    // ---- sender ECM

    fn s_block_range(&self) -> (usize, usize) {
        let start = self.s.block * 256;
        let end = (start + 256).min(self.s.chunks.len());
        (start, end)
    }

    fn s_send_block(&mut self, resend: Option<Vec<u8>>) {
        let dcs = self.s.dcs.clone().expect("dcs");
        let (start, end) = self.s_block_range();
        let n = end - start;
        let nums: Vec<u8> = match resend {
            Some(v) => v,
            None => (0..n).map(|i| i as u8).collect(),
        };
        let mut fr: Vec<Vec<u8>> = nums
            .iter()
            .map(|&i| frames::fcd_frame(i, &self.s.chunks[start + i as usize]))
            .collect();
        for _ in 0..3 {
            fr.push(frames::rcp_frame());
        }
        let post = if end >= self.s.chunks.len() { self.s_post_cmd() } else { PostCmd::Null };
        self.s.block_post = Some(post);
        let pps = Pps { post, page: self.s.page as u8, block: self.s.block as u8, frames: n as u16 };
        let pps_frame = self.frame(Fcf::Pps, true, pps.to_fif(self.x));
        self.s.last_hdlc = vec![pps_frame.clone()];
        self.s.tries = 1;
        tlog!(self, info, ">> ECM page {} block {}: {} of {} frames, {}",
            self.s.page,
            self.s.block,
            nums.len(),
            n,
            frames::modulation_name(dcs.modulation)
        );
        let data_cmd = if self.v34_mode {
            Command::SendV34Primary { frames: fr }
        } else {
            Command::SendEcmFrames { modulation: dcs.modulation, training: self.s.training, frames: fr }
        };
        let pps_cmd = self.ctrl_cmd(vec![pps_frame]);
        self.transmit(
            vec![Self::silence(), data_cmd, Self::silence(), pps_cmd],
            St::WaitEcmResp,
        );
    }

    fn s_ecm_mcf(&mut self, now: u64) {
        self.s.ppr = 0;
        self.s.t5 = None;
        self.s.training = Training::Short;
        if self.s.block_post == Some(PostCmd::Null) {
            self.s.block += 1;
            self.s_send_block(None);
        } else {
            self.s_page_confirmed(now, false);
        }
    }

    fn s_ecm_ppr(&mut self, now: u64, fif: &[u8]) {
        let (start, end) = self.s_block_range();
        let n = end - start;
        let missing: Vec<u8> =
            frames::ppr_frames(fif).into_iter().filter(|&i| (i as usize) < n).collect();
        if missing.is_empty() {
            debug!("{} PPR without frames: treating as MCF", self.tag());
            self.s_ecm_mcf(now);
            return;
        }
        self.s.ppr += 1;
        self.s.t5 = None;
        tlog!(self, warn, "PPR #{} for block {}: {} frames to resend",
            self.s.ppr,
            self.s.block,
            missing.len()
        );
        if self.s.ppr >= MAX_PPR {
            if self.s_fallback() {
                let m = self.s.mods[self.s.mod_idx];
                self.s.ctc_resend = missing;
                self.s.tries = 1;
                if self.v34_mode {
                    // ITU-T T.30 Annex F §F.3.2.2: step down via V.34 control channel (no CTC/CTR).
                    self.v34_mod = Some(m);
                    self.s.ppr = 0;
                    self.transmit(
                        vec![Command::V34RateStepDown { max_bit_rate: m.bit_rate() }],
                        St::V34ResendBlock,
                    );
                } else {
                    let ctc = self.frame(Fcf::Ctc, true, frames::ctc_fif(m));
                    self.s.last_hdlc = vec![ctc.clone()];
                    let ctrl = self.ctrl_cmd(vec![ctc]);
                    self.transmit(vec![Self::silence(), ctrl], St::WaitCtr);
                }
            } else {
                self.disconnect(now, Some(FaxError::EcmFailure));
            }
            return;
        }
        self.s.training = Training::Short;
        self.s_send_block(Some(missing));
    }

    fn s_ecm_rnr(&mut self, now: u64) {
        let t5 = *self.s.t5.get_or_insert(now + T5_MS);
        if now >= t5 {
            self.disconnect(now, Some(FaxError::EcmFailure));
            return;
        }
        let rr = self.simple(Fcf::Rr);
        self.s.last_hdlc = vec![rr.clone()];
        self.s.tries = 1;
        let ctrl = self.ctrl_cmd(vec![rr]);
        self.transmit(vec![Self::silence(), ctrl], St::WaitEcmResp);
    }

    // ------------------------------------------------------------------ receiver

    fn local_dis(&self) -> Dis {
        let max = max_speed_index(self.cfg.max_speed);
        let comp = &self.cfg.compressions;
        let res = &self.cfg.accept_resolutions;
        Dis {
            v8: self.cfg.v34_allowed(),
            ready_to_receive: true,
            v17: max <= 3,
            v29: max <= 5,
            v27ter: max <= 6,
            fine: res.contains(&Resolution::Fine),
            superfine: res.contains(&Resolution::SuperFine),
            r16: res.contains(&Resolution::UltraFine),
            mr: comp.contains(&Compression::MR),
            mmr: self.cfg.ecm && comp.contains(&Compression::MMR),
            ecm: self.cfg.ecm,
            width: WidthCaps::A4,
            length: LengthCaps::Unlimited,
            min_scan_ms: 0,
            fine_scan_half: false,
            ..Default::default()
        }
    }

    fn r_send_dis(&mut self, turnaround: bool) {
        let csi = self.frame(Fcf::Csi, false, frames::encode_id(&self.cfg.local_id));
        let dis = self.frame(Fcf::Dis, true, self.local_dis().to_fif());
        self.r.last_resp = vec![csi.clone(), dis.clone()];
        self.r.last_then = St::WaitDcs;
        let mut cmds = Vec::new();
        if turnaround {
            cmds.push(Self::silence());
        }
        cmds.push(self.ctrl_cmd(vec![csi, dis]));
        self.transmit(cmds, St::WaitDcs);
    }

    fn r_start(&mut self, now: u64) {
        if self.cfg.v34_allowed() && self.cfg.send_ced {
            // ITU-T V.8: transmit ANSam while listening for caller's CM on V.21 Ch1.
            // If ANSam finishes without CM arriving, we fall back to V.21 CSI+DIS.
            self.listen(RxMode::V8);
            let mut pending = 0u32;
            if self.cfg.answer_silence_ms > 0 {
                self.cmds.push_back(Command::Silence { ms: self.cfg.answer_silence_ms });
                pending += 1;
            }
            self.cmds.push_back(Command::SendTone(Tone::Ansam));
            pending += 1;
            self.tx_pending = pending;
            self.state = St::RWaitV8Cm;
            self.deadline = Some(self.t1_deadline.max(now));
            return;
        }
        let csi = self.frame(Fcf::Csi, false, frames::encode_id(&self.cfg.local_id));
        let dis = self.frame(Fcf::Dis, true, self.local_dis().to_fif());
        self.r.last_resp = vec![csi.clone(), dis.clone()];
        self.r.last_then = St::WaitDcs;
        let mut cmds = Vec::new();
        if self.cfg.answer_silence_ms > 0 {
            cmds.push(Command::Silence {
                ms: self.cfg.answer_silence_ms,
            });
        }
        if self.cfg.send_ced {
            cmds.push(Command::SendTone(Tone::Ced));
        }
        cmds.push(Self::silence());
        cmds.push(self.ctrl_cmd(vec![csi, dis]));
        self.transmit(cmds, St::WaitDcs);
    }

    fn r_respond(&mut self, frames: Vec<Vec<u8>>, then: St) {
        self.r.last_resp = frames.clone();
        self.r.last_then = then;
        let ctrl = self.ctrl_cmd(frames);
        self.transmit(vec![Self::silence(), ctrl], then);
    }

    fn r_respond_simple(&mut self, fcf: Fcf, then: St) {
        let f = self.simple(fcf);
        tlog!(self, info, ">> {}", fcf.name());
        self.r_respond(vec![f], then);
    }

    fn r_repeat_response(&mut self) {
        let frames = self.r.last_resp.clone();
        let then = self.r.last_then;
        if frames.is_empty() {
            return;
        }
        debug!("{} repeating last response", self.tag());
        let ctrl = self.ctrl_cmd(frames);
        self.transmit(vec![Self::silence(), ctrl], then);
    }

    fn r_event(&mut self, now: u64, ev: Event) {
        match ev {
            Event::HdlcFrame { data, crc_ok, fast: true } => {
                if self.state == St::RxPage {
                    self.deadline = Some(now + DATA_STALL_MS);
                    if crc_ok {
                        self.r_ecm_frame(&data);
                    }
                }
            }
            Event::HdlcFrame { crc_ok: false, fast: false, .. } => {
                if !self.r.fast_carrier {
                    debug!("{} << frame with bad FCS", self.tag());
                    self.r.bad_in_burst = true;
                }
            }
            Event::HdlcFrame { data, crc_ok: true, fast: false } => match Frame::parse(&data) {
                Ok(f) => {
                    debug!("{} << {}", self.tag(), f);
                    if f.last {
                        self.r.cmd_in_burst = true;
                    }
                    self.r_frame(now, f);
                }
                Err(e) => debug!("{} << unparsable frame: {}", self.tag(), e),
            },
            Event::CarrierUp { fast: true } => {
                self.r.fast_carrier = true;
                if self.state == St::RxPage {
                    // A new page transmission (not a repeated post-message command).
                    self.r.last_post = None;
                    self.deadline = Some(now + DATA_STALL_MS);
                    self.r_page_started();
                }
            }
            Event::TrainingSucceeded => {
                if self.state == St::RxPage {
                    self.deadline = Some(now + DATA_STALL_MS);
                    self.r_page_started();
                }
            }
            Event::TrainingFailed => {
                if self.state == St::WaitTcf {
                    self.r.tcf_failed = true;
                }
            }
            Event::CarrierDown { fast: true } => {
                self.r.fast_carrier = false;
                match self.state {
                    St::WaitTcf if self.r.tcf_failed => {
                        tlog!(self, info, "TCF training failed");
                        self.r_respond_simple(Fcf::Ftt, St::WaitCmd);
                    }
                    St::RxPage => self.deadline = Some(now + T2_MS),
                    _ => {}
                }
            }
            Event::CarrierDown { fast: false } => {
                let bad = self.r.bad_in_burst && !self.r.cmd_in_burst;
                self.r.bad_in_burst = false;
                self.r.cmd_in_burst = false;
                if bad
                    && !self.r.fast_carrier
                    && matches!(self.state, St::WaitDcs | St::WaitCmd | St::RxPage | St::WaitDcn)
                {
                    tlog!(self, info, ">> CRP (corrupted command)");
                    let crp = self.simple(Fcf::Crp);
                    let then = self.state;
                    let ctrl = self.ctrl_cmd(vec![crp]);
                    self.transmit(vec![Self::silence(), ctrl], then);
                }
            }
            Event::V8MenuReceived { is_jm: false, v34_hdx } => {
                if self.state == St::RWaitV8Cm {
                    self.tx_pending = 0;
                    if v34_hdx {
                        tlog!(self, info, "<< V.8 CM (V.34 HDX), sending JM");
                        self.tx_pending = 1;
                        self.cmds.push_back(Command::SendV8Menu { is_jm: true, v34_hdx: true });
                        self.state = St::RWaitV8Cj;
                        self.deadline = Some(now + 5_000);
                    } else {
                        tlog!(self, info, "<< V.8 CM without V.34 HDX, falling back to V.21");
                        self.r_send_dis(true);
                    }
                }
            }
            Event::V8CjReceived => {
                if self.state == St::RWaitV8Cj {
                    tlog!(self, info, "<< V.8 CJ, starting V.34 Phase 2");
                    self.tx_pending = 1;
                    self.cmds.push_back(Command::StartV34 {
                        role: Role::Receiver,
                        max_bit_rate: self.cfg.max_speed.max_bit_rate(),
                    });
                    self.state = St::WaitV34Ready;
                    self.deadline = Some(now + 10_000);
                }
            }
            Event::V34Ready { modulation, control_rate } => {
                if self.state == St::WaitV34Ready {
                    tlog!(self, info, "V.34 ready: {} (control {} bps)",
                        frames::modulation_name(modulation),
                        control_rate
                    );
                    self.v34_mode = true;
                    self.v34_mod = Some(modulation);
                    self.tx_pending = 0;
                    self.r_send_dis(false);
                }
            }
            Event::V34Failed => {
                if self.state == St::WaitV34Ready {
                    self.fail_now(FaxError::TrainingFailed);
                }
            }
            Event::TcfResult { total_bytes, longest_zero_run_bytes } => {
                if self.state == St::WaitTcf {
                    self.r_on_tcf(total_bytes, longest_zero_run_bytes);
                }
            }
            Event::ImageData(d) => {
                if self.state == St::RxPage && !self.r.dcs.as_ref().is_some_and(|d| d.ecm) {
                    self.deadline = Some(now + DATA_STALL_MS);
                    if self.r.image.is_empty() {
                        self.r_page_started();
                    }
                    self.r.last_post = None;
                    self.r.image.extend_from_slice(&d);
                }
            }
            Event::ToneDetected(t) => debug!("{} tone {:?} detected", self.tag(), t),
            Event::TxDone
            | Event::CarrierUp { fast: false }
            | Event::V8MenuReceived { is_jm: true, .. }
            | Event::V34RateChanged { .. } => {}
        }
    }

    fn r_page_started(&mut self) {
        if !self.r.page_started {
            self.r.page_started = true;
            self.note(Notification::PageStarted { page: self.r.pages });
        }
    }

    fn r_frame(&mut self, now: u64, f: Frame) {
        self.r.t2_expiries = 0;
        match f.fcf {
            Fcf::Dcn => self.on_remote_dcn(),
            Fcf::Tsi => self.set_remote_id(&f),
            Fcf::Dcs => self.r_on_dcs(now, &f),
            Fcf::Crp => self.r_repeat_response(),
            Fcf::Mps | Fcf::Eop | Fcf::Eom | Fcf::PriMps | Fcf::PriEop | Fcf::PriEom => {
                let ecm = self.r.dcs.as_ref().map(|d| d.ecm);
                if ecm == Some(false) && matches!(self.state, St::RxPage | St::WaitCmd | St::WaitDcn) {
                    let post = PostCmd::from_fcf(f.fcf).expect("post").base();
                    self.r_on_post(post);
                }
            }
            Fcf::Pps if self.r.dcs.as_ref().is_some_and(|d| d.ecm) => match Pps::from_fif(&f.fif) {
                Ok(p) => self.r_on_pps(p),
                Err(e) => debug!("{} bad PPS: {}", self.tag(), e),
            },
            Fcf::Eor if self.r.dcs.as_ref().is_some_and(|d| d.ecm) => {
                let post = f.fif.first().and_then(|&b| PostCmd::from_byte(b));
                self.r_on_eor(post.unwrap_or(PostCmd::Null));
            }
            Fcf::Ctc => match frames::ctc_modulation(&f.fif) {
                Some(m) => {
                    if let Some(d) = self.r.dcs.as_mut() {
                        d.modulation = m;
                    }
                    let dcs = self.r.dcs.clone();
                    if let Some(d) = dcs {
                        self.set_negotiated(&d);
                    }
                    self.r.training = Training::Long;
                    self.r_respond_simple(Fcf::Ctr, St::RxPage);
                }
                None => debug!("{} bad CTC", self.tag()),
            },
            Fcf::Rr => self.r_repeat_response(),
            _ => {}
        }
    }

    fn r_on_dcs(&mut self, now: u64, f: &Frame) {
        let mut dcs = match Dcs::from_fif(&f.fif) {
            Ok(d) => d,
            Err(e) => {
                tlog!(self, warn, "invalid DCS: {}", e);
                return;
            }
        };
        if self.state == St::WaitDcn {
            return;
        }
        if self.v34_mode {
            dcs.modulation = self.v34_mod.unwrap_or(Modulation::V34_14400);
            dcs.ecm = true;
        }
        tlog!(self, info, "<< DCS {}", dcs);
        if dcs.compression == Compression::MMR && !dcs.ecm {
            tlog!(self, warn, "DCS requests MMR without ECM");
            self.disconnect(now, Some(FaxError::Incompatible));
            return;
        }
        if let Some(old) = &self.r.dcs
            && (old.ecm != dcs.ecm || old.compression != dcs.compression)
        {
            self.r.image.clear();
            self.r.ecm_page.clear();
            self.r.slots.iter_mut().for_each(|s| *s = None);
        }
        if self.v34_mode {
            // ITU-T T.30 Annex F §F.3.2.1: no TCF in V.34; confirm immediately with CFR.
            self.set_negotiated(&dcs);
            self.r.dcs = Some(dcs);
            self.r_respond_simple(Fcf::Cfr, St::RxPage);
            return;
        }
        self.r.dcs = Some(dcs);
        self.enter(now, St::WaitTcf);
    }

    fn r_on_tcf(&mut self, total: usize, zero_run: usize) {
        let m = self.r.dcs.as_ref().map(|d| d.modulation).unwrap_or(Modulation::V27ter2400);
        let need = m.bit_rate() as usize / 8 * TCF_MIN_ZERO_TENTHS / 10;
        let ok = !self.r.tcf_failed && zero_run >= need;
        tlog!(self, info, "TCF {}: {} octets, zero run {} (need {})",
            if ok { "ok" } else { "bad" },
            total,
            zero_run,
            need
        );
        if ok {
            let dcs = self.r.dcs.clone().expect("dcs");
            self.set_negotiated(&dcs);
            self.r.training = Training::Short;
            self.r_respond_simple(Fcf::Cfr, St::RxPage);
        } else {
            self.r_respond_simple(Fcf::Ftt, St::WaitCmd);
        }
    }

    fn r_decode(&mut self, data: &[u8]) -> Result<DecodeResult, String> {
        let dcs = self.r.dcs.clone().expect("dcs");
        if data.is_empty() {
            return Err("no data".into());
        }
        match self.cfg.codec.decode(data, dcs.compression, dcs.width_pels(), dcs.resolution) {
            Ok(r) if r.bitmap.height > 0 => Ok(r),
            Ok(_) => Err("empty page".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn r_deliver(&mut self, image: Bitmap, bad_rows: u32) {
        let page = self.r.pages;
        tlog!(self, info, "page {} received: {}x{} {} bad rows",
            page,
            image.width,
            image.height,
            bad_rows
        );
        self.note(Notification::PageReceived { page, image, bad_rows });
        self.note(Notification::PageDone { page });
        self.r.pages += 1;
        self.r.page_started = false;
        self.r.pending_bad = None;
    }

    /// State after a positive response to a post-message command.
    fn r_after_post(&mut self, post: PostCmd) -> St {
        match post.base() {
            PostCmd::Mps | PostCmd::Null => St::RxPage,
            PostCmd::Eop => {
                self.r.got_eop = true;
                St::WaitDcn
            }
            _ => St::PhaseB,
        }
    }

    fn r_on_post(&mut self, post: PostCmd) {
        if self.r.image.is_empty() && self.r.last_post == Some(post) {
            // Our response got lost: repeat it.
            self.r_repeat_response();
            return;
        }
        let data = std::mem::take(&mut self.r.image);
        self.r.last_post = Some(post);
        let resp = match self.r_decode(&data) {
            Ok(res) => {
                let rows = res.bitmap.height.max(1);
                let bad = res.bad_rows;
                if bad * 100 <= rows * 3 {
                    self.r_deliver(res.bitmap, bad);
                    Fcf::Mcf
                } else if bad * 100 <= rows * 10 {
                    self.r_deliver(res.bitmap, bad);
                    Fcf::Rtp
                } else {
                    tlog!(self, warn, "page quality bad: {}/{} rows", bad, rows);
                    self.r.pending_bad = Some((res.bitmap, bad));
                    Fcf::Rtn
                }
            }
            Err(e) => {
                tlog!(self, warn, "page could not be decoded: {}", e);
                Fcf::Rtn
            }
        };
        self.r.training = Training::Short;
        let then = match resp {
            Fcf::Mcf => self.r_after_post(post),
            Fcf::Rtp if post.base() == PostCmd::Eop => {
                self.r.got_eop = true;
                St::WaitDcn
            }
            _ => St::WaitCmd,
        };
        self.r_respond_simple(resp, then);
    }

    fn r_ecm_frame(&mut self, data: &[u8]) {
        let f = match Frame::parse(data) {
            Ok(f) => f,
            Err(_) => return,
        };
        match f.fcf {
            Fcf::Fcd if !f.fif.is_empty() => {
                self.r_page_started();
                let n = f.fif[0] as usize;
                if self.r.slots[n].is_none() {
                    self.r.slots[n] = Some(f.fif[1..].to_vec());
                }
            }
            Fcf::Rcp => {}
            _ => debug!("{} unexpected fast frame {}", self.tag(), f),
        }
    }

    fn r_accept_block(&mut self, frames: u16, zero_fill: bool) {
        let fs = self.r.dcs.as_ref().map(|d| d.frame_size).unwrap_or(256);
        for i in 0..frames as usize {
            match self.r.slots[i].take() {
                Some(d) => self.r.ecm_page.extend_from_slice(&d),
                None if zero_fill => self.r.ecm_page.extend(std::iter::repeat_n(0u8, fs)),
                None => {}
            }
        }
        self.r.slots.iter_mut().for_each(|s| *s = None);
    }

    fn r_finish_ecm_page(&mut self) {
        let data = std::mem::take(&mut self.r.ecm_page);
        match self.r_decode(&data) {
            Ok(res) => self.r_deliver(res.bitmap, res.bad_rows),
            Err(e) => {
                tlog!(self, warn, "ECM page could not be decoded: {}", e);
                self.r.decode_failed = true;
                self.r.page_started = false;
            }
        }
    }

    fn r_on_pps(&mut self, pps: Pps) {
        debug!("{} << PPS-{}", self.tag(), pps);
        if self.r.last_confirmed == Some((pps.page, pps.block)) {
            self.r_repeat_response();
            return;
        }
        self.r.last_pps_frames = pps.frames;
        let missing: Vec<u8> =
            (0..pps.frames as usize).filter(|&i| self.r.slots[i].is_none()).map(|i| i as u8).collect();
        self.r.training = Training::Short;
        if missing.is_empty() {
            self.r_accept_block(pps.frames, false);
            self.r.last_confirmed = Some((pps.page, pps.block));
            let then = if pps.post == PostCmd::Null {
                St::RxPage
            } else {
                self.r_finish_ecm_page();
                self.r_after_post(pps.post)
            };
            self.r_respond_simple(Fcf::Mcf, then);
        } else {
            tlog!(self, info, ">> PPR ({} of {} frames missing)", missing.len(), pps.frames);
            let ppr = self.frame(Fcf::Ppr, true, frames::ppr_fif(missing));
            self.r_respond(vec![ppr], St::RxPage);
        }
    }

    fn r_on_eor(&mut self, post: PostCmd) {
        tlog!(self, warn, "<< EOR-{}: accepting block with errors", post.name());
        let frames = self.r.last_pps_frames.max(1);
        self.r_accept_block(frames, true);
        self.r.training = Training::Short;
        let then = if post == PostCmd::Null {
            St::RxPage
        } else {
            self.r_finish_ecm_page();
            self.r_after_post(post)
        };
        self.r_respond_simple(Fcf::Err, then);
    }

    fn r_timeout(&mut self, now: u64) {
        match self.state {
            St::RWaitV8Cm => self.fail_now(FaxError::NoRemoteFax),
            St::RWaitV8Cj => {
                tlog!(self, info, "no V.8 CJ received, falling back to V.21 DIS");
                self.tx_pending = 0;
                self.r_send_dis(true);
            }
            St::WaitV34Ready => self.fail_now(FaxError::TrainingFailed),
            St::WaitDcs => {
                if now >= self.t1_deadline {
                    if self.r.dcs.is_some() {
                        self.disconnect(now, Some(FaxError::NoResponse));
                    } else {
                        self.fail_now(FaxError::NoRemoteFax);
                    }
                } else {
                    debug!("{} repeating DIS", self.tag());
                    self.r_send_dis(false);
                }
            }
            St::WaitTcf => {
                tlog!(self, info, "no TCF received");
                self.r_respond_simple(Fcf::Ftt, St::WaitCmd);
            }
            St::RxPage | St::WaitCmd => {
                // Allow for the sender's repetitions (3 tries × T4) before giving up.
                if self.r.t2_expiries < 2 {
                    self.r.t2_expiries += 1;
                    self.deadline = Some(now + T2_MS);
                } else {
                    self.disconnect(now, Some(FaxError::NoResponse));
                }
            }
            St::WaitDcn => self.finish(),
            _ => {}
        }
    }

    fn s_timeout(&mut self, now: u64) {
        match self.state {
            St::SWaitV8Jm => {
                tlog!(self, info, "no V.8 JM received, falling back to V.21");
                self.tx_pending = 0;
                self.listen(RxMode::Hdlc);
                self.enter(now, St::WaitDis);
            }
            St::WaitV34Ready => self.fail_now(FaxError::TrainingFailed),
            St::WaitDis => self.fail_now(FaxError::NoRemoteFax),
            St::WaitTrainResp => {
                debug!("{} no response to DCS/TCF", self.tag());
                self.s_retry_training(now);
            }
            St::WaitPostResp | St::WaitEcmResp | St::WaitCtr => {
                debug!("{} no response, repeating command", self.tag());
                let st = self.state;
                self.s_repeat_last(now, st);
            }
            _ => {}
        }
    }
}

/// Convert a source page to the negotiated resolution/width/length.
fn prepare_page(src: &Bitmap, dcs: &Dcs) -> Bitmap {
    let mut page = src.clone();
    if page.resolution == Resolution::UltraFine && dcs.resolution != Resolution::UltraFine {
        page = scale(&page, page.width / 2, page.height);
        page.resolution = Resolution::SuperFine;
    }
    if page.resolution != dcs.resolution {
        page = page.convert_resolution(dcs.resolution);
    }
    let target = dcs.width_pels();
    if page.width != target {
        page = fit_width(&page, target);
    }
    let lines_per_mm = match dcs.resolution {
        Resolution::Standard => 3.85,
        Resolution::Fine => 7.7,
        Resolution::SuperFine | Resolution::UltraFine => 15.4,
    };
    let max_mm = match dcs.length {
        PageLength::A4 => Some(297.0),
        PageLength::B4 => Some(364.0),
        PageLength::Unlimited => None,
    };
    if let Some(mm) = max_mm {
        let max_rows = (mm * lines_per_mm) as u32;
        if page.height > max_rows {
            page.height = max_rows;
            page.data.truncate(page.stride() * max_rows as usize);
        }
    }
    page
}

/// Fit a page to `target` pels: narrower pages are centred on a white background, wider
/// ones are scaled down (keeping the aspect ratio).
fn fit_width(page: &Bitmap, target: u32) -> Bitmap {
    if page.width < target {
        let mut out = Bitmap::new(target, page.height, page.resolution);
        let off = (target - page.width) / 2;
        for y in 0..page.height {
            for x in 0..page.width {
                if page.get(x, y) {
                    out.set(x + off, y, true);
                }
            }
        }
        out
    } else {
        let h = ((page.height as u64 * target as u64) / page.width as u64).max(1) as u32;
        scale(page, target, h)
    }
}

/// Downscale (or upscale) by "any black pixel in the covered source area" sampling.
fn scale(page: &Bitmap, w: u32, h: u32) -> Bitmap {
    let mut out = Bitmap::new(w, h, page.resolution);
    if page.width == 0 || page.height == 0 {
        return out;
    }
    for y in 0..h {
        let sy0 = (y as u64 * page.height as u64 / h as u64) as u32;
        let sy1 = (((y + 1) as u64 * page.height as u64).div_ceil(h as u64) as u32).clamp(sy0 + 1, page.height);
        for x in 0..w {
            let sx0 = (x as u64 * page.width as u64 / w as u64) as u32;
            let sx1 =
                (((x + 1) as u64 * page.width as u64).div_ceil(w as u64) as u32).clamp(sx0 + 1, page.width);
            let black = (sy0..sy1).any(|sy| (sx0..sx1).any(|sx| page.get(sx, sy)));
            if black {
                out.set(x, y, true);
            }
        }
    }
    out
}

impl SessionApi for Session {
    fn start(&mut self, now_ms: u64) {
        if self.started {
            return;
        }
        self.started = true;
        self.t1_deadline = now_ms + self.cfg.t1_ms;
        tlog!(self, info, "start ({:?}, id \"{}\")", self.cfg.role, self.cfg.local_id);
        match self.cfg.role {
            Role::Sender => self.s_start(now_ms),
            Role::Receiver => self.r_start(now_ms),
        }
    }

    fn handle_event(&mut self, now_ms: u64, ev: Event) {
        if self.state == St::Done || !self.started {
            return;
        }
        if ev == Event::TxDone {
            if self.tx_pending == 0 {
                debug!("{} unexpected TxDone", self.tag());
                return;
            }
            self.tx_pending -= 1;
            if self.tx_pending == 0 {
                if self.state == St::Tx {
                    let next = self.after_tx;
                    self.enter(now_ms, next);
                } else if self.state == St::RWaitV8Cm {
                    // ANSam finished with no V.8 CM from caller: fall back to V.21 CSI+DIS.
                    debug!("{} ANSam completed without CM, falling back to V.21 DIS", self.tag());
                    self.r_send_dis(true);
                }
            }
            return;
        }
        if let Event::V34RateChanged { modulation } = ev {
            tlog!(self, info, "V.34 rate changed to {}", frames::modulation_name(modulation));
            self.v34_mod = Some(modulation);
            if let Some(d) = self.s.dcs.as_mut() {
                d.modulation = modulation;
                let d_clone = d.clone();
                self.set_negotiated(&d_clone);
            }
            if let Some(d) = self.r.dcs.as_mut() {
                d.modulation = modulation;
                let d_clone = d.clone();
                self.set_negotiated(&d_clone);
            }
            return;
        }
        if self.state == St::Tx {
            // Half duplex: ignore what arrives while we transmit, except DCN.
            if let Event::HdlcFrame { data, crc_ok: true, fast: false } = &ev
                && let Ok(f) = Frame::parse(data) {
                    if f.fcf == Fcf::Dcn && self.after_tx != St::Done {
                        self.on_remote_dcn();
                    } else {
                        debug!("{} << {} (ignored while transmitting)", self.tag(), f);
                    }
                }
            if let Event::CarrierDown { fast } = ev
                && fast {
                    self.r.fast_carrier = false;
                }
            return;
        }
        match self.cfg.role {
            Role::Sender => self.s_event(now_ms, ev),
            Role::Receiver => self.r_event(now_ms, ev),
        }
    }

    fn handle_timeout(&mut self, now_ms: u64) {
        let Some(d) = self.deadline else { return };
        if now_ms < d || self.state == St::Done {
            return;
        }
        self.deadline = None;
        if self.state == St::Tx {
            if self.after_tx == St::Done {
                tlog!(self, warn, "no TxDone for DCN; finishing");
                self.finish();
            }
            return;
        }
        match self.cfg.role {
            Role::Sender => self.s_timeout(now_ms),
            Role::Receiver => self.r_timeout(now_ms),
        }
    }

    fn next_timeout(&self) -> Option<u64> {
        if self.state == St::Done { None } else { self.deadline }
    }

    fn poll_command(&mut self) -> Option<Command> {
        self.cmds.pop_front()
    }

    fn poll_notification(&mut self) -> Option<Notification> {
        self.notes.pop_front()
    }

    fn cancel(&mut self, now_ms: u64) {
        if self.state == St::Done {
            return;
        }
        if self.state == St::Tx && self.after_tx == St::Done {
            return; // already disconnecting
        }
        tlog!(self, info, "cancelled");
        self.error = Some(FaxError::Cancelled);
        let contact = match self.cfg.role {
            Role::Sender => self.s.dcs.is_some(),
            Role::Receiver => true,
        };
        if !self.started || !contact {
            self.finish();
        } else {
            self.disconnect(now_ms, None);
        }
    }

    fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_and_scale() {
        let mut b = Bitmap::new(2432, 100, Resolution::Fine);
        b.set(2431, 99, true);
        b.set(0, 0, true);
        let f = fit_width(&b, 1728);
        assert_eq!(f.width, 1728);
        assert_eq!(f.height, 71);
        assert!(f.get(0, 0));
        assert!(f.get(1727, 70));
        let mut n = Bitmap::new(1000, 10, Resolution::Fine);
        n.set(0, 5, true);
        let p = fit_width(&n, 1728);
        assert_eq!((p.width, p.height), (1728, 10));
        assert!(p.get(364, 5));
    }

    #[test]
    fn prepare_converts() {
        let src = Bitmap::new(3456, 400, Resolution::UltraFine);
        let dcs = Dcs { resolution: Resolution::Fine, length: PageLength::A4, ..Default::default() };
        let p = prepare_page(&src, &dcs);
        assert_eq!((p.width, p.resolution), (1728, Resolution::Fine));
        assert_eq!(p.height, 200);
        let long = Bitmap::new(1728, 5000, Resolution::Fine);
        let p = prepare_page(&long, &dcs);
        assert_eq!(p.height, (297.0 * 7.7) as u32);
    }

    #[test]
    fn local_dis_reflects_config() {
        let mut cfg = Config::new(Role::Receiver, "123");
        cfg.max_speed = MaxSpeed::V29_9600;
        cfg.ecm = false;
        let s = Session::new(cfg, None);
        let d = s.local_dis();
        assert!(!d.v17 && d.v29 && d.v27ter && !d.ecm && !d.mmr && d.mr && d.fine);
        let back = Dis::from_fif(&d.to_fif());
        assert_eq!(back.modulations()[0], Modulation::V29_9600);
    }
}
