//! SDP (RFC 4566) parsing/generation, the offer/answer pieces we need (RFC 3264) and the
//! T.38 media attributes (ITU-T T.38 Annex D, RFC 4612).

use crate::Codec;
use mecofax_t38::{ErrorCorrection, RateManagement, T38Params};
use std::fmt::{self, Write as _};
use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SdpError {
    #[error("malformed SDP line: {0}")]
    Malformed(String),
    #[error("SDP has no media")]
    NoMedia,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: Option<String>,
}

impl Attribute {
    pub fn flag(name: &str) -> Self {
        Self {
            name: name.into(),
            value: None,
        }
    }
    pub fn new(name: &str, value: impl fmt::Display) -> Self {
        Self {
            name: name.into(),
            value: Some(value.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub username: String,
    /// Kept as text: real-world devices send non-numeric ids.
    pub session_id: String,
    pub session_version: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    /// "audio", "image", ...
    pub kind: String,
    pub port: u16,
    pub proto: String,
    pub formats: Vec<String>,
    pub connection: Option<IpAddr>,
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDescription {
    pub origin: Origin,
    pub session_name: String,
    pub connection: Option<IpAddr>,
    pub attributes: Vec<Attribute>,
    pub media: Vec<Media>,
}

fn parse_conn(v: &str) -> Option<IpAddr> {
    // "IN IP4 192.0.2.1" (multicast "/ttl" suffixes are stripped)
    let mut it = v.split_whitespace();
    let _net = it.next()?;
    let _ty = it.next()?;
    let addr = it.next()?.split('/').next()?;
    addr.parse().ok()
}

fn parse_attr(v: &str) -> Attribute {
    match v.split_once(':') {
        Some((n, val)) => Attribute {
            name: n.trim().to_string(),
            value: Some(val.trim().to_string()),
        },
        None => Attribute {
            name: v.trim().to_string(),
            value: None,
        },
    }
}

impl SessionDescription {
    pub fn parse(text: &str) -> Result<SessionDescription, SdpError> {
        let mut sdp = SessionDescription {
            origin: Origin {
                username: "-".into(),
                session_id: "0".into(),
                session_version: "0".into(),
                address: "0.0.0.0".into(),
            },
            session_name: "-".into(),
            connection: None,
            attributes: Vec::new(),
            media: Vec::new(),
        };
        for line in text.lines() {
            let line = line.trim_end_matches('\r').trim();
            if line.is_empty() {
                continue;
            }
            let Some((t, v)) = line.split_once('=') else {
                return Err(SdpError::Malformed(line.into()));
            };
            let in_media = !sdp.media.is_empty();
            match t {
                "o" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    if f.len() >= 6 {
                        sdp.origin = Origin {
                            username: f[0].into(),
                            session_id: f[1].into(),
                            session_version: f[2].into(),
                            address: f[5].into(),
                        };
                    }
                }
                "s" => sdp.session_name = v.to_string(),
                "c" => {
                    let c = parse_conn(v);
                    if in_media {
                        sdp.media.last_mut().expect("media").connection = c;
                    } else {
                        sdp.connection = c;
                    }
                }
                "m" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    if f.len() < 3 {
                        return Err(SdpError::Malformed(line.into()));
                    }
                    let port = f[1]
                        .split('/')
                        .next()
                        .and_then(|p| p.parse().ok())
                        .ok_or_else(|| SdpError::Malformed(line.into()))?;
                    sdp.media.push(Media {
                        kind: f[0].to_string(),
                        port,
                        proto: f[2].to_string(),
                        formats: f[3..].iter().map(|s| s.to_string()).collect(),
                        connection: None,
                        attributes: Vec::new(),
                    });
                }
                "a" => {
                    let a = parse_attr(v);
                    if in_media {
                        sdp.media.last_mut().expect("media").attributes.push(a);
                    } else {
                        sdp.attributes.push(a);
                    }
                }
                _ => {} // v, t, b, i, u, e, p, z, k, r: not needed
            }
        }
        Ok(sdp)
    }

    /// The connection address of a media section (media-level c= or session-level).
    pub fn media_addr(&self, m: &Media) -> Option<IpAddr> {
        m.connection.or(self.connection)
    }

    /// The first usable (port != 0) audio stream.
    pub fn audio(&self) -> Option<&Media> {
        self.media.iter().find(|m| m.is_audio() && m.port != 0)
    }

    /// The first usable T.38 stream.
    pub fn t38(&self) -> Option<&Media> {
        self.media.iter().find(|m| m.is_t38() && m.port != 0)
    }
}

impl fmt::Display for SessionDescription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ipv = |a: &IpAddr| if a.is_ipv4() { "IP4" } else { "IP6" };
        let o = &self.origin;
        let oip: Option<IpAddr> = o.address.parse().ok();
        write!(f, "v=0\r\n")?;
        write!(
            f,
            "o={} {} {} IN {} {}\r\n",
            o.username,
            o.session_id,
            o.session_version,
            oip.as_ref().map_or("IP4", ipv),
            o.address
        )?;
        write!(
            f,
            "s={}\r\n",
            if self.session_name.is_empty() {
                "-"
            } else {
                &self.session_name
            }
        )?;
        if let Some(c) = &self.connection {
            write!(f, "c=IN {} {}\r\n", ipv(c), c)?;
        }
        write!(f, "t=0 0\r\n")?;
        for a in &self.attributes {
            write_attr(f, a)?;
        }
        for m in &self.media {
            write!(f, "m={} {} {}", m.kind, m.port, m.proto)?;
            for fmt_ in &m.formats {
                write!(f, " {fmt_}")?;
            }
            write!(f, "\r\n")?;
            if let Some(c) = &m.connection {
                write!(f, "c=IN {} {}\r\n", ipv(c), c)?;
            }
            for a in &m.attributes {
                write_attr(f, a)?;
            }
        }
        Ok(())
    }
}

fn write_attr(f: &mut fmt::Formatter<'_>, a: &Attribute) -> fmt::Result {
    match &a.value {
        Some(v) => write!(f, "a={}:{}\r\n", a.name, v),
        None => write!(f, "a={}\r\n", a.name),
    }
}

impl Media {
    pub fn is_audio(&self) -> bool {
        self.kind.eq_ignore_ascii_case("audio")
            && self.proto.to_ascii_uppercase().starts_with("RTP/")
    }
    pub fn is_t38(&self) -> bool {
        self.kind.eq_ignore_ascii_case("image")
            && self.proto.eq_ignore_ascii_case("udptl")
            && self.formats.iter().any(|f| f.eq_ignore_ascii_case("t38"))
    }
    /// Attribute lookup (case-insensitive). `Some(None)` = flag present without value.
    pub fn attr(&self, name: &str) -> Option<Option<&str>> {
        self.attributes
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
            .map(|a| a.value.as_deref())
    }
    /// Direction attribute (sendrecv if absent).
    pub fn direction(&self) -> &'static str {
        for d in ["sendonly", "recvonly", "inactive", "sendrecv"] {
            if self.attr(d).is_some() {
                return d;
            }
        }
        "sendrecv"
    }
    /// Codecs offered in this audio section, in the offer's order.
    pub fn codecs(&self) -> Vec<Codec> {
        let mut out = Vec::new();
        for f in &self.formats {
            let Ok(pt) = f.parse::<u8>() else { continue };
            let by_map = self.attributes.iter().find_map(|a| {
                if !a.name.eq_ignore_ascii_case("rtpmap") {
                    return None;
                }
                let v = a.value.as_deref()?;
                let (p, enc) = v.split_once(' ')?;
                if p.trim().parse::<u8>().ok()? != pt {
                    return None;
                }
                let name = enc.split('/').next()?.trim();
                if name.eq_ignore_ascii_case("PCMA") {
                    Some(Some(Codec::Pcma))
                } else if name.eq_ignore_ascii_case("PCMU") {
                    Some(Some(Codec::Pcmu))
                } else {
                    Some(None)
                }
            });
            let c = match by_map {
                Some(c) => c,
                None => Codec::from_payload_type(pt),
            };
            if let Some(c) = c
                && !out.contains(&c)
            {
                out.push(c);
            }
        }
        out
    }
    /// The payload type number the remote uses for a codec.
    pub fn payload_type_of(&self, c: Codec) -> Option<u8> {
        self.formats
            .iter()
            .filter_map(|f| f.parse::<u8>().ok())
            .find(|&pt| {
                let mapped = self.attributes.iter().any(|a| {
                    a.name.eq_ignore_ascii_case("rtpmap")
                        && a.value.as_deref().is_some_and(|v| {
                            v.split_once(' ').is_some_and(|(p, e)| {
                                p.trim().parse::<u8>().ok() == Some(pt)
                                    && e.split('/').next().is_some_and(|n| {
                                        n.trim().eq_ignore_ascii_case(c.encoding_name())
                                    })
                            })
                        })
                });
                mapped || Codec::from_payload_type(pt) == Some(c)
            })
    }
}

/// Choose the codec for an answer: the intersection of offer and allowed codecs, PCMA
/// preferred over PCMU.
pub fn choose_codec(offer: &Media, allowed: &[Codec]) -> Option<Codec> {
    let offered = offer.codecs();
    [Codec::Pcma, Codec::Pcmu]
        .into_iter()
        .find(|c| allowed.contains(c) && offered.contains(c))
}

/// Our origin line state for a session.
#[derive(Debug, Clone)]
pub struct OriginState {
    pub session_id: u64,
    pub version: u64,
    pub address: IpAddr,
}

impl OriginState {
    pub fn new(address: IpAddr) -> Self {
        let id = (rand::random::<u32>() as u64) + 1_000_000;
        Self {
            session_id: id,
            version: id,
            address,
        }
    }
    pub fn origin(&self) -> Origin {
        Origin {
            username: "MecoFax".into(),
            session_id: self.session_id.to_string(),
            session_version: self.version.to_string(),
            address: self.address.to_string(),
        }
    }
    /// Increment the version (the session changed).
    pub fn bump(&mut self) {
        self.version += 1;
    }
}

fn session(o: &OriginState, ip: IpAddr, media: Vec<Media>) -> SessionDescription {
    SessionDescription {
        origin: o.origin(),
        session_name: "MecoFax".into(),
        connection: Some(ip),
        attributes: Vec::new(),
        media,
    }
}

/// An audio media section with the given codecs (order = preference).
pub fn audio_media(port: u16, codecs: &[Codec], telephone_event: bool) -> Media {
    let mut formats: Vec<String> = codecs
        .iter()
        .map(|c| c.payload_type().to_string())
        .collect();
    let mut attributes: Vec<Attribute> = codecs
        .iter()
        .map(|c| {
            Attribute::new(
                "rtpmap",
                format!("{} {}/8000", c.payload_type(), c.encoding_name()),
            )
        })
        .collect();
    if telephone_event {
        formats.push("101".into());
        attributes.push(Attribute::new("rtpmap", "101 telephone-event/8000"));
        attributes.push(Attribute::new("fmtp", "101 0-15"));
    }
    attributes.push(Attribute::new("ptime", 20));
    attributes.push(Attribute::flag("sendrecv"));
    Media {
        kind: "audio".into(),
        port,
        proto: "RTP/AVP".into(),
        formats,
        connection: None,
        attributes,
    }
}

/// An audio SDP (offer or answer).
pub fn audio_sdp(o: &OriginState, ip: IpAddr, port: u16, codecs: &[Codec]) -> SessionDescription {
    session(o, ip, vec![audio_media(port, codecs, false)])
}

/// T.38 media section with our parameters.
pub fn t38_media(port: u16, p: &T38Params) -> Media {
    let mut a = vec![
        Attribute::new("T38FaxVersion", p.version),
        Attribute::new("T38MaxBitRate", p.max_bit_rate),
    ];
    if p.fill_bit_removal {
        a.push(Attribute::flag("T38FaxFillBitRemoval"));
    }
    a.push(Attribute::new(
        "T38FaxRateManagement",
        match p.rate_management {
            RateManagement::TransferredTcf => "transferredTCF",
            RateManagement::LocalTcf => "localTCF",
        },
    ));
    a.push(Attribute::new("T38FaxMaxBuffer", p.max_buffer));
    a.push(Attribute::new("T38FaxMaxDatagram", p.max_datagram));
    a.push(Attribute::new(
        "T38FaxUdpEC",
        match p.error_correction {
            ErrorCorrection::None => "t38UDPNoEC",
            ErrorCorrection::Redundancy(_) => "t38UDPRedundancy",
            ErrorCorrection::Fec { .. } => "t38UDPFEC",
        },
    ));
    Media {
        kind: "image".into(),
        port,
        proto: "udptl".into(),
        formats: vec!["t38".into()],
        connection: None,
        attributes: a,
    }
}

pub fn t38_sdp(o: &OriginState, ip: IpAddr, port: u16, p: &T38Params) -> SessionDescription {
    session(o, ip, vec![t38_media(port, p)])
}

/// Redundancy depth / FEC parameters we use when sending.
pub const OUR_REDUNDANCY: u8 = 3;
/// Largest UDPTL datagram we accept (we advertise this).
pub const OUR_MAX_DATAGRAM: u32 = 400;
/// Our receive buffer (advertised).
pub const OUR_MAX_BUFFER: u32 = 2000;
/// Highest T.38 version we offer or accept in an answer.
///
/// Version 3 is used exclusively when negotiating V.34 (Super G3, `T38MaxBitRate > 14400`)
/// with a version-3 peer. For non-V.34 sessions (`version < 3` or `T38MaxBitRate <= 14400`),
/// we negotiate version 0 so that deployed gear such as AVM FRITZ!Box (which advertises
/// version 1 or 3 at <= 14400 bit/s while encoding the 1998 v0 IFP layout) interoperates
/// without IFP field-type ambiguity.
pub const OUR_MAX_T38_VERSION: u8 = 3;

fn flag_value(v: Option<&str>) -> bool {
    match v {
        None => true,
        Some(v) => !matches!(v.trim(), "0" | "false" | "FALSE" | "False"),
    }
}

/// The parameters a T.38 media section declares.
pub fn parse_t38(m: &Media) -> T38Params {
    let num = |n: &str| {
        m.attr(n)
            .flatten()
            .and_then(|v| v.trim().parse::<u32>().ok())
    };
    let d = T38Params::default();
    // A peer may list several T38FaxUdpEC lines (a FRITZ!Box offers redundancy and FEC).
    // Prefer FEC, then redundancy, as Asterisk/spandsp do: that combination is verified
    // against a FRITZ!Box, our redundancy stream was not accepted by it.
    let ecs: Vec<String> = m
        .attributes
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case("T38FaxUdpEC"))
        .filter_map(|a| a.value.as_deref())
        .map(|v| v.trim().to_ascii_lowercase())
        .collect();
    let ec = if ecs.iter().any(|v| v == "t38udpfec") {
        ErrorCorrection::Fec {
            span: 3,
            entries: 3,
        }
    } else if !ecs.is_empty() && ecs.iter().all(|v| v == "t38udpnoec") {
        ErrorCorrection::None
    } else {
        ErrorCorrection::Redundancy(OUR_REDUNDANCY)
    };
    let rm = match m.attr("T38FaxRateManagement").flatten() {
        Some(v) if v.trim().eq_ignore_ascii_case("localTCF") => RateManagement::LocalTcf,
        _ => RateManagement::TransferredTcf,
    };
    T38Params {
        version: num("T38FaxVersion").unwrap_or(0).min(255) as u8,
        max_bit_rate: num("T38MaxBitRate")
            .or_else(|| num("T38FaxMaxRate"))
            .unwrap_or(14400),
        rate_management: rm,
        max_buffer: num("T38FaxMaxBuffer").unwrap_or(d.max_buffer),
        max_datagram: num("T38FaxMaxDatagram")
            .or_else(|| num("T38FaxMaxIFP"))
            .unwrap_or(d.max_datagram),
        error_correction: ec,
        fill_bit_removal: m.attr("T38FaxFillBitRemoval").is_some_and(flag_value),
    }
}

/// Our T.38 offer parameters for a given maximum bit rate (2400..=33600).
/// Offers version 3 when `max_bit_rate > 14400` (V.34 Super G3), and version 0 otherwise.
pub fn t38_offer_params_for(max_bit_rate: u32) -> T38Params {
    let max_bit_rate = max_bit_rate.clamp(2400, 33600);
    let version = if max_bit_rate > 14400 {
        OUR_MAX_T38_VERSION
    } else {
        0
    };
    T38Params {
        version,
        max_bit_rate,
        rate_management: RateManagement::TransferredTcf,
        max_buffer: OUR_MAX_BUFFER,
        max_datagram: OUR_MAX_DATAGRAM,
        error_correction: ErrorCorrection::Redundancy(OUR_REDUNDANCY),
        fill_bit_removal: false,
    }
}

/// Our default T.38 offer parameters (version 3, up to 33,600 bit/s).
pub fn t38_offer_params() -> T38Params {
    t38_offer_params_for(33600)
}

/// Answer a remote T.38 offer with a local maximum bit-rate cap. Returns (parameters to put
/// into our answer SDP, parameters for the session = what the front-end uses for sending).
pub fn t38_answer_for(remote: &T38Params, local_max_bit_rate: u32) -> (T38Params, T38Params) {
    let v34 = remote.version >= 3 && remote.max_bit_rate > 14400 && local_max_bit_rate > 14400;
    let version = if v34 {
        remote.version.min(OUR_MAX_T38_VERSION)
    } else {
        0
    };
    let cap = if v34 {
        local_max_bit_rate.clamp(2400, 33600)
    } else {
        local_max_bit_rate.clamp(2400, 14400)
    };
    let max_bit_rate = remote.max_bit_rate.clamp(2400, cap);
    let ours = T38Params {
        version,
        max_bit_rate,
        rate_management: remote.rate_management,
        max_buffer: OUR_MAX_BUFFER,
        max_datagram: OUR_MAX_DATAGRAM,
        error_correction: remote.error_correction,
        fill_bit_removal: false,
    };
    let session = session_params(&ours, remote);
    (ours, session)
}

/// Answer a remote T.38 offer. Returns (parameters to put into our answer SDP,
/// parameters for the session = what the front-end uses for sending).
pub fn t38_answer(remote: &T38Params) -> (T38Params, T38Params) {
    t38_answer_for(remote, 33600)
}

/// Session parameters from our side's and the remote side's declarations.
pub fn session_params(ours: &T38Params, remote: &T38Params) -> T38Params {
    let v34 = ours.version >= 3
        && remote.version >= 3
        && ours.max_bit_rate > 14400
        && remote.max_bit_rate > 14400;
    let version = if v34 {
        ours.version.min(remote.version).min(3)
    } else {
        0
    };
    T38Params {
        version,
        max_bit_rate: ours.max_bit_rate.min(remote.max_bit_rate),
        rate_management: remote.rate_management,
        // for sending we must respect what the remote accepts
        max_buffer: remote.max_buffer,
        max_datagram: remote.max_datagram.max(32),
        error_correction: match remote.error_correction {
            ErrorCorrection::None => ErrorCorrection::None,
            ErrorCorrection::Redundancy(_) => ErrorCorrection::Redundancy(OUR_REDUNDANCY),
            ErrorCorrection::Fec { span, entries } => ErrorCorrection::Fec { span, entries },
        },
        fill_bit_removal: false,
    }
}

/// A rejected (port 0) copy of a media section, for answers.
pub fn rejected(m: &Media) -> Media {
    Media {
        kind: m.kind.clone(),
        port: 0,
        proto: m.proto.clone(),
        formats: m.formats.clone(),
        connection: None,
        attributes: Vec::new(),
    }
}

/// Render to the wire format.
pub fn render(s: &SessionDescription) -> Vec<u8> {
    let mut out = String::new();
    let _ = write!(out, "{s}");
    out.into_bytes()
}
