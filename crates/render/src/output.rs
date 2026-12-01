//! Previews (PNG) and PDF output.

use crate::PdfMeta;
use crate::gray::Gray;
use mecofax_t4::{Bitmap, Compression, EncodeOptions};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, TextStr};

/// Grayscale preview with physically correct aspect ratio, area-averaged.
pub(crate) fn preview_png(page: &Bitmap, width: u32) -> Vec<u8> {
    let width = width.clamp(1, 8192);
    let phys_w = page.width.max(1) as f64 / page.resolution.dpi_x() as f64;
    let phys_h = page.height.max(1) as f64 / page.resolution.dpi_y() as f64;
    let height = ((width as f64 * phys_h / phys_w).round() as u32).clamp(1, 65_535);
    let gray = if page.width == 0 || page.height == 0 {
        Gray::new(width, height, 255)
    } else {
        preview_gray(page, width, height)
    };
    encode_png(&gray)
}

/// Downscale a bitmap directly from its packed bits: horizontal box filter on bit counts,
/// then the generic vertical pass.
fn preview_gray(page: &Bitmap, tw: u32, th: u32) -> Gray {
    if tw >= page.width {
        return Gray::from_bitmap(page).resample(tw, th);
    }
    // Horizontal: for each output column, its source span [s0, s1) in pixels with
    // fractional ends; compute coverage via prefix popcounts per row.
    let scale = page.width as f64 / tw as f64;
    let spans: Vec<(f64, f64)> = (0..tw)
        .map(|o| (o as f64 * scale, (o + 1) as f64 * scale))
        .collect();
    let mut mid = Gray::new(tw, page.height, 255);
    let mut prefix = vec![0u32; page.width as usize + 1];
    for y in 0..page.height {
        let row = page.row(y);
        // prefix[x] = number of black pixels in [0, x)
        let mut acc = 0u32;
        let mut x = 0usize;
        for &b in row {
            for bit in 0..8 {
                if x >= page.width as usize {
                    break;
                }
                prefix[x] = acc;
                acc += ((b >> (7 - bit)) & 1) as u32;
                x += 1;
            }
        }
        prefix[page.width as usize] = acc;
        let dst = &mut mid.data[(y * tw) as usize..((y + 1) * tw) as usize];
        for (d, &(s0, s1)) in dst.iter_mut().zip(&spans) {
            let black_at = |p: f64| -> f64 {
                // Black count in [0, p) with linear interpolation within a pixel.
                let i = (p.floor() as usize).min(page.width as usize);
                let f = p - i as f64;
                let base = prefix[i] as f64;
                if i < page.width as usize {
                    base + f * (prefix[i + 1] - prefix[i]) as f64
                } else {
                    base
                }
            };
            let black = black_at(s1) - black_at(s0);
            *d = (255.0 * (1.0 - black / (s1 - s0)))
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    mid.resample(tw, th)
}

fn encode_png(g: &Gray) -> Vec<u8> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut out = Vec::new();
    let enc = PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
    enc.write_image(&g.data, g.w, g.h, image::ExtendedColorType::L8)
        .expect("PNG encoding into memory");
    out
}

/// PDF with one CCITT G4 image per page; the page size follows from pixel size and
/// resolution so that pages print at their physical size.
pub(crate) fn pages_to_pdf(pages: &[Bitmap], meta: &PdfMeta) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let tree_id = Ref::new(2);
    let info_id = Ref::new(3);
    let mut next = 4;
    let mut alloc = || {
        let r = Ref::new(next);
        next += 1;
        r
    };
    let ids: Vec<(Ref, Ref, Ref)> = pages.iter().map(|_| (alloc(), alloc(), alloc())).collect();

    pdf.catalog(catalog_id).pages(tree_id);
    pdf.pages(tree_id)
        .kids(ids.iter().map(|i| i.0))
        .count(pages.len() as i32);

    let encoded = encode_pages_mmr(pages);
    for ((page, data), &(page_id, image_id, content_id)) in pages.iter().zip(&encoded).zip(&ids) {
        let w_pt = page.width as f32 / page.resolution.dpi_x() * 72.0;
        let h_pt = page.height as f32 / page.resolution.dpi_y() * 72.0;
        let name = Name(b"Im0");

        let mut image = pdf.image_xobject(image_id, data);
        image.filter(Filter::CcittFaxDecode);
        image.width(page.width as i32);
        image.height(page.height as i32);
        image.color_space().device_gray();
        image.bits_per_component(1);
        image.interpolate(false);
        // BlackIs1 = false (default): the filter yields 0 for black, which is black in
        // DeviceGray.
        image
            .decode_parms()
            .k(-1)
            .columns(page.width as i32)
            .rows(page.height as i32)
            .black_is_1(false)
            .end_of_block(true);
        image.finish();

        let mut content = Content::new();
        content.save_state();
        content.transform([w_pt, 0.0, 0.0, h_pt, 0.0, 0.0]);
        content.x_object(name);
        content.restore_state();
        let content = content.finish();
        pdf.stream(content_id, &content);

        let mut p = pdf.page(page_id);
        p.media_box(Rect::new(0.0, 0.0, w_pt, h_pt));
        p.parent(tree_id);
        p.contents(content_id);
        p.resources().x_objects().pair(name, image_id);
        p.finish();
    }

    let mut info = pdf.document_info(info_id);
    if !meta.title.is_empty() {
        info.title(TextStr(&meta.title));
    }
    if !meta.author.is_empty() {
        info.author(TextStr(&meta.author));
    }
    if !meta.subject.is_empty() {
        info.subject(TextStr(&meta.subject));
    }
    info.creator(TextStr("MecoFax"));
    info.producer(TextStr("MecoFax"));
    info.finish();
    pdf.finish()
}

/// MMR (T.6) data of each page as stored in PDF/TIFF, encoded in parallel.
pub(crate) fn encode_pages_mmr(pages: &[Bitmap]) -> Vec<Vec<u8>> {
    crate::par::par_map(pages, |page| {
        let mut data = mecofax_t4::encode(
            page,
            &EncodeOptions {
                compression: Compression::MMR,
                min_bits_per_row: 0,
                end_of_page: true,
            },
        );
        mecofax_t4::reverse_bits(&mut data);
        data
    })
}
