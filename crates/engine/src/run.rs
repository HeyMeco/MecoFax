//! Engine internals: call handling and the media loop that drives a T.30 session.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mecofax_sip::{Call, CallError, CallEvent, DialRequest, IncomingCall, SipService, T38Mode};
use mecofax_t30::audio::AudioFrontEnd;
use mecofax_t30::frames::{Dis, modulation_name};
use mecofax_t30::{
    Command, Config, Event, Notification, Outcome, PageList, Role, Session, SessionApi, Tone,
};
use mecofax_t38::T38FrontEnd;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::*;

pub(crate) struct Inner {
    sip: SipService,
    events: mpsc::UnboundedSender<EngineEvent>,
    accounts: Mutex<HashMap<String, AccountConfig>>,
    jobs: Mutex<HashMap<String, CancellationToken>>,
    active: AtomicUsize,
    policy: Arc<dyn IncomingPolicy>,
    shutdown: CancellationToken,
}

/// Decrements the active-call counter when dropped.
struct ActiveGuard<'a>(&'a AtomicUsize);
impl<'a> ActiveGuard<'a> {
    fn new(c: &'a AtomicUsize) -> Self {
        c.fetch_add(1, Ordering::SeqCst);
        Self(c)
    }
}
impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Inner {
    pub(crate) async fn start(
        sip_cfg: SipConfig,
        accounts: Vec<AccountConfig>,
        policy: Arc<dyn IncomingPolicy>,
    ) -> Result<(Arc<Inner>, mpsc::UnboundedReceiver<EngineEvent>), EngineError> {
        let (sip, mut incoming) = SipService::start(sip_cfg, accounts.clone())
            .await
            .map_err(|e| EngineError::Sip(e.to_string()))?;
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            sip,
            events: tx,
            accounts: Mutex::new(accounts.into_iter().map(|a| (a.id.clone(), a)).collect()),
            jobs: Mutex::new(HashMap::new()),
            active: AtomicUsize::new(0),
            policy,
            shutdown: CancellationToken::new(),
        });

        // Registration status forwarding.
        {
            let inner2 = inner.clone();
            let mut status = inner.sip.status();
            tokio::spawn(async move {
                let _ = inner2.events.send(EngineEvent::RegistrationChanged(status.borrow().clone()));
                loop {
                    tokio::select! {
                        r = status.changed() => {
                            if r.is_err() { break; }
                            let s = status.borrow_and_update().clone();
                            let _ = inner2.events.send(EngineEvent::RegistrationChanged(s));
                        }
                        _ = inner2.shutdown.cancelled() => break,
                    }
                }
            });
        }

        // Incoming calls.
        {
            let inner2 = inner.clone();
            tokio::spawn(async move {
                loop {
                    let ic = tokio::select! {
                        ic = incoming.recv() => match ic { Some(ic) => ic, None => break },
                        _ = inner2.shutdown.cancelled() => break,
                    };
                    let inner3 = inner2.clone();
                    tokio::spawn(async move { inner3.handle_incoming(ic).await });
                }
            });
        }
        Ok((inner, rx))
    }

    pub(crate) async fn set_accounts(&self, accounts: Vec<AccountConfig>) {
        *self.accounts.lock().unwrap() = accounts.iter().map(|a| (a.id.clone(), a.clone())).collect();
        self.sip.set_accounts(accounts).await;
    }

    pub(crate) fn status(&self) -> Vec<AccountStatus> {
        self.sip.status().borrow().clone()
    }

    pub(crate) fn cancel(&self, job_id: &str) {
        if let Some(t) = self.jobs.lock().unwrap().get(job_id) {
            t.cancel();
        }
    }

    pub(crate) fn active_calls(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    pub(crate) async fn shutdown(&self) {
        self.shutdown.cancel();
        for t in self.jobs.lock().unwrap().values() {
            t.cancel();
        }
        // Give running sessions a moment to send DCN / BYE.
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.active_calls() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.sip.shutdown().await;
    }

    fn t38_mode(&self, account_id: &str) -> T38Mode {
        self.accounts.lock().unwrap().get(account_id).map(|a| a.t38).unwrap_or_default()
    }

    pub(crate) fn send(self: &Arc<Self>, req: SendRequest) {
        let token = self.shutdown.child_token();
        self.jobs.lock().unwrap().insert(req.job_id.clone(), token.clone());
        let inner = self.clone();
        tokio::spawn(async move {
            let job_id = req.job_id.clone();
            let result = inner.run_send(req, token).await;
            inner.jobs.lock().unwrap().remove(&job_id);
            let _ = inner.events.send(EngineEvent::SendFinished { job_id, result });
        });
    }

    fn progress(&self, job_id: &str, phase: Phase, info: &SessionInfo) {
        let _ = self.events.send(EngineEvent::SendProgress {
            job_id: job_id.to_string(),
            phase,
            info: info.clone(),
        });
    }

    async fn run_send(&self, req: SendRequest, cancel: CancellationToken) -> SendResult {
        let started = Instant::now();
        let mut info = SessionInfo::default();
        let fail = |failure: Failure, info: SessionInfo, pages_sent: u32| SendResult {
            success: false,
            pages_sent,
            info,
            failure: Some(failure),
            duration_secs: started.elapsed().as_secs() as u32,
        };
        if req.pages.is_empty() {
            return fail(Failure::Fax { error: FaxError::Protocol("no pages".into()) }, info, 0);
        }
        let _guard = ActiveGuard::new(&self.active);
        self.progress(&req.job_id, Phase::Dialing, &info);
        let dial = DialRequest {
            account_id: req.account_id.clone(),
            destination: req.destination.clone(),
            from_number: req.from_number.clone(),
            timeout_secs: req.ring_timeout.as_secs().max(5) as u32,
        };
        let call = tokio::select! {
            r = self.sip.dial(dial) => r,
            _ = cancel.cancelled() => return fail(Failure::Cancelled, info, 0),
        };
        let mut call = match call {
            Ok(c) => c,
            Err(e) => return fail(map_call_error(e), info, 0),
        };
        info!(job = %req.job_id, dest = %req.destination, "call answered, starting fax transmission");
        self.progress(&req.job_id, Phase::Connected, &info);

        let total = req.pages.len() as u32;
        let cfg = t30_config(Role::Sender, &req.options);
        let t38 = self.t38_mode(&req.account_id);
        let pages = req.pages;
        let job_id = req.job_id.clone();
        let mut confirmed = 0u32;
        let outcome = run_session(
            &mut call,
            cfg,
            Some(&pages),
            t38,
            &cancel,
            &mut info,
            |n, info| {
                match n {
                    Notification::PageStarted { page } => self.progress(
                        &job_id,
                        Phase::Transferring { page: page + 1, total_pages: Some(total) },
                        info,
                    ),
                    Notification::PageDone { page } => {
                        confirmed = confirmed.max(page + 1);
                        if page + 1 == total {
                            self.progress(&job_id, Phase::Finishing, info);
                        }
                    }
                    Notification::RemoteId(_) | Notification::Negotiated(_) => {
                        self.progress(&job_id, Phase::Negotiating, info)
                    }
                    _ => {}
                }
            },
        )
        .await;
        call.hangup().await;

        let (success, failure) = match outcome {
            SessionEnd::Done(o) => {
                confirmed = confirmed.max(o.pages);
                if o.success {
                    (true, None)
                } else if cancel.is_cancelled() {
                    (false, Some(Failure::Cancelled))
                } else {
                    (false, Some(Failure::Fax { error: o.error.unwrap_or(FaxError::Protocol("unknown".into())) }))
                }
            }
            // The receiver confirmed every page (MCF) and hung up before/while we sent DCN:
            // the document was delivered.
            SessionEnd::HungUp if confirmed == total => (true, None),
            SessionEnd::HungUp => (false, Some(Failure::HungUp)),
            SessionEnd::Cancelled => (false, Some(Failure::Cancelled)),
        };
        SendResult {
            success,
            pages_sent: confirmed,
            info,
            failure,
            duration_secs: started.elapsed().as_secs() as u32,
        }
    }

    async fn handle_incoming(self: Arc<Self>, ic: IncomingCall) {
        let mut call = ic.call;
        let account_id = call.account_id().to_string();
        let called = call.called_number().to_string();
        let caller = call.remote().number.clone();
        let caller_name = call.remote().display_name.clone();
        let call_id = call.id().to_string();
        match self.policy.decide(&account_id, &called, &caller) {
            IncomingDecision::Reject { code } => {
                info!(%caller, %called, code, "rejecting incoming call");
                let _ = call.reject(code).await;
            }
            IncomingDecision::Answer { delay, options } => {
                if !delay.is_zero() {
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        ev = call.next_event() => {
                            debug!(?ev, "caller gave up before answer");
                            return;
                        }
                    }
                }
                if let Err(e) = call.answer().await {
                    warn!(error = %e, "failed to answer incoming call");
                    return;
                }
                let _guard = ActiveGuard::new(&self.active);
                let started = Instant::now();
                info!(%caller, %called, "answered incoming fax call");
                let _ = self.events.send(EngineEvent::ReceiveStarted {
                    call_id: call_id.clone(),
                    account_id: account_id.clone(),
                    called_number: called.clone(),
                    caller_number: caller.clone(),
                    caller_name: caller_name.clone(),
                });
                let cancel = self.shutdown.child_token();
                let mut info = SessionInfo::default();
                let mut pages = Vec::new();
                let cfg = t30_config(Role::Receiver, &options);
                let t38 = self.t38_mode(&account_id);
                let events = self.events.clone();
                let rp = |phase: Phase, info: &SessionInfo| {
                    let _ = events.send(EngineEvent::ReceiveProgress {
                        call_id: call_id.clone(),
                        phase,
                        info: info.clone(),
                    });
                };
                let outcome = run_session(&mut call, cfg, None, t38, &cancel, &mut info, |n, info| match n {
                    Notification::PageStarted { page } => {
                        rp(Phase::Transferring { page: page + 1, total_pages: None }, info)
                    }
                    Notification::PageReceived { image, .. } => pages.push(image),
                    Notification::RemoteId(_) | Notification::Negotiated(_) => rp(Phase::Negotiating, info),
                    _ => {}
                })
                .await;
                call.hangup().await;
                let failure = match outcome {
                    SessionEnd::Done(o) if o.success => None,
                    SessionEnd::Done(o) => {
                        Some(Failure::Fax { error: o.error.unwrap_or(FaxError::Protocol("unknown".into())) })
                    }
                    SessionEnd::HungUp => Some(Failure::HungUp),
                    SessionEnd::Cancelled => Some(Failure::Cancelled),
                };
                info!(%caller, pages = pages.len(), ok = failure.is_none(), "incoming fax finished");
                let _ = self.events.send(EngineEvent::FaxReceived(Box::new(ReceivedFax {
                    call_id,
                    account_id,
                    called_number: called,
                    caller_number: caller,
                    caller_name,
                    pages,
                    info,
                    failure,
                    duration_secs: started.elapsed().as_secs() as u32,
                })));
            }
        }
    }
}

fn map_call_error(e: CallError) -> Failure {
    match e {
        CallError::Busy => Failure::Busy,
        CallError::NoAnswer => Failure::NoAnswer,
        CallError::Rejected { code, reason } => Failure::Rejected { code, reason },
        CallError::NotRegistered | CallError::UnknownAccount => Failure::NotRegistered,
        CallError::NoMedia => Failure::Rejected { code: 488, reason: "no compatible media".into() },
        CallError::Network(m) => Failure::Network { message: m },
        CallError::Ended => Failure::HungUp,
    }
}

pub(crate) fn t30_config(role: Role, o: &FaxOptions) -> Config {
    let mut cfg = Config::new(role, o.station_id.clone());
    cfg.ecm = o.ecm;
    cfg.max_speed = o.max_speed;
    cfg.v8_enabled = o.ecm && o.max_speed.allows_v34();
    cfg.compressions = if o.allow_2d_compression {
        if o.ecm {
            vec![Compression::MMR, Compression::MR, Compression::MH]
        } else {
            vec![Compression::MR, Compression::MH]
        }
    } else {
        vec![Compression::MH]
    };
    cfg.send_ced = o.answer_tone;
    cfg
}

/// Adjust a T.30 session configuration for a negotiated T.38 channel.
/// * Version 3 + V.34 allowed: enable V.8 (`v8-ansam`) and cap speed to `params.max_bit_rate`.
/// * Version < 3 (e.g. T.38 v0 / FRITZ!Box / Asterisk): disable V.8 and cap speed to V.17 14400.
fn t38_session_config(base: &Config, params: &mecofax_t38::T38Params, restarted: bool) -> Config {
    let mut c = base.clone();
    if params.version >= 3 && base.v34_allowed() {
        let cap = c.max_speed.max_bit_rate().min(params.max_bit_rate);
        c.max_speed = MaxSpeed::from_v34_bit_rate(cap);
        c.v8_enabled = true;
        // T.38 v3 receiver emits `v8-ansam` immediately after switch to trigger V.8 CM.
        c.send_ced = true;
        if restarted {
            c.answer_silence_ms = 0;
        }
    } else {
        c.v8_enabled = false;
        if c.max_speed.allows_v34() {
            c.max_speed = MaxSpeed::V17_14400;
        }
        if restarted {
            c.send_ced = false;
            c.answer_silence_ms = 0;
        }
    }
    c
}

fn t38_offer_rate(cfg: &Config) -> u32 {
    if cfg.v34_allowed() {
        cfg.max_speed.max_bit_rate()
    } else {
        cfg.max_speed.max_bit_rate().min(14400)
    }
}

pub(crate) enum SessionEnd {
    Done(Outcome),
    HungUp,
    Cancelled,
}

enum FrontEnd {
    Audio(Box<AudioFrontEnd>),
    T38(Box<T38FrontEnd>),
}

fn update_info(info: &mut SessionInfo, n: &Notification, t_ms: u64) {
    match n {
        Notification::RemoteId(id) => info.remote_id = Some(id.trim().to_string()),
        Notification::Negotiated(neg) => {
            let name = modulation_name(neg.modulation).to_string();
            // A later, different modulation (e.g. a V.34 rate step-down) is a fallback.
            if info.modulation.as_ref().is_some_and(|m| *m != name)
                && info.fallbacks.last() != Some(&name)
            {
                info.fallbacks.push(name.clone());
            }
            info.modulation = Some(name);
            info.bit_rate = Some(neg.modulation.bit_rate());
            info.ecm = Some(neg.ecm);
            info.compression = Some(
                match neg.compression {
                    Compression::MH => "MH",
                    Compression::MR => "MR",
                    Compression::MMR => "MMR",
                }
                .into(),
            );
            info.resolution = Some(
                match neg.resolution {
                    Resolution::Standard => "standard",
                    Resolution::Fine => "fine",
                    Resolution::SuperFine => "super_fine",
                    Resolution::UltraFine => "ultra_fine",
                }
                .into(),
            );
        }
        Notification::Fallback { to } => {
            let name = modulation_name(*to).to_string();
            if info.fallbacks.last() != Some(&name) {
                info.fallbacks.push(name.clone());
            }
            info.modulation = Some(name);
            info.bit_rate = Some(to.bit_rate());
        }
        Notification::RemoteDis(dis) => info.remote_caps = Some(remote_caps(dis)),
        Notification::PageReceived { page, image, bad_rows } => {
            let detail = PageDetail { number: page + 1, width: image.width, height: image.height, bad_rows: *bad_rows };
            match info.pages.iter_mut().find(|p| p.number == detail.number) {
                Some(p) => *p = detail,
                None => info.pages.push(detail),
            }
        }
        Notification::Log { warn, text } => push_log(info, t_ms, *warn, text.clone()),
        Notification::PageStarted { .. } | Notification::PageDone { .. } => {}
    }
}

/// Upper bound for the per-call protocol log (a normal call has well under 200 lines).
const MAX_LOG_LINES: usize = 1000;

fn push_log(info: &mut SessionInfo, t_ms: u64, warn: bool, text: String) {
    if info.log.len() < MAX_LOG_LINES {
        info.log.push(LogLine { t_ms, warn, text });
    } else if info.log.len() == MAX_LOG_LINES {
        info.log.push(LogLine { t_ms, warn: true, text: "log truncated".into() });
    }
}

fn remote_caps(dis: &Dis) -> RemoteCaps {
    let pick = |items: &[(bool, &str)]| items.iter().filter(|i| i.0).map(|i| i.1.to_string()).collect();
    RemoteCaps {
        modulations: pick(&[(dis.v17, "V.17"), (dis.v29, "V.29"), (dis.v27ter, "V.27ter")]),
        v8: dis.v8,
        ecm: dis.ecm,
        compressions: pick(&[(dis.mr, "MR"), (dis.mmr && dis.ecm, "MMR")]),
        resolutions: pick(&[(dis.fine, "fine"), (dis.superfine, "superfine"), (dis.r300, "300dpi"), (dis.r16, "ultrafine")]),
        text: dis.to_string(),
    }
}

fn t38_info(p: &mecofax_t38::T38Params, remote_initiated: bool) -> T38Info {
    T38Info {
        version: p.version,
        max_bit_rate: p.max_bit_rate,
        rate_management: match p.rate_management {
            mecofax_t38::RateManagement::TransferredTcf => "transferredTCF",
            mecofax_t38::RateManagement::LocalTcf => "localTCF",
        }
        .into(),
        error_correction: match p.error_correction {
            mecofax_t38::ErrorCorrection::None => "none",
            mecofax_t38::ErrorCorrection::Redundancy(_) => "redundancy",
            mecofax_t38::ErrorCorrection::Fec { .. } => "fec",
        }
        .into(),
        remote_initiated,
    }
}

fn t38_log_text(p: &mecofax_t38::T38Params) -> String {
    format!("T.38 version {}, max {} bit/s", p.version, p.max_bit_rate)
}

/// Follows V.8 / V.34 startup through the commands and front-end events of a call, to
/// explain afterwards why Super G3 was (not) used.
#[derive(Default)]
struct V8Track {
    ansam_sent: bool,
    ansam_heard: bool,
    ced_heard: bool,
    menu_sent: bool,
    /// V.34 HDX offered in the remote's CM/JM.
    menu_v34: Option<bool>,
    v34_ready: bool,
    v34_failed: bool,
}

impl V8Track {
    fn on_command(&mut self, cmd: &Command, info: &mut SessionInfo, t_ms: u64) {
        match cmd {
            Command::SendTone(Tone::Ansam) => {
                self.ansam_sent = true;
                push_log(info, t_ms, false, ">> ANSam (V.8 answer tone)".into());
            }
            Command::SendTone(Tone::Ced) => push_log(info, t_ms, false, ">> CED (answer tone)".into()),
            Command::SendV8Menu { is_jm, v34_hdx } => {
                self.menu_sent = true;
                let what = if *is_jm { "JM" } else { "CM" };
                push_log(info, t_ms, false, format!(">> V.8 {what}{}", if *v34_hdx { " (V.34 HDX)" } else { "" }));
            }
            Command::StartV34 { max_bit_rate, .. } => {
                push_log(info, t_ms, false, format!("V.34 startup, up to {max_bit_rate} bit/s"))
            }
            _ => {}
        }
    }

    fn on_event(&mut self, ev: &Event, info: &mut SessionInfo, t_ms: u64) {
        match ev {
            Event::ToneDetected(Tone::Ansam) if !self.ansam_heard => {
                self.ansam_heard = true;
                push_log(info, t_ms, false, "ANSam detected (V.8 answer tone)".into());
            }
            Event::ToneDetected(Tone::Ced) if !self.ced_heard => {
                self.ced_heard = true;
                push_log(info, t_ms, false, "CED detected (2100 Hz answer tone)".into());
            }
            Event::V8MenuReceived { v34_hdx, .. } => self.menu_v34 = Some(*v34_hdx),
            Event::V34Ready { modulation, control_rate } => {
                self.v34_ready = true;
                push_log(
                    info,
                    t_ms,
                    false,
                    format!("V.34 ready: {}, control channel {control_rate} bit/s", modulation_name(*modulation)),
                );
            }
            Event::V34Failed => {
                self.v34_failed = true;
                push_log(info, t_ms, true, "V.34 startup failed".into());
            }
            _ => {}
        }
    }

    fn status(&self, base: &Config, info: &SessionInfo) -> V34Status {
        if self.v34_ready || info.modulation.as_deref().is_some_and(|m| m.starts_with("V.34")) {
            V34Status::Used
        } else if !base.max_speed.allows_v34() {
            V34Status::Disabled
        } else if !base.ecm {
            V34Status::EcmOff
        } else if info.transport == Some(Transport::T38) && info.t38.as_ref().is_some_and(|t| t.version < 3) {
            V34Status::T38Version
        } else if self.v34_failed {
            V34Status::TrainingFailed
        } else if self.menu_v34 == Some(false) {
            V34Status::RemoteNoV34
        } else if self.menu_sent || self.menu_v34.is_some() {
            V34Status::V8Failed
        } else if base.role == Role::Receiver {
            if self.ansam_sent { V34Status::NoCm } else { V34Status::AnswerToneOff }
        } else if info.remote_caps.as_ref().is_some_and(|c| !c.v8) {
            V34Status::RemoteNoV8
        } else if self.ansam_heard {
            V34Status::V8Failed
        } else {
            V34Status::NoAnsam
        }
    }
}

fn v34_status_text(s: V34Status) -> &'static str {
    match s {
        V34Status::Used => "used",
        V34Status::Disabled => "disabled by the maximum speed setting",
        V34Status::EcmOff => "ECM is off",
        V34Status::T38Version => "T.38 below version 3 (max V.17 14400)",
        V34Status::AnswerToneOff => "answer tone is off, no ANSam sent",
        V34Status::RemoteNoV8 => "receiver's DIS has no V.8 capability",
        V34Status::NoAnsam => "receiver sent no ANSam",
        V34Status::NoCm => "caller did not answer ANSam with a V.8 CM",
        V34Status::RemoteNoV34 => "remote V.8 menu does not offer V.34",
        V34Status::V8Failed => "V.8 negotiation did not complete",
        V34Status::TrainingFailed => "V.34 training failed",
    }
}

/// Run one T.30 session on an established call until it finishes, the call ends or the
/// token is cancelled, and record in `info` whether Super G3 (V.34) was used.
pub(crate) async fn run_session(
    call: &mut Call,
    cfg: Config,
    pages: Option<&Vec<Bitmap>>,
    t38_mode: T38Mode,
    cancel: &CancellationToken,
    info: &mut SessionInfo,
    notify: impl FnMut(Notification, &SessionInfo),
) -> SessionEnd {
    let base = cfg.clone();
    let mut track = V8Track::default();
    let epoch = Instant::now();
    let end = run_session_inner(call, cfg, pages, t38_mode, cancel, info, &mut track, epoch, notify).await;
    let status = track.status(&base, info);
    info.v34 = Some(status);
    if status != V34Status::Used {
        let t = epoch.elapsed().as_millis() as u64;
        push_log(info, t, false, format!("Super G3 (V.34) not used: {}", v34_status_text(status)));
    }
    end
}

/// Handles switching from G.711 to T.38 at any time (the session is restarted on the new
/// transport, as the remote will repeat its signals).
#[allow(clippy::too_many_arguments)]
async fn run_session_inner(
    call: &mut Call,
    cfg: Config,
    pages: Option<&Vec<Bitmap>>,
    t38_mode: T38Mode,
    cancel: &CancellationToken,
    info: &mut SessionInfo,
    track: &mut V8Track,
    epoch: Instant,
    mut notify: impl FnMut(Notification, &SessionInfo),
) -> SessionEnd {
    let now_ms = || epoch.elapsed().as_millis() as u64;
    let make_session = |cfg: Config| {
        Session::new(
            cfg,
            pages.map(|p| Box::new(PageList(p.clone())) as Box<dyn mecofax_t30::Document>),
        )
    };
    // A session restarted on audio mid-call does not answer again: the caller already got
    // the silence and CED, so go straight to DIS.
    let new_audio_session = || {
        let mut c = cfg.clone();
        c.send_ced = false;
        c.answer_silence_ms = 0;
        make_session(c)
    };

    if let Some(a) = call.audio() {
        let codec = match a.codec() {
            mecofax_sip::Codec::Pcma => "PCMA",
            mecofax_sip::Codec::Pcmu => "PCMU",
        };
        info.codec = Some(codec.into());
    }
    let mut fe = if let Some(ch) = call.t38() {
        info.transport = Some(Transport::T38);
        info.t38 = Some(t38_info(&ch.params, true));
        push_log(info, now_ms(), false, format!("call is on {}", t38_log_text(&ch.params)));
        FrontEnd::T38(Box::new(T38FrontEnd::new(ch.params.clone())))
    } else {
        info.transport = Some(Transport::G711);
        let codec = info.codec.clone().unwrap_or_default();
        push_log(info, now_ms(), false, format!("call is on G.711 {codec}"));
        FrontEnd::Audio(Box::new(AudioFrontEnd::new()))
    };

    // Whether we still may/should try to initiate a T.38 switch ourselves.
    let mut want_t38 = matches!(t38_mode, T38Mode::Initiate) && matches!(fe, FrontEnd::Audio(_));
    if want_t38 && cfg.role == Role::Receiver {
        // As the answering side we initiate right away (like a T.38 gateway would on CED).
        want_t38 = false;
        if try_switch_t38(call, t38_offer_rate(&cfg)).await {
            let params = call.t38().unwrap().params.clone();
            push_log(info, now_ms(), false, format!("switched to {} (we asked)", t38_log_text(&params)));
            info.t38 = Some(t38_info(&params, false));
            fe = FrontEnd::T38(Box::new(T38FrontEnd::new(params)));
            info.transport = Some(Transport::T38);
        } else {
            push_log(info, now_ms(), false, "T.38 re-INVITE not accepted, staying on G.711".into());
        }
    }

    let mut session = if let Some(ch) = call.t38() {
        make_session(t38_session_config(&cfg, &ch.params, false))
    } else {
        make_session(cfg.clone())
    };
    session.start(now_ms());

    let mut audio_tick = tokio::time::interval(Duration::from_millis(20));
    audio_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
    let mut t38_tick = tokio::time::interval(Duration::from_millis(10));
    t38_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut rx_buf = vec![0u8; 2048];
    let mut cancelled_at: Option<Instant> = None;
    let mut tx_frame = [0i16; 160];
    let mut pages_done = 0u32;

    loop {
        // Commands and notifications from the session.
        while let Some(cmd) = session.poll_command() {
            debug!(?cmd, "t30 command");
            track.on_command(&cmd, info, now_ms());
            let finished = matches!(cmd, Command::Finished);
            match &mut fe {
                FrontEnd::Audio(a) => a.execute(cmd),
                FrontEnd::T38(t) => t.execute(now_ms(), cmd),
            }
            if finished {
                break;
            }
        }
        while let Some(n) = session.poll_notification() {
            if matches!(n, Notification::PageDone { .. } | Notification::PageReceived { .. }) {
                pages_done += 1;
            }
            update_info(info, &n, now_ms());
            notify(n, info);
        }
        if let Some(o) = session.outcome() {
            let o = o.clone();
            // Let the front-end flush the final frames (DCN) for a moment.
            flush_frontend(call, &mut fe, now_ms, Duration::from_millis(600)).await;
            return if cancelled_at.is_some() && !o.success { SessionEnd::Cancelled } else { SessionEnd::Done(o) };
        }
        if let Some(t) = cancelled_at
            && t.elapsed() > Duration::from_secs(5)
        {
            return SessionEnd::Cancelled;
        }

        let timeout = session.next_timeout();
        let sleep_until = timeout
            .map(|t| epoch + Duration::from_millis(t))
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
        let t38_sock = call.t38().map(|c| (c.socket.clone(), c.remote));

        let mut events: Vec<Event> = Vec::new();
        enum Wake {
            Audio,
            T38Tick,
            T38Packet(usize),
            Timeout,
            Call(CallEvent),
            Cancel,
        }
        let is_audio = matches!(fe, FrontEnd::Audio(_));
        let wake = tokio::select! {
            _ = audio_tick.tick(), if is_audio => Wake::Audio,
            _ = t38_tick.tick(), if !is_audio => Wake::T38Tick,
            r = async {
                match &t38_sock {
                    Some((s, _)) => s.recv_from(&mut rx_buf).await.map(|(n, _)| n),
                    None => std::future::pending().await,
                }
            }, if !is_audio => match r { Ok(n) => Wake::T38Packet(n), Err(_) => Wake::T38Tick },
            _ = tokio::time::sleep_until(sleep_until.into()) => Wake::Timeout,
            ev = call.next_event() => Wake::Call(ev),
            _ = cancel.cancelled(), if cancelled_at.is_none() => Wake::Cancel,
        };

        match wake {
            Wake::Audio => {
                if let (FrontEnd::Audio(a), Some(stream)) = (&mut fe, call.audio()) {
                    let rx = stream.recv_frame();
                    events = a.process(&rx, &mut tx_frame);
                    stream.send_frame(&tx_frame);
                }
            }
            Wake::T38Tick => {
                if let FrontEnd::T38(t) = &mut fe {
                    let mut out = Vec::new();
                    events = t.poll(now_ms(), &mut out);
                    send_datagrams(&t38_sock, out).await;
                }
            }
            Wake::T38Packet(n) => {
                if let FrontEnd::T38(t) = &mut fe {
                    events = t.handle_datagram(now_ms(), &rx_buf[..n]);
                }
            }
            Wake::Timeout => session.handle_timeout(now_ms()),
            Wake::Call(CallEvent::SwitchedToT38) => {
                info!("remote switched the call to T.38; restarting T.30 session on T.38");
                if let Some(ch) = call.t38() {
                    let params = ch.params.clone();
                    push_log(info, now_ms(), false, format!("remote switched the call to {}", t38_log_text(&params)));
                    info.t38 = Some(t38_info(&params, true));
                    fe = FrontEnd::T38(Box::new(T38FrontEnd::new(params.clone())));
                    info.transport = Some(Transport::T38);
                    want_t38 = false;
                    session = make_session(t38_session_config(&cfg, &params, true));
                    session.start(now_ms());
                }
                continue;
            }
            Wake::Call(CallEvent::SwitchedToAudio) if pages_done > 0 || session.document_complete() => {
                // Gateways (e.g. Asterisk) switch back to audio when their fax application
                // finished: the document transfer is over, keep the T.38 result.
                info!("remote switched back to audio after the transfer; finishing");
                push_log(info, now_ms(), false, "remote switched back to G.711 after the transfer".into());
                if let Some(o) = session.outcome() {
                    return SessionEnd::Done(o.clone());
                }
                return SessionEnd::HungUp;
            }
            Wake::Call(CallEvent::SwitchedToAudio) => {
                info!("remote switched the call back to audio; restarting T.30 session on G.711");
                push_log(info, now_ms(), true, "remote switched the call back to G.711".into());
                fe = FrontEnd::Audio(Box::new(AudioFrontEnd::new()));
                info.transport = Some(Transport::G711);
                session = new_audio_session();
                session.start(now_ms());
                continue;
            }
            Wake::Call(CallEvent::Ended { reason }) => {
                info!(%reason, "call ended during fax session");
                push_log(info, now_ms(), !session.document_complete(), format!("call ended: {reason}"));
                // A receiver that got everything and only misses the final DCN is fine.
                if let Some(o) = session.outcome() {
                    return SessionEnd::Done(o.clone());
                }
                if session.document_complete() {
                    // Remote hung up without DCN after we confirmed EOP: complete.
                    return SessionEnd::Done(Outcome {
                        success: true,
                        pages: 0,
                        remote_id: info.remote_id.clone(),
                        negotiated: None,
                        error: None,
                    });
                }
                return SessionEnd::HungUp;
            }
            Wake::Cancel => {
                cancelled_at = Some(Instant::now());
                session.cancel(now_ms());
                continue;
            }
        }

        for ev in events {
            track.on_event(&ev, info, now_ms());
            if want_t38
                && cfg.role == Role::Sender
                && matches!(
                    ev,
                    Event::ToneDetected(Tone::Ced | Tone::Ansam) | Event::HdlcFrame { .. }
                )
            {
                want_t38 = false;
                if try_switch_t38(call, t38_offer_rate(&cfg)).await {
                    info!("switched to T.38 (initiated by us); restarting T.30 session");
                    let params = call.t38().unwrap().params.clone();
                    push_log(info, now_ms(), false, format!("switched to {} (we asked)", t38_log_text(&params)));
                    info.t38 = Some(t38_info(&params, false));
                    fe = FrontEnd::T38(Box::new(T38FrontEnd::new(params.clone())));
                    info.transport = Some(Transport::T38);
                    session = make_session(t38_session_config(&cfg, &params, true));
                    session.start(now_ms());
                    break;
                }
            }
            session.handle_event(now_ms(), ev);
        }
        if let Some(t) = session.next_timeout()
            && now_ms() >= t
        {
            session.handle_timeout(now_ms());
        }
    }
}

async fn try_switch_t38(call: &mut Call, max_bit_rate: u32) -> bool {
    match tokio::time::timeout(Duration::from_secs(5), call.request_t38_with_rate(max_bit_rate))
        .await
    {
        Ok(Ok(())) if call.t38().is_some() => true,
        Ok(Ok(())) => false,
        Ok(Err(e)) => {
            info!(error = %e, "T.38 re-INVITE not accepted, staying on G.711");
            false
        }
        Err(_) => {
            info!("T.38 re-INVITE timed out, staying on G.711");
            false
        }
    }
}

async fn send_datagrams(
    sock: &Option<(Arc<tokio::net::UdpSocket>, std::net::SocketAddr)>,
    out: Vec<Vec<u8>>,
) {
    if let Some((s, remote)) = sock {
        for d in out {
            if let Err(e) = s.send_to(&d, remote).await {
                debug!(error = %e, "UDPTL send failed");
            }
        }
    }
}

/// Keep the media running for a short time so the last signals (e.g. DCN) go out.
async fn flush_frontend(
    call: &mut Call,
    fe: &mut FrontEnd,
    now_ms: impl Fn() -> u64,
    dur: Duration,
) {
    let end = Instant::now() + dur;
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    let mut tx = [0i16; 160];
    while Instant::now() < end {
        tick.tick().await;
        match fe {
            FrontEnd::Audio(a) => {
                if let Some(stream) = call.audio() {
                    let rx = stream.recv_frame();
                    let _ = a.process(&rx, &mut tx);
                    stream.send_frame(&tx);
                }
            }
            FrontEnd::T38(t) => {
                let mut out = Vec::new();
                let _ = t.poll(now_ms(), &mut out);
                let sock = call.t38().map(|c| (c.socket.clone(), c.remote));
                send_datagrams(&sock, out).await;
            }
        }
    }
}
