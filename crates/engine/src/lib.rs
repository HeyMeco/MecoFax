//! The fax engine: places and answers SIP calls and runs T.30 sessions over G.711 audio or
//! T.38. This is the only interface the server uses for telephony.
#![forbid(unsafe_code)]

use std::time::Duration;

pub use mecofax_sip::{AccountConfig, AccountStatus, NumberConfig, RegistrationState, SipConfig};
pub use mecofax_t30::{FaxError, MaxSpeed};
pub use mecofax_t4::{Bitmap, Compression, Resolution};

/// Per-call fax options (from settings / job options).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FaxOptions {
    /// Our station id (TSI/CSID), max 20 chars.
    pub station_id: String,
    pub ecm: bool,
    pub max_speed: MaxSpeed,
    /// Allow MMR/MR compression (else MH only) — for troubleshooting.
    pub allow_2d_compression: bool,
    /// Receiving: play the 2100 Hz answer tone (CED) before the first DIS. Off by default:
    /// CED is optional in T.30, and a FRITZ!Box that hears it from an IP phone takes over
    /// the call for T.38 in a way that some senders never recover from.
    #[serde(default)]
    pub answer_tone: bool,
}

/// A fax to send.
#[derive(Debug, Clone)]
pub struct SendRequest {
    /// Application job id, echoed in events.
    pub job_id: String,
    pub account_id: String,
    /// Configured number of the account to send from (caller id, dial prefix).
    pub from_number: Option<String>,
    pub destination: String,
    /// Final pages (header lines / cover page already drawn).
    pub pages: Vec<Bitmap>,
    pub options: FaxOptions,
    pub ring_timeout: Duration,
}

/// Which transport carried the fax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    G711,
    T38,
}

/// Live phase of a send or receive session (for progress display).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    Dialing,
    Ringing,
    Connected,
    /// Negotiating (DIS/DCS/training).
    Negotiating,
    Transferring { page: u32, total_pages: Option<u32> },
    Finishing,
}

/// Information about a negotiated session.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct SessionInfo {
    pub remote_id: Option<String>,
    pub bit_rate: Option<u32>,
    pub ecm: Option<bool>,
    pub compression: Option<String>,
    pub resolution: Option<String>,
    pub transport: Option<Transport>,
}

/// Why a call/fax failed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Failure {
    Busy,
    NoAnswer,
    Rejected { code: u16, reason: String },
    NotRegistered,
    Network { message: String },
    /// The call connected but the fax protocol failed.
    Fax { error: FaxError },
    /// The call ended before the fax completed.
    HungUp,
    Cancelled,
}

impl Failure {
    /// Whether retrying later makes sense.
    pub fn retryable(&self) -> bool {
        !matches!(self, Failure::Cancelled | Failure::Rejected { code: 404 | 484 | 604, .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SendResult {
    pub success: bool,
    /// Pages confirmed by the receiver.
    pub pages_sent: u32,
    pub info: SessionInfo,
    pub failure: Option<Failure>,
    pub duration_secs: u32,
}

#[derive(Debug, Clone)]
pub struct ReceivedFax {
    pub call_id: String,
    pub account_id: String,
    pub called_number: String,
    pub caller_number: String,
    pub caller_name: Option<String>,
    pub pages: Vec<Bitmap>,
    pub info: SessionInfo,
    /// Present if the session did not complete cleanly (pages may still be non-empty).
    pub failure: Option<Failure>,
    pub duration_secs: u32,
}

/// Events from the engine.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    RegistrationChanged(Vec<AccountStatus>),
    SendProgress { job_id: String, phase: Phase, info: SessionInfo },
    SendFinished { job_id: String, result: SendResult },
    /// An incoming call is being answered/received.
    ReceiveStarted { call_id: String, account_id: String, called_number: String, caller_number: String, caller_name: Option<String> },
    ReceiveProgress { call_id: String, phase: Phase, info: SessionInfo },
    /// Always sent after `ReceiveStarted`, also for failed receptions.
    FaxReceived(Box<ReceivedFax>),
}

/// Decides how to handle an incoming call. Called by the engine for every INVITE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingDecision {
    /// Answer after the given delay (simulated rings) with these options.
    Answer { delay: Duration, options: FaxOptions },
    /// Reject with SIP code (e.g. 486 busy, 603 decline).
    Reject { code: u16 },
}

pub trait IncomingPolicy: Send + Sync + 'static {
    fn decide(&self, account_id: &str, called_number: &str, caller_number: &str) -> IncomingDecision;
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("SIP error: {0}")]
    Sip(String),
}

mod run;

/// Handle to the engine. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    inner: std::sync::Arc<run::Inner>,
}

impl Engine {
    pub async fn start(
        sip: SipConfig,
        accounts: Vec<AccountConfig>,
        policy: std::sync::Arc<dyn IncomingPolicy>,
    ) -> Result<(Engine, tokio::sync::mpsc::UnboundedReceiver<EngineEvent>), EngineError> {
        let (inner, rx) = run::Inner::start(sip, accounts, policy).await?;
        Ok((Engine { inner }, rx))
    }
    /// Replace accounts (hot reload).
    pub async fn set_accounts(&self, accounts: Vec<AccountConfig>) {
        self.inner.set_accounts(accounts).await
    }
    /// Current registration status.
    pub fn status(&self) -> Vec<AccountStatus> {
        self.inner.status()
    }
    /// Start sending; progress and the result arrive as events.
    pub fn send(&self, req: SendRequest) {
        run::Inner::send(&self.inner, req)
    }
    /// Cancel a running send job (no-op if unknown).
    pub fn cancel(&self, job_id: &str) {
        self.inner.cancel(job_id)
    }
    /// Number of calls currently active.
    pub fn active_calls(&self) -> usize {
        self.inner.active_calls()
    }
    pub async fn shutdown(&self) {
        self.inner.shutdown().await
    }
}
