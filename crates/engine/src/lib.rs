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
#[serde(default)]
pub struct SessionInfo {
    pub remote_id: Option<String>,
    pub bit_rate: Option<u32>,
    pub ecm: Option<bool>,
    pub compression: Option<String>,
    pub resolution: Option<String>,
    pub transport: Option<Transport>,
    /// Negotiated modulation, e.g. "V.17 14400" or "V.34 33600".
    pub modulation: Option<String>,
    /// G.711 codec of the call: "PCMA" or "PCMU".
    pub codec: Option<String>,
    /// T.38 parameters, when the call was switched to T.38.
    pub t38: Option<T38Info>,
    /// Sending: the receiver's capabilities (its last DIS).
    pub remote_caps: Option<RemoteCaps>,
    /// Whether Super G3 (V.34) was used, or why not.
    pub v34: Option<V34Status>,
    /// Slower modulations used after failed training, in order.
    pub fallbacks: Vec<String>,
    /// Receiving: per-page details.
    pub pages: Vec<PageDetail>,
    /// Protocol log of the call (T.30 frames, tones, V.8, transport switches).
    pub log: Vec<LogLine>,
}

/// Negotiated T.38 parameters.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct T38Info {
    pub version: u8,
    pub max_bit_rate: u32,
    /// "transferredTCF" or "localTCF".
    pub rate_management: String,
    /// "none", "redundancy" or "fec".
    pub error_correction: String,
    /// Whether the remote (true) or we (false) initiated the switch to T.38.
    pub remote_initiated: bool,
}

/// Capabilities the remote receiver advertised in its DIS.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteCaps {
    /// Modem families, fastest first ("V.17", "V.29", "V.27ter").
    pub modulations: Vec<String>,
    /// V.8 capability bit: the receiver can negotiate V.34 (Super G3) via V.8.
    pub v8: bool,
    pub ecm: bool,
    /// Compressions besides MH ("MR", "MMR").
    pub compressions: Vec<String>,
    /// Resolutions besides standard ("fine", "superfine", "300dpi", "ultrafine").
    pub resolutions: Vec<String>,
    /// The DIS as decoded text.
    pub text: String,
}

/// Super G3 (V.34) result of a call: used, or the first reason it was not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V34Status {
    /// V.34 was negotiated.
    Used,
    /// Maximum speed setting does not allow V.34.
    Disabled,
    /// ECM is off (V.34 fax requires ECM).
    EcmOff,
    /// The call ran over T.38 below version 3 (limited to V.17 14400).
    T38Version,
    /// Receiving on G.711 without the answer tone: no ANSam, so the caller cannot start V.8.
    AnswerToneOff,
    /// Sending: the receiver's DIS lacks the V.8 bit (no V.34 support).
    RemoteNoV8,
    /// Sending: the receiver never sent ANSam (the V.8 answer tone).
    NoAnsam,
    /// Receiving: ANSam was sent, but the caller did not answer with a V.8 CM.
    NoCm,
    /// The V.8 menu of the remote did not offer V.34 half-duplex.
    RemoteNoV34,
    /// V.8 negotiation started but did not complete.
    V8Failed,
    /// V.34 line probing / training failed; fell back to V.17 or slower.
    TrainingFailed,
}

/// One received page.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageDetail {
    /// 1-based.
    pub number: u32,
    pub width: u32,
    pub height: u32,
    /// Rows that could not be decoded (concealed).
    pub bad_rows: u32,
}

/// One protocol log line.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LogLine {
    /// Milliseconds since the call was connected.
    pub t_ms: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warn: bool,
    pub text: String,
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
