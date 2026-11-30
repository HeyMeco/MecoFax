//! PDF input via the pure-Rust `hayro` rasterizer.

use crate::RenderError;
use crate::gray::Gray;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

pub(crate) struct PdfDoc {
    pdf: Pdf,
    /// Page sizes in points after /Rotate (width, height).
    sizes: Vec<(f32, f32)>,
}

fn panic_msg() -> RenderError {
    RenderError::Invalid("the PDF renderer failed on this document".into())
}

pub(crate) fn load(bytes: Arc<Vec<u8>>) -> Result<PdfDoc, RenderError> {
    let pdf = catch_unwind(AssertUnwindSafe(|| Pdf::new(bytes))).map_err(|_| panic_msg())?;
    let pdf = match pdf {
        Ok(p) => p,
        Err(LoadPdfError::Decryption(_)) => return Err(RenderError::Encrypted),
        Err(LoadPdfError::Invalid) => {
            return Err(RenderError::Invalid(
                "the PDF file is damaged or not a PDF".into(),
            ));
        }
    };
    let sizes = catch_unwind(AssertUnwindSafe(|| {
        pdf.pages()
            .iter()
            .map(|p| p.render_dimensions())
            .collect::<Vec<_>>()
    }))
    .map_err(|_| panic_msg())?;
    if sizes.is_empty() {
        return Err(RenderError::Empty);
    }
    Ok(PdfDoc { pdf, sizes })
}

impl PdfDoc {
    pub fn page_count(&self) -> usize {
        self.sizes.len()
    }

    /// Page size in points (after /Rotate and crop box).
    pub fn page_size(&self, index: usize) -> (f32, f32) {
        self.sizes[index]
    }

    /// Render a page into a `w × h` pixel grayscale image (the page is stretched to fill
    /// it exactly, so anisotropic resolutions are rendered directly).
    pub fn render(&self, index: usize, w: u32, h: u32) -> Result<Gray, RenderError> {
        if w == 0 || h == 0 || w > u16::MAX as u32 || h > u16::MAX as u32 {
            return Err(RenderError::Invalid("page too large to render".into()));
        }
        let (pw, ph) = self.sizes[index];
        catch_unwind(AssertUnwindSafe(|| {
            let page = &self.pdf.pages()[index];
            let cache = RenderCache::new();
            let settings = InterpreterSettings::default();
            let mut ctx = RenderContext::new(w as u16, h as u16);
            let transform = Affine::scale_non_uniform(w as f64 / pw as f64, h as f64 / ph as f64)
                * page.initial_transform(true).to_kurbo();
            hayro::render_into(
                page,
                &cache,
                &settings,
                &RenderSettings::default(),
                &mut ctx,
                transform,
            );
            ctx.flush();
            let mut pixmap = Pixmap::new(w as u16, h as u16);
            ctx.render_with(
                &mut pixmap,
                &mut Resources::default(),
                RasterizerSettings {
                    target_init: TargetInit::Clear(WHITE),
                    ..Default::default()
                },
            );
            let rgba = pixmap.data_as_u8_slice();
            let mut g = Gray::new(w, h, 255);
            for (d, &[r, gg, b, a]) in g.data.iter_mut().zip(rgba.as_chunks::<4>().0) {
                // Premultiplied over white.
                let (r, gg, b, a) = (r as u32, gg as u32, b as u32, a as u32);
                let lum = (r * 77 + gg * 150 + b * 29) >> 8;
                *d = (lum + (255 - a)).min(255) as u8;
            }
            g
        }))
        .map_err(|_| panic_msg())
    }
}
