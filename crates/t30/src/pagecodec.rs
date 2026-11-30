//! Page coding hook used by the session (so tests and alternative codecs can be injected).
use mecofax_t4::codec::DecodeResult;
use mecofax_t4::{Bitmap, Compression, DecodeError, EncodeOptions, Resolution};

/// Encodes pages to and decodes pages from the T.4/T.6 bit stream (LSB first).
///
/// The default implementation [`T4Codec`] uses `mecofax_t4`. Tests may inject a trivial
/// codec through [`crate::Config::codec`].
pub trait PageCodec: Send + Sync {
    fn encode(&self, page: &Bitmap, opts: &EncodeOptions) -> Vec<u8>;
    fn decode(
        &self,
        data: &[u8],
        compression: Compression,
        width: u32,
        resolution: Resolution,
    ) -> Result<DecodeResult, DecodeError>;
}

impl std::fmt::Debug for dyn PageCodec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PageCodec")
    }
}

/// The real codec: `mecofax_t4::encode` / `mecofax_t4::decode`.
#[derive(Debug, Clone, Copy, Default)]
pub struct T4Codec;

impl PageCodec for T4Codec {
    fn encode(&self, page: &Bitmap, opts: &EncodeOptions) -> Vec<u8> {
        mecofax_t4::encode(page, opts)
    }
    fn decode(
        &self,
        data: &[u8],
        compression: Compression,
        width: u32,
        resolution: Resolution,
    ) -> Result<DecodeResult, DecodeError> {
        mecofax_t4::decode(data, compression, width, resolution)
    }
}
