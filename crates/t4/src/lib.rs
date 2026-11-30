//! Fax page images and T.4/T.6 coding.
//!
//! Bit order of encoded data: the coded bitstream is packed LSB first into bytes, i.e. the
//! first transmitted bit of the T.4 stream is bit 0 of byte 0 (this is the order in which
//! fax modems send octets and the order used by T.38 and by TIFF FillOrder=2). Use
//! [`reverse_bits`] to convert to MSB-first (TIFF FillOrder=1 / PDF CCITTFaxDecode).
#![forbid(unsafe_code)]

mod bitio;
mod bitmap;
pub mod codec;
mod tables;

pub use bitmap::*;
pub use codec::{
    Compression, DecodeError, DecodeOptions, DecodeResult, EncodeOptions, decode, decode_with,
    encode, mr_k_factor,
};

/// Reverse bit order in every byte (LSB-first <-> MSB-first).
pub fn reverse_bits(data: &mut [u8]) {
    for b in data {
        *b = b.reverse_bits();
    }
}
