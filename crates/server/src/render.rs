//! Document rendering behind the [`Renderer`] trait (real impl: `mecofax_render`), the
//! built-in [`SimpleRenderer`] (tests/development), a compact on-disk page store and a tiny
//! PNG encoder.

use std::panic::{AssertUnwindSafe, catch_unwind};

pub use mecofax_render::{
    CoverPage, Dither, Fit, HeaderLine, PdfMeta, RasterOptions, RenderError, Rotation, SourceKind,
};
pub use mecofax_t4::{Bitmap, Resolution, WIDTH_A4};

/// A loaded source document. `Send + Sync` so one parsed document can be shared by
/// rasterization tasks running in parallel.
pub trait Document: Send + Sync {
    fn kind(&self) -> SourceKind;
    fn page_count(&self) -> usize;
    fn rasterize(&self, index: usize, opts: &RasterOptions) -> Result<Vec<Bitmap>, RenderError>;
}

/// Everything the server needs from document rendering.
pub trait Renderer: Send + Sync + 'static {
    fn load(
        &self,
        bytes: Vec<u8>,
        filename: Option<&str>,
    ) -> Result<Box<dyn Document>, RenderError>;
    fn draw_header(&self, page: &mut Bitmap, header: &HeaderLine);
    fn cover_page(&self, cover: &CoverPage, resolution: Resolution) -> Bitmap;
    fn preview_png(&self, page: &Bitmap, width: u32) -> Vec<u8>;
    fn pdf(&self, pages: &[Bitmap], meta: &PdfMeta) -> Vec<u8>;
    fn tiff(&self, pages: &[Bitmap]) -> Vec<u8>;
}

fn panic_msg(p: Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "renderer panicked".into())
}

// ------------------------------------------------------------------ real renderer

/// `mecofax_render` behind the trait. Panics inside the render crate become errors.
pub struct RealRenderer;

struct RealDocument(mecofax_render::SourceDocument);

impl Document for RealDocument {
    fn kind(&self) -> SourceKind {
        self.0.kind
    }
    fn page_count(&self) -> usize {
        catch_unwind(AssertUnwindSafe(|| self.0.page_count())).unwrap_or(0)
    }
    fn rasterize(&self, index: usize, opts: &RasterOptions) -> Result<Vec<Bitmap>, RenderError> {
        catch_unwind(AssertUnwindSafe(|| self.0.rasterize(index, opts)))
            .unwrap_or_else(|p| Err(RenderError::Invalid(panic_msg(p))))
    }
}

impl Renderer for RealRenderer {
    fn load(
        &self,
        bytes: Vec<u8>,
        filename: Option<&str>,
    ) -> Result<Box<dyn Document>, RenderError> {
        let doc = catch_unwind(AssertUnwindSafe(|| {
            mecofax_render::SourceDocument::load(bytes, filename)
        }))
        .unwrap_or_else(|p| Err(RenderError::Invalid(panic_msg(p))))?;
        Ok(Box::new(RealDocument(doc)))
    }
    fn draw_header(&self, page: &mut Bitmap, header: &HeaderLine) {
        if catch_unwind(AssertUnwindSafe(|| {
            mecofax_render::draw_header(page, header)
        }))
        .is_err()
        {
            tracing::error!("draw_header panicked");
        }
    }
    fn cover_page(&self, cover: &CoverPage, resolution: Resolution) -> Bitmap {
        catch_unwind(AssertUnwindSafe(|| {
            mecofax_render::render_cover_page(cover, resolution)
        }))
        .unwrap_or_else(|_| {
            tracing::error!("render_cover_page panicked; using the built-in cover page");
            SimpleRenderer.cover_page(cover, resolution)
        })
    }
    fn preview_png(&self, page: &Bitmap, width: u32) -> Vec<u8> {
        catch_unwind(AssertUnwindSafe(|| {
            mecofax_render::preview_png(page, width)
        }))
        .unwrap_or_else(|_| {
            tracing::error!("preview_png panicked; using the built-in preview");
            SimpleRenderer.preview_png(page, width)
        })
    }
    fn pdf(&self, pages: &[Bitmap], meta: &PdfMeta) -> Vec<u8> {
        catch_unwind(AssertUnwindSafe(|| {
            mecofax_render::pages_to_pdf(pages, meta)
        }))
        .unwrap_or_else(|_| {
            tracing::error!("pages_to_pdf panicked; using the built-in PDF writer");
            SimpleRenderer.pdf(pages, meta)
        })
    }
    fn tiff(&self, pages: &[Bitmap]) -> Vec<u8> {
        catch_unwind(AssertUnwindSafe(|| mecofax_render::pages_to_tiff(pages))).unwrap_or_else(
            |_| {
                tracing::error!("pages_to_tiff panicked; using the built-in TIFF writer");
                SimpleRenderer.tiff(pages)
            },
        )
    }
}

// ------------------------------------------------------------------ simple renderer

/// A small self-contained renderer used in tests and as a development fallback: PNG
/// uploads become patterned pages, text becomes striped "lines", PDFs count `/Type /Page`.
/// Output PDFs/TIFFs are valid but uncompressed.
pub struct SimpleRenderer;

struct SimpleDocument {
    kind: SourceKind,
    pages: usize,
    seed: u32,
}

pub fn page_height(res: Resolution) -> u32 {
    match res {
        Resolution::Standard => 1143,
        Resolution::Fine => 2287,
        Resolution::SuperFine | Resolution::UltraFine => 4573,
    }
}

impl Document for SimpleDocument {
    fn kind(&self) -> SourceKind {
        self.kind
    }
    fn page_count(&self) -> usize {
        self.pages
    }
    fn rasterize(&self, index: usize, opts: &RasterOptions) -> Result<Vec<Bitmap>, RenderError> {
        if index >= self.pages {
            return Err(RenderError::Invalid(format!("page {index} out of range")));
        }
        let h = page_height(opts.resolution);
        let mut b = Bitmap::new(WIDTH_A4, h, opts.resolution);
        // A frame and some "text lines" whose pattern depends on the page and threshold.
        let step = 40 + (self.seed as usize + index * 7) % 30;
        for y in (200..h - 200).step_by(step) {
            let len =
                400 + ((y as usize * 13 + index * 101 + opts.threshold as usize) % 1000) as u32;
            for yy in y..(y + 12).min(h) {
                for x in 150..(150 + len).min(WIDTH_A4 - 150) {
                    b.set(x, yy, true);
                }
            }
        }
        for x in 100..WIDTH_A4 - 100 {
            b.set(x, 100, true);
            b.set(x, h - 100, true);
        }
        if matches!(opts.rotation, Rotation::R90 | Rotation::R270) {
            for y in 100..h - 100 {
                b.set(100, y, true);
            }
        }
        Ok(vec![b])
    }
}

impl Renderer for SimpleRenderer {
    fn load(
        &self,
        bytes: Vec<u8>,
        filename: Option<&str>,
    ) -> Result<Box<dyn Document>, RenderError> {
        let lower = filename.unwrap_or("").to_lowercase();
        let seed = bytes
            .iter()
            .take(64)
            .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(*b as u32));
        if bytes.starts_with(b"%PDF") {
            let text = String::from_utf8_lossy(&bytes);
            if text.contains("/Encrypt") {
                return Err(RenderError::Encrypted);
            }
            let n = text.matches("/Type /Page").count() - text.matches("/Type /Pages").count();
            let n = if n == 0 {
                text.matches("/Type/Page")
                    .count()
                    .saturating_sub(text.matches("/Type/Pages").count())
            } else {
                n
            };
            if n == 0 {
                return Err(RenderError::Invalid("no pages found".into()));
            }
            return Ok(Box::new(SimpleDocument {
                kind: SourceKind::Pdf,
                pages: n,
                seed,
            }));
        }
        let is_image = bytes.starts_with(b"\x89PNG")
            || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
            || bytes.starts_with(b"GIF8")
            || bytes.starts_with(b"II*\0")
            || bytes.starts_with(b"MM\0*")
            || bytes.starts_with(b"BM");
        if is_image {
            return Ok(Box::new(SimpleDocument {
                kind: SourceKind::Image,
                pages: 1,
                seed,
            }));
        }
        match std::str::from_utf8(&bytes) {
            Ok(text)
                if !text.contains('\0')
                    && (lower.ends_with(".txt") || !lower.contains('.') || !text.is_empty()) =>
            {
                if text.trim().is_empty() {
                    return Err(RenderError::Empty);
                }
                let pages = text
                    .split('\u{c}')
                    .count()
                    .max(text.lines().count().div_ceil(60));
                Ok(Box::new(SimpleDocument {
                    kind: SourceKind::Text,
                    pages: pages.max(1),
                    seed,
                }))
            }
            _ => Err(RenderError::Unsupported),
        }
    }

    fn draw_header(&self, page: &mut Bitmap, header: &HeaderLine) {
        let band = match page.resolution {
            Resolution::Standard => 16,
            Resolution::Fine => 32,
            _ => 64,
        }
        .min(page.height);
        for y in 0..band {
            page.row_mut(y).fill(0);
        }
        // A dotted line whose length encodes the text length (enough for tests).
        let len = ((header.left.len() + header.center.len() + header.right.len()) as u32 * 8)
            .min(page.width);
        for x in (0..len).step_by(2) {
            page.set(x, band / 2, true);
        }
    }

    fn cover_page(&self, cover: &CoverPage, resolution: Resolution) -> Bitmap {
        let h = page_height(resolution);
        let mut b = Bitmap::new(WIDTH_A4, h, resolution);
        // Big block at the top, one bar per filled field.
        for y in 150..300.min(h) {
            for x in 150..900 {
                b.set(x, y, true);
            }
        }
        let fields = [
            &cover.to_name,
            &cover.to_number,
            &cover.from_name,
            &cover.subject,
            &cover.message,
        ];
        for (i, f) in fields.iter().enumerate() {
            let y0 = 400 + i as u32 * 80;
            let len = (f.chars().count() as u32 * 20).min(1400);
            for y in y0..(y0 + 20).min(h) {
                for x in 150..150 + len {
                    b.set(x, y, true);
                }
            }
        }
        b
    }

    fn preview_png(&self, page: &Bitmap, width: u32) -> Vec<u8> {
        let (w, h, gray) = downscale_gray(page, width.clamp(16, 2000));
        encode_png_gray(w, h, &gray)
    }

    fn pdf(&self, pages: &[Bitmap], meta: &PdfMeta) -> Vec<u8> {
        simple_pdf(pages, meta)
    }

    fn tiff(&self, pages: &[Bitmap]) -> Vec<u8> {
        simple_tiff(pages)
    }
}

/// Box-filter downscale of a bilevel page to 8-bit gray (white = 255), respecting the
/// physical aspect ratio of the page.
pub fn downscale_gray(page: &Bitmap, target_w: u32) -> (u32, u32, Vec<u8>) {
    let phys_h = page.height as f32 / page.resolution.dpi_y();
    let phys_w = page.width as f32 / page.resolution.dpi_x();
    let tw = target_w.min(page.width).max(1);
    let th = ((tw as f32 * phys_h / phys_w).round() as u32).max(1);
    let mut out = vec![255u8; (tw * th) as usize];
    for ty in 0..th {
        let y0 = (ty as u64 * page.height as u64 / th as u64) as u32;
        let y1 = (((ty + 1) as u64 * page.height as u64 / th as u64) as u32)
            .max(y0 + 1)
            .min(page.height);
        for tx in 0..tw {
            let x0 = (tx as u64 * page.width as u64 / tw as u64) as u32;
            let x1 = (((tx + 1) as u64 * page.width as u64 / tw as u64) as u32)
                .max(x0 + 1)
                .min(page.width);
            let mut black = 0u32;
            let mut total = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    total += 1;
                    if page.get(x, y) {
                        black += 1;
                    }
                }
            }
            if let Some(frac) = (black * 255).checked_div(total) {
                out[(ty * tw + tx) as usize] = (255 - frac) as u8;
            }
        }
    }
    (tw, th, out)
}

// ------------------------------------------------------------------ PNG encoder

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut c = Vec::with_capacity(4 + data.len());
    c.extend_from_slice(kind);
    c.extend_from_slice(data);
    out.extend_from_slice(&c);
    out.extend_from_slice(&crc32(&c).to_be_bytes());
}

/// Encode an 8-bit grayscale image as PNG.
pub fn encode_png_gray(w: u32, h: u32, gray: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(((w + 1) * h) as usize);
    for y in 0..h as usize {
        raw.push(0);
        raw.extend_from_slice(&gray[y * w as usize..(y + 1) * w as usize]);
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(
        &mut out,
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6),
    );
    png_chunk(&mut out, b"IEND", &[]);
    out
}

// ------------------------------------------------------------------ simple PDF / TIFF

fn simple_pdf(pages: &[Bitmap], meta: &PdfMeta) -> Vec<u8> {
    use pdf_writer::{Filter, Finish, Name, Pdf, Rect, Ref, TextStr};
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let tree = Ref::new(2);
    let info = Ref::new(3);
    let mut next = 4;
    let mut page_refs = Vec::new();
    let mut objs = Vec::new();
    for _ in pages {
        let (p, img, content) = (Ref::new(next), Ref::new(next + 1), Ref::new(next + 2));
        next += 3;
        page_refs.push(p);
        objs.push((p, img, content));
    }
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree)
        .kids(page_refs.iter().copied())
        .count(pages.len() as i32);
    {
        let mut i = pdf.document_info(info);
        i.title(TextStr(&meta.title));
        i.author(TextStr(&meta.author));
        i.subject(TextStr(&meta.subject));
        i.producer(TextStr("MecoFax"));
        i.finish();
    }
    for (page, (p, img, content)) in pages.iter().zip(objs) {
        let w_pt = page.width as f32 / page.resolution.dpi_x() * 72.0;
        let h_pt = page.height as f32 / page.resolution.dpi_y() * 72.0;
        let mut pg = pdf.page(p);
        pg.media_box(Rect::new(0.0, 0.0, w_pt, h_pt));
        pg.parent(tree);
        pg.contents(content);
        pg.resources().x_objects().pair(Name(b"Im0"), img);
        pg.finish();
        let data = miniz_oxide::deflate::compress_to_vec_zlib(&page.data, 6);
        let mut x = pdf.image_xobject(img, &data);
        x.filter(Filter::FlateDecode);
        x.width(page.width as i32);
        x.height(page.height as i32);
        x.color_space().device_gray();
        x.bits_per_component(1);
        x.decode([1.0, 0.0]);
        x.finish();
        let c = format!("q {w_pt} 0 0 {h_pt} 0 0 cm /Im0 Do Q");
        pdf.stream(content, c.as_bytes());
    }
    pdf.finish()
}

fn simple_tiff(pages: &[Bitmap]) -> Vec<u8> {
    // Little-endian baseline bilevel TIFF, uncompressed, PhotometricInterpretation=0
    // (WhiteIsZero, so our 1=black bits map directly).
    let mut out = b"II*\0\0\0\0\0".to_vec();
    let mut prev_ifd_ptr = 4usize;
    for p in pages {
        let data_off = out.len();
        out.extend_from_slice(&p.data);
        if out.len() % 2 == 1 {
            out.push(0);
        }
        let ifd_off = out.len();
        out[prev_ifd_ptr..prev_ifd_ptr + 4].copy_from_slice(&(ifd_off as u32).to_le_bytes());
        let xres_off = ifd_off + 2 + 12 * 12 + 4;
        let entries: [(u16, u16, u32, u32); 12] = [
            (256, 4, 1, p.width),
            (257, 4, 1, p.height),
            (258, 3, 1, 1),
            (259, 3, 1, 1),
            (262, 3, 1, 0),
            (273, 4, 1, data_off as u32),
            (277, 3, 1, 1),
            (278, 4, 1, p.height),
            (279, 4, 1, p.data.len() as u32),
            (282, 5, 1, xres_off as u32),
            (283, 5, 1, xres_off as u32 + 8),
            (296, 3, 1, 2),
        ];
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, typ, count, val) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&val.to_le_bytes());
        }
        prev_ifd_ptr = out.len();
        out.extend_from_slice(&0u32.to_le_bytes());
        for v in [p.resolution.dpi_x(), p.resolution.dpi_y()] {
            out.extend_from_slice(&((v * 100.0) as u32).to_le_bytes());
            out.extend_from_slice(&100u32.to_le_bytes());
        }
    }
    out
}

// ------------------------------------------------------------------ page store

const MAGIC: &[u8; 5] = b"MFXB1";

fn res_code(r: Resolution) -> u8 {
    match r {
        Resolution::Standard => 0,
        Resolution::Fine => 1,
        Resolution::SuperFine => 2,
        Resolution::UltraFine => 3,
    }
}
fn res_from(c: u8) -> Resolution {
    match c {
        0 => Resolution::Standard,
        2 => Resolution::SuperFine,
        3 => Resolution::UltraFine,
        _ => Resolution::Fine,
    }
}

/// Serialize pages into the compact store format (deflate-compressed bitmaps; fax pages
/// compress to a few KB).
pub fn encode_pages(pages: &[Bitmap]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(pages.len() as u32).to_le_bytes());
    for p in pages {
        out.extend_from_slice(&p.width.to_le_bytes());
        out.extend_from_slice(&p.height.to_le_bytes());
        out.push(res_code(p.resolution));
        let z = miniz_oxide::deflate::compress_to_vec(&p.data, 6);
        out.extend_from_slice(&(z.len() as u32).to_le_bytes());
        out.extend_from_slice(&z);
    }
    out
}

pub fn decode_pages(data: &[u8]) -> anyhow::Result<Vec<Bitmap>> {
    anyhow::ensure!(data.starts_with(MAGIC), "not a page store file");
    let mut pos = MAGIC.len();
    let rd32 = |pos: &mut usize| -> anyhow::Result<u32> {
        let b = data
            .get(*pos..*pos + 4)
            .ok_or_else(|| anyhow::anyhow!("truncated page store"))?;
        *pos += 4;
        Ok(u32::from_le_bytes(b.try_into().unwrap()))
    };
    let n = rd32(&mut pos)?;
    let mut pages = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let w = rd32(&mut pos)?;
        let h = rd32(&mut pos)?;
        let r = *data
            .get(pos)
            .ok_or_else(|| anyhow::anyhow!("truncated page store"))?;
        pos += 1;
        let len = rd32(&mut pos)? as usize;
        let z = data
            .get(pos..pos + len)
            .ok_or_else(|| anyhow::anyhow!("truncated page store"))?;
        pos += len;
        let raw = miniz_oxide::inflate::decompress_to_vec(z)
            .map_err(|e| anyhow::anyhow!("inflate: {e:?}"))?;
        let mut b = Bitmap::new(w, h, res_from(r));
        anyhow::ensure!(raw.len() == b.data.len(), "page size mismatch");
        b.data = raw;
        pages.push(b);
    }
    Ok(pages)
}

pub fn write_pages(path: &std::path::Path, pages: &[Bitmap]) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, encode_pages(pages))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn read_pages(path: &std::path::Path) -> anyhow::Result<Vec<Bitmap>> {
    decode_pages(&std::fs::read(path)?)
}

// ------------------------------------------------------------------ option parsing

pub fn parse_resolution(s: &str) -> Option<Resolution> {
    match s {
        "standard" | "normal" => Some(Resolution::Standard),
        "fine" => Some(Resolution::Fine),
        "super_fine" | "superfine" => Some(Resolution::SuperFine),
        _ => None,
    }
}
pub fn resolution_name(r: Resolution) -> &'static str {
    match r {
        Resolution::Standard => "standard",
        Resolution::Fine => "fine",
        Resolution::SuperFine => "super_fine",
        Resolution::UltraFine => "ultra_fine",
    }
}
pub fn parse_dither(s: &str) -> Option<Dither> {
    match s {
        "threshold" => Some(Dither::Threshold),
        "floyd_steinberg" => Some(Dither::FloydSteinberg),
        "ordered" => Some(Dither::Ordered),
        _ => None,
    }
}
pub fn parse_fit(s: &str) -> Option<Fit> {
    match s {
        "contain" => Some(Fit::Contain),
        "width" => Some(Fit::Width),
        "actual" => Some(Fit::Actual),
        _ => None,
    }
}
pub fn parse_rotation(s: &str) -> Option<Rotation> {
    match s {
        "0" | "" => Some(Rotation::R0),
        "90" => Some(Rotation::R90),
        "180" => Some(Rotation::R180),
        "270" => Some(Rotation::R270),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_store_roundtrip() {
        let mut b = Bitmap::new(WIDTH_A4, 100, Resolution::Standard);
        b.set(5, 5, true);
        let b2 = Bitmap::new(WIDTH_A4, 50, Resolution::Fine);
        let enc = encode_pages(&[b.clone(), b2.clone()]);
        let dec = decode_pages(&enc).unwrap();
        assert_eq!(dec, vec![b, b2]);
        assert!(decode_pages(b"junk").is_err());
    }

    #[test]
    fn simple_renderer_outputs() {
        let r = SimpleRenderer;
        let doc = r.load(b"hello\nworld".to_vec(), Some("a.txt")).unwrap();
        assert_eq!(doc.kind(), SourceKind::Text);
        let pages = doc.rasterize(0, &RasterOptions::default()).unwrap();
        let png = r.preview_png(&pages[0], 200);
        assert!(png.starts_with(b"\x89PNG"));
        assert!(r.pdf(&pages, &PdfMeta::default()).starts_with(b"%PDF"));
        assert!(r.tiff(&pages).starts_with(b"II*\0"));
        assert!(matches!(
            r.load(vec![0, 1, 2, 0xff], Some("x.bin")),
            Err(RenderError::Unsupported)
        ));
    }
}
