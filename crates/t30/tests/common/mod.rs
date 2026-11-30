//! Shared test helpers: a trivial page codec and synthetic pages.
#![allow(dead_code)]

use mecofax_t30::{DecodeResult, PageCodec};
use mecofax_t4::{Bitmap, Compression, DecodeError, EncodeOptions, Resolution};

/// "Raw" page codec: header (compression, width, height) and every row followed by a
/// checksum octet, so corrupted rows can be detected and counted.
#[derive(Debug, Default)]
pub struct RawCodec;

fn tag(c: Compression) -> u8 {
    match c {
        Compression::MH => 1,
        Compression::MR => 2,
        Compression::MMR => 3,
    }
}

fn row_sum(row: &[u8]) -> u8 {
    row.iter().fold(0x5Au8, |a, &b| a.wrapping_mul(31).wrapping_add(b))
}

impl PageCodec for RawCodec {
    fn encode(&self, page: &Bitmap, opts: &EncodeOptions) -> Vec<u8> {
        let mut v = vec![0xA5, tag(opts.compression)];
        v.extend_from_slice(&(page.width as u16).to_le_bytes());
        v.extend_from_slice(&(page.height as u16).to_le_bytes());
        let hs = row_sum(&v);
        v.push(hs);
        for y in 0..page.height {
            let row = page.row(y);
            v.extend_from_slice(row);
            v.push(row_sum(row));
        }
        v
    }

    fn decode(
        &self,
        data: &[u8],
        compression: Compression,
        width: u32,
        resolution: Resolution,
    ) -> Result<DecodeResult, DecodeError> {
        if data.len() < 7 || data[0] != 0xA5 || row_sum(&data[..6]) != data[6] {
            return Err(DecodeError::InvalidCode { row: 0 });
        }
        if data[1] != tag(compression) {
            return Err(DecodeError::InvalidCode { row: 0 });
        }
        let w = u16::from_le_bytes([data[2], data[3]]) as u32;
        let h = u16::from_le_bytes([data[4], data[5]]) as u32;
        if w != width {
            return Err(DecodeError::InvalidCode { row: 0 });
        }
        let mut bm = Bitmap::new(w, h, resolution);
        let stride = bm.stride();
        let mut bad = 0;
        let mut pos = 7;
        for y in 0..h {
            let ok = pos + stride < data.len()
                && row_sum(&data[pos..pos + stride]) == data[pos + stride];
            if ok {
                bm.row_mut(y).copy_from_slice(&data[pos..pos + stride]);
            } else {
                bad += 1;
                if y > 0 {
                    let prev = bm.row(y - 1).to_vec();
                    bm.row_mut(y).copy_from_slice(&prev);
                }
            }
            pos += stride + 1;
        }
        Ok(DecodeResult { bitmap: bm, bad_rows: bad })
    }
}

/// A synthetic page with a recognisable pattern depending on `seed`.
pub fn test_page(seed: u32, width: u32, height: u32, res: Resolution) -> Bitmap {
    let mut b = Bitmap::new(width, height, res);
    for y in 0..height {
        for x in 0..width {
            let v = (x / 8 + y * 3 + seed * 7).is_multiple_of(11) || (x + y + seed).is_multiple_of(97);
            if v {
                b.set(x, y, true);
            }
        }
    }
    b
}
