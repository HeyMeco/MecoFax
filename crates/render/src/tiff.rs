//! Minimal TIFF reader (page enumeration, CCITT G3/G4 pages decoded with mecofax-t4) and a
//! Class-F-style G4 multi-page TIFF writer.

use crate::RenderError;
use crate::gray::Gray;
use mecofax_t4::{Bitmap, Compression, DecodeOptions, EncodeOptions, Resolution};

const MAX_PAGES: usize = 2000;

/// One TIFF page (image file directory).
#[derive(Debug, Clone, Default)]
pub(crate) struct TiffPage {
    pub width: u32,
    pub height: u32,
    pub compression: u16,
    pub photometric: u16,
    pub fill_order: u16,
    pub bits_per_sample: u16,
    pub samples_per_pixel: u16,
    pub rows_per_strip: u32,
    pub strip_offsets: Vec<u64>,
    pub strip_byte_counts: Vec<u64>,
    pub t4_options: u32,
    pub tiled: bool,
    pub x_res: Option<f64>,
    pub y_res: Option<f64>,
    /// 1 = none, 2 = inch, 3 = cm
    pub res_unit: u16,
}

impl TiffPage {
    pub fn is_fax(&self) -> bool {
        matches!(self.compression, 2..=4) && !self.tiled
    }

    /// Resolution in dots per inch (x, y), if given.
    pub fn dpi(&self) -> Option<(f64, f64)> {
        let (x, y) = (self.x_res?, self.y_res.or(self.x_res)?);
        let f = match self.res_unit {
            3 => 2.54,
            1 => return None,
            _ => 1.0,
        };
        let (x, y) = (x * f, y * f);
        if (10.0..=4800.0).contains(&x) && (10.0..=4800.0).contains(&y) {
            Some((x, y))
        } else {
            None
        }
    }
}

struct Reader<'a> {
    d: &'a [u8],
    le: bool,
}

impl Reader<'_> {
    fn u16(&self, off: usize) -> Option<u16> {
        let b = self.d.get(off..off + 2)?;
        Some(if self.le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }
    fn u32(&self, off: usize) -> Option<u32> {
        let b = self.d.get(off..off + 4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Some(if self.le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        })
    }
    /// Values of an IFD entry as u64 (SHORT, LONG) or f64 pairs for RATIONAL.
    fn values(&self, entry: usize) -> Option<(u16, Vec<u64>)> {
        let typ = self.u16(entry + 2)?;
        let count = self.u32(entry + 4)? as usize;
        let size = match typ {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        if count > 1_000_000 {
            return None;
        }
        let total = size * count;
        let base = if total <= 4 {
            entry + 8
        } else {
            self.u32(entry + 8)? as usize
        };
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let o = base + i * size;
            let v = match typ {
                1 | 2 | 6 | 7 => *self.d.get(o)? as u64,
                3 | 8 => self.u16(o)? as u64,
                4 | 9 => self.u32(o)? as u64,
                5 | 10 => {
                    // Encode rational as f64 bits.
                    let n = self.u32(o)? as f64;
                    let dnm = self.u32(o + 4)? as f64;
                    (if dnm == 0.0 { 0.0 } else { n / dnm }).to_bits()
                }
                _ => return None,
            };
            out.push(v);
        }
        Some((typ, out))
    }
}

pub(crate) fn is_tiff(d: &[u8]) -> bool {
    d.len() >= 8 && (d.starts_with(b"II*\0") || d.starts_with(b"MM\0*"))
}

/// Parse all image pages of a (classic, non-BigTIFF) TIFF file.
pub(crate) fn parse(d: &[u8]) -> Result<Vec<TiffPage>, RenderError> {
    let pages: Vec<TiffPage> = parse_ifds(d)?
        .into_iter()
        .filter(|p| p.width > 0 && p.height > 0)
        .collect();
    if pages.is_empty() {
        return Err(RenderError::Empty);
    }
    Ok(pages)
}

/// Parse all IFDs (including ones without image data, e.g. EXIF blocks).
pub(crate) fn parse_ifds(d: &[u8]) -> Result<Vec<TiffPage>, RenderError> {
    if !is_tiff(d) {
        return Err(RenderError::Invalid("not a TIFF file".into()));
    }
    let r = Reader {
        d,
        le: d[0] == b'I',
    };
    let mut off = r
        .u32(4)
        .ok_or_else(|| RenderError::Invalid("truncated TIFF".into()))? as usize;
    let mut pages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while off != 0 && pages.len() < MAX_PAGES && seen.insert(off) {
        let Some(n) = r.u16(off) else { break };
        let mut p = TiffPage {
            fill_order: 1,
            bits_per_sample: 1,
            samples_per_pixel: 1,
            res_unit: 2,
            ..Default::default()
        };
        p.rows_per_strip = u32::MAX;
        for i in 0..n as usize {
            let e = off + 2 + i * 12;
            let Some(tag) = r.u16(e) else { break };
            let Some((typ, v)) = r.values(e) else {
                continue;
            };
            let first = v.first().copied().unwrap_or(0);
            let rational = || {
                if typ == 5 || typ == 10 {
                    Some(f64::from_bits(first))
                } else {
                    Some(first as f64)
                }
            };
            match tag {
                256 => p.width = first as u32,
                257 => p.height = first as u32,
                258 => p.bits_per_sample = first as u16,
                259 => p.compression = first as u16,
                262 => p.photometric = first as u16,
                266 => p.fill_order = first as u16,
                273 => p.strip_offsets = v,
                277 => p.samples_per_pixel = first as u16,
                278 => p.rows_per_strip = first as u32,
                279 => p.strip_byte_counts = v,
                282 => p.x_res = rational(),
                283 => p.y_res = rational(),
                292 => p.t4_options = first as u32,
                296 => p.res_unit = first as u16,
                322..=325 => p.tiled = true,
                _ => {}
            }
        }
        pages.push(p);
        off = r.u32(off + 2 + n as usize * 12).unwrap_or(0) as usize;
    }
    Ok(pages)
}

/// Map a vertical resolution to the nearest fax resolution.
pub(crate) fn fax_resolution(dpi_y: f64) -> Resolution {
    if dpi_y < 140.0 {
        Resolution::Standard
    } else if dpi_y < 290.0 {
        Resolution::Fine
    } else {
        Resolution::SuperFine
    }
}

/// Decode a CCITT-compressed page with mecofax-t4.
pub(crate) fn decode_fax_page(d: &[u8], p: &TiffPage) -> Result<Bitmap, RenderError> {
    if p.width > 20_000 || p.height > 100_000 {
        return Err(RenderError::Invalid("TIFF page too large".into()));
    }
    let res = fax_resolution(p.dpi().map(|d| d.1).unwrap_or(196.0));
    let mut page = Bitmap::new(p.width, p.height, res);
    let stride = page.stride();
    let rps = p.rows_per_strip.clamp(1, p.height);
    let mut y = 0u32;
    for (i, &off) in p.strip_offsets.iter().enumerate() {
        if y >= p.height {
            break;
        }
        let rows = rps.min(p.height - y);
        let len = p
            .strip_byte_counts
            .get(i)
            .copied()
            .unwrap_or(d.len() as u64);
        let start = (off as usize).min(d.len());
        let end = (start as u64 + len).min(d.len() as u64) as usize;
        let mut strip = d[start..end].to_vec();
        if p.fill_order != 2 {
            mecofax_t4::reverse_bits(&mut strip);
        }
        let compression = match p.compression {
            4 => Compression::MMR,
            3 if p.t4_options & 1 != 0 => Compression::MR,
            _ => Compression::MH,
        };
        let mut o = DecodeOptions::new(compression, p.width, res);
        o.rows = rows;
        if p.compression == 2 {
            o.no_eols = true;
            o.byte_aligned_rows = true;
        }
        let mut result = mecofax_t4::decode_with(&strip, &o);
        // Some writers omit EOLs in G3 TIFFs; retry without them if that decodes better.
        if p.compression == 3 && compression == Compression::MH {
            let bad = result.as_ref().map(|r| r.bad_rows).unwrap_or(u32::MAX);
            if bad > rows / 4 {
                o.no_eols = true;
                if let Ok(alt) = mecofax_t4::decode_with(&strip, &o)
                    && alt.bad_rows < bad
                {
                    result = Ok(alt);
                }
            }
        }
        if let Ok(r) = result {
            let n = (r.bitmap.height.min(rows) as usize) * stride;
            let dst = y as usize * stride;
            page.data[dst..dst + n].copy_from_slice(&r.bitmap.data[..n]);
        } else if i == 0 {
            return Err(RenderError::Invalid(
                "the fax TIFF data could not be decoded".into(),
            ));
        }
        y += rows;
    }
    if p.photometric == 1 {
        // BlackIsZero: the coded "white" runs are black.
        for (i, b) in page.data.iter_mut().enumerate() {
            *b = !*b;
            // Keep padding bits clear.
            if !p.width.is_multiple_of(8) && (i + 1) % stride == 0 {
                *b &= 0xFF << (8 - p.width % 8);
            }
        }
    }
    Ok(page)
}

/// Decode a non-CCITT page with the `tiff` crate.
pub(crate) fn decode_other_page(d: &[u8], index: usize) -> Result<Gray, RenderError> {
    use tiff::ColorType;
    use tiff::decoder::{Decoder, DecodingResult};
    let inv = |e: tiff::TiffError| RenderError::Invalid(format!("TIFF: {e}"));
    let mut dec = Decoder::new(std::io::Cursor::new(d)).map_err(inv)?;
    dec.seek_to_image(index).map_err(inv)?;
    let (w, h) = dec.dimensions().map_err(inv)?;
    if w as u64 * h as u64 > 200_000_000 {
        return Err(RenderError::Invalid("TIFF page too large".into()));
    }
    let ct = dec.colortype().map_err(inv)?;
    let img = dec.read_image().map_err(inv)?;
    if let ColorType::Gray(b) = ct
        && b < 8
    {
        let DecodingResult::U8(v) = img else {
            return Err(RenderError::Unsupported);
        };
        return unpack_gray(&v, w, h, b);
    }
    let n = w as usize * h as usize;
    let samples: Vec<f32> = match img {
        DecodingResult::U8(v) => v.into_iter().map(|x| x as f32 / 255.0).collect(),
        DecodingResult::U16(v) => v.into_iter().map(|x| x as f32 / 65535.0).collect(),
        DecodingResult::F32(v) => v,
        _ => return Err(RenderError::Unsupported),
    };
    let (spp, kind) = match ct {
        ColorType::Gray(_) => (1, 0),
        ColorType::GrayA(_) => (2, 0),
        ColorType::RGB(_) => (3, 1),
        ColorType::RGBA(_) => (4, 1),
        ColorType::CMYK(_) => (4, 2),
        ColorType::CMYKA(_) => (5, 2),
        _ => return Err(RenderError::Unsupported),
    };
    if samples.len() < n * spp {
        return Err(RenderError::Invalid("TIFF: short image data".into()));
    }
    let mut g = Gray::new(w, h, 255);
    for (i, px) in g.data.iter_mut().enumerate() {
        let s = &samples[i * spp..(i + 1) * spp];
        let lum = match kind {
            0 => s[0],
            1 => 0.299 * s[0] + 0.587 * s[1] + 0.114 * s[2],
            _ => {
                let k = 1.0 - s[3];
                0.299 * (1.0 - s[0]) * k + 0.587 * (1.0 - s[1]) * k + 0.114 * (1.0 - s[2]) * k
            }
        };
        let alpha = if (kind == 0 && spp == 2) || (kind == 1 && spp == 4) {
            s[spp - 1]
        } else {
            1.0
        };
        let v = lum * alpha + (1.0 - alpha);
        *px = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    Ok(g)
}

/// Expand packed 1/2/4-bit gray samples (rows padded to whole bytes).
fn unpack_gray(v: &[u8], w: u32, h: u32, bits: u8) -> Result<Gray, RenderError> {
    let bits = bits as usize;
    let row_bytes = (w as usize * bits).div_ceil(8);
    let max = ((1u32 << bits) - 1) as f32;
    let mut g = Gray::new(w, h, 255);
    for y in 0..h as usize {
        let row = v
            .get(y * row_bytes..(y + 1) * row_bytes)
            .ok_or(RenderError::Invalid("TIFF: short data".into()))?;
        for x in 0..w as usize {
            let bit = x * bits;
            let byte = row[bit / 8];
            let val = (byte >> (8 - bits - bit % 8)) & ((1u16 << bits) - 1) as u8;
            g.data[y * w as usize + x] = (val as f32 / max * 255.0).round() as u8;
        }
    }
    Ok(g)
}

/// Write pages as a multi-page TIFF: CCITT T.6 (Compression = 4), FillOrder = 1,
/// WhiteIsZero, one strip per page.
pub(crate) fn write(pages: &[Bitmap]) -> Vec<u8> {
    let mut out: Vec<u8> = b"II*\0".to_vec();
    out.extend_from_slice(&0u32.to_le_bytes()); // first IFD offset, patched below
    let mut prev_next_ptr = 4usize;
    let total = pages.len() as u16;
    for (i, page) in pages.iter().enumerate() {
        let mut data = mecofax_t4::encode(
            page,
            &EncodeOptions {
                compression: Compression::MMR,
                min_bits_per_row: 0,
                end_of_page: true,
            },
        );
        mecofax_t4::reverse_bits(&mut data);
        let strip_off = out.len() as u32;
        out.extend_from_slice(&data);
        if out.len() % 2 == 1 {
            out.push(0);
        }
        // Resolution rationals and software string live before the IFD.
        let xres_off = out.len() as u32;
        let dpi_y = match page.resolution {
            Resolution::Standard => 98,
            Resolution::Fine => 196,
            Resolution::SuperFine | Resolution::UltraFine => 391,
        };
        let dpi_x = page.resolution.dpi_x() as u32;
        for v in [dpi_x, 1, dpi_y, 1] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let yres_off = xres_off + 8;
        let sw_off = out.len() as u32;
        out.extend_from_slice(b"MecoFax\0");
        let ifd_off = out.len() as u32;
        let page_num = (i as u32 & 0xFFFF) | ((total as u32) << 16);
        // (tag, type, count, value)
        let entries: [(u16, u16, u32, u32); 18] = [
            (254, 4, 1, 2),
            (256, 4, 1, page.width),
            (257, 4, 1, page.height),
            (258, 3, 1, 1),
            (259, 3, 1, 4),
            (262, 3, 1, 0),
            (266, 3, 1, 1),
            (273, 4, 1, strip_off),
            (277, 3, 1, 1),
            (278, 4, 1, page.height),
            (279, 4, 1, data.len() as u32),
            (282, 5, 1, xres_off),
            (283, 5, 1, yres_off),
            (284, 3, 1, 1),
            (293, 4, 1, 0),
            (296, 3, 1, 2),
            (297, 3, 2, page_num),
            (305, 2, 8, sw_off),
        ];
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, typ, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out[prev_next_ptr..prev_next_ptr + 4].copy_from_slice(&ifd_off.to_le_bytes());
        prev_next_ptr = out.len();
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out
}
