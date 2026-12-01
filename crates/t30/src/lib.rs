//! Sans-IO T.30 fax protocol engine.
//!
//! The [`Session`] knows nothing about audio, RTP or T.38. It is driven by a *front-end*
//! that turns [`Command`]s into signals on the wire and reports what it received as
//! [`Event`]s. Two front-ends exist:
//!  * [`audio::AudioFrontEnd`] (this crate) — G.711 audio using the `mecofax-dsp` modems,
//!  * `mecofax_t38::T38FrontEnd` — T.38 IFP packets over UDPTL.
//!
//! Time is passed explicitly as milliseconds since an arbitrary epoch (`now_ms`), so the
//! engine is fully deterministic and testable.
#![forbid(unsafe_code)]

pub mod audio;
pub mod frames;
mod pagecodec;
mod session;

pub use mecofax_dsp::{Modulation, Training};
pub use mecofax_t4::codec::DecodeResult;
pub use pagecodec::{PageCodec, T4Codec};
pub use session::Session;

use std::sync::Arc;

use mecofax_t4::{Bitmap, Compression, Resolution};

/// Which side of the call we are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// We place the call and transmit the document (sends CNG, receives DIS).
    Sender,
    /// We answer the call and receive the document (sends CED + DIS).
    Receiver,
}

/// Tones of the call establishment phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Calling tone 1100 Hz, 0.5 s on / 3 s off.
    Cng,
    /// Called terminal identification, 2100 Hz for ~3 s.
    Ced,
    /// ITU-T V.8 modified answer tone: 2100 Hz with 15 Hz AM and 180° phase reversals
    /// every 450 ms (signals V.8 / V.34 Super G3 capability).
    Ansam,
}

/// Maximum modem speed the user allows (Settings → Fax → Max speed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaxSpeed {
    #[default]
    V34_33600,
    V34_31200,
    V34_28800,
    V34_26400,
    V34_24000,
    V34_21600,
    V34_19200,
    V34_16800,
    V34_14400,
    V17_14400,
    V17_12000,
    V29_9600,
    V29_7200,
    V27ter4800,
    V27ter2400,
}

impl MaxSpeed {
    /// Whether this speed cap permits V.34 (Super G3) negotiation.
    pub const fn allows_v34(self) -> bool {
        matches!(
            self,
            MaxSpeed::V34_33600
                | MaxSpeed::V34_31200
                | MaxSpeed::V34_28800
                | MaxSpeed::V34_26400
                | MaxSpeed::V34_24000
                | MaxSpeed::V34_21600
                | MaxSpeed::V34_19200
                | MaxSpeed::V34_16800
                | MaxSpeed::V34_14400
        )
    }

    /// Maximum bit rate in bit/s.
    pub const fn max_bit_rate(self) -> u32 {
        match self {
            MaxSpeed::V34_33600 => 33600,
            MaxSpeed::V34_31200 => 31200,
            MaxSpeed::V34_28800 => 28800,
            MaxSpeed::V34_26400 => 26400,
            MaxSpeed::V34_24000 => 24000,
            MaxSpeed::V34_21600 => 21600,
            MaxSpeed::V34_19200 => 19200,
            MaxSpeed::V34_16800 => 16800,
            MaxSpeed::V34_14400 | MaxSpeed::V17_14400 => 14400,
            MaxSpeed::V17_12000 => 12000,
            MaxSpeed::V29_9600 => 9600,
            MaxSpeed::V29_7200 => 7200,
            MaxSpeed::V27ter4800 => 4800,
            MaxSpeed::V27ter2400 => 2400,
        }
    }

    /// Best matching `MaxSpeed` at or below `bps` (for V.34-capable transports).
    pub const fn from_v34_bit_rate(bps: u32) -> Self {
        match bps {
            33600.. => MaxSpeed::V34_33600,
            31200..33600 => MaxSpeed::V34_31200,
            28800..31200 => MaxSpeed::V34_28800,
            26400..28800 => MaxSpeed::V34_26400,
            24000..26400 => MaxSpeed::V34_24000,
            21600..24000 => MaxSpeed::V34_21600,
            19200..21600 => MaxSpeed::V34_19200,
            16800..19200 => MaxSpeed::V34_16800,
            14400..16800 => MaxSpeed::V34_14400,
            12000..14400 => MaxSpeed::V17_12000,
            9600..12000 => MaxSpeed::V29_9600,
            7200..9600 => MaxSpeed::V29_7200,
            4800..7200 => MaxSpeed::V27ter4800,
            _ => MaxSpeed::V27ter2400,
        }
    }
}

/// Session configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub role: Role,
    /// Our station identifier (TSI when sending, CSID when receiving): up to 20 chars,
    /// digits, '+' and space.
    pub local_id: String,
    pub max_speed: MaxSpeed,
    /// Offer/use error correction mode.
    pub ecm: bool,
    /// Enable ITU-T V.8 negotiation for V.34 (Super G3). Effective only when `ecm` is
    /// true and `max_speed.allows_v34()` is true.
    pub v8_enabled: bool,
    /// Allowed compressions (in order of preference best-first). MMR requires ECM.
    pub compressions: Vec<Compression>,
    /// Resolutions we accept when receiving.
    pub accept_resolutions: Vec<Resolution>,
    /// Non-standard: emit CNG when sending. Usually true for audio; T.38 front-end maps it.
    pub send_cng: bool,
    /// Overall timeout T1 (ms) waiting for the remote fax to appear (35 s by spec).
    pub t1_ms: u64,
    /// Receiving: silence after the call is answered before CED/ANSam. T.30 asks for 1.8 to
    /// 2.5 s; some senders never respond when the answer tone starts right away.
    pub answer_silence_ms: u32,
    /// Receiving: send CED/ANSam before the first DIS. Turned off when the session is restarted
    /// on another transport (T.38 v0 switch), where the caller already heard it.
    pub send_ced: bool,
    /// Page coder/decoder. Defaults to [`T4Codec`] (`mecofax_t4`); tests can inject their
    /// own.
    pub codec: Arc<dyn PageCodec>,
}

impl Config {
    pub fn new(role: Role, local_id: impl Into<String>) -> Self {
        Self {
            role,
            local_id: local_id.into(),
            max_speed: MaxSpeed::default(),
            ecm: true,
            v8_enabled: true,
            compressions: vec![Compression::MMR, Compression::MR, Compression::MH],
            accept_resolutions: vec![Resolution::Standard, Resolution::Fine, Resolution::SuperFine],
            send_cng: true,
            t1_ms: 35_000,
            answer_silence_ms: 2000,
            send_ced: true,
            codec: Arc::new(T4Codec),
        }
    }

    /// Whether V.34 (T.30 Annex F) negotiation is permitted by this configuration.
    /// Per ITU-T T.30 Annex F, ECM is mandatory for V.34.
    pub fn v34_allowed(&self) -> bool {
        self.v8_enabled && self.ecm && self.max_speed.allows_v34()
    }
}

/// Commands from the engine to the front-end. The front-end executes them strictly in
/// order. Transmit commands complete with [`Event::TxDone`]; a `Receive` command just
/// switches what the front-end listens for (it does not complete).
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Transmit a tone. Cng repeats (0.5 s on / 3 s off) until the next *transmit*
    /// command (or `Finished`) and never produces TxDone; `Receive` commands do not stop
    /// it (the sender listens for DIS while sending CNG: the engine emits `Receive(Hdlc)`
    /// and then `SendTone(Cng)`). Ced and Ansam are ~3 s and complete with TxDone
    /// (Ansam may be interrupted early by `SendV8Menu`).
    SendTone(Tone),
    /// Transmit silence for the given duration, then TxDone.
    Silence { ms: u32 },
    /// Transmit HDLC frames using V.21 (preceded by ~1 s of flags preamble). Frames do NOT
    /// include the FCS; the front-end appends it. Frames are sent back to back separated by
    /// flags. After the last frame TxDone. Octets are in transmission order, LSB first
    /// (address 0xFF, control 0x03/0x13, DIS FCF 0x80 — see [`frames`]).
    SendHdlc { frames: Vec<Vec<u8>> },
    /// Transmit the 1.5 s TCF (training check, all zeros) using a fast modem, then TxDone.
    SendTcf { modulation: Modulation, training: mecofax_dsp::Training },
    /// Transmit non-ECM T.4 page data with a fast modem, then TxDone.
    SendImage { modulation: Modulation, training: mecofax_dsp::Training, data: Vec<u8> },
    /// Transmit ECM frames (HDLC, FCS appended by the front-end) with a fast modem, then
    /// TxDone. Includes the RCP frames at the end (the engine supplies them). Over audio
    /// the frames are preceded by ~200 ms of flags after the modem training.
    SendEcmFrames { modulation: Modulation, training: mecofax_dsp::Training, frames: Vec<Vec<u8>> },
    /// Transmit a V.8 Call Menu (`is_jm = false`, caller) or Joint Menu (`is_jm = true`,
    /// answerer). Interrupts any active ANSam/silence and completes with TxDone unless
    /// interrupted by `SendV8Cj` or `StartV34`.
    SendV8Menu { is_jm: bool, v34_hdx: bool },
    /// Transmit the V.8 `CJ` confirmation (caller), interrupting any active CM.
    SendV8Cj,
    /// Enter V.34 half-duplex Phase 2/3 startup (line probing + MPh over audio, or
    /// `v34-cntl-channel-1200` + `v34-pri-rate` over T.38 v3). Emits `Event::V34Ready`
    /// (or `Event::V34Failed`) and `Event::TxDone`.
    StartV34 { role: Role, max_bit_rate: u32 },
    /// Transmit T.30 control HDLC frames over the V.34 Control Channel (1200 bit/s).
    SendV34Control { frames: Vec<Vec<u8>> },
    /// Transmit ECM HDLC frames (FCD + RCP) over the V.34 Primary Channel.
    SendV34Primary { frames: Vec<Vec<u8>> },
    /// Step down the V.34 primary channel rate (T.30 Annex F §F.3.2.2) after repeated PPRs.
    V34RateStepDown { max_bit_rate: u32 },
    /// Start listening. Replaces the previous receive mode. Re-issuing the same fast mode
    /// means "wait for a new carrier" (e.g. the next ECM block or page).
    Receive(RxMode),
    /// The session is over: the front-end should stop transmitting; the call can be hung up.
    Finished,
}

/// What the front-end should listen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxMode {
    /// Nothing (e.g. while transmitting).
    Idle,
    /// V.21 HDLC control frames (and tones like CED/CNG which are reported as events).
    Hdlc,
    /// V.8 negotiation (ANSam/CED detection + V.21 Ch1/Ch2 CM/JM/CJ) in parallel with
    /// legacy V.21 HDLC so fallback to a non-V.8 peer is seamless.
    V8,
    /// V.34 Control Channel (1200 bit/s HDLC control frames).
    V34Control,
    /// V.34 Primary Channel (ECM HDLC frames) in parallel with V.34 Control Channel.
    V34Primary,
    /// TCF with the given modem: report `Event::TcfResult` when the carrier drops.
    /// The front-end should also listen to V.21 in parallel and report HDLC (some
    /// senders re-send DCS).
    Tcf { modulation: Modulation, training: mecofax_dsp::Training },
    /// Non-ECM image data. Report `ImageData` chunks, then `CarrierDown`. Listen to V.21 in
    /// parallel (the far end may send HDLC instead, e.g. after failed training).
    Image { modulation: Modulation, training: mecofax_dsp::Training },
    /// ECM image frames (HDLC over the fast modem). Report each frame as `HdlcFrame`
    /// (with `fast: true`), then `CarrierDown`. Listen to V.21 in parallel.
    EcmImage { modulation: Modulation, training: mecofax_dsp::Training },
}

/// Events from the front-end to the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The last transmit command completed.
    TxDone,
    ToneDetected(Tone),
    /// A V.8 menu was decoded: `is_jm = false` for CM (from caller), `true` for JM (from answerer).
    V8MenuReceived { is_jm: bool, v34_hdx: bool },
    /// V.8 `CJ` confirmation received (answerer may enter V.34 Phase 2).
    V8CjReceived,
    /// V.34 Phase 2/3 startup succeeded with the negotiated primary modulation and control rate.
    V34Ready { modulation: Modulation, control_rate: u32 },
    /// V.34 primary channel rate changed (e.g. after a control-channel rate step-down).
    V34RateChanged { modulation: Modulation },
    /// V.34 Phase 2/3 startup failed.
    V34Failed,
    /// A carrier appeared (`fast` = the high-speed modem, else V.21 / V.34 control).
    CarrierUp { fast: bool },
    /// Fast modem training succeeded (data follows).
    TrainingSucceeded,
    TrainingFailed,
    CarrierDown { fast: bool },
    /// A complete HDLC frame (FCS stripped). `crc_ok` false frames are still reported.
    HdlcFrame { data: Vec<u8>, crc_ok: bool, fast: bool },
    /// TCF finished: number of bytes received and the longest run of zero bytes.
    /// The receiver accepts training if the zero run covers >= ~1 s of the TCF.
    TcfResult { total_bytes: usize, longest_zero_run_bytes: usize },
    /// Non-ECM image data bytes (LSB-first T.4 stream).
    ImageData(Vec<u8>),
}

/// Progress/outcome notifications for the application.
#[derive(Debug, Clone, PartialEq)]
pub enum Notification {
    /// Remote station identification (CSID when sending, TSI when receiving).
    RemoteId(String),
    /// Negotiated parameters for the following page(s).
    Negotiated(Negotiated),
    /// A page starts being transmitted/received (0-based).
    PageStarted { page: u32 },
    /// Sending: page confirmed by receiver. Receiving: page complete.
    PageDone { page: u32 },
    /// Receiving: a completed page image (concealed lines counted).
    PageReceived { page: u32, image: Bitmap, bad_rows: u32 },
    /// Training failed; falling back to slower speed.
    Fallback { to: Modulation },
    /// Sending: the receiver's capabilities (DIS), each time one is received.
    RemoteDis(frames::Dis),
    /// A protocol log line (also written to `tracing`), for a per-call protocol log.
    Log { warn: bool, text: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Negotiated {
    pub modulation: Modulation,
    pub ecm: bool,
    pub compression: Compression,
    pub resolution: Resolution,
    pub width: u32,
}

/// Final session result.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub success: bool,
    pub pages: u32,
    pub remote_id: Option<String>,
    pub negotiated: Option<Negotiated>,
    pub error: Option<FaxError>,
}

/// Why a session failed. Stable identifiers: the UI maps them to translated messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaxError {
    #[error("no fax machine answered (T1 timeout)")]
    NoRemoteFax,
    #[error("remote side has no compatible capabilities")]
    Incompatible,
    #[error("training failed at all speeds")]
    TrainingFailed,
    #[error("page rejected by remote")]
    PageRejected,
    #[error("remote did not respond (T4 timeout after 3 tries)")]
    NoResponse,
    #[error("remote disconnected unexpectedly (DCN)")]
    RemoteDisconnect,
    #[error("ECM retransmission limit reached")]
    EcmFailure,
    #[error("received document could not be decoded")]
    DecodeFailure,
    #[error("cancelled")]
    Cancelled,
    #[error("protocol error: {0}")]
    Protocol(String),
}

/// Supplies the pages to send. Pages are given at their source resolution; the engine
/// converts resolution/width and encodes as negotiated.
pub trait Document: Send {
    fn page_count(&self) -> u32;
    fn page(&self, index: u32) -> &Bitmap;
}

/// A simple in-memory document.
pub struct PageList(pub Vec<Bitmap>);
impl Document for PageList {
    fn page_count(&self) -> u32 {
        self.0.len() as u32
    }
    fn page(&self, index: u32) -> &Bitmap {
        &self.0[index as usize]
    }
}

pub use session::SessionApi;
