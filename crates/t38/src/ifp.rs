//! IFP (Internet Facsimile Protocol) packets, T.38 clause 6/7 and Annex A, coded with
//! ASN.1 PER (aligned variant, X.691).
//!
//! ```text
//! IFPPacket ::= SEQUENCE { type-of-msg Type-of-msg, data-field Data-Field OPTIONAL }
//! Type-of-msg ::= CHOICE {
//!     t30-indicator ENUMERATED { no-signal, cng, ced, v21-preamble, ... (16 root values),
//!                                ..., v8-ansam, v8-signal, v34-cntl-channel-1200,
//!                                v34-pri-channel, v34-CC-retrain, v33-12000-training,
//!                                v33-14400-training },
//!     t30-data ENUMERATED { v21, v27-2400, ... v17-14400 (9 root values),
//!                           ..., v8, v34-pri-rate, v34-CC-1200, v34-pri-ch, v33-12000,
//!                           v33-14400 } }
//! Data-Field ::= SEQUENCE OF SEQUENCE {
//!     field-type ENUMERATED { hdlc-data, hdlc-sig-end, hdlc-fcs-OK, hdlc-fcs-BAD,
//!                             hdlc-fcs-OK-sig-end, hdlc-fcs-BAD-sig-end,
//!                             t4-non-ecm-data, t4-non-ecm-sig-end,
//!                             ..., cm-message, jm-message, ci-message, v34rate },
//!     field-data OCTET STRING (SIZE(1..65535)) OPTIONAL }
//! ```
//!
//! Version differences handled here:
//! * T.38 (1998) = version 0 has no extension marker in `field-type`: a field is
//!   1 presence bit + 3 type bits, and fields without data are packed back to back
//!   (two per octet). Versions 1–3 add the extension marker (presence bit, extension bit,
//!   3 type bits); as in deployed implementations, every field then starts octet-aligned.
//! * The extension values of `t30-indicator`/`t30-data` (V.8, V.34, V.33) and the extended
//!   field types do not exist in version 0; encoding them for version 0 is an error.
//!   The decoder accepts them in every version.
//!
//! Examples (hand-derived from the ASN.1): CNG indicator = `[0x02]`, CED = `[0x04]`,
//! V.21 preamble = `[0x06]`, V.21 data with one hdlc-data field `[0xFF]` =
//! `[0xC0, 0x01, 0x80, 0x00, 0x00, 0xFF]`.

use std::fmt;

/// Errors decoding/encoding IFP packets.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IfpError {
    #[error("IFP packet truncated")]
    Truncated,
    #[error("invalid IFP value: {0}")]
    Invalid(&'static str),
    #[error("{0} cannot be encoded in T.38 version 0")]
    NotInVersion0(&'static str),
    #[error("field data too long ({0} bytes)")]
    TooLong(usize),
}

macro_rules! coded_enum {
    ($(#[$m:meta])* $name:ident, root = $root:expr, { $($var:ident = $val:expr, $txt:expr;)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($var,)* }
        impl $name {
            /// Number of values in the extension root.
            pub const ROOT: u8 = $root;
            /// The ASN.1 enumeration index (root values first, then extensions).
            pub fn index(self) -> u8 { match self { $($name::$var => $val,)* } }
            pub fn from_index(i: u8) -> Option<Self> { match i { $($val => Some($name::$var),)* _ => None } }
            pub fn is_extension(self) -> bool { self.index() >= Self::ROOT }
            pub fn name(self) -> &'static str { match self { $($name::$var => $txt,)* } }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.name()) }
        }
    };
}

coded_enum!(
    /// `t30-indicator` values.
    Indicator, root = 16, {
    NoSignal = 0, "no-signal";
    Cng = 1, "cng";
    Ced = 2, "ced";
    V21Preamble = 3, "v21-preamble";
    V27_2400Training = 4, "v27-2400-training";
    V27_4800Training = 5, "v27-4800-training";
    V29_7200Training = 6, "v29-7200-training";
    V29_9600Training = 7, "v29-9600-training";
    V17_7200ShortTraining = 8, "v17-7200-short-training";
    V17_7200LongTraining = 9, "v17-7200-long-training";
    V17_9600ShortTraining = 10, "v17-9600-short-training";
    V17_9600LongTraining = 11, "v17-9600-long-training";
    V17_12000ShortTraining = 12, "v17-12000-short-training";
    V17_12000LongTraining = 13, "v17-12000-long-training";
    V17_14400ShortTraining = 14, "v17-14400-short-training";
    V17_14400LongTraining = 15, "v17-14400-long-training";
    V8Ansam = 16, "v8-ansam";
    V8Signal = 17, "v8-signal";
    V34CntlChannel1200 = 18, "v34-cntl-channel-1200";
    V34PriChannel = 19, "v34-pri-channel";
    V34CcRetrain = 20, "v34-CC-retrain";
    V33_12000Training = 21, "v33-12000-training";
    V33_14400Training = 22, "v33-14400-training";
});

coded_enum!(
    /// `t30-data` values (the modulation carrying the data).
    DataType, root = 9, {
    V21 = 0, "v21";
    V27_2400 = 1, "v27-2400";
    V27_4800 = 2, "v27-4800";
    V29_7200 = 3, "v29-7200";
    V29_9600 = 4, "v29-9600";
    V17_7200 = 5, "v17-7200";
    V17_9600 = 6, "v17-9600";
    V17_12000 = 7, "v17-12000";
    V17_14400 = 8, "v17-14400";
    V8 = 9, "v8";
    V34PriRate = 10, "v34-pri-rate";
    V34Cc1200 = 11, "v34-CC-1200";
    V34PriCh = 12, "v34-pri-ch";
    V33_12000 = 13, "v33-12000";
    V33_14400 = 14, "v33-14400";
});

coded_enum!(
    /// `field-type` values.
    FieldType, root = 8, {
    HdlcData = 0, "hdlc-data";
    HdlcSigEnd = 1, "hdlc-sig-end";
    HdlcFcsOk = 2, "hdlc-fcs-OK";
    HdlcFcsBad = 3, "hdlc-fcs-BAD";
    HdlcFcsOkSigEnd = 4, "hdlc-fcs-OK-sig-end";
    HdlcFcsBadSigEnd = 5, "hdlc-fcs-BAD-sig-end";
    T4NonEcmData = 6, "t4-non-ecm-data";
    T4NonEcmSigEnd = 7, "t4-non-ecm-sig-end";
    CmMessage = 8, "cm-message";
    JmMessage = 9, "jm-message";
    CiMessage = 10, "ci-message";
    V34Rate = 11, "v34rate";
});

impl Indicator {
    /// The fast-modem training indicator for a modulation (None for V.21).
    pub fn training(m: mecofax_dsp::Modulation, t: mecofax_dsp::Training) -> Option<Indicator> {
        use mecofax_dsp::{Modulation as M, Training as T};
        Some(match (m, t) {
            (M::V21, _) => return None,
            (M::V27ter2400, _) => Indicator::V27_2400Training,
            (M::V27ter4800, _) => Indicator::V27_4800Training,
            (M::V29_7200, _) => Indicator::V29_7200Training,
            (M::V29_9600, _) => Indicator::V29_9600Training,
            (M::V17_7200, T::Short) => Indicator::V17_7200ShortTraining,
            (M::V17_7200, T::Long) => Indicator::V17_7200LongTraining,
            (M::V17_9600, T::Short) => Indicator::V17_9600ShortTraining,
            (M::V17_9600, T::Long) => Indicator::V17_9600LongTraining,
            (M::V17_12000, T::Short) => Indicator::V17_12000ShortTraining,
            (M::V17_12000, T::Long) => Indicator::V17_12000LongTraining,
            (M::V17_14400, T::Short) => Indicator::V17_14400ShortTraining,
            (M::V17_14400, T::Long) => Indicator::V17_14400LongTraining,
            (m, _) if m.is_v34() => Indicator::V34PriChannel,
            _ => return None,
        })
    }

    /// The modulation announced by a training indicator.
    pub fn modulation(self) -> Option<mecofax_dsp::Modulation> {
        use Indicator as I;
        use mecofax_dsp::Modulation as M;
        Some(match self {
            I::V21Preamble => M::V21,
            I::V27_2400Training => M::V27ter2400,
            I::V27_4800Training => M::V27ter4800,
            I::V29_7200Training => M::V29_7200,
            I::V29_9600Training => M::V29_9600,
            I::V17_7200ShortTraining | I::V17_7200LongTraining => M::V17_7200,
            I::V17_9600ShortTraining | I::V17_9600LongTraining => M::V17_9600,
            I::V17_12000ShortTraining | I::V17_12000LongTraining => M::V17_12000,
            I::V17_14400ShortTraining | I::V17_14400LongTraining => M::V17_14400,
            _ => return None,
        })
    }

    /// True for the training indicators of the high-speed modems (incl. V.33/V.34 primary).
    pub fn is_fast_training(self) -> bool {
        use Indicator as I;
        !matches!(
            self,
            I::NoSignal
                | I::Cng
                | I::Ced
                | I::V21Preamble
                | I::V8Ansam
                | I::V8Signal
                | I::V34CntlChannel1200
                | I::V34CcRetrain
        )
    }
}

impl DataType {
    pub fn from_modulation(m: mecofax_dsp::Modulation) -> DataType {
        use mecofax_dsp::Modulation as M;
        match m {
            M::V21 => DataType::V21,
            M::V27ter2400 => DataType::V27_2400,
            M::V27ter4800 => DataType::V27_4800,
            M::V29_7200 => DataType::V29_7200,
            M::V29_9600 => DataType::V29_9600,
            M::V17_7200 => DataType::V17_7200,
            M::V17_9600 => DataType::V17_9600,
            M::V17_12000 => DataType::V17_12000,
            M::V17_14400 => DataType::V17_14400,
            m if m.is_v34() => DataType::V34PriCh,
            _ => DataType::V21,
        }
    }
}

/// Encode a V.34 primary channel bit rate (2400..=33600) into the ITU-T T.38 v3 `v34rate`
/// field (3 ASCII digits representing `bit_rate / 100`, e.g. `b"336"` for 33600 bit/s).
pub fn encode_v34_rate(bps: u32) -> Vec<u8> {
    let rate = ((bps / 2400).clamp(1, 14) * 2400) / 100;
    format!("{rate:03}").into_bytes()
}

/// Decode an ITU-T T.38 v3 `v34rate` field into a V.34 bit rate (2400..=33600).
/// Accepts the standard 3 ASCII digits (`b"336"` → 33600) as well as 2-byte big-endian
/// integer encodings used by some gateways.
pub fn decode_v34_rate(data: &[u8]) -> Option<u32> {
    if data.len() == 3 && data.iter().all(|b| b.is_ascii_digit()) {
        let s = std::str::from_utf8(data).ok()?;
        let val: u32 = s.parse().ok()?;
        let bps = val * 100;
        if (2400..=33600).contains(&bps) && bps.is_multiple_of(2400) {
            return Some(bps);
        }
    }
    if data.len() == 2 {
        let raw = u16::from_be_bytes([data[0], data[1]]) as u32;
        let bps = if raw <= 336 { raw * 100 } else { raw };
        if (2400..=33600).contains(&bps) && bps.is_multiple_of(2400) {
            return Some(bps);
        }
    }
    None
}

/// One element of the `data-field`. An empty `data` means `field-data` is absent.
#[derive(Clone, PartialEq, Eq)]
pub struct DataField {
    pub field_type: FieldType,
    pub data: Vec<u8>,
}

impl DataField {
    pub fn new(field_type: FieldType, data: impl Into<Vec<u8>>) -> Self {
        Self {
            field_type,
            data: data.into(),
        }
    }
    pub fn empty(field_type: FieldType) -> Self {
        Self {
            field_type,
            data: Vec::new(),
        }
    }
}

impl fmt::Debug for DataField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.data.is_empty() {
            write!(f, "{}", self.field_type)
        } else if self.data.len() <= 16 {
            write!(f, "{}{:02x?}", self.field_type, self.data)
        } else {
            write!(f, "{}[{} bytes]", self.field_type, self.data.len())
        }
    }
}

/// `type-of-msg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgType {
    Indicator(Indicator),
    Data(DataType),
}

/// An IFP packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfpPacket {
    pub msg: MsgType,
    /// The data field (empty = absent).
    pub fields: Vec<DataField>,
}

impl IfpPacket {
    pub fn indicator(i: Indicator) -> Self {
        Self {
            msg: MsgType::Indicator(i),
            fields: Vec::new(),
        }
    }
    pub fn data(t: DataType, fields: Vec<DataField>) -> Self {
        Self {
            msg: MsgType::Data(t),
            fields,
        }
    }

    /// Encode for the given T.38 version (0..=3).
    pub fn encode(&self, version: u8) -> Result<Vec<u8>, IfpError> {
        let mut w = BitWriter::default();
        w.bit(!self.fields.is_empty());
        match self.msg {
            MsgType::Indicator(i) => {
                w.bit(false);
                if version == 0 && i.is_extension() {
                    return Err(IfpError::NotInVersion0(i.name()));
                }
                w.enumerated(i.index(), Indicator::ROOT, 4);
            }
            MsgType::Data(d) => {
                w.bit(true);
                if version == 0 && d.is_extension() {
                    return Err(IfpError::NotInVersion0(d.name()));
                }
                w.enumerated(d.index(), DataType::ROOT, 4);
            }
        }
        if !self.fields.is_empty() {
            w.align();
            w.length(self.fields.len());
            for f in &self.fields {
                let present = !f.data.is_empty();
                if f.data.len() > 65535 {
                    return Err(IfpError::TooLong(f.data.len()));
                }
                w.bit(present);
                if version == 0 {
                    if f.field_type.is_extension() {
                        return Err(IfpError::NotInVersion0(f.field_type.name()));
                    }
                    w.bits(f.field_type.index() as u32, 3);
                } else {
                    w.enumerated(f.field_type.index(), FieldType::ROOT, 3);
                }
                if present {
                    w.align();
                    w.bits((f.data.len() - 1) as u32, 16);
                    w.bytes(&f.data);
                } else if version != 0 {
                    w.align();
                }
            }
        }
        w.align();
        Ok(w.finish())
    }

    /// Decode (trailing bytes after the encoding are ignored — they occur after FEC
    /// recovery).
    pub fn decode(buf: &[u8], version: u8) -> Result<IfpPacket, IfpError> {
        let mut r = BitReader::new(buf);
        let has_fields = r.bit()?;
        let msg = if !r.bit()? {
            let i = r.enumerated(Indicator::ROOT, 4)?;
            MsgType::Indicator(Indicator::from_index(i).ok_or(IfpError::Invalid("t30-indicator"))?)
        } else {
            let d = r.enumerated(DataType::ROOT, 4)?;
            MsgType::Data(DataType::from_index(d).ok_or(IfpError::Invalid("t30-data"))?)
        };
        let mut fields = Vec::new();
        if has_fields {
            r.align();
            let n = r.length()?;
            if n > 1000 {
                return Err(IfpError::Invalid("data-field count"));
            }
            for _ in 0..n {
                let present = r.bit()?;
                let ft = if version == 0 {
                    r.bits(3)? as u8
                } else {
                    r.enumerated(FieldType::ROOT, 3)?
                };
                let field_type =
                    FieldType::from_index(ft).ok_or(IfpError::Invalid("field-type"))?;
                let data = if present {
                    r.align();
                    let len = r.bits(16)? as usize + 1;
                    r.bytes(len)?.to_vec()
                } else {
                    if version != 0 {
                        r.align();
                    }
                    Vec::new()
                };
                fields.push(DataField { field_type, data });
            }
        }
        Ok(IfpPacket { msg, fields })
    }
}

// ---------------------------------------------------------------------------------------
// Minimal aligned-PER bit writer/reader.

#[derive(Default)]
pub(crate) struct BitWriter {
    buf: Vec<u8>,
    nbits: usize,
}

impl BitWriter {
    pub(crate) fn bit(&mut self, b: bool) {
        if self.nbits.is_multiple_of(8) {
            self.buf.push(0);
        }
        if b {
            let last = self.buf.len() - 1;
            self.buf[last] |= 0x80 >> (self.nbits % 8);
        }
        self.nbits += 1;
    }
    pub(crate) fn bits(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            self.bit((v >> i) & 1 == 1);
        }
    }
    pub(crate) fn align(&mut self) {
        self.nbits = self.buf.len() * 8;
    }
    pub(crate) fn bytes(&mut self, b: &[u8]) {
        self.align();
        self.buf.extend_from_slice(b);
        self.nbits = self.buf.len() * 8;
    }
    /// ENUMERATED with extension marker: extension bit, then the root index in
    /// `root_bits` bits, or a normally-small non-negative whole number for extensions.
    pub(crate) fn enumerated(&mut self, index: u8, root: u8, root_bits: u32) {
        if index < root {
            self.bit(false);
            self.bits(index as u32, root_bits);
        } else {
            self.bit(true);
            self.bit(false); // normally small: value <= 63
            self.bits((index - root) as u32, 6);
        }
    }
    /// Unconstrained length determinant (aligned; lengths < 16384).
    pub(crate) fn length(&mut self, n: usize) {
        self.align();
        if n < 128 {
            self.buf.push(n as u8);
        } else {
            debug_assert!(n < 16384);
            self.buf.push(0x80 | (n >> 8) as u8);
            self.buf.push(n as u8);
        }
        self.nbits = self.buf.len() * 8;
    }
    pub(crate) fn finish(self) -> Vec<u8> {
        self.buf
    }
}

pub(crate) struct BitReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    pub(crate) fn bit(&mut self) -> Result<bool, IfpError> {
        let byte = *self.buf.get(self.pos / 8).ok_or(IfpError::Truncated)?;
        let b = byte & (0x80 >> (self.pos % 8)) != 0;
        self.pos += 1;
        Ok(b)
    }
    pub(crate) fn bits(&mut self, n: u32) -> Result<u32, IfpError> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit()? as u32;
        }
        Ok(v)
    }
    pub(crate) fn align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
    pub(crate) fn bytes(&mut self, n: usize) -> Result<&'a [u8], IfpError> {
        self.align();
        let start = self.pos / 8;
        let end = start.checked_add(n).ok_or(IfpError::Truncated)?;
        let s = self.buf.get(start..end).ok_or(IfpError::Truncated)?;
        self.pos = end * 8;
        Ok(s)
    }
    pub(crate) fn enumerated(&mut self, root: u8, root_bits: u32) -> Result<u8, IfpError> {
        if !self.bit()? {
            let v = self.bits(root_bits)? as u8;
            if v >= root {
                return Err(IfpError::Invalid("enumeration root index"));
            }
            Ok(v)
        } else {
            if self.bit()? {
                return Err(IfpError::Invalid("large extension index"));
            }
            Ok(root + self.bits(6)? as u8)
        }
    }
    /// Unconstrained length determinant (aligned). Fragmented lengths are rejected.
    pub(crate) fn length(&mut self) -> Result<usize, IfpError> {
        let b = self.bytes(1)?[0];
        if b & 0x80 == 0 {
            Ok(b as usize)
        } else if b & 0x40 == 0 {
            let b2 = self.bytes(1)?[0];
            Ok((((b & 0x3f) as usize) << 8) | b2 as usize)
        } else {
            Err(IfpError::Invalid("fragmented length"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(p: &IfpPacket, v: u8) -> Vec<u8> {
        p.encode(v).unwrap()
    }

    #[test]
    fn indicator_vectors() {
        // [present=0][choice=0][ext=0][4-bit index][pad]
        for v in 0..=3 {
            assert_eq!(enc(&IfpPacket::indicator(Indicator::NoSignal), v), [0x00]);
            assert_eq!(enc(&IfpPacket::indicator(Indicator::Cng), v), [0x02]);
            assert_eq!(enc(&IfpPacket::indicator(Indicator::Ced), v), [0x04]);
            assert_eq!(
                enc(&IfpPacket::indicator(Indicator::V21Preamble), v),
                [0x06]
            );
            assert_eq!(
                enc(&IfpPacket::indicator(Indicator::V29_9600Training), v),
                [0x0E]
            );
            assert_eq!(
                enc(&IfpPacket::indicator(Indicator::V17_14400LongTraining), v),
                [0x1E]
            );
        }
        // Extension: [0][0][ext=1][small=0][6-bit (16-16)] = 0010 0000 00.. -> 20 00
        assert_eq!(
            enc(&IfpPacket::indicator(Indicator::V8Ansam), 3),
            [0x20, 0x00]
        );
        // v33-14400-training = ext index 6: 0010 0001 10.. -> 21 80
        assert_eq!(
            enc(&IfpPacket::indicator(Indicator::V33_14400Training), 2),
            [0x21, 0x80]
        );
        assert!(IfpPacket::indicator(Indicator::V8Ansam).encode(0).is_err());
    }

    #[test]
    fn data_vectors() {
        // V.21 data, one hdlc-data field with 0xFF:
        // [1][1][0][0000] pad -> C0 ; count 01 ; [1][0][000] pad -> 80 ; len-1 = 00 00 ; FF
        let p = IfpPacket::data(
            DataType::V21,
            vec![DataField::new(FieldType::HdlcData, [0xFF])],
        );
        for v in 1..=3 {
            assert_eq!(enc(&p, v), [0xC0, 0x01, 0x80, 0x00, 0x00, 0xFF]);
        }
        // Version 0: [1][000] -> 80 as well for hdlc-data.
        assert_eq!(enc(&p, 0), [0xC0, 0x01, 0x80, 0x00, 0x00, 0xFF]);

        // V.21 hdlc-fcs-OK-sig-end without data: v1+: [0][0][100] -> 0x20; v0: [0][100] -> 0x40.
        let p = IfpPacket::data(
            DataType::V21,
            vec![DataField::empty(FieldType::HdlcFcsOkSigEnd)],
        );
        assert_eq!(enc(&p, 2), [0xC0, 0x01, 0x20]);
        assert_eq!(enc(&p, 0), [0xC0, 0x01, 0x40]);

        // V.17 14400 t4-non-ecm-data [0x00, 0x01]: type byte [1][1][0][1000] -> 0xD0.
        let p = IfpPacket::data(
            DataType::V17_14400,
            vec![DataField::new(FieldType::T4NonEcmData, [0x00, 0x01])],
        );
        assert_eq!(enc(&p, 3), [0xD0, 0x01, 0xB0, 0x00, 0x01, 0x00, 0x01]);
        assert_eq!(enc(&p, 0), [0xD0, 0x01, 0xE0, 0x00, 0x01, 0x00, 0x01]);

        // Two data-less fields, version 0: nibble packed -> [0][010][0][001] = 0x21.
        let p = IfpPacket::data(
            DataType::V21,
            vec![
                DataField::empty(FieldType::HdlcFcsOk),
                DataField::empty(FieldType::HdlcSigEnd),
            ],
        );
        assert_eq!(enc(&p, 0), [0xC0, 0x02, 0x21]);
        assert_eq!(enc(&p, 1), [0xC0, 0x02, 0x10, 0x08]);

        // Data packet without data-field: [0][1][0][0001] pad -> 0x42
        let p = IfpPacket::data(DataType::V27_2400, vec![]);
        assert_eq!(enc(&p, 2), [0x42]);
    }

    #[test]
    fn roundtrip_all() {
        for v in 0..=3u8 {
            for i in 0..23 {
                let ind = Indicator::from_index(i).unwrap();
                let p = IfpPacket::indicator(ind);
                match p.encode(v) {
                    Ok(b) => assert_eq!(IfpPacket::decode(&b, v).unwrap(), p),
                    Err(_) => assert!(v == 0 && ind.is_extension()),
                }
            }
            for d in 0..15 {
                let dt = DataType::from_index(d).unwrap();
                if v == 0 && dt.is_extension() {
                    continue;
                }
                let mut fields = Vec::new();
                for f in 0..12 {
                    let ft = FieldType::from_index(f).unwrap();
                    if v == 0 && ft.is_extension() {
                        continue;
                    }
                    // mix of fields with and without data
                    let data: Vec<u8> = if f % 3 == 1 {
                        vec![]
                    } else {
                        (0..(f * 7 + 1)).collect()
                    };
                    fields.push(DataField {
                        field_type: ft,
                        data,
                    });
                    fields.push(DataField::empty(ft));
                }
                let p = IfpPacket::data(dt, fields);
                let b = p.encode(v).unwrap();
                assert_eq!(
                    IfpPacket::decode(&b, v).unwrap(),
                    p,
                    "version {v} type {dt}"
                );
            }
        }
    }

    #[test]
    fn long_field_and_many_fields() {
        let data: Vec<u8> = (0..3000u32).map(|i| i as u8).collect();
        let mut fields = vec![DataField::new(FieldType::T4NonEcmData, data)];
        for _ in 0..200 {
            fields.push(DataField::new(FieldType::T4NonEcmData, [1, 2, 3]));
        }
        let p = IfpPacket::data(DataType::V29_9600, fields);
        let b = p.encode(2).unwrap();
        assert_eq!(b[1], 0x80); // two-octet length determinant: 201 = 0x80 0xC9
        assert_eq!(b[2], 0xC9);
        assert_eq!(IfpPacket::decode(&b, 2).unwrap(), p);
    }

    #[test]
    fn decode_errors_and_trailing_bytes() {
        assert_eq!(IfpPacket::decode(&[], 0), Err(IfpError::Truncated));
        // root index 9..15 of t30-data is invalid
        assert!(IfpPacket::decode(&[0x52], 2).is_err());
        // truncated field data
        assert!(IfpPacket::decode(&[0xC0, 0x01, 0x80, 0x00, 0x05, 0xFF], 2).is_err());
        // trailing zeros (FEC recovery) are ignored
        assert_eq!(
            IfpPacket::decode(&[0x04, 0, 0, 0], 2).unwrap(),
            IfpPacket::indicator(Indicator::Ced)
        );
    }
}
