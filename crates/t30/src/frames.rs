//! T.30 frame (HDLC address/control/FCF/FIF) encoding and decoding.
//!
//! # Bit order
//! All octets in this module are given **as transmitted, LSB first**: bit 0 of an octet is
//! the first bit on the line. This is the natural order of an HDLC bit stream built with
//! [`mecofax_dsp::bits`], and the order used inside T.38 IFP HDLC data fields. In this
//! representation the address is `0xFF`, the control field is `0x03` (non-final) or
//! `0x13` (final), and e.g. the FCF of DIS (`0000 0001` in T.30 notation, first transmitted
//! bit written first) is `0x80`.
//!
//! The frames handled here never contain the FCS; the front-end appends/strips it.
//!
//! # X bit
//! T.30 §5.3.6.1: the first FCF bit ("X") is set to 1 by the station that received a valid
//! DIS (normally the *calling* station, i.e. the document sender) and 0 by the station that
//! sent it. Frames of the initial identification group (DIS/CSI/NSF), of the polling group
//! (DTC/CIG/NSC...) and the ECM data frames FCD/RCP have a fixed first bit and no X bit.
//!
//! # FIF bit numbering
//! DIS/DTC/DCS bits are numbered as in T.30 Table 2: bit 1 is the first transmitted bit of
//! FIF octet 1, i.e. `fif[0] & 0x01`; bit 9 is `fif[1] & 0x01`, and so on.

use std::fmt;

use mecofax_dsp::Modulation;
use mecofax_t4::{Compression, Resolution, WIDTH_A3, WIDTH_A4, WIDTH_B4};

/// HDLC address field (all ones).
pub const ADDRESS: u8 = 0xFF;
/// Control field of a non-final frame (`1100 0000`).
pub const CONTROL: u8 = 0x03;
/// Control field of the final frame of a command/response (`1100 1000`).
pub const CONTROL_FINAL: u8 = 0x13;
/// X bit position in the FCF octet.
pub const X_BIT: u8 = 0x01;

/// Length of the CSI/TSI/CIG identifier FIF.
pub const ID_LEN: usize = 20;

/// Facsimile control field values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fcf {
    // Initial identification (from the called terminal); no X bit.
    Dis,
    Csi,
    Nsf,
    // Command to send (polling); no X bit.
    Dtc,
    Cig,
    Nsc,
    Pwd,
    Sep,
    Psa,
    Cia,
    Isp,
    // Command to receive.
    Dcs,
    Tsi,
    Nss,
    Sub,
    Sid,
    Tsa,
    Ira,
    /// ECM: continue to correct.
    Ctc,
    // Pre-message responses.
    Cfr,
    Ftt,
    Csa,
    /// ECM: response to CTC.
    Ctr,
    // Post-message commands.
    Eom,
    Mps,
    Eop,
    PriEom,
    PriMps,
    PriEop,
    /// ECM partial page signal.
    Pps,
    /// ECM end of retransmission.
    Eor,
    /// ECM receive ready (poll after RNR).
    Rr,
    // Post-message responses.
    Mcf,
    Rtp,
    Rtn,
    Pip,
    Pin,
    /// ECM partial page request.
    Ppr,
    /// ECM receive not ready.
    Rnr,
    /// ECM response to EOR.
    Err,
    // Other line control.
    Dcn,
    Crp,
    Fnv,
    // ECM image data frames (sent with the fast modem); no X bit.
    Fcd,
    Rcp,
    /// Unrecognised FCF octet (as received, X bit included).
    Unknown(u8),
}

/// (fcf, code, has_x)
const FCF_TABLE: &[(Fcf, u8, bool)] = &[
    (Fcf::Dis, 0x80, false),
    (Fcf::Csi, 0x40, false),
    (Fcf::Nsf, 0x20, false),
    (Fcf::Dtc, 0x81, false),
    (Fcf::Cig, 0x41, false),
    (Fcf::Nsc, 0x21, false),
    (Fcf::Pwd, 0xC1, false),
    (Fcf::Sep, 0xA1, false),
    (Fcf::Psa, 0x61, false),
    (Fcf::Cia, 0xE1, false),
    (Fcf::Isp, 0x11, false),
    (Fcf::Fcd, 0x06, false),
    (Fcf::Rcp, 0x86, false),
    (Fcf::Dcs, 0x82, true),
    (Fcf::Tsi, 0x42, true),
    (Fcf::Nss, 0x22, true),
    (Fcf::Sub, 0xC2, true),
    (Fcf::Sid, 0xA2, true),
    (Fcf::Tsa, 0x62, true),
    (Fcf::Ira, 0xE2, true),
    (Fcf::Ctc, 0x12, true),
    (Fcf::Cfr, 0x84, true),
    (Fcf::Ftt, 0x44, true),
    (Fcf::Csa, 0x24, true),
    (Fcf::Ctr, 0xC4, true),
    (Fcf::Eom, 0x8E, true),
    (Fcf::Mps, 0x4E, true),
    (Fcf::Eop, 0x2E, true),
    (Fcf::PriEom, 0x9E, true),
    (Fcf::PriMps, 0x5E, true),
    (Fcf::PriEop, 0x3E, true),
    (Fcf::Pps, 0xBE, true),
    (Fcf::Eor, 0xCE, true),
    (Fcf::Rr, 0x6E, true),
    (Fcf::Mcf, 0x8C, true),
    (Fcf::Rtp, 0xCC, true),
    (Fcf::Rtn, 0x4C, true),
    (Fcf::Pip, 0xAC, true),
    (Fcf::Pin, 0x2C, true),
    (Fcf::Ppr, 0xBC, true),
    (Fcf::Rnr, 0xEC, true),
    (Fcf::Err, 0x1C, true),
    (Fcf::Dcn, 0xFA, true),
    (Fcf::Crp, 0x1A, true),
    (Fcf::Fnv, 0xCA, true),
];

impl Fcf {
    /// FCF octet without the X bit.
    pub fn code(self) -> u8 {
        if let Fcf::Unknown(b) = self {
            return b;
        }
        FCF_TABLE.iter().find(|e| e.0 == self).map(|e| e.1).unwrap_or(0)
    }

    /// Whether the first bit of this FCF is the X bit.
    pub fn has_x(self) -> bool {
        FCF_TABLE.iter().find(|e| e.0 == self).map(|e| e.2).unwrap_or(false)
    }

    /// FCF octet to transmit, with the X bit applied where the FCF has one.
    pub fn to_byte(self, x: bool) -> u8 {
        let c = self.code();
        if x && self.has_x() { c | X_BIT } else { c }
    }

    /// Decode an FCF octet. Returns the FCF and the X bit (false for FCFs without X).
    pub fn from_byte(b: u8) -> (Fcf, bool) {
        if let Some(e) = FCF_TABLE.iter().find(|e| !e.2 && e.1 == b) {
            return (e.0, false);
        }
        if let Some(e) = FCF_TABLE.iter().find(|e| e.2 && e.1 == b & !X_BIT) {
            return (e.0, b & X_BIT != 0);
        }
        (Fcf::Unknown(b), false)
    }

    /// Short mnemonic ("DIS", "MCF", ...).
    pub fn name(self) -> &'static str {
        match self {
            Fcf::Dis => "DIS",
            Fcf::Csi => "CSI",
            Fcf::Nsf => "NSF",
            Fcf::Dtc => "DTC",
            Fcf::Cig => "CIG",
            Fcf::Nsc => "NSC",
            Fcf::Pwd => "PWD",
            Fcf::Sep => "SEP",
            Fcf::Psa => "PSA",
            Fcf::Cia => "CIA",
            Fcf::Isp => "ISP",
            Fcf::Dcs => "DCS",
            Fcf::Tsi => "TSI",
            Fcf::Nss => "NSS",
            Fcf::Sub => "SUB",
            Fcf::Sid => "SID",
            Fcf::Tsa => "TSA",
            Fcf::Ira => "IRA",
            Fcf::Ctc => "CTC",
            Fcf::Cfr => "CFR",
            Fcf::Ftt => "FTT",
            Fcf::Csa => "CSA",
            Fcf::Ctr => "CTR",
            Fcf::Eom => "EOM",
            Fcf::Mps => "MPS",
            Fcf::Eop => "EOP",
            Fcf::PriEom => "PRI-EOM",
            Fcf::PriMps => "PRI-MPS",
            Fcf::PriEop => "PRI-EOP",
            Fcf::Pps => "PPS",
            Fcf::Eor => "EOR",
            Fcf::Rr => "RR",
            Fcf::Mcf => "MCF",
            Fcf::Rtp => "RTP",
            Fcf::Rtn => "RTN",
            Fcf::Pip => "PIP",
            Fcf::Pin => "PIN",
            Fcf::Ppr => "PPR",
            Fcf::Rnr => "RNR",
            Fcf::Err => "ERR",
            Fcf::Dcn => "DCN",
            Fcf::Crp => "CRP",
            Fcf::Fnv => "FNV",
            Fcf::Fcd => "FCD",
            Fcf::Rcp => "RCP",
            Fcf::Unknown(_) => "???",
        }
    }
}

/// Errors when parsing a frame.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("frame too short ({0} octets)")]
    TooShort(usize),
    #[error("bad address field 0x{0:02x}")]
    BadAddress(u8),
    #[error("bad control field 0x{0:02x}")]
    BadControl(u8),
    #[error("malformed {0} information field")]
    BadFif(&'static str),
}

/// A T.30 HDLC frame without FCS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub fcf: Fcf,
    /// X bit (only meaningful when `fcf.has_x()`).
    pub x: bool,
    /// Final frame of the command/response (control field 0x13).
    pub last: bool,
    /// Facsimile information field.
    pub fif: Vec<u8>,
}

impl Frame {
    pub fn new(fcf: Fcf, x: bool, last: bool, fif: Vec<u8>) -> Self {
        Self { fcf, x, last, fif }
    }

    /// A final frame without FIF (e.g. MCF, DCN).
    pub fn simple(fcf: Fcf, x: bool) -> Self {
        Self::new(fcf, x, true, Vec::new())
    }

    /// Serialise (address, control, FCF, FIF).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(3 + self.fif.len());
        v.push(ADDRESS);
        v.push(if self.last { CONTROL_FINAL } else { CONTROL });
        v.push(self.fcf.to_byte(self.x));
        v.extend_from_slice(&self.fif);
        v
    }

    /// Parse a frame (without FCS). Accepts any control field whose low bits are `11`
    /// (the P/F bit gives `last`).
    pub fn parse(data: &[u8]) -> Result<Frame, FrameError> {
        if data.len() < 3 {
            return Err(FrameError::TooShort(data.len()));
        }
        if data[0] != ADDRESS {
            return Err(FrameError::BadAddress(data[0]));
        }
        if data[1] & 0xEF != CONTROL {
            return Err(FrameError::BadControl(data[1]));
        }
        let (fcf, x) = Fcf::from_byte(data[2]);
        Ok(Frame { fcf, x, last: data[1] & 0x10 != 0, fif: data[3..].to_vec() })
    }
}

impl fmt::Display for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.fcf.name())?;
        match self.fcf {
            Fcf::Unknown(b) => write!(f, "(0x{b:02x})")?,
            Fcf::Csi | Fcf::Tsi | Fcf::Cig => write!(f, " \"{}\"", decode_id(&self.fif))?,
            Fcf::Dis | Fcf::Dtc => write!(f, " {}", Dis::from_fif(&self.fif))?,
            Fcf::Dcs => match Dcs::from_fif(&self.fif) {
                Ok(d) => write!(f, " {d}")?,
                Err(e) => write!(f, " <{e}>")?,
            },
            Fcf::Pps => match Pps::from_fif(&self.fif) {
                Ok(p) => write!(f, "-{p}")?,
                Err(e) => write!(f, " <{e}>")?,
            },
            Fcf::Eor => match self.fif.first() {
                Some(&b) => write!(f, "-{}", post_name(b))?,
                None => write!(f, " <no FIF>")?,
            },
            Fcf::Ppr => {
                let n = ppr_frames(&self.fif).len();
                write!(f, " ({n} frames)")?
            }
            Fcf::Ctc => match ctc_modulation(&self.fif) {
                Some(m) => write!(f, " {}", modulation_name(m))?,
                None => write!(f, " <bad>")?,
            },
            Fcf::Fcd => {
                let n = self.fif.first().copied().unwrap_or(0);
                write!(f, " #{n} ({} octets)", self.fif.len().saturating_sub(1))?
            }
            _ => {
                if !self.fif.is_empty() {
                    write!(f, " [{} octets]", self.fif.len())?
                }
            }
        }
        if self.fcf.has_x() && self.x {
            write!(f, " (X)")?;
        }
        Ok(())
    }
}

/// Human readable description of raw frame bytes (for logs).
pub fn describe(data: &[u8]) -> String {
    match Frame::parse(data) {
        Ok(f) => f.to_string(),
        Err(e) => format!("<{e}: {data:02x?}>"),
    }
}

/// Human readable modulation name.
pub fn modulation_name(m: Modulation) -> &'static str {
    match m {
        Modulation::V21 => "V.21 300",
        Modulation::V27ter2400 => "V.27ter 2400",
        Modulation::V27ter4800 => "V.27ter 4800",
        Modulation::V29_7200 => "V.29 7200",
        Modulation::V29_9600 => "V.29 9600",
        Modulation::V17_7200 => "V.17 7200",
        Modulation::V17_9600 => "V.17 9600",
        Modulation::V17_12000 => "V.17 12000",
        Modulation::V17_14400 => "V.17 14400",
        Modulation::V34_2400 => "V.34 2400",
        Modulation::V34_4800 => "V.34 4800",
        Modulation::V34_7200 => "V.34 7200",
        Modulation::V34_9600 => "V.34 9600",
        Modulation::V34_12000 => "V.34 12000",
        Modulation::V34_14400 => "V.34 14400",
        Modulation::V34_16800 => "V.34 16800",
        Modulation::V34_19200 => "V.34 19200",
        Modulation::V34_21600 => "V.34 21600",
        Modulation::V34_24000 => "V.34 24000",
        Modulation::V34_26400 => "V.34 26400",
        Modulation::V34_28800 => "V.34 28800",
        Modulation::V34_31200 => "V.34 31200",
        Modulation::V34_33600 => "V.34 33600",
    }
}

// ---------------------------------------------------------------------------------------
// Identifiers (CSI/TSI/CIG)

/// Encode a station identifier: max 20 characters, transmitted last character first,
/// padded with spaces (T.30 §5.3.6.2.4).
pub fn encode_id(id: &str) -> Vec<u8> {
    let chars: Vec<u8> = id
        .chars()
        .map(|c| if c.is_ascii() && !c.is_ascii_control() { c as u8 } else { b' ' })
        .take(ID_LEN)
        .collect();
    let mut v: Vec<u8> = chars.into_iter().rev().collect();
    v.resize(ID_LEN, b' ');
    v
}

/// Decode a station identifier FIF (any length), trimming the padding.
pub fn decode_id(fif: &[u8]) -> String {
    let s: String = fif
        .iter()
        .rev()
        .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '?' })
        .collect();
    s.trim().to_string()
}

// ---------------------------------------------------------------------------------------
// FIF bit helpers

/// Read DIS/DTC/DCS bit `n` (1-based, T.30 numbering).
pub fn get_bit(fif: &[u8], n: usize) -> bool {
    debug_assert!(n >= 1);
    let i = (n - 1) / 8;
    i < fif.len() && fif[i] & (1 << ((n - 1) % 8)) != 0
}

/// Set or clear DIS/DTC/DCS bit `n` (1-based), growing the FIF as needed.
pub fn set_bit(fif: &mut Vec<u8>, n: usize, v: bool) {
    debug_assert!(n >= 1);
    let i = (n - 1) / 8;
    if fif.len() <= i {
        fif.resize(i + 1, 0);
    }
    let m = 1 << ((n - 1) % 8);
    if v {
        fif[i] |= m;
    } else {
        fif[i] &= !m;
    }
}

/// Number of valid FIF octets of a DIS/DTC/DCS following the extend-field chain (bits
/// 24, 32, 40, ...). At least 3 (or the FIF length if shorter).
pub fn valid_len(fif: &[u8]) -> usize {
    let mut n = 3.min(fif.len());
    while n >= 3 && n < fif.len() && get_bit(fif, n * 8) {
        n += 1;
    }
    n
}

/// Truncate a DIS/DCS FIF after the last octet with a set bit (minimum 3 octets) and set
/// the extend bits of all octets but the last.
fn finish_fif(mut fif: Vec<u8>) -> Vec<u8> {
    if fif.len() < 3 {
        fif.resize(3, 0);
    }
    // Clear any extend bits we may have set, then find the length.
    for k in 3..=fif.len() {
        set_bit(&mut fif, k * 8, false);
    }
    let mut len = fif.len();
    while len > 3 && fif[len - 1] == 0 {
        len -= 1;
    }
    fif.truncate(len);
    for k in 3..len {
        set_bit(&mut fif, k * 8, true);
    }
    fif
}

/// Valid-bit view on a FIF: bits beyond the extend chain read as 0.
struct Bits<'a>(&'a [u8]);
impl Bits<'_> {
    fn new(fif: &[u8]) -> Bits<'_> {
        Bits(&fif[..valid_len(fif)])
    }
    fn b(&self, n: usize) -> bool {
        get_bit(self.0, n)
    }
}

// ---------------------------------------------------------------------------------------
// DIS / DTC

/// Recording width capability (DIS bits 17-18).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WidthCaps {
    /// 215 mm (1728 pels) only.
    #[default]
    A4,
    /// 215 and 255 mm.
    A4B4,
    /// 215, 255 and 303 mm.
    A4B4A3,
}

/// Recording length capability (DIS bits 19-20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LengthCaps {
    /// A4 (297 mm).
    A4,
    /// A4 and B4 (364 mm).
    A4B4,
    /// Unlimited.
    #[default]
    Unlimited,
}

/// Decoded DIS/DTC (receiver capabilities). Only commonly used bits are modelled.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dis {
    /// Bit 1: T.37 store and forward Internet fax.
    pub t37: bool,
    /// Bit 3: T.38 real-time Internet fax.
    pub t38: bool,
    /// Bit 6: V.8 capabilities.
    pub v8: bool,
    /// Bit 9: ready to transmit a facsimile document (polling).
    pub ready_to_transmit: bool,
    /// Bit 10: ready to receive (receiver fax operation).
    pub ready_to_receive: bool,
    /// Bit 11: V.29 (9600/7200).
    pub v29: bool,
    /// Bit 12: V.27ter 4800 (2400 is always supported).
    pub v27ter: bool,
    /// Bit 14 (with 11 and 12): V.17.
    pub v17: bool,
    /// Bit 15: R8 × 7.7 lines/mm (fine).
    pub fine: bool,
    /// Bit 16: two-dimensional coding (MR).
    pub mr: bool,
    pub width: WidthCaps,
    pub length: LengthCaps,
    /// Minimum scan line time at standard resolution (bits 21-23): 0, 5, 10, 20 or 40 ms.
    pub min_scan_ms: u8,
    /// Bits 21-23: T7.7 = ½ T3.85 (scan line time at fine is half of the standard one).
    pub fine_scan_half: bool,
    /// Bit 26: uncompressed mode.
    pub uncompressed: bool,
    /// Bit 27: error correction mode.
    pub ecm: bool,
    /// Bit 31: T.6 coding (MMR).
    pub mmr: bool,
    /// Bit 41: R8 × 15.4 lines/mm (superfine).
    pub superfine: bool,
    /// Bit 42: 300 × 300 pels/25.4 mm.
    pub r300: bool,
    /// Bit 43: R16 × 15.4 lines/mm and/or 400 × 400 pels/25.4 mm (ultrafine).
    pub r16: bool,
    /// Bit 44: inch based resolution preferred.
    pub inch_preferred: bool,
    /// Bit 45: metric based resolution preferred.
    pub metric_preferred: bool,
    /// Bit 46: minimum scan line time for higher resolutions: T15.4 = ½ T7.7.
    pub higher_res_scan_half: bool,
    /// Bit 47: selective polling.
    pub selective_polling: bool,
    /// Bit 49: subaddressing.
    pub subaddressing: bool,
    /// Bit 50: password.
    pub password: bool,
    /// Bit 76: North American Letter.
    pub letter: bool,
    /// Bit 77: North American Legal.
    pub legal: bool,
}

/// Scan-line-time codes, indexed by `b21 + 2*b22 + 4*b23`: (ms at 3.85 l/mm, fine = half).
const DIS_SCAN: [(u8, bool); 8] = [
    (20, false), // 000
    (5, false),  // 100
    (10, false), // 010
    (20, true),  // 110
    (40, false), // 001
    (40, true),  // 101
    (10, true),  // 011
    (0, false),  // 111
];

impl Dis {
    pub fn from_fif(fif: &[u8]) -> Dis {
        let b = Bits::new(fif);
        let code = b.b(21) as usize | (b.b(22) as usize) << 1 | (b.b(23) as usize) << 2;
        let (min_scan_ms, fine_scan_half) = DIS_SCAN[code];
        Dis {
            t37: b.b(1),
            t38: b.b(3),
            v8: b.b(6),
            ready_to_transmit: b.b(9),
            ready_to_receive: b.b(10),
            v29: b.b(11),
            v27ter: b.b(12),
            v17: b.b(14),
            fine: b.b(15),
            mr: b.b(16),
            width: match (b.b(17), b.b(18)) {
                (false, false) | (true, true) => WidthCaps::A4,
                (true, false) => WidthCaps::A4B4,
                (false, true) => WidthCaps::A4B4A3,
            },
            length: match (b.b(19), b.b(20)) {
                (false, false) => LengthCaps::A4,
                (true, false) | (true, true) => LengthCaps::A4B4,
                (false, true) => LengthCaps::Unlimited,
            },
            min_scan_ms,
            fine_scan_half,
            uncompressed: b.b(26),
            ecm: b.b(27),
            mmr: b.b(31),
            superfine: b.b(41),
            r300: b.b(42),
            r16: b.b(43),
            inch_preferred: b.b(44),
            metric_preferred: b.b(45),
            higher_res_scan_half: b.b(46),
            selective_polling: b.b(47),
            subaddressing: b.b(49),
            password: b.b(50),
            letter: b.b(76),
            legal: b.b(77),
        }
    }

    pub fn to_fif(&self) -> Vec<u8> {
        let mut f = vec![0u8; 3];
        set_bit(&mut f, 1, self.t37);
        set_bit(&mut f, 3, self.t38);
        set_bit(&mut f, 6, self.v8);
        set_bit(&mut f, 9, self.ready_to_transmit);
        set_bit(&mut f, 10, self.ready_to_receive);
        set_bit(&mut f, 11, self.v29 || self.v17);
        set_bit(&mut f, 12, self.v27ter || self.v17);
        set_bit(&mut f, 14, self.v17);
        set_bit(&mut f, 15, self.fine);
        set_bit(&mut f, 16, self.mr);
        let (w17, w18) = match self.width {
            WidthCaps::A4 => (false, false),
            WidthCaps::A4B4 => (true, false),
            WidthCaps::A4B4A3 => (false, true),
        };
        set_bit(&mut f, 17, w17);
        set_bit(&mut f, 18, w18);
        let (l19, l20) = match self.length {
            LengthCaps::A4 => (false, false),
            LengthCaps::A4B4 => (true, false),
            LengthCaps::Unlimited => (false, true),
        };
        set_bit(&mut f, 19, l19);
        set_bit(&mut f, 20, l20);
        let code = DIS_SCAN
            .iter()
            .position(|&(ms, half)| ms == self.min_scan_ms && half == self.fine_scan_half)
            .or_else(|| DIS_SCAN.iter().position(|&(ms, _)| ms >= self.min_scan_ms))
            .unwrap_or(4);
        set_bit(&mut f, 21, code & 1 != 0);
        set_bit(&mut f, 22, code & 2 != 0);
        set_bit(&mut f, 23, code & 4 != 0);
        set_bit(&mut f, 26, self.uncompressed);
        set_bit(&mut f, 27, self.ecm);
        set_bit(&mut f, 31, self.mmr);
        set_bit(&mut f, 41, self.superfine);
        set_bit(&mut f, 42, self.r300);
        set_bit(&mut f, 43, self.r16);
        set_bit(&mut f, 44, self.inch_preferred);
        set_bit(&mut f, 45, self.metric_preferred);
        set_bit(&mut f, 46, self.higher_res_scan_half);
        set_bit(&mut f, 47, self.selective_polling);
        set_bit(&mut f, 49, self.subaddressing);
        set_bit(&mut f, 50, self.password);
        set_bit(&mut f, 76, self.letter);
        set_bit(&mut f, 77, self.legal);
        finish_fif(f)
    }

    /// Modulations the remote can receive, fastest first (T.30 fallback order).
    pub fn modulations(&self) -> Vec<Modulation> {
        FALLBACK_ORDER
            .iter()
            .copied()
            .filter(|m| match m {
                Modulation::V17_14400
                | Modulation::V17_12000
                | Modulation::V17_9600
                | Modulation::V17_7200 => self.v17,
                Modulation::V29_9600 | Modulation::V29_7200 => self.v29,
                Modulation::V27ter4800 => self.v27ter,
                Modulation::V27ter2400 => true,
                Modulation::V21 => false,
                _ => false,
            })
            .collect()
    }

    pub fn supports_resolution(&self, r: Resolution) -> bool {
        match r {
            Resolution::Standard => true,
            Resolution::Fine => self.fine,
            Resolution::SuperFine => self.superfine,
            Resolution::UltraFine => self.r16,
        }
    }

    /// Minimum scan line time (ms) the receiver requires at the given resolution.
    pub fn min_scan_ms_for(&self, r: Resolution) -> f32 {
        let std = self.min_scan_ms as f32;
        let fine = if self.fine_scan_half { std / 2.0 } else { std };
        match r {
            Resolution::Standard => std,
            Resolution::Fine => fine,
            Resolution::SuperFine | Resolution::UltraFine => {
                if self.higher_res_scan_half {
                    fine / 2.0
                } else {
                    fine
                }
            }
        }
    }
}

impl fmt::Display for Dis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let speeds: Vec<&str> = [
            (self.v17, "V.17"),
            (self.v29, "V.29"),
            (self.v27ter, "V.27ter"),
        ]
        .iter()
        .filter(|e| e.0)
        .map(|e| e.1)
        .collect();
        write!(f, "[{}]", if speeds.is_empty() { "V.27ter fallback".into() } else { speeds.join(",") })?;
        if self.v8 {
            write!(f, " V.8")?;
        }
        if self.t38 {
            write!(f, " T.38")?;
        }
        if self.ecm {
            write!(f, " ECM")?;
        }
        if self.mr {
            write!(f, " MR")?;
        }
        if self.mmr {
            write!(f, " MMR")?;
        }
        if self.fine {
            write!(f, " fine")?;
        }
        if self.superfine {
            write!(f, " superfine")?;
        }
        if self.r16 {
            write!(f, " ultrafine")?;
        }
        write!(f, " width={:?} length={:?} scan={}ms", self.width, self.length, self.min_scan_ms)?;
        if self.fine_scan_half {
            write!(f, "(fine/2)")?;
        }
        if !self.ready_to_receive {
            write!(f, " not-ready-to-receive")?;
        }
        Ok(())
    }
}

/// Modulation fallback order (fastest first).
pub const FALLBACK_ORDER: [Modulation; 8] = [
    Modulation::V17_14400,
    Modulation::V17_12000,
    Modulation::V17_9600,
    Modulation::V17_7200,
    Modulation::V29_9600,
    Modulation::V29_7200,
    Modulation::V27ter4800,
    Modulation::V27ter2400,
];

// ---------------------------------------------------------------------------------------
// DCS

/// Recording width selected in DCS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageWidth {
    #[default]
    A4,
    B4,
    A3,
}

impl PageWidth {
    /// Width in pels at R8 (204 dpi); doubled for R16.
    pub fn pels(self, r: Resolution) -> u32 {
        let w = match self {
            PageWidth::A4 => WIDTH_A4,
            PageWidth::B4 => WIDTH_B4,
            PageWidth::A3 => WIDTH_A3,
        };
        if r == Resolution::UltraFine { w * 2 } else { w }
    }
}

/// Recording length selected in DCS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageLength {
    A4,
    B4,
    #[default]
    Unlimited,
}

/// Decoded DCS (sender's selected parameters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dcs {
    /// Bit 10: receiver fax operation (always 1 for a normal transfer).
    pub receive: bool,
    pub modulation: Modulation,
    pub resolution: Resolution,
    pub compression: Compression,
    pub ecm: bool,
    /// ECM frame size: 256 (bit 28 = 0) or 64 octets.
    pub frame_size: usize,
    pub width: PageWidth,
    pub length: PageLength,
    /// Minimum scan line time used: 0, 5, 10, 20 or 40 ms.
    pub min_scan_ms: u8,
}

impl Default for Dcs {
    fn default() -> Self {
        Dcs {
            receive: true,
            modulation: Modulation::V27ter2400,
            resolution: Resolution::Standard,
            compression: Compression::MH,
            ecm: false,
            frame_size: 256,
            width: PageWidth::A4,
            length: PageLength::Unlimited,
            min_scan_ms: 20,
        }
    }
}

/// 4-bit data signalling rate code `b11 + 2*b12 + 4*b13 + 8*b14` used in DCS and CTC.
/// Per T.30 Annex F, bits 11–14 are set to 0000 for V.34 (rate is set by V.34 control channel).
pub fn rate_code(m: Modulation) -> u8 {
    match m {
        Modulation::V27ter2400 | Modulation::V21 => 0,
        Modulation::V27ter4800 => 2,
        Modulation::V29_9600 => 1,
        Modulation::V29_7200 => 3,
        Modulation::V17_14400 => 8,
        Modulation::V17_12000 => 10,
        Modulation::V17_9600 => 9,
        Modulation::V17_7200 => 11,
        m if m.is_v34() => 0,
        _ => 0,
    }
}

/// Inverse of [`rate_code`].
pub fn modulation_from_rate_code(code: u8) -> Option<Modulation> {
    Some(match code & 0x0F {
        0 => Modulation::V27ter2400,
        2 => Modulation::V27ter4800,
        1 => Modulation::V29_9600,
        3 => Modulation::V29_7200,
        8 => Modulation::V17_14400,
        10 => Modulation::V17_12000,
        9 => Modulation::V17_9600,
        11 => Modulation::V17_7200,
        _ => return None,
    })
}

fn rate_code_of(fif: &[u8]) -> u8 {
    get_bit(fif, 11) as u8
        | (get_bit(fif, 12) as u8) << 1
        | (get_bit(fif, 13) as u8) << 2
        | (get_bit(fif, 14) as u8) << 3
}

fn set_rate_code(fif: &mut Vec<u8>, code: u8) {
    for i in 0..4 {
        set_bit(fif, 11 + i, code & (1 << i) != 0);
    }
}

/// DCS scan line time codes indexed by `b21 + 2*b22 + 4*b23`.
fn dcs_scan_ms(code: usize) -> Option<u8> {
    match code {
        0 => Some(20),
        4 => Some(40),
        2 => Some(10),
        1 => Some(5),
        7 => Some(0),
        _ => None,
    }
}

/// Round a scan line time up to a value encodable in DCS (0, 5, 10, 20, 40 ms).
pub fn encodable_scan_ms(ms: f32) -> u8 {
    [0u8, 5, 10, 20, 40].into_iter().find(|&v| v as f32 >= ms - 0.001).unwrap_or(40)
}

impl Dcs {
    pub fn from_fif(fif: &[u8]) -> Result<Dcs, FrameError> {
        if fif.len() < 3 {
            return Err(FrameError::BadFif("DCS"));
        }
        let b = Bits::new(fif);
        let modulation =
            modulation_from_rate_code(rate_code_of(b.0)).ok_or(FrameError::BadFif("DCS"))?;
        let resolution = if b.b(43) {
            Resolution::UltraFine
        } else if b.b(41) {
            Resolution::SuperFine
        } else if b.b(15) || b.b(42) {
            Resolution::Fine
        } else {
            Resolution::Standard
        };
        let compression = if b.b(31) {
            Compression::MMR
        } else if b.b(16) {
            Compression::MR
        } else {
            Compression::MH
        };
        let width = match (b.b(17), b.b(18)) {
            (false, false) | (true, true) => PageWidth::A4,
            (true, false) => PageWidth::B4,
            (false, true) => PageWidth::A3,
        };
        let length = match (b.b(19), b.b(20)) {
            (false, false) => PageLength::A4,
            (true, false) | (true, true) => PageLength::B4,
            (false, true) => PageLength::Unlimited,
        };
        let code = b.b(21) as usize | (b.b(22) as usize) << 1 | (b.b(23) as usize) << 2;
        Ok(Dcs {
            receive: b.b(10),
            modulation,
            resolution,
            compression,
            ecm: b.b(27),
            frame_size: if b.b(28) { 64 } else { 256 },
            width,
            length,
            min_scan_ms: dcs_scan_ms(code).unwrap_or(20),
        })
    }

    pub fn to_fif(&self) -> Vec<u8> {
        let mut f = vec![0u8; 3];
        set_bit(&mut f, 10, self.receive);
        set_rate_code(&mut f, rate_code(self.modulation));
        match self.resolution {
            Resolution::Standard => {}
            Resolution::Fine => set_bit(&mut f, 15, true),
            Resolution::SuperFine => set_bit(&mut f, 41, true),
            Resolution::UltraFine => set_bit(&mut f, 43, true),
        }
        match self.compression {
            Compression::MH => {}
            Compression::MR => set_bit(&mut f, 16, true),
            Compression::MMR => set_bit(&mut f, 31, true),
        }
        match self.width {
            PageWidth::A4 => {}
            PageWidth::B4 => set_bit(&mut f, 17, true),
            PageWidth::A3 => set_bit(&mut f, 18, true),
        }
        match self.length {
            PageLength::A4 => {}
            PageLength::B4 => set_bit(&mut f, 19, true),
            PageLength::Unlimited => set_bit(&mut f, 20, true),
        }
        let code = match encodable_scan_ms(self.min_scan_ms as f32) {
            20 => 0,
            40 => 4,
            10 => 2,
            5 => 1,
            _ => 7,
        };
        set_bit(&mut f, 21, code & 1 != 0);
        set_bit(&mut f, 22, code & 2 != 0);
        set_bit(&mut f, 23, code & 4 != 0);
        set_bit(&mut f, 27, self.ecm);
        set_bit(&mut f, 28, self.ecm && self.frame_size == 64);
        finish_fif(f)
    }

    /// Width of the page in pels.
    pub fn width_pels(&self) -> u32 {
        self.width.pels(self.resolution)
    }
}

impl fmt::Display for Dcs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:?} {:?} {:?} {} scan={}ms",
            modulation_name(self.modulation),
            self.resolution,
            self.compression,
            self.width,
            if self.ecm { if self.frame_size == 64 { "ECM64" } else { "ECM" } } else { "noECM" },
            self.min_scan_ms
        )
    }
}

// ---------------------------------------------------------------------------------------
// ECM: PPS / PPR / CTC / EOR / FCD

/// The post-message part of PPS/EOR (`FCF2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostCmd {
    /// End of a partial page inside a page.
    Null,
    Mps,
    Eom,
    Eop,
    PriMps,
    PriEom,
    PriEop,
}

impl PostCmd {
    pub fn to_byte(self, x: bool) -> u8 {
        match self {
            PostCmd::Null => 0,
            PostCmd::Mps => Fcf::Mps.to_byte(x),
            PostCmd::Eom => Fcf::Eom.to_byte(x),
            PostCmd::Eop => Fcf::Eop.to_byte(x),
            PostCmd::PriMps => Fcf::PriMps.to_byte(x),
            PostCmd::PriEom => Fcf::PriEom.to_byte(x),
            PostCmd::PriEop => Fcf::PriEop.to_byte(x),
        }
    }
    pub fn from_byte(b: u8) -> Option<PostCmd> {
        if b & !X_BIT == 0 {
            return Some(PostCmd::Null);
        }
        Some(match Fcf::from_byte(b).0 {
            Fcf::Mps => PostCmd::Mps,
            Fcf::Eom => PostCmd::Eom,
            Fcf::Eop => PostCmd::Eop,
            Fcf::PriMps => PostCmd::PriMps,
            Fcf::PriEom => PostCmd::PriEom,
            Fcf::PriEop => PostCmd::PriEop,
            _ => return None,
        })
    }
    /// The plain post-message command for a FCF (MPS/EOM/EOP and their PRI- forms).
    pub fn from_fcf(f: Fcf) -> Option<PostCmd> {
        Some(match f {
            Fcf::Mps => PostCmd::Mps,
            Fcf::Eom => PostCmd::Eom,
            Fcf::Eop => PostCmd::Eop,
            Fcf::PriMps => PostCmd::PriMps,
            Fcf::PriEom => PostCmd::PriEom,
            Fcf::PriEop => PostCmd::PriEop,
            _ => return None,
        })
    }
    /// PRI-xxx mapped to xxx.
    pub fn base(self) -> PostCmd {
        match self {
            PostCmd::PriMps => PostCmd::Mps,
            PostCmd::PriEom => PostCmd::Eom,
            PostCmd::PriEop => PostCmd::Eop,
            o => o,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            PostCmd::Null => "NULL",
            PostCmd::Mps => "MPS",
            PostCmd::Eom => "EOM",
            PostCmd::Eop => "EOP",
            PostCmd::PriMps => "PRI-MPS",
            PostCmd::PriEom => "PRI-EOM",
            PostCmd::PriEop => "PRI-EOP",
        }
    }
}

fn post_name(b: u8) -> &'static str {
    PostCmd::from_byte(b).map(|p| p.name()).unwrap_or("???")
}

/// Partial page signal FIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pps {
    pub post: PostCmd,
    /// Page counter (mod 256).
    pub page: u8,
    /// Block (partial page) counter within the page (mod 256).
    pub block: u8,
    /// Number of frames in the partial page (1..=256).
    pub frames: u16,
}

impl Pps {
    pub fn to_fif(&self, x: bool) -> Vec<u8> {
        vec![self.post.to_byte(x), self.page, self.block, (self.frames.clamp(1, 256) - 1) as u8]
    }
    pub fn from_fif(fif: &[u8]) -> Result<Pps, FrameError> {
        if fif.len() < 4 {
            return Err(FrameError::BadFif("PPS"));
        }
        Ok(Pps {
            post: PostCmd::from_byte(fif[0]).ok_or(FrameError::BadFif("PPS"))?,
            page: fif[1],
            block: fif[2],
            frames: fif[3] as u16 + 1,
        })
    }
}

impl fmt::Display for Pps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} page={} block={} frames={}", self.post.name(), self.page, self.block, self.frames)
    }
}

/// Build a PPR FIF (32 octets, bit n = frame n must be retransmitted).
pub fn ppr_fif(missing: impl IntoIterator<Item = u8>) -> Vec<u8> {
    let mut v = vec![0u8; 32];
    for n in missing {
        v[n as usize / 8] |= 1 << (n % 8);
    }
    v
}

/// Frame numbers requested in a PPR FIF.
pub fn ppr_frames(fif: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, &b) in fif.iter().take(32).enumerate() {
        for bit in 0..8 {
            if b & (1 << bit) != 0 {
                out.push((i * 8 + bit) as u8);
            }
        }
    }
    out
}

/// CTC FIF: DCS octets 1-2 with only the rate bits (11-14) significant.
pub fn ctc_fif(m: Modulation) -> Vec<u8> {
    let mut f = vec![0u8; 2];
    set_rate_code(&mut f, rate_code(m));
    f
}

/// Modulation requested by a CTC FIF.
pub fn ctc_modulation(fif: &[u8]) -> Option<Modulation> {
    if fif.len() < 2 {
        return None;
    }
    modulation_from_rate_code(rate_code_of(fif))
}

/// Build an FCD frame (ECM image data, frame number + data).
pub fn fcd_frame(frame_no: u8, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + data.len());
    v.extend_from_slice(&[ADDRESS, CONTROL, Fcf::Fcd.code(), frame_no]);
    v.extend_from_slice(data);
    v
}

/// Build an RCP frame (return to control for partial page).
pub fn rcp_frame() -> Vec<u8> {
    vec![ADDRESS, CONTROL_FINAL, Fcf::Rcp.code()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fcf_codes_round_trip() {
        for &(f, code, has_x) in FCF_TABLE {
            assert_eq!(Fcf::from_byte(code), (f, false), "{f:?}");
            if has_x {
                assert_eq!(Fcf::from_byte(code | 1), (f, true), "{f:?}");
            }
            assert_eq!(f.to_byte(true), if has_x { code | 1 } else { code });
        }
        // Decoding is unambiguous: every octet decodes to something that re-encodes to it.
        for b in 0..=255u8 {
            let (f, x) = Fcf::from_byte(b);
            if !matches!(f, Fcf::Unknown(_)) {
                assert_eq!(f.to_byte(x), b, "{f:?}");
            }
        }
        assert_eq!(Fcf::from_byte(0x77), (Fcf::Unknown(0x77), false));
    }

    /// FCF values against the T.30 bit strings (written in transmission order).
    #[test]
    fn fcf_against_spec_bit_strings() {
        fn from_spec(s: &str, x: bool) -> u8 {
            let bits: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
            assert_eq!(bits.len(), 8);
            let mut v = 0u8;
            for (i, c) in bits.iter().enumerate() {
                let one = match c {
                    '1' => true,
                    '0' => false,
                    'X' => x,
                    _ => panic!(),
                };
                if one {
                    v |= 1 << i;
                }
            }
            v
        }
        let cases = [
            (Fcf::Dis, "0000 0001"),
            (Fcf::Csi, "0000 0010"),
            (Fcf::Nsf, "0000 0100"),
            (Fcf::Dtc, "1000 0001"),
            (Fcf::Cig, "1000 0010"),
            (Fcf::Dcs, "X100 0001"),
            (Fcf::Tsi, "X100 0010"),
            (Fcf::Nss, "X100 0100"),
            (Fcf::Ctc, "X100 1000"),
            (Fcf::Cfr, "X010 0001"),
            (Fcf::Ftt, "X010 0010"),
            (Fcf::Ctr, "X010 0011"),
            (Fcf::Eom, "X111 0001"),
            (Fcf::Mps, "X111 0010"),
            (Fcf::Eop, "X111 0100"),
            (Fcf::PriEom, "X111 1001"),
            (Fcf::PriMps, "X111 1010"),
            (Fcf::PriEop, "X111 1100"),
            (Fcf::Pps, "X111 1101"),
            (Fcf::Eor, "X111 0011"),
            (Fcf::Rr, "X111 0110"),
            (Fcf::Mcf, "X011 0001"),
            (Fcf::Rtp, "X011 0011"),
            (Fcf::Rtn, "X011 0010"),
            (Fcf::Pip, "X011 0101"),
            (Fcf::Pin, "X011 0100"),
            (Fcf::Ppr, "X011 1101"),
            (Fcf::Rnr, "X011 0111"),
            (Fcf::Err, "X011 1000"),
            (Fcf::Dcn, "X101 1111"),
            (Fcf::Crp, "X101 1000"),
            (Fcf::Fcd, "0110 0000"),
            (Fcf::Rcp, "0110 0001"),
        ];
        for (f, s) in cases {
            assert_eq!(f.to_byte(false), from_spec(s, false), "{f:?}");
            assert_eq!(f.to_byte(true), from_spec(s, true), "{f:?}");
        }
    }

    #[test]
    fn frame_round_trip() {
        let f = Frame::new(Fcf::Dcs, true, true, vec![0, 0x46, 0xC0]);
        let b = f.to_bytes();
        assert_eq!(&b[..3], &[0xFF, 0x13, 0x83]);
        assert_eq!(Frame::parse(&b).unwrap(), f);
        let t = Frame::new(Fcf::Tsi, true, false, encode_id("123"));
        assert_eq!(t.to_bytes()[1], 0x03);
        assert!(!Frame::parse(&t.to_bytes()).unwrap().last);
        assert_eq!(Frame::parse(&[0xFF, 0x13]), Err(FrameError::TooShort(2)));
        assert_eq!(Frame::parse(&[0x7F, 0x13, 0x80]), Err(FrameError::BadAddress(0x7F)));
        assert_eq!(Frame::parse(&[0xFF, 0x00, 0x80]), Err(FrameError::BadControl(0)));
    }

    #[test]
    fn identifiers() {
        let fif = encode_id("+49 30 1234");
        assert_eq!(fif.len(), 20);
        assert_eq!(&fif[..11], b"4321 03 94+");
        assert!(fif[11..].iter().all(|&b| b == b' '));
        assert_eq!(decode_id(&fif), "+49 30 1234");
        assert_eq!(decode_id(&encode_id("123456789012345678901234")), "12345678901234567890");
        assert_eq!(decode_id(&encode_id("")), "");
        // Some machines send shorter fields.
        assert_eq!(decode_id(b"321"), "123");
    }

    #[test]
    fn bits_and_extend() {
        let mut f = Vec::new();
        set_bit(&mut f, 1, true);
        set_bit(&mut f, 10, true);
        assert_eq!(f, vec![0x01, 0x02]);
        assert!(get_bit(&f, 10));
        assert!(!get_bit(&f, 100));
        // extend chain
        let fif = [0, 0, 0x80, 0x80, 0x00, 0xFF];
        assert_eq!(valid_len(&fif), 5);
        assert_eq!(valid_len(&[0, 0]), 2);
        assert_eq!(valid_len(&[0, 0, 0x80]), 3);
    }

    /// A typical DIS of a G3 fax with V.17, fine, MR, MMR, ECM, A4, unlimited, 20 ms,
    /// superfine — constructed bit by bit from T.30 Table 2.
    #[test]
    fn dis_known_bytes() {
        // octet 1 (bits 1-8): 0x00
        // octet 2 (bits 9-16): bit10 ready, 11 V.29, 12 V.27, 14 V.17, 15 fine, 16 MR
        //   -> bits(2,3,4,6,7,8 of octet) = 0x02|0x04|0x08|0x20|0x40|0x80 = 0xEE
        // octet 3 (bits 17-24): bit 20 unlimited (0x08), scan 20 ms (000), bit 24 extend
        //   -> 0x08|0x80 = 0x88
        // octet 4 (bits 25-32): bit 27 ECM (0x04), bit 31 MMR (0x40), extend (0x80) = 0xC4
        // octet 5 (bits 33-40): extend only = 0x80
        // octet 6 (bits 41-48): bit 41 superfine = 0x01
        let bytes = [0xFF, 0x13, 0x80, 0x00, 0xEE, 0x88, 0xC4, 0x80, 0x01];
        let f = Frame::parse(&bytes).unwrap();
        assert_eq!(f.fcf, Fcf::Dis);
        assert!(f.last);
        let d = Dis::from_fif(&f.fif);
        assert!(d.ready_to_receive && d.v17 && d.v29 && d.v27ter && d.fine && d.mr);
        assert!(d.ecm && d.mmr && d.superfine && !d.r16);
        assert_eq!(d.width, WidthCaps::A4);
        assert_eq!(d.length, LengthCaps::Unlimited);
        assert_eq!(d.min_scan_ms, 20);
        assert!(!d.fine_scan_half);
        assert_eq!(d.modulations()[0], Modulation::V17_14400);
        assert_eq!(d.modulations().len(), 8);
        // Re-encode gives the same bytes.
        assert_eq!(Frame::new(Fcf::Dis, false, true, d.to_fif()).to_bytes(), bytes);
    }

    /// Older machine: V.29/V.27ter, fine, MH only, no ECM, 3 octets, B4 width, 40 ms
    /// with half time at fine.
    #[test]
    fn dis_short_legacy() {
        // octet 2: bit10, bit11, bit12, bit15 -> 0x02|0x04|0x08|0x40 = 0x4E
        // octet 3: bit17 (B4) 0x01, bit 19 (B4 len) 0x04, scan 40ms half = "101" -> bit21,
        //   bit23 -> 0x10|0x40; no extend -> 0x55
        let fif = [0x00, 0x4E, 0x55];
        let d = Dis::from_fif(&fif);
        assert!(d.v29 && d.v27ter && !d.v17 && d.fine && !d.mr && !d.ecm);
        assert_eq!(d.width, WidthCaps::A4B4);
        assert_eq!(d.length, LengthCaps::A4B4);
        assert_eq!((d.min_scan_ms, d.fine_scan_half), (40, true));
        assert_eq!(d.min_scan_ms_for(Resolution::Fine), 20.0);
        assert_eq!(d.min_scan_ms_for(Resolution::Standard), 40.0);
        assert_eq!(
            d.modulations(),
            vec![Modulation::V29_9600, Modulation::V29_7200, Modulation::V27ter4800, Modulation::V27ter2400]
        );
        assert_eq!(d.to_fif(), fif.to_vec());
    }

    #[test]
    fn dis_robust_parsing() {
        // Garbage after a non-extended octet 3 is ignored.
        let d = Dis::from_fif(&[0x00, 0x02, 0x00, 0xFF, 0xFF, 0xFF]);
        assert!(d.ready_to_receive && !d.ecm && !d.superfine);
        // Truncated chain (extend bit set but no more octets) is fine.
        let d = Dis::from_fif(&[0x00, 0x02, 0x80]);
        assert!(!d.ecm);
        // Even shorter.
        let d = Dis::from_fif(&[0x00]);
        assert!(!d.ready_to_receive);
        assert_eq!(Dis::from_fif(&[]).modulations(), vec![Modulation::V27ter2400]);
        // Long DIS with unknown high bits.
        let mut fif = vec![0u8; 12];
        for k in 3..12 {
            set_bit(&mut fif, k * 8, true);
        }
        set_bit(&mut fif, 76, true);
        set_bit(&mut fif, 90, true);
        let d = Dis::from_fif(&fif);
        assert!(d.letter && !d.legal);
    }

    #[test]
    fn dis_scan_codes() {
        for &(ms, half) in &DIS_SCAN {
            let d = Dis { min_scan_ms: ms, fine_scan_half: half, ..Default::default() };
            let back = Dis::from_fif(&d.to_fif());
            assert_eq!((back.min_scan_ms, back.fine_scan_half), (ms, half));
        }
    }

    #[test]
    fn dcs_rates_and_bits() {
        for m in FALLBACK_ORDER {
            let d = Dcs { modulation: m, ..Default::default() };
            assert_eq!(Dcs::from_fif(&d.to_fif()).unwrap().modulation, m);
        }
        // Known DCS: V.17 14400, fine, MMR, ECM, A4, unlimited, 0 ms.
        let d = Dcs {
            receive: true,
            modulation: Modulation::V17_14400,
            resolution: Resolution::Fine,
            compression: Compression::MMR,
            ecm: true,
            frame_size: 256,
            width: PageWidth::A4,
            length: PageLength::Unlimited,
            min_scan_ms: 0,
        };
        // octet 2: bit 10 (0x02), bit 14 (0x20), bit 15 (0x40) = 0x62
        // octet 3: bit 20 (0x08), scan 111 (0x70), extend 0x80 = 0xF8
        // octet 4: bit 27 (0x04), bit 31 (0x40) = 0x44
        assert_eq!(d.to_fif(), vec![0x00, 0x62, 0xF8, 0x44]);
        assert_eq!(Dcs::from_fif(&d.to_fif()).unwrap(), d);
        // V.29 9600 standard MH 20 ms, 3 octets.
        let d2 = Dcs { modulation: Modulation::V29_9600, ..Default::default() };
        assert_eq!(d2.to_fif(), vec![0x00, 0x06, 0x08]);
        for r in [Resolution::Standard, Resolution::Fine, Resolution::SuperFine, Resolution::UltraFine] {
            for c in [Compression::MH, Compression::MR, Compression::MMR] {
                for w in [PageWidth::A4, PageWidth::B4, PageWidth::A3] {
                    for ms in [0u8, 5, 10, 20, 40] {
                        let d = Dcs {
                            resolution: r,
                            compression: c,
                            width: w,
                            min_scan_ms: ms,
                            ecm: c == Compression::MMR,
                            frame_size: if ms == 5 { 64 } else { 256 },
                            ..Default::default()
                        };
                        let back = Dcs::from_fif(&d.to_fif()).unwrap();
                        if !d.ecm {
                            assert_eq!(back.frame_size, 256);
                            assert_eq!(Dcs { frame_size: 256, ..d.clone() }, back);
                        } else {
                            assert_eq!(back, d);
                        }
                    }
                }
            }
        }
        assert_eq!(Dcs::from_fif(&[0, 0]), Err(FrameError::BadFif("DCS")));
        assert_eq!(PageWidth::A4.pels(Resolution::UltraFine), 3456);
        assert_eq!(encodable_scan_ms(2.5), 5);
        assert_eq!(encodable_scan_ms(10.0), 10);
        assert_eq!(encodable_scan_ms(0.0), 0);
    }

    #[test]
    fn ecm_frames() {
        let p = Pps { post: PostCmd::Eop, page: 3, block: 1, frames: 256 };
        let fif = p.to_fif(true);
        assert_eq!(fif, vec![0x2F, 3, 1, 255]);
        assert_eq!(Pps::from_fif(&fif).unwrap(), p);
        let n = Pps { post: PostCmd::Null, page: 0, block: 0, frames: 1 };
        assert_eq!(n.to_fif(true), vec![0, 0, 0, 0]);
        assert_eq!(Pps::from_fif(&n.to_fif(false)).unwrap(), n);
        assert!(Pps::from_fif(&[0x2E, 1]).is_err());
        assert!(Pps::from_fif(&[0x8C, 1, 1, 1]).is_err());

        let ppr = ppr_fif([0u8, 7, 8, 255]);
        assert_eq!(ppr.len(), 32);
        assert_eq!(ppr[0], 0x81);
        assert_eq!(ppr[1], 0x01);
        assert_eq!(ppr[31], 0x80);
        assert_eq!(ppr_frames(&ppr), vec![0, 7, 8, 255]);

        for m in FALLBACK_ORDER {
            assert_eq!(ctc_modulation(&ctc_fif(m)), Some(m));
        }
        let f = fcd_frame(5, &[1, 2, 3]);
        assert_eq!(f, vec![0xFF, 0x03, 0x06, 5, 1, 2, 3]);
        let p = Frame::parse(&f).unwrap();
        assert_eq!((p.fcf, p.fif.as_slice()), (Fcf::Fcd, &[5u8, 1, 2, 3][..]));
        assert_eq!(Frame::parse(&rcp_frame()).unwrap().fcf, Fcf::Rcp);
    }

    #[test]
    fn describe_frames() {
        let dis = Dis { ready_to_receive: true, v17: true, ecm: true, ..Default::default() };
        let s = describe(&Frame::new(Fcf::Dis, false, true, dis.to_fif()).to_bytes());
        assert!(s.starts_with("DIS [V.17"), "{s}");
        let s = describe(&Frame::new(Fcf::Csi, false, false, encode_id("+1 555")).to_bytes());
        assert_eq!(s, "CSI \"+1 555\"");
        let pps = Pps { post: PostCmd::Mps, page: 0, block: 0, frames: 10 };
        let s = describe(&Frame::new(Fcf::Pps, true, true, pps.to_fif(true)).to_bytes());
        assert_eq!(s, "PPS-MPS page=0 block=0 frames=10 (X)");
        assert!(describe(&[1, 2]).starts_with('<'));
    }
}
