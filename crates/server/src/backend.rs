//! Telephony behind the [`FaxBackend`] trait: the real engine ([`EngineBackend`]) or a
//! realistic simulator ([`SimulatedBackend`]) for UI development, demos and tests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use mecofax_engine::{
    AccountConfig, AccountStatus, Bitmap, EngineEvent, Failure, FaxError, IncomingDecision,
    IncomingPolicy, Phase, ReceivedFax, RegistrationState, SendRequest, SendResult, SessionInfo,
    SipConfig, Transport,
};
use rand::Rng;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

use crate::config::SimulatorConfig;

/// Parameters of a simulated incoming fax (debug endpoint).
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct SimIncoming {
    pub caller_number: Option<String>,
    pub caller_name: Option<String>,
    pub called_number: Option<String>,
    pub account_id: Option<String>,
    pub pages: Option<u32>,
    /// Simulate a reception that breaks off (partial fax).
    pub fail: bool,
}

pub trait FaxBackend: Send + Sync + 'static {
    /// Start sending; progress and result arrive as events.
    fn send(&self, req: SendRequest);
    /// Cancel a running send (no-op if unknown).
    fn cancel(&self, job_id: &str);
    fn status(&self) -> Vec<AccountStatus>;
    fn set_accounts(&self, accounts: Vec<AccountConfig>) -> BoxFuture<'_, ()>;
    fn active_calls(&self) -> usize;
    fn shutdown(&self) -> BoxFuture<'_, ()>;
    /// Trigger a simulated incoming fax (only the simulator supports this).
    fn simulate_incoming(&self, _req: SimIncoming) -> Result<(), String> {
        Err("not running in simulation mode".into())
    }
    fn is_simulated(&self) -> bool {
        false
    }
}

// ------------------------------------------------------------------ real engine

pub struct EngineBackend {
    engine: mecofax_engine::Engine,
}

impl EngineBackend {
    pub async fn start(
        sip: SipConfig,
        accounts: Vec<AccountConfig>,
        policy: Arc<dyn IncomingPolicy>,
    ) -> anyhow::Result<(Arc<dyn FaxBackend>, UnboundedReceiver<EngineEvent>)> {
        let (engine, rx) = mecofax_engine::Engine::start(sip, accounts, policy).await?;
        Ok((Arc::new(EngineBackend { engine }), rx))
    }
}

impl FaxBackend for EngineBackend {
    fn send(&self, req: SendRequest) {
        self.engine.send(req)
    }
    fn cancel(&self, job_id: &str) {
        self.engine.cancel(job_id)
    }
    fn status(&self) -> Vec<AccountStatus> {
        self.engine.status()
    }
    fn set_accounts(&self, accounts: Vec<AccountConfig>) -> BoxFuture<'_, ()> {
        Box::pin(self.engine.set_accounts(accounts))
    }
    fn active_calls(&self) -> usize {
        self.engine.active_calls()
    }
    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.engine.shutdown())
    }
}

// ------------------------------------------------------------------ simulator

/// Generates pages for simulated incoming faxes.
pub type PageGenerator = Arc<dyn Fn(u32) -> Vec<Bitmap> + Send + Sync>;

struct SimInner {
    accounts: Vec<AccountConfig>,
    status: Vec<AccountStatus>,
    running: HashMap<String, CancellationToken>,
    generation: u64,
}

pub struct SimulatedBackend {
    inner: Arc<Mutex<SimInner>>,
    events: UnboundedSender<EngineEvent>,
    policy: Arc<dyn IncomingPolicy>,
    cfg: SimulatorConfig,
    pages: PageGenerator,
    shutdown: CancellationToken,
}

const SIM_CALLERS: &[(&str, Option<&str>)] = &[
    ("+49301234567", Some("Kanzlei Weber")),
    ("+4940987654", None),
    ("08912345678", Some("Praxis Dr. Schmidt")),
    ("+43122233344", None),
    ("anonymous", None),
];

impl SimulatedBackend {
    pub fn start(
        accounts: Vec<AccountConfig>,
        policy: Arc<dyn IncomingPolicy>,
        cfg: SimulatorConfig,
        pages: PageGenerator,
    ) -> (Arc<SimulatedBackend>, UnboundedReceiver<EngineEvent>) {
        let (tx, rx) = unbounded_channel();
        let be = Arc::new(SimulatedBackend {
            inner: Arc::new(Mutex::new(SimInner {
                accounts: vec![],
                status: vec![],
                running: HashMap::new(),
                generation: 0,
            })),
            events: tx,
            policy,
            cfg: cfg.clone(),
            pages,
            shutdown: CancellationToken::new(),
        });
        be.apply_accounts(accounts);
        if cfg.incoming_interval_secs > 0 {
            let weak = Arc::downgrade(&be);
            let stop = be.shutdown.clone();
            tokio::spawn(async move {
                let period = Duration::from_secs(cfg.incoming_interval_secs);
                loop {
                    // Some jitter so it doesn't feel mechanical.
                    let jitter = rand::rng().random_range(0.7..1.3);
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(period.mul_f64(jitter)) => {}
                    }
                    let Some(be) = weak.upgrade() else { return };
                    let _ = be.simulate_incoming(SimIncoming::default());
                }
            });
        }
        (be, rx)
    }

    fn apply_accounts(&self, accounts: Vec<AccountConfig>) {
        let generation = {
            let mut inner = self.inner.lock().unwrap();
            inner.generation += 1;
            inner.status = accounts
                .iter()
                .map(|a| AccountStatus {
                    account_id: a.id.clone(),
                    registration: if !a.enabled {
                        RegistrationState::Disabled
                    } else if !a.register {
                        RegistrationState::Registered { expires_in_secs: 0 }
                    } else {
                        RegistrationState::Registering
                    },
                    contact: None,
                })
                .collect();
            inner.accounts = accounts;
            inner.generation
        };
        self.emit_status();
        let inner = self.inner.clone();
        let events = self.events.clone();
        let delay = Duration::from_millis(self.cfg.register_delay_ms);
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let snapshot = {
                let mut g = inner.lock().unwrap();
                if g.generation != generation {
                    return;
                }
                let accounts = g.accounts.clone();
                for st in g.status.iter_mut() {
                    if !matches!(st.registration, RegistrationState::Registering) {
                        continue;
                    }
                    let acc = accounts.iter().find(|a| a.id == st.account_id);
                    let fail =
                        acc.is_some_and(|a| a.registrar.contains("fail") || a.password == "wrong");
                    st.registration = if fail {
                        RegistrationState::Failed {
                            reason: "401 Unauthorized (simulated)".into(),
                            status_code: Some(401),
                        }
                    } else {
                        RegistrationState::Registered {
                            expires_in_secs: acc.map(|a| a.register_expires).unwrap_or(300),
                        }
                    };
                    st.contact = acc.map(|a| format!("sip:{}@192.0.2.10:5060", a.username));
                }
                g.status.clone()
            };
            let _ = events.send(EngineEvent::RegistrationChanged(snapshot));
        });
    }

    fn emit_status(&self) {
        let s = self.inner.lock().unwrap().status.clone();
        let _ = self.events.send(EngineEvent::RegistrationChanged(s));
    }

    fn is_registered(&self, account_id: &str) -> bool {
        let g = self.inner.lock().unwrap();
        g.status.iter().any(|s| {
            s.account_id == account_id
                && matches!(s.registration, RegistrationState::Registered { .. })
        })
    }

    fn phase_dur(&self) -> Duration {
        Duration::from_secs_f64(self.cfg.phase_secs.max(0.0))
    }
}

fn sim_info(pages_res: Option<&Bitmap>, t38: bool) -> SessionInfo {
    SessionInfo {
        remote_id: Some("+49 30 9876543".into()),
        bit_rate: Some(14400),
        ecm: Some(true),
        compression: Some("MMR".into()),
        resolution: pages_res.map(|p| crate::render::resolution_name(p.resolution).to_string()),
        transport: Some(if t38 { Transport::T38 } else { Transport::G711 }),
        modulation: Some("V.17 14400".into()),
        codec: Some("PCMA".into()),
        t38: t38.then(|| mecofax_engine::T38Info {
            version: 0,
            max_bit_rate: 14400,
            rate_management: "transferredTCF".into(),
            error_correction: "redundancy".into(),
            remote_initiated: true,
        }),
        v34: Some(if t38 { mecofax_engine::V34Status::T38Version } else { mecofax_engine::V34Status::AnswerToneOff }),
        log: [
            (0, "call is on G.711 PCMA"),
            (2000, ">> CSI \"+49 30 9876543\""),
            (2100, ">> DIS"),
            (3400, "<< DCS V.17 14400 Fine MMR A4 ECM scan=0ms"),
            (5200, "negotiated V.17 14400 Fine MMR A4 ECM scan=0ms"),
            (5200, ">> CFR"),
        ]
        .into_iter()
        .map(|(t_ms, text)| mecofax_engine::LogLine { t_ms, warn: false, text: text.into() })
        .collect(),
        ..Default::default()
    }
}

impl FaxBackend for SimulatedBackend {
    fn send(&self, req: SendRequest) {
        let token = self.shutdown.child_token();
        self.inner
            .lock()
            .unwrap()
            .running
            .insert(req.job_id.clone(), token.clone());
        let events = self.events.clone();
        let inner = self.inner.clone();
        let registered = self.is_registered(&req.account_id);
        let phase = self.phase_dur();
        let per_page = Duration::from_secs_f64(self.cfg.seconds_per_page.max(0.0));
        let success_rate = self.cfg.success_rate;
        tokio::spawn(async move {
            let job_id = req.job_id.clone();
            let started = std::time::Instant::now();
            let total = req.pages.len() as u32;
            let t38 = req.account_id.len().is_multiple_of(2);
            let info = sim_info(req.pages.first(), t38);
            let progress = |phase: Phase, info: SessionInfo| {
                let _ = events.send(EngineEvent::SendProgress {
                    job_id: job_id.clone(),
                    phase,
                    info,
                });
            };
            let finish = |pages_sent: u32, info: SessionInfo, failure: Option<Failure>| {
                inner.lock().unwrap().running.remove(&job_id);
                let _ = events.send(EngineEvent::SendFinished {
                    job_id: job_id.clone(),
                    result: SendResult {
                        success: failure.is_none(),
                        pages_sent,
                        info,
                        failure,
                        duration_secs: started.elapsed().as_secs() as u32,
                    },
                });
            };
            macro_rules! wait {
                ($d:expr, $sent:expr, $info:expr) => {
                    tokio::select! {
                        _ = token.cancelled() => { finish($sent, $info, Some(Failure::Cancelled)); return; }
                        _ = tokio::time::sleep($d) => {}
                    }
                };
            }
            if !registered {
                wait!(phase / 4, 0, SessionInfo::default());
                finish(0, SessionInfo::default(), Some(Failure::NotRegistered));
                return;
            }
            // Deterministic outcomes by destination suffix (handy for demos/tests), else random.
            let dest: String = req
                .destination
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            let outcome = if dest.ends_with("666") {
                "busy"
            } else if dest.ends_with("777") {
                "no_answer"
            } else if dest.ends_with("888") {
                "fax_error"
            } else if dest.ends_with("999") {
                "rejected"
            } else {
                let r: f64 = rand::rng().random();
                if r < success_rate {
                    "ok"
                } else if r < success_rate + (1.0 - success_rate) / 2.0 {
                    "busy"
                } else {
                    "no_answer"
                }
            };
            progress(Phase::Dialing, SessionInfo::default());
            wait!(phase, 0, SessionInfo::default());
            if outcome == "rejected" {
                finish(
                    0,
                    SessionInfo::default(),
                    Some(Failure::Rejected {
                        code: 404,
                        reason: "Not Found".into(),
                    }),
                );
                return;
            }
            if outcome == "busy" {
                finish(0, SessionInfo::default(), Some(Failure::Busy));
                return;
            }
            progress(Phase::Ringing, SessionInfo::default());
            wait!(phase * 2, 0, SessionInfo::default());
            if outcome == "no_answer" {
                finish(0, SessionInfo::default(), Some(Failure::NoAnswer));
                return;
            }
            progress(
                Phase::Connected,
                SessionInfo {
                    transport: info.transport,
                    ..Default::default()
                },
            );
            wait!(phase / 2, 0, info.clone());
            progress(Phase::Negotiating, info.clone());
            wait!(phase, 0, info.clone());
            for page in 1..=total {
                progress(
                    Phase::Transferring {
                        page,
                        total_pages: Some(total),
                    },
                    info.clone(),
                );
                wait!(per_page, page - 1, info.clone());
                if outcome == "fax_error" && page == total.div_ceil(2) {
                    finish(
                        page - 1,
                        info.clone(),
                        Some(Failure::Fax {
                            error: FaxError::NoResponse,
                        }),
                    );
                    return;
                }
            }
            progress(Phase::Finishing, info.clone());
            wait!(phase / 2, total, info.clone());
            finish(total, info, None);
        });
    }

    fn cancel(&self, job_id: &str) {
        if let Some(t) = self.inner.lock().unwrap().running.get(job_id) {
            t.cancel();
        }
    }

    fn status(&self) -> Vec<AccountStatus> {
        self.inner.lock().unwrap().status.clone()
    }

    fn set_accounts(&self, accounts: Vec<AccountConfig>) -> BoxFuture<'_, ()> {
        Box::pin(async move { self.apply_accounts(accounts) })
    }

    fn active_calls(&self) -> usize {
        self.inner.lock().unwrap().running.len()
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.shutdown.cancel();
            // Give send tasks a moment to report cancellation.
            for _ in 0..20 {
                if self.inner.lock().unwrap().running.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
    }

    fn is_simulated(&self) -> bool {
        true
    }

    fn simulate_incoming(&self, req: SimIncoming) -> Result<(), String> {
        let (account_id, called) = {
            let g = self.inner.lock().unwrap();
            let acc = match &req.account_id {
                Some(id) => g.accounts.iter().find(|a| &a.id == id),
                None => g.accounts.iter().find(|a| a.enabled),
            };
            match acc {
                Some(a) => (
                    a.id.clone(),
                    req.called_number
                        .clone()
                        .or_else(|| a.numbers.first().map(|n| n.number.clone()))
                        .unwrap_or_else(|| a.username.clone()),
                ),
                None => {
                    if req.account_id.is_some() {
                        return Err("unknown account".into());
                    }
                    (
                        "simulated".to_string(),
                        req.called_number
                            .clone()
                            .unwrap_or_else(|| "4930000000".into()),
                    )
                }
            }
        };
        let (caller, caller_name) = match &req.caller_number {
            Some(c) => (c.clone(), req.caller_name.clone()),
            None => {
                let (n, name) = SIM_CALLERS[rand::rng().random_range(0..SIM_CALLERS.len())];
                (
                    n.to_string(),
                    req.caller_name.clone().or(name.map(str::to_string)),
                )
            }
        };
        let decision = self.policy.decide(&account_id, &called, &caller);
        let delay = match decision {
            IncomingDecision::Reject { code } => {
                tracing::info!(caller, code, "simulated incoming call rejected by policy");
                return Ok(());
            }
            IncomingDecision::Answer { delay, .. } => delay,
        };
        let events = self.events.clone();
        let gen_pages = self.pages.clone();
        let phase = self.phase_dur();
        let per_page = Duration::from_secs_f64(self.cfg.seconds_per_page.max(0.0));
        let n_pages = req
            .pages
            .unwrap_or_else(|| rand::rng().random_range(1..=3))
            .clamp(1, 50);
        let stop = self.shutdown.clone();
        let call_id = crate::util::new_id();
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let _ = events.send(EngineEvent::ReceiveStarted {
                call_id: call_id.clone(),
                account_id: account_id.clone(),
                called_number: called.clone(),
                caller_number: caller.clone(),
                caller_name: caller_name.clone(),
            });
            let pages = gen_pages(n_pages);
            let info = sim_info(pages.first(), false);
            let progress = |phase: Phase, info: SessionInfo| {
                let _ = events.send(EngineEvent::ReceiveProgress {
                    call_id: call_id.clone(),
                    phase,
                    info,
                });
            };
            let mut received: Vec<Bitmap> = Vec::new();
            let mut failure = None;
            progress(Phase::Ringing, SessionInfo::default());
            tokio::select! { _ = stop.cancelled() => {}, _ = tokio::time::sleep(delay + phase) => {} }
            progress(Phase::Negotiating, info.clone());
            tokio::time::sleep(phase).await;
            for (i, p) in pages.into_iter().enumerate() {
                if stop.is_cancelled() {
                    failure = Some(Failure::HungUp);
                    break;
                }
                progress(
                    Phase::Transferring {
                        page: i as u32 + 1,
                        total_pages: None,
                    },
                    info.clone(),
                );
                tokio::time::sleep(per_page).await;
                if req.fail && i as u32 + 1 >= n_pages.div_ceil(2) && n_pages > 1 {
                    failure = Some(Failure::HungUp);
                    break;
                }
                received.push(p);
            }
            if req.fail && failure.is_none() {
                failure = Some(Failure::Fax {
                    error: FaxError::RemoteDisconnect,
                });
                received.truncate(received.len().saturating_sub(1));
            }
            progress(Phase::Finishing, info.clone());
            let _ = events.send(EngineEvent::FaxReceived(Box::new(ReceivedFax {
                call_id,
                account_id,
                called_number: called,
                caller_number: caller,
                caller_name,
                pages: received,
                info,
                failure,
                duration_secs: started.elapsed().as_secs() as u32,
            })));
        });
        Ok(())
    }
}
