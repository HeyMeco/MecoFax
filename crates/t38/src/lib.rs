//! T.38 (fax over IP) for MecoFax: IFP packet coding (ASN.1 PER, T.38 versions 0–3),
//! UDPTL framing with redundancy / parity FEC, and [`T38FrontEnd`] — a sans-IO front-end
//! that executes `mecofax_t30::Command`s as IFP packets and turns received IFP packets into
//! `mecofax_t30::Event`s. Socket I/O is done by the caller.
#![forbid(unsafe_code)]

mod frontend;
pub mod ifp;
pub mod udptl;

pub use frontend::{FrontEndConfig, T38FrontEnd, training_ms};

/// TCF handling negotiated in SDP (`T38FaxRateManagement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RateManagement {
    /// TCF is transferred as data (`transferredTCF`) — required for UDP.
    #[default]
    TransferredTcf,
    /// TCF generated/checked locally by gateways (`localTCF`).
    LocalTcf,
}

/// UDPTL error correction (`T38FaxUdpEC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCorrection {
    None,
    /// Send this many redundant previous IFP packets in each UDPTL packet.
    Redundancy(u8),
    /// Parity FEC (span, entries).
    Fec {
        span: u8,
        entries: u8,
    },
}

/// Negotiated T.38 parameters (from SDP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct T38Params {
    pub version: u8,
    pub max_bit_rate: u32,
    pub rate_management: RateManagement,
    pub max_buffer: u32,
    pub max_datagram: u32,
    pub error_correction: ErrorCorrection,
    pub fill_bit_removal: bool,
}

impl Default for T38Params {
    fn default() -> Self {
        Self {
            version: 0,
            max_bit_rate: 14400,
            rate_management: RateManagement::TransferredTcf,
            max_buffer: 2000,
            max_datagram: 400,
            error_correction: ErrorCorrection::Redundancy(3),
            fill_bit_removal: false,
        }
    }
}
