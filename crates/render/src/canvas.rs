//! Embedded fonts and a simple coverage canvas for drawing text and rules at fax
//! resolution (anisotropic pixel grid). Coordinates are in PostScript points from the
//! top-left corner, y pointing down.

use ab_glyph::{Font, FontRef, GlyphId, PxScale, point};
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::gray::Gray;
use mecofax_t4::Bitmap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FontKind {
    Regular,
    SemiBold,
    Bold,
    Mono,
}

struct Fonts {
    regular: FontRef<'static>,
    semibold: FontRef<'static>,
    bold: FontRef<'static>,
    mono: FontRef<'static>,
}

fn fonts() -> &'static Fonts {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    FONTS.get_or_init(|| {
        let load =
            |data: &'static [u8]| FontRef::try_from_slice(data).expect("embedded font is valid");
        Fonts {
            regular: load(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
            semibold: load(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
            bold: load(include_bytes!("../assets/fonts/Inter-Bold.ttf")),
            mono: load(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        }
    })
}

fn font(kind: FontKind) -> &'static FontRef<'static> {
    let f = fonts();
    match kind {
        FontKind::Regular => &f.regular,
        FontKind::SemiBold => &f.semibold,
        FontKind::Bold => &f.bold,
        FontKind::Mono => &f.mono,
    }
}

/// Resolve a character to a font and glyph, falling back to the other embedded fonts for
/// characters the preferred font lacks.
fn resolve(kind: FontKind, c: char) -> (FontKind, GlyphId) {
    let id = font(kind).glyph_id(c);
    if id.0 != 0 {
        return (kind, id);
    }
    let fallbacks: &[FontKind] = match kind {
        FontKind::Mono => &[FontKind::Regular],
        _ => &[FontKind::Mono],
    };
    for &k in fallbacks {
        let id = font(k).glyph_id(c);
        if id.0 != 0 {
            return (k, id);
        }
    }
    // Replacement character, or '?' as a last resort.
    for k in [kind, FontKind::Regular] {
        let id = font(k).glyph_id('\u{FFFD}');
        if id.0 != 0 {
            return (k, id);
        }
    }
    (kind, font(kind).glyph_id('?'))
}

/// ab_glyph's `PxScale` is the font's ascent-descent height in pixels; convert from an em
/// size in pixels.
fn px_scale(f: &FontRef<'static>, em_x: f32, em_y: f32) -> PxScale {
    let upem = f.units_per_em().unwrap_or(1000.0);
    let h = f.height_unscaled();
    PxScale {
        x: em_x * h / upem,
        y: em_y * h / upem,
    }
}

/// Font metrics in points for a given size (pt).
pub(crate) struct Metrics {
    pub cap_height: f32,
}

pub(crate) fn metrics(kind: FontKind, size: f32) -> Metrics {
    let f = font(kind);
    let upem = f.units_per_em().unwrap_or(1000.0);
    // Cap height from the outline of 'H', rasterized at 1 px per font unit.
    let scale = px_scale(f, upem, upem);
    let cap = f
        .outline_glyph(f.glyph_id('H').with_scale(scale))
        .map(|o| o.px_bounds().height())
        .unwrap_or(upem * 0.7);
    Metrics {
        cap_height: cap * size / upem,
    }
}

/// Advance width of `text` in points (`tracking` in points is added between characters).
pub(crate) fn text_width(kind: FontKind, size: f32, text: &str, tracking: f32) -> f32 {
    let mut w = 0.0;
    let mut prev: Option<(FontKind, GlyphId)> = None;
    let mut n = 0;
    for c in text.chars() {
        let (k, id) = resolve(kind, c);
        let f = font(k);
        let upem = f.units_per_em().unwrap_or(1000.0);
        if let Some((pk, pid)) = prev
            && pk == k
        {
            w += f.kern_unscaled(pid, id) * size / upem;
        }
        w += f.h_advance_unscaled(id) * size / upem;
        prev = Some((k, id));
        n += 1;
    }
    if n > 1 {
        w += tracking * (n - 1) as f32;
    }
    w
}

/// Greedy word wrap of a single paragraph (no newlines) to `max_width` points. Words that
/// are longer than a line are broken.
pub(crate) fn wrap_paragraph(kind: FontKind, size: f32, text: &str, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if text_width(kind, size, &candidate, 0.0) <= max_width {
            line = candidate;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        // Break over-long words.
        let mut rest = word.to_string();
        while text_width(kind, size, &rest, 0.0) > max_width && rest.chars().count() > 1 {
            let chars: Vec<char> = rest.chars().collect();
            let mut n = chars.len() - 1;
            while n > 1
                && text_width(kind, size, &chars[..n].iter().collect::<String>(), 0.0) > max_width
            {
                n -= 1;
            }
            lines.push(chars[..n].iter().collect());
            rest = chars[n..].iter().collect();
        }
        line = rest;
    }
    lines.push(line);
    lines
}

/// Shorten `text` with an ellipsis so that it fits into `max_width` points.
pub(crate) fn ellipsize(kind: FontKind, size: f32, text: &str, max_width: f32) -> String {
    if text_width(kind, size, text, 0.0) <= max_width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 0 {
        n -= 1;
        let s: String = chars[..n].iter().collect::<String>().trim_end().to_string() + "…";
        if text_width(kind, size, &s, 0.0) <= max_width {
            return s;
        }
    }
    String::new()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Align {
    Left,
    Center,
    Right,
}

/// A rasterized glyph: coverage values for a box at an offset from the pen position.
struct GlyphBitmap {
    dx: i32,
    dy: i32,
    w: u32,
    h: u32,
    cov: Vec<u8>,
}

type GlyphCache = HashMap<(FontKind, u16, u32), Option<GlyphBitmap>>;

fn rasterize_glyph(
    cache: &mut GlyphCache,
    sx: f32,
    sy: f32,
    kind: FontKind,
    id: GlyphId,
    size: f32,
) -> Option<&GlyphBitmap> {
    cache
        .entry((kind, id.0, size.to_bits()))
        .or_insert_with(|| {
            let f = font(kind);
            let scale = px_scale(f, size * sx, size * sy);
            let g = id.with_scale_and_position(scale, point(0.0, 0.0));
            let og = f.outline_glyph(g)?;
            let b = og.px_bounds();
            let (w, h) = (b.width().ceil() as u32 + 1, b.height().ceil() as u32 + 1);
            let mut cov = vec![0u8; (w * h) as usize];
            og.draw(|x, y, c| {
                if x < w && y < h {
                    let v = &mut cov[(y * w + x) as usize];
                    *v = (*v).max((c.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            });
            Some(GlyphBitmap {
                dx: b.min.x.floor() as i32,
                dy: b.min.y.floor() as i32,
                w,
                h,
                cov,
            })
        })
        .as_ref()
}

/// Coverage canvas (0 = nothing, 255 = fully covered/black).
pub(crate) struct Canvas {
    pub w: u32,
    pub h: u32,
    /// Pixels per point horizontally / vertically.
    pub sx: f32,
    pub sy: f32,
    pub cov: Vec<u8>,
    cache: GlyphCache,
}

impl Canvas {
    pub fn new(w: u32, h: u32, sx: f32, sy: f32) -> Self {
        Self {
            w,
            h,
            sx,
            sy,
            cov: vec![0; w as usize * h as usize],
            cache: HashMap::new(),
        }
    }

    /// Fill a rectangle (points). The height is at least `min_px` device rows so that thin
    /// rules survive low vertical resolutions; edges are snapped to whole pixels.
    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, min_px: u32) {
        let x0 = (x * self.sx).round().max(0.0) as i64;
        let x1 = ((x + w) * self.sx).round().min(self.w as f32) as i64;
        let y0 = (y * self.sy).round().max(0.0) as i64;
        let mut y1 = ((y + h) * self.sy).round() as i64;
        if y1 - y0 < min_px as i64 {
            y1 = y0 + min_px as i64;
        }
        let y1 = y1.min(self.h as i64);
        for yy in y0..y1 {
            let row =
                &mut self.cov[yy as usize * self.w as usize..(yy as usize + 1) * self.w as usize];
            for c in &mut row[x0.max(0) as usize..x1.max(x0).max(0) as usize] {
                *c = 255;
            }
        }
    }

    /// Draw text with its baseline at `baseline` (points); `x` is the left edge, centre or
    /// right edge according to `align`. Returns the advance width in points.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        kind: FontKind,
        size: f32,
        x: f32,
        baseline: f32,
        text: &str,
        align: Align,
        tracking: f32,
    ) -> f32 {
        let width = text_width(kind, size, text, tracking);
        let start = match align {
            Align::Left => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        let mut pen = start;
        let by = (baseline * self.sy).round() as i32;
        let mut prev: Option<(FontKind, GlyphId)> = None;
        for c in text.chars() {
            let (k, id) = resolve(kind, c);
            let f = font(k);
            let upem = f.units_per_em().unwrap_or(1000.0);
            if let Some((pk, pid)) = prev
                && pk == k
            {
                pen += f.kern_unscaled(pid, id) * size / upem;
            }
            let px = (pen * self.sx).round() as i32;
            if !c.is_whitespace() {
                let (w, h) = (self.w as i32, self.h as i32);
                if let Some(g) = rasterize_glyph(&mut self.cache, self.sx, self.sy, k, id, size) {
                    let (gx, gy) = (px + g.dx, by + g.dy);
                    let (gw, gh) = (g.w as i32, g.h as i32);
                    for yy in 0..gh {
                        let ty = gy + yy;
                        if ty < 0 || ty >= h {
                            continue;
                        }
                        for xx in 0..gw {
                            let tx = gx + xx;
                            if tx < 0 || tx >= w {
                                continue;
                            }
                            let c = g.cov[(yy * gw + xx) as usize] as u32;
                            if c > 0 {
                                let d = &mut self.cov[ty as usize * w as usize + tx as usize];
                                // Union of coverages: 1 - (1-a)(1-b).
                                *d = (*d as u32 + c - (*d as u32 * c) / 255) as u8;
                            }
                        }
                    }
                }
            }
            pen += f.h_advance_unscaled(id) * size / upem + tracking;
            prev = Some((k, id));
        }
        width
    }

    /// Grayscale image (255 = white).
    pub fn to_gray(&self) -> Gray {
        Gray {
            w: self.w,
            h: self.h,
            data: self.cov.iter().map(|&c| 255 - c).collect(),
        }
    }

    /// OR the thresholded coverage into a bitmap at row offset `y0`.
    pub fn paint_into(&self, page: &mut Bitmap, y0: u32, level: u8) {
        for y in 0..self.h.min(page.height.saturating_sub(y0)) {
            let src = &self.cov[(y * self.w) as usize..((y + 1) * self.w) as usize];
            let pw = page.width as usize;
            let row = page.row_mut(y0 + y);
            for (x, &c) in src.iter().enumerate().take(pw) {
                if c >= level {
                    row[x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_cover_german_and_latin_extended() {
        for kind in [
            FontKind::Regular,
            FontKind::SemiBold,
            FontKind::Bold,
            FontKind::Mono,
        ] {
            for c in "äöüÄÖÜßéèêàçñøåæœłŁśŚžŽčČőŐűŰ€„“”–—…§°".chars()
            {
                assert_ne!(font(kind).glyph_id(c).0, 0, "{kind:?} lacks {c}");
            }
            // Latin-1 Supplement and Latin Extended-A letters.
            for cp in (0xC0u32..=0xFF).chain(0x100..=0x17F) {
                let c = char::from_u32(cp).unwrap();
                assert_ne!(resolve(kind, c).1.0, 0, "{kind:?} lacks U+{cp:04X}");
            }
        }
    }

    #[test]
    fn measuring_and_wrapping() {
        let w = text_width(FontKind::Mono, 10.0, "0123456789", 0.0);
        assert!((w - 60.0).abs() < 0.5, "{w}");
        let lines = wrap_paragraph(
            FontKind::Regular,
            11.0,
            "Lorem ipsum dolor sit amet, consetetur sadipscing elitr",
            100.0,
        );
        assert!(lines.len() > 2);
        for l in &lines {
            assert!(text_width(FontKind::Regular, 11.0, l, 0.0) <= 100.0);
        }
        let long = wrap_paragraph(FontKind::Regular, 11.0, &"x".repeat(200), 100.0);
        assert!(long.len() > 3);
        let e = ellipsize(
            FontKind::Regular,
            10.0,
            "A rather long text that will not fit",
            60.0,
        );
        assert!(e.ends_with('…') && text_width(FontKind::Regular, 10.0, &e, 0.0) <= 60.0);
        let m = metrics(FontKind::Regular, 10.0);
        assert!(m.cap_height > 6.0 && m.cap_height < 8.0, "{}", m.cap_height);
    }

    #[test]
    fn draws_text() {
        let mut c = Canvas::new(400, 60, 204.0 / 72.0, 98.0 / 72.0);
        c.draw_text(
            FontKind::Bold,
            12.0,
            5.0,
            30.0,
            "Hällo Wörld",
            Align::Left,
            0.0,
        );
        let inked = c.cov.iter().filter(|&&v| v > 128).count();
        assert!(inked > 200, "{inked}");
    }
}
