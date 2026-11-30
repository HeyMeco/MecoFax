//! SIP user agent for MecoFax. Registers like an IP phone (e.g. at a FRITZ!Box, a PBX or
//! directly at a provider), with any number of accounts and numbers per account. Provides
//! G.711 audio streams (RTP) and switching to T.38 (UDPTL) via re-INVITE in both directions.
#![forbid(unsafe_code)]

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

pub mod g711;
pub mod rtp;
pub mod sdp;
pub mod stun;
mod ua;
pub mod util;

pub use mecofax_t38::T38Params;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Udp,
    Tcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    Pcma,
    Pcmu,
}

/// How to use T.38 on this account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum T38Mode {
    /// Never use T.38; reject T.38 re-INVITEs (488) and fax over G.711.
    Off,
    /// Accept T.38 re-INVITEs from the remote; we never initiate. (default)
    #[default]
    Accept,
    /// Accept, and initiate a T.38 re-INVITE ourselves after the call is answered
    /// (on fax tone detection, by the engine). Falls back to G.711 if rejected.
    Initiate,
}

/// NAT handling.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NatConfig {
    /// Public IP to advertise in Contact/Via/SDP (static NAT). None = local address.
    pub public_ip: Option<IpAddr>,
    /// STUN server (host:port) to discover the public address, e.g. "stun.l.google.com:19302".
    pub stun_server: Option<String>,
    /// Use the received/rport address from the registrar's response for Contact.
    pub use_rport: bool,
    /// Send keep-alive (CRLF / OPTIONS) every N seconds (0 = off).
    pub keepalive_secs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SipConfig {
    /// Local SIP bind address, e.g. 0.0.0.0:5060.
    pub bind: SocketAddr,
    /// Inclusive RTP/UDPTL port range.
    pub rtp_port_min: u16,
    pub rtp_port_max: u16,
    pub nat: NatConfig,
    pub user_agent: String,
}

impl Default for SipConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:5060".parse().unwrap(),
            rtp_port_min: 40000,
            rtp_port_max: 40100,
            nat: NatConfig::default(),
            user_agent: concat!("MecoFax/", env!("CARGO_PKG_VERSION")).to_string(),
        }
    }
}

/// A phone number reachable through an account.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NumberConfig {
    /// The number as it appears in incoming To / Request-URI user part (e.g. "4930123456"
    /// or a FRITZ!Box internal number like "**620"). Matching ignores non-digits except '*'/'#',
    /// and also matches by suffix so national/international forms match.
    pub number: String,
    /// Optional caller-ID to use for outgoing calls with this number (From user /
    /// P-Preferred-Identity). None = account default.
    pub outgoing_caller_id: Option<String>,
    /// Optional prefix dialed before the destination when sending from this number
    /// (e.g. FRITZ!Box line selection codes).
    pub dial_prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AccountConfig {
    /// Stable id (application chosen).
    pub id: String,
    pub enabled: bool,
    pub display_name: Option<String>,
    /// Registrar/domain, "fritz.box", "sip.example.com:5070", or an IP.
    pub registrar: String,
    /// Optional outbound proxy (host[:port]).
    pub outbound_proxy: Option<String>,
    pub transport: Transport,
    /// SIP user (AOR user part).
    pub username: String,
    /// Auth user if different from `username`.
    pub auth_username: Option<String>,
    pub password: String,
    /// Domain for the AOR if different from the registrar host.
    pub domain: Option<String>,
    /// Register (true) or only use for outbound calls/accept unregistered incoming (false).
    pub register: bool,
    pub register_expires: u32,
    pub codecs: Vec<Codec>,
    pub t38: T38Mode,
    /// Numbers on this account. Empty = accept all incoming calls for the account.
    pub numbers: Vec<NumberConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RegistrationState {
    Disabled,
    Registering,
    Registered {
        expires_in_secs: u32,
    },
    Failed {
        reason: String,
        status_code: Option<u16>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AccountStatus {
    pub account_id: String,
    pub registration: RegistrationState,
    /// Public contact address as seen by the registrar (if known).
    pub contact: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Party {
    /// User part / number (may be empty if anonymous).
    pub number: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    #[error("busy")]
    Busy,
    #[error("no answer")]
    NoAnswer,
    #[error("rejected ({code} {reason})")]
    Rejected { code: u16, reason: String },
    #[error("unknown account")]
    UnknownAccount,
    #[error("account not registered")]
    NotRegistered,
    #[error("no compatible media")]
    NoMedia,
    #[error("network error: {0}")]
    Network(String),
    #[error("call ended")]
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialRequest {
    pub account_id: String,
    /// Destination number (digits, '+', '*', '#') or full SIP URI.
    pub destination: String,
    /// Which configured number of the account to send from (caller id / dial prefix).
    pub from_number: Option<String>,
    /// Ring timeout.
    pub timeout_secs: u32,
}

pub use rtp::{AudioStats, AudioStream};

/// UDPTL transport for an established T.38 session. `params` are the negotiated session
/// parameters for our sending side: `max_datagram`/`max_buffer` are the remote's limits.
#[derive(Debug)]
pub struct T38Channel {
    pub socket: Arc<tokio::net::UdpSocket>,
    pub remote: SocketAddr,
    pub params: T38Params,
}

#[derive(Debug)]
pub enum CallEvent {
    /// The remote switched the call to T.38 (we accepted its re-INVITE). Audio stops.
    /// Also delivered once after answering an INVITE that offered T.38 directly.
    SwitchedToT38,
    /// The remote switched a T.38 call back to audio (re-INVITE with audio; rare).
    /// `audio()` returns the new stream, `t38()` is None.
    SwitchedToAudio,
    /// The call ended (BYE / CANCEL / error).
    Ended { reason: String },
}

/// An established (or ringing incoming) call.
pub struct Call {
    pub(crate) c: ua::CallCore,
}

/// An incoming call that has not been answered yet.
pub struct IncomingCall {
    pub call: Call,
}

/// The SIP user agent.
#[derive(Clone)]
pub struct SipService {
    pub(crate) inner: Arc<ua::Inner>,
}
