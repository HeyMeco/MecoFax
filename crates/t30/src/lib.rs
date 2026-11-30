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
}

/// Maximum modem speed the user allows (Settings → Fax → Max speed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaxSpeed {
    #[default]
    V17_14400,
    V17_12000,
    V29_9600,
    V29_7200,
    V27ter4800,
    V27ter2400,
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
    /// Allowed compressions (in order of preference best-first). MMR requires ECM.
    pub compressions: Vec<Compression>,
    /// Resolutions we accept when receiving.
    pub accept_resolutions: Vec<Resolution>,
    /// Non-standard: emit CNG when sending. Usually true for audio; T.38 front-end maps it.
    pub send_cng: bool,
    /// Overall timeout T1 (ms) waiting for the remote fax to appear (35 s by spec).
    pub t1_ms: u64,
    /// Receiving: silence after the call is answered before CED. T.30 asks for 1.8 to
    /// 2.5 s; some senders never respond when the answer tone starts right away.
    pub answer_silence_ms: u32,
    /// Receiving: send CED before the first DIS. Turned off when the session is restarted
    /// on another transport (T.38 switch), where the caller already heard it.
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
            compressions: vec![Compression::MMR, Compression::MR, Compression::MH],
            accept_resolutions: vec![Resolution::Standard, Resolution::Fine, Resolution::SuperFine],
            send_cng: true,
            t1_ms: 35_000,
            answer_silence_ms: 2000,
            send_ced: true,
            codec: Arc::new(T4Codec),
        }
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
    /// and then `SendTone(Cng)`). Ced is ~3 s and then completes with TxDone.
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
    /// A carrier appeared (`fast` = the high-speed modem, else V.21).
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
