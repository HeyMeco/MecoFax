//! Raster image loading (PNG, JPEG, GIF, BMP, WebP) with DPI metadata and EXIF
//! orientation.

use crate::RenderError;
use crate::gray::Gray;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::io::Cursor;

/// Default resolution assumed for images without (plausible) DPI metadata.
pub(crate) const DEFAULT_DPI: f64 = 200.0;

pub(crate) fn sniff(d: &[u8]) -> Option<ImageFormat> {
    if d.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if d.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if d.starts_with(b"GIF87a") || d.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if d.starts_with(b"BM") && d.len() > 26 {
        Some(ImageFormat::Bmp)
    } else if d.len() > 12 && &d[0..4] == b"RIFF" && &d[8..12] == b"WEBP" {
        Some(ImageFormat::WebP)
    } else {
        None
    }
}

/// Decode an image to grayscale (alpha composited onto white), honouring EXIF
/// orientation. Returns the image and its (x, y) resolution in dpi.
pub(crate) fn decode(d: &[u8], format: ImageFormat) -> Result<(Gray, (f64, f64)), RenderError> {
    let inv = |e: image::ImageError| RenderError::Invalid(format!("image: {e}"));
    let mut reader = ImageReader::with_format(Cursor::new(d), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(768 * 1024 * 1024);
    limits.max_image_width = Some(30_000);
    limits.max_image_height = Some(30_000);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(inv)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(inv)?;
    img.apply_orientation(orientation);
    let mut dpi = dpi(d, format).unwrap_or((DEFAULT_DPI, DEFAULT_DPI));
    // A 90° EXIF rotation swaps the axes.
    use image::metadata::Orientation::*;
    if matches!(
        orientation,
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH
    ) {
        dpi = (dpi.1, dpi.0);
    }
    Ok((to_gray(&img), dpi))
}

pub(crate) fn to_gray(img: &DynamicImage) -> Gray {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut g = Gray::new(w, h, 255);
    for (d, p) in g.data.iter_mut().zip(rgba.pixels()) {
        let [r, gg, b, a] = p.0;
        let lum = (r as u32 * 77 + gg as u32 * 150 + b as u32 * 29) >> 8;
        // Composite onto white.
        let v = (lum * a as u32 + 255 * (255 - a as u32)) / 255;
        *d = v as u8;
    }
    g
}

fn plausible(x: f64, y: f64) -> Option<(f64, f64)> {
    let ok = |v: f64| (30.0..=2400.0).contains(&v);
    if ok(x) && ok(y) { Some((x, y)) } else { None }
}

/// Read the resolution from PNG pHYs, JPEG JFIF/EXIF or BMP headers.
fn dpi(d: &[u8], format: ImageFormat) -> Option<(f64, f64)> {
    match format {
        ImageFormat::Png => {
            let mut off = 8;
            while off + 8 <= d.len() {
                let len = u32::from_be_bytes(d[off..off + 4].try_into().ok()?) as usize;
                let typ = &d[off + 4..off + 8];
                if typ == b"pHYs" && len >= 9 && off + 17 <= d.len() {
                    let x = u32::from_be_bytes(d[off + 8..off + 12].try_into().ok()?) as f64;
                    let y = u32::from_be_bytes(d[off + 12..off + 16].try_into().ok()?) as f64;
                    if d[off + 16] == 1 {
                        return plausible(x * 0.0254, y * 0.0254);
                    }
                    return None;
                }
                if typ == b"IDAT" || typ == b"IEND" {
                    return None;
                }
                off += 12 + len;
            }
            None
        }
        ImageFormat::Jpeg => {
            let mut off = 2;
            while off + 4 <= d.len() && d[off] == 0xFF {
                let marker = d[off + 1];
                let len = u16::from_be_bytes([d[off + 2], d[off + 3]]) as usize;
                let seg = d.get(off + 4..off + 2 + len)?;
                if marker == 0xE0 && seg.starts_with(b"JFIF\0") && seg.len() >= 12 {
                    let unit = seg[7];
                    let x = u16::from_be_bytes([seg[8], seg[9]]) as f64;
                    let y = u16::from_be_bytes([seg[10], seg[11]]) as f64;
                    match unit {
                        1 => return plausible(x, y),
                        2 => return plausible(x * 2.54, y * 2.54),
                        _ => {}
                    }
                }
                if marker == 0xE1
                    && seg.starts_with(b"Exif\0\0")
                    && let Some(r) = exif_dpi(&seg[6..])
                {
                    return Some(r);
                }
                if marker == 0xDA {
                    break;
                }
                off += 2 + len;
            }
            None
        }
        ImageFormat::Bmp => {
            if d.len() < 46 {
                return None;
            }
            let x = i32::from_le_bytes(d[38..42].try_into().ok()?) as f64;
            let y = i32::from_le_bytes(d[42..46].try_into().ok()?) as f64;
            plausible(x * 0.0254, y * 0.0254)
        }
        _ => None,
    }
}

/// XResolution/YResolution from an EXIF (TIFF-structured) block. 72 dpi is the usual
/// meaningless camera default and is ignored.
fn exif_dpi(t: &[u8]) -> Option<(f64, f64)> {
    let pages = crate::tiff::parse_ifds(t).ok()?;
    let p = pages.first()?;
    let (x, y) = p.dpi()?;
    if (x - 72.0).abs() < 0.5 && (y - 72.0).abs() < 0.5 {
        return None;
    }
    plausible(x, y)
}
