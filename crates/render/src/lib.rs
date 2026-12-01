//! Turns user documents into fax pages and fax pages into previews and PDFs.
//!
//! All output pages are A4 fax bitmaps: 1728 px wide at 204 dpi, height according to the
//! resolution (A4 297 mm: 1143 lines standard, 2287 fine, 4573 superfine).
#![forbid(unsafe_code)]

mod canvas;
mod cover;
mod gray;
mod images;
mod output;
pub mod par;
mod pdf;
mod textdoc;
mod tiff;

use gray::Gray;
use mecofax_t4::{Bitmap, Resolution};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("unsupported file type")]
    Unsupported,
    #[error("the document is encrypted or password protected")]
    Encrypted,
    #[error("the document could not be read: {0}")]
    Invalid(String),
    #[error("the document has no pages")]
    Empty,
}

/// Kind of input detected from content (magic bytes), falling back to file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Pdf,
    /// PNG, JPEG, GIF, BMP, WebP, multi-page TIFF (incl. fax TIFF G3/G4).
    Image,
    /// Plain UTF-8 text.
    Text,
}

/// Page rotation applied before fitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Rotation {
    #[default]
    #[serde(rename = "0")]
    R0,
    #[serde(rename = "90")]
    R90,
    #[serde(rename = "180")]
    R180,
    #[serde(rename = "270")]
    R270,
}

impl Rotation {
    /// Clockwise quarter turns.
    fn quarter_turns(self) -> u32 {
        match self {
            Rotation::R0 => 0,
            Rotation::R90 => 1,
            Rotation::R180 => 2,
            Rotation::R270 => 3,
        }
    }
}

/// Grayscale → black/white conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dither {
    /// Fixed threshold — best for text documents (default).
    #[default]
    Threshold,
    /// Floyd–Steinberg error diffusion — best for photos.
    FloydSteinberg,
    /// Ordered 8×8 Bayer dithering.
    Ordered,
}

/// How a page is scaled onto the A4 fax page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Scale to fit inside A4 keeping aspect ratio, centered (default).
    #[default]
    Contain,
    /// Scale to page width; long pages are split over several fax pages (images/text only).
    Width,
    /// Use the physical size of the source (PDF points / image DPI), centered; downscale
    /// if too large.
    Actual,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RasterOptions {
    pub resolution: Resolution,
    pub dither: Dither,
    /// Threshold for `Dither::Threshold`, 0–255 (pixels darker than this become black).
    pub threshold: u8,
    /// Brightness/contrast adjustments, -100..100 (0 = unchanged).
    pub brightness: i8,
    pub contrast: i8,
    pub fit: Fit,
    pub rotation: Rotation,
    /// Auto-rotate landscape pages to portrait.
    pub auto_rotate: bool,
    /// Keep the top ~5 mm of the page (where [`draw_header`] prints the header line) free
    /// of document content when fitting PDFs and images.
    #[serde(default = "default_true")]
    pub reserve_header_band: bool,
}
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

impl Default for RasterOptions {
    fn default() -> Self {
        Self {
            resolution: Resolution::Fine,
            dither: Dither::Threshold,
            threshold: 160,
            brightness: 0,
            contrast: 0,
            fit: Fit::Contain,
            rotation: Rotation::R0,
            auto_rotate: true,
            reserve_header_band: true,
        }
    }
}

/// Width of an output fax page in pixels.
pub const PAGE_WIDTH: u32 = mecofax_t4::WIDTH_A4;

/// Height of an A4 fax page in lines at the given resolution.
pub fn page_height(resolution: Resolution) -> u32 {
    match resolution {
        Resolution::Standard => 1143,
        Resolution::Fine => 2287,
        Resolution::SuperFine | Resolution::UltraFine => 4573,
    }
}

/// Maximum number of fax pages one source page may be split into (`Fit::Width`).
const MAX_SPLIT_PAGES: f64 = 20.0;
/// Margin around raster images (mm).
const IMAGE_MARGIN_MM: f64 = 5.0;

enum Inner {
    Pdf(pdf::PdfDoc),
    Image {
        gray: Gray,
        dpi: (f64, f64),
    },
    Tiff {
        bytes: Arc<Vec<u8>>,
        pages: Vec<tiff::TiffPage>,
    },
    Text(textdoc::TextDoc),
}

/// A loaded user document.
pub struct SourceDocument {
    pub kind: SourceKind,
    inner: Inner,
}

impl std::fmt::Debug for SourceDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceDocument")
            .field("kind", &self.kind)
            .field("pages", &self.page_count())
            .finish()
    }
}

fn extension(filename: Option<&str>) -> String {
    filename
        .and_then(|f| f.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()))
        .unwrap_or_default()
}

/// Decode bytes as text: UTF-8 (optionally with BOM), UTF-16 with BOM, or — only when
/// `latin1_ok` — Windows-1252/Latin-1. Returns `None` for binary data.
fn decode_text(bytes: &[u8], latin1_ok: bool) -> Option<String> {
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()?
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_string()
    } else if latin1_ok {
        bytes.iter().map(|&b| b as char).collect()
    } else {
        return None;
    };
    // Mostly printable: allow tabs, newlines, form feeds.
    let total = text.chars().count().max(1);
    let bad = text
        .chars()
        .filter(|&c| {
            (c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{0C}')) || c == '\u{FFFD}'
        })
        .count();
    if bad * 100 > total { None } else { Some(text) }
}

impl SourceDocument {
    /// Load from bytes. `filename` is only a hint for type detection.
    pub fn load(bytes: Vec<u8>, filename: Option<&str>) -> Result<Self, RenderError> {
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Err(RenderError::Empty);
        }
        let head = &bytes[..bytes.len().min(1024)];
        if head.windows(5).any(|w| w == b"%PDF-") {
            let doc = pdf::load(Arc::new(bytes))?;
            return Ok(Self {
                kind: SourceKind::Pdf,
                inner: Inner::Pdf(doc),
            });
        }
        if tiff::is_tiff(&bytes) {
            let pages = tiff::parse(&bytes)?;
            let bytes = Arc::new(bytes);
            // Validate the first page.
            let first = &pages[0];
            if first.is_fax() {
                tiff::decode_fax_page(&bytes, first)?;
            } else {
                tiff::decode_other_page(&bytes, 0)?;
            }
            return Ok(Self {
                kind: SourceKind::Image,
                inner: Inner::Tiff { bytes, pages },
            });
        }
        if let Some(format) = images::sniff(&bytes) {
            let (gray, dpi) = images::decode(&bytes, format)?;
            if gray.w == 0 || gray.h == 0 {
                return Err(RenderError::Empty);
            }
            return Ok(Self {
                kind: SourceKind::Image,
                inner: Inner::Image { gray, dpi },
            });
        }
        let ext = extension(filename);
        let text_ext = matches!(
            ext.as_str(),
            "txt" | "text" | "log" | "csv" | "md" | "asc" | "eml" | ""
        );
        if let Some(text) = decode_text(&bytes, text_ext && !ext.is_empty()) {
            let doc = textdoc::layout(&text);
            if doc.pages.is_empty() {
                return Err(RenderError::Empty);
            }
            return Ok(Self {
                kind: SourceKind::Text,
                inner: Inner::Text(doc),
            });
        }
        match ext.as_str() {
            "pdf" | "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" => Err(
                RenderError::Invalid(format!("the file is not a valid .{ext} file")),
            ),
            _ => Err(RenderError::Unsupported),
        }
    }

    /// Number of source pages (for text/`Fit::Width`, the number of *fax* pages may be
    /// larger — use `rasterize` output length).
    pub fn page_count(&self) -> usize {
        match &self.inner {
            Inner::Pdf(d) => d.page_count(),
            Inner::Image { .. } => 1,
            Inner::Tiff { pages, .. } => pages.len(),
            Inner::Text(t) => t.pages.len(),
        }
    }

    /// Rasterize one source page to one or more fax pages.
    pub fn rasterize(
        &self,
        index: usize,
        opts: &RasterOptions,
    ) -> Result<Vec<Bitmap>, RenderError> {
        if index >= self.page_count() {
            return Err(RenderError::Invalid(format!(
                "page {} does not exist",
                index + 1
            )));
        }
        let mut opts = *opts;
        if opts.resolution == Resolution::UltraFine {
            opts.resolution = Resolution::SuperFine;
        }
        match &self.inner {
            Inner::Pdf(d) => {
                let (w, h) = d.page_size(index);
                let render = |rw: u32, rh: u32| d.render(index, rw, rh);
                layout_and_render(
                    Source::Vector {
                        w_pt: w as f64,
                        h_pt: h as f64,
                        render: &render,
                    },
                    &opts,
                    Margins::none(&opts),
                )
            }
            Inner::Image { gray, dpi } => layout_and_render(
                Source::Raster { gray, dpi: *dpi },
                &opts,
                Margins::image(&opts),
            ),
            Inner::Tiff { bytes, pages } => {
                let p = &pages[index];
                if p.is_fax() {
                    let bitmap = tiff::decode_fax_page(bytes, p)?;
                    let dpi = p.dpi().unwrap_or((204.0, bitmap.resolution.dpi_y() as f64));
                    if let Some(pages) = fax_passthrough(&bitmap, dpi, &opts) {
                        return Ok(pages);
                    }
                    let gray = Gray::from_bitmap(&bitmap);
                    layout_and_render(
                        Source::Raster { gray: &gray, dpi },
                        &opts,
                        Margins::none(&opts),
                    )
                } else {
                    let gray = tiff::decode_other_page(bytes, index)?;
                    let dpi = p
                        .dpi()
                        .unwrap_or((images::DEFAULT_DPI, images::DEFAULT_DPI));
                    layout_and_render(
                        Source::Raster { gray: &gray, dpi },
                        &opts,
                        Margins::image(&opts),
                    )
                }
            }
            Inner::Text(t) => {
                let render = |rw: u32, rh: u32| Ok(t.render(index, rw, rh));
                // Text pages carry their own margins and are typeset at their natural size.
                let mut o = opts;
                o.fit = Fit::Contain;
                o.reserve_header_band = false;
                layout_and_render(
                    Source::Vector {
                        w_pt: textdoc::A4_W_PT as f64,
                        h_pt: textdoc::A4_H_PT as f64,
                        render: &render,
                    },
                    &o,
                    Margins::none(&o),
                )
            }
        }
    }
}

type RenderFn<'a> = &'a dyn Fn(u32, u32) -> Result<Gray, RenderError>;

enum Source<'a> {
    /// Rendered on demand at any pixel size (PDF pages, text pages).
    Vector {
        w_pt: f64,
        h_pt: f64,
        render: RenderFn<'a>,
    },
    /// Pixel image with resolution (dpi x, y).
    Raster { gray: &'a Gray, dpi: (f64, f64) },
}

/// Free space around content, in device pixels.
struct Margins {
    x: u32,
    top: u32,
    bottom: u32,
}

impl Margins {
    fn band(opts: &RasterOptions) -> u32 {
        if opts.reserve_header_band {
            mm_to_rows(cover::HEADER_BAND_MM as f64, opts.resolution)
        } else {
            0
        }
    }
    fn none(opts: &RasterOptions) -> Self {
        Self {
            x: 0,
            top: Self::band(opts),
            bottom: 0,
        }
    }
    fn image(opts: &RasterOptions) -> Self {
        let m = mm_to_rows(IMAGE_MARGIN_MM, opts.resolution);
        Self {
            x: (IMAGE_MARGIN_MM / 25.4 * 204.0).round() as u32,
            top: m.max(Self::band(opts) + m / 2),
            bottom: m,
        }
    }
}

fn mm_to_rows(mm: f64, res: Resolution) -> u32 {
    (mm / 25.4 * res.dpi_y() as f64).round() as u32
}

/// A received/forwarded fax page at 204 dpi and A4 width is reused without resampling.
fn fax_passthrough(bitmap: &Bitmap, dpi: (f64, f64), opts: &RasterOptions) -> Option<Vec<Bitmap>> {
    if opts.rotation != Rotation::R0 || (dpi.0 - 204.0).abs() > 12.0 || bitmap.width != PAGE_WIDTH {
        return None;
    }
    if opts.brightness != 0 || opts.contrast != 0 {
        return None;
    }
    let converted = bitmap.convert_resolution(opts.resolution);
    let h = page_height(opts.resolution);
    if converted.height as f64 > h as f64 * 1.03 {
        return None;
    }
    let mut page = Bitmap::new(PAGE_WIDTH, h, opts.resolution);
    let n = converted.height.min(h) as usize * page.stride();
    page.data[..n].copy_from_slice(&converted.data[..n]);
    Some(vec![page])
}

fn layout_and_render(
    src: Source<'_>,
    opts: &RasterOptions,
    m: Margins,
) -> Result<Vec<Bitmap>, RenderError> {
    let res = opts.resolution;
    let page_h = page_height(res);
    let (w_pt, h_pt) = match &src {
        Source::Vector { w_pt, h_pt, .. } => (*w_pt, *h_pt),
        Source::Raster { gray, dpi } => {
            (gray.w as f64 / dpi.0 * 72.0, gray.h as f64 / dpi.1 * 72.0)
        }
    };
    let mut rot = opts.rotation.quarter_turns();
    let (mut fw, mut fh) = if rot % 2 == 1 {
        (h_pt, w_pt)
    } else {
        (w_pt, h_pt)
    };
    if opts.auto_rotate && fw > fh * 1.05 {
        // Landscape: rotate counter-clockwise so the top of the content is on the left.
        rot = (rot + 3) % 4;
        std::mem::swap(&mut fw, &mut fh);
    }
    let avail_w = (PAGE_WIDTH - 2 * m.x) as f64;
    let avail_h = (page_h - m.top - m.bottom) as f64;
    let nat_w = fw / 72.0 * 204.0;
    let nat_h = fh / 72.0 * res.dpi_y() as f64;
    let contain = (avail_w / nat_w).min(avail_h / nat_h);
    let k = match opts.fit {
        Fit::Contain => contain,
        Fit::Width => (avail_w / nat_w).min(avail_h * MAX_SPLIT_PAGES / nat_h),
        Fit::Actual => contain.min(1.0),
    };
    let tw = ((nat_w * k).round() as u32).clamp(1, PAGE_WIDTH);
    let th = ((nat_h * k).round() as u32).max(1);
    if th > u16::MAX as u32 {
        return Err(RenderError::Invalid("page too long".into()));
    }
    let gray = match src {
        Source::Vector { render, .. } => {
            let (rw, rh) = if rot % 2 == 1 { (th, tw) } else { (tw, th) };
            render(rw, rh)?.rotate(rot)
        }
        Source::Raster { gray, .. } => {
            // Rotate after downscaling when shrinking (cheaper), before otherwise.
            let (rw, rh) = if rot % 2 == 1 { (th, tw) } else { (tw, th) };
            gray.resample(rw, rh).rotate(rot)
        }
    };
    let avail_h = avail_h as u32;
    let x0 = ((PAGE_WIDTH - gray.w) / 2) as i64;
    let mut out = Vec::new();
    if gray.h <= avail_h + 1 {
        let y0 = match opts.fit {
            Fit::Width => m.top,
            _ => m.top + avail_h.saturating_sub(gray.h) / 2,
        };
        let mut page = Bitmap::new(PAGE_WIDTH, page_h, res);
        gray::dither_into(&gray, opts, &mut page, x0, y0 as i64);
        out.push(page);
    } else {
        for (s, e) in split_points(&gray, avail_h) {
            let piece = gray.crop_rows(s, e);
            let mut page = Bitmap::new(PAGE_WIDTH, page_h, res);
            gray::dither_into(&piece, opts, &mut page, x0, m.top as i64);
            out.push(page);
        }
    }
    Ok(out)
}

/// Split a tall image into pieces of at most `max_h` rows, cutting at the whitest row in
/// the last eighth of each piece so that text lines are not cut in half.
fn split_points(g: &Gray, max_h: u32) -> Vec<(u32, u32)> {
    let darkness: Vec<u64> = (0..g.h)
        .map(|y| g.row(y).iter().map(|&v| 255 - v as u64).sum())
        .collect();
    let mut out = Vec::new();
    let mut s = 0;
    while s < g.h {
        let mut e = (s + max_h).min(g.h);
        if e < g.h {
            let lo = e - max_h / 8;
            // Prefer the latest row with minimal darkness.
            let mut best = e;
            let mut best_d = u64::MAX;
            for y in (lo..e).rev() {
                if darkness[y as usize] < best_d {
                    best_d = darkness[y as usize];
                    best = y + 1;
                    if best_d == 0 {
                        break;
                    }
                }
            }
            e = best.max(s + 1);
        }
        out.push((s, e));
        s = e;
    }
    out
}

/// The fax header line printed at the top of every sent page (like a fax machine's TTI):
/// e.g. "30.11.2026 14:05   MecoFax GmbH  +49 30 1234567      Seite 1/3".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderLine {
    pub left: String,
    pub center: String,
    pub right: String,
}

/// Draw a header line into the top margin of the page (~4 mm band, small font). The band
/// is cleared to white first.
pub fn draw_header(page: &mut Bitmap, header: &HeaderLine) {
    cover::draw_header(page, header)
}

/// Content of a cover page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CoverPage {
    /// UI language: "de" or "en" (labels like "An/To", "Von/From", "Seiten/Pages").
    pub language: String,
    pub to_name: String,
    pub to_company: String,
    pub to_number: String,
    pub from_name: String,
    pub from_company: String,
    pub from_number: String,
    pub from_email: String,
    pub subject: String,
    pub message: String,
    pub date: String,
    /// Total pages including the cover page.
    pub total_pages: u32,
    /// Optional logo (PNG/JPEG bytes) shown top right.
    #[serde(skip)]
    pub logo: Option<Vec<u8>>,
}

/// Render a cover page as a fax page.
pub fn render_cover_page(cover: &CoverPage, resolution: Resolution) -> Bitmap {
    cover::render_cover_page(cover, resolution)
}

/// Render a PNG preview of a fax page with correct aspect ratio (standard resolution pages
/// are stretched vertically), anti-aliased (grayscale) when downscaling, at the given
/// target width in pixels (height follows A4 aspect).
pub fn preview_png(page: &Bitmap, width: u32) -> Vec<u8> {
    output::preview_png(page, width)
}

/// Metadata written into generated PDFs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfMeta {
    pub title: String,
    pub author: String,
    pub subject: String,
}

/// Create a PDF from fax pages (CCITT G4 compressed images, page size from resolution).
pub fn pages_to_pdf(pages: &[Bitmap], meta: &PdfMeta) -> Vec<u8> {
    output::pages_to_pdf(pages, meta)
}

/// Create a multi-page TIFF (Class F style, G4) from fax pages.
pub fn pages_to_tiff(pages: &[Bitmap]) -> Vec<u8> {
    tiff::write(pages)
}

/// Read the pages of a fax TIFF (or any TIFF) back as fax bitmaps without resampling where
/// possible (CCITT pages are returned as stored, other pages are rasterized like images).
pub fn tiff_to_pages(bytes: &[u8]) -> Result<Vec<Bitmap>, RenderError> {
    let pages = tiff::parse(bytes)?;
    let mut out = Vec::with_capacity(pages.len());
    for (i, p) in pages.iter().enumerate() {
        if p.is_fax() {
            out.push(tiff::decode_fax_page(bytes, p)?);
        } else {
            let gray = tiff::decode_other_page(bytes, i)?;
            let dpi = p
                .dpi()
                .unwrap_or((images::DEFAULT_DPI, images::DEFAULT_DPI));
            out.extend(layout_and_render(
                Source::Raster { gray: &gray, dpi },
                &RasterOptions::default(),
                Margins::none(&RasterOptions::default()),
            )?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_document_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<SourceDocument>();
    }
}
