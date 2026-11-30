//! Fax header line (TTI) and cover page.

use crate::canvas::{Align, Canvas, FontKind, ellipsize, metrics, text_width, wrap_paragraph};
use crate::gray::Gray;
use crate::{CoverPage, Dither, HeaderLine, RasterOptions, gray, images, page_height};
use mecofax_t4::{Bitmap, Resolution};

const PT_PER_MM: f32 = 72.0 / 25.4;

/// Height of the header band from the top edge in millimetres.
pub(crate) const HEADER_BAND_MM: f32 = 5.0;

fn rows_for_mm(mm: f32, res: Resolution) -> u32 {
    (mm / 25.4 * res.dpi_y()).round() as u32
}

pub(crate) fn draw_header(page: &mut Bitmap, header: &HeaderLine) {
    let res = page.resolution;
    let band = rows_for_mm(HEADER_BAND_MM, res).min(page.height);
    // Clear the band.
    let stride = page.stride();
    page.data[..band as usize * stride].fill(0);
    if band == 0 {
        return;
    }
    let sx = res.dpi_x() / 72.0;
    let sy = res.dpi_y() / 72.0;
    let mut c = Canvas::new(page.width, band, sx, sy);
    // Bold at standard resolution (few rows per glyph), semibold otherwise.
    let font = if res == Resolution::Standard {
        FontKind::Bold
    } else {
        FontKind::SemiBold
    };
    let cap_mm = 2.25;
    let size = cap_mm * PT_PER_MM / (metrics(font, 1.0).cap_height);
    let baseline = 4.0 * PT_PER_MM;
    let page_w = page.width as f32 / sx;
    let margin = 7.0 * PT_PER_MM;
    let gap = 5.0 * PT_PER_MM;
    let tracking = 0.15;
    let avail = page_w - 2.0 * margin;
    let width = |t: &str| text_width(font, size, t, tracking);

    let mut left = header.left.trim().to_string();
    let mut right = header.right.trim().to_string();
    let mut center = header.center.trim().to_string();
    // Left and right have priority; shorten left if both do not fit.
    if width(&left) + width(&right) + gap > avail {
        left = ellipsize(
            font,
            size,
            &left,
            (avail - width(&right) - gap).max(avail * 0.3),
        );
        if width(&left) + width(&right) + gap > avail {
            right = ellipsize(font, size, &right, avail - width(&left) - gap);
        }
    }
    let (lw, rw) = (
        if left.is_empty() { 0.0 } else { width(&left) },
        if right.is_empty() { 0.0 } else { width(&right) },
    );
    // Centre text: centred on the page if possible, otherwise in the free space between.
    let free_l = margin + lw + if lw > 0.0 { gap } else { 0.0 };
    let free_r = page_w - margin - rw - if rw > 0.0 { gap } else { 0.0 };
    let mut cx = page_w / 2.0;
    if !center.is_empty() && free_r > free_l {
        center = ellipsize(font, size, &center, free_r - free_l);
        let cw = width(&center);
        if cx - cw / 2.0 < free_l {
            cx = free_l + cw / 2.0;
        }
        if cx + cw / 2.0 > free_r {
            cx = free_r - cw / 2.0;
        }
    } else {
        center.clear();
    }
    c.draw_text(font, size, margin, baseline, &left, Align::Left, tracking);
    c.draw_text(font, size, cx, baseline, &center, Align::Center, tracking);
    c.draw_text(
        font,
        size,
        page_w - margin,
        baseline,
        &right,
        Align::Right,
        tracking,
    );
    c.paint_into(page, 0, 110);
}

struct Labels {
    title: &'static str,
    to: &'static str,
    from: &'static str,
    company: &'static str,
    fax: &'static str,
    email: &'static str,
    date: &'static str,
    pages: &'static str,
    subject: &'static str,
    message: &'static str,
    footer: &'static str,
}

const DE: Labels = Labels {
    title: "Telefax",
    to: "An",
    from: "Von",
    company: "Firma",
    fax: "Fax",
    email: "E-Mail",
    date: "Datum",
    pages: "Seiten (inkl. Deckblatt)",
    subject: "Betreff",
    message: "Nachricht",
    footer: "Sollten Sie dieses Fax nicht vollständig oder irrtümlich erhalten haben, \
             benachrichtigen Sie bitte umgehend den Absender.",
};

const EN: Labels = Labels {
    title: "Telefax",
    to: "To",
    from: "From",
    company: "Company",
    fax: "Fax",
    email: "E-mail",
    date: "Date",
    pages: "Pages (incl. cover)",
    subject: "Subject",
    message: "Message",
    footer: "If you did not receive all pages or received this fax in error, \
             please notify the sender immediately.",
};

/// Layout helper working in millimetres on the fax page.
struct Layout {
    c: Canvas,
    /// Minimum rule thickness in device rows.
    min_rule_px: u32,
}

impl Layout {
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        font: FontKind,
        size: f32,
        x_mm: f32,
        baseline_mm: f32,
        t: &str,
        align: Align,
        tracking: f32,
    ) -> f32 {
        self.c.draw_text(
            font,
            size,
            x_mm * PT_PER_MM,
            baseline_mm * PT_PER_MM,
            t,
            align,
            tracking,
        ) / PT_PER_MM
    }
    fn rule(&mut self, x_mm: f32, y_mm: f32, w_mm: f32, thick_mm: f32) {
        self.c.fill_rect(
            x_mm * PT_PER_MM,
            y_mm * PT_PER_MM,
            w_mm * PT_PER_MM,
            thick_mm * PT_PER_MM,
            self.min_rule_px,
        );
    }
    /// Small uppercase section label.
    fn label(&mut self, x_mm: f32, baseline_mm: f32, t: &str) {
        self.text(
            FontKind::SemiBold,
            8.0,
            x_mm,
            baseline_mm,
            &t.to_uppercase(),
            Align::Left,
            0.9,
        );
    }
}

pub(crate) fn render_cover_page(cover: &CoverPage, resolution: Resolution) -> Bitmap {
    let resolution = match resolution {
        Resolution::UltraFine => Resolution::SuperFine,
        r => r,
    };
    let l = if cover.language.to_ascii_lowercase().starts_with("de") {
        &DE
    } else {
        &EN
    };
    let w = crate::PAGE_WIDTH;
    let h = page_height(resolution);
    let sx = resolution.dpi_x() / 72.0;
    let sy = resolution.dpi_y() / 72.0;
    let page_w_mm = w as f32 / resolution.dpi_x() * 25.4;
    let page_h_mm = h as f32 / resolution.dpi_y() * 25.4;
    let mut ly = Layout {
        c: Canvas::new(w, h, sx, sy),
        min_rule_px: 2,
    };

    let left = 20.0 + (page_w_mm - 210.0) / 2.0;
    let right = page_w_mm - left;
    let content_w = right - left;
    let col2 = left + content_w * 0.52;

    // Title and logo.
    let title_base = 30.0;
    ly.text(
        FontKind::Bold,
        30.0,
        left - 0.6,
        title_base,
        l.title,
        Align::Left,
        -0.3,
    );
    ly.rule(left, title_base + 5.5, content_w, 0.8);
    let logo_box = (right, 16.0, 62.0, title_base + 2.5 - 16.0);

    // Recipient / sender blocks.
    let block_top = title_base + 17.0;
    let row = 6.2;
    let label_w = 19.0;
    let column =
        |ly: &mut Layout, x: f32, heading: &str, name: &str, rows: &[(&str, &str)]| -> f32 {
            ly.label(x, block_top, heading);
            let mut y = block_top + 8.0;
            let col_w = content_w * 0.46;
            if !name.trim().is_empty() {
                let name = ellipsize(FontKind::SemiBold, 13.0, name.trim(), col_w * PT_PER_MM);
                ly.text(FontKind::SemiBold, 13.0, x, y, &name, Align::Left, 0.0);
                y += row + 1.0;
            }
            for (label, value) in rows {
                if value.trim().is_empty() {
                    continue;
                }
                ly.text(FontKind::Regular, 9.0, x, y, label, Align::Left, 0.0);
                let v = ellipsize(
                    FontKind::Regular,
                    10.5,
                    value.trim(),
                    (col_w - label_w) * PT_PER_MM,
                );
                ly.text(
                    FontKind::Regular,
                    10.5,
                    x + label_w,
                    y,
                    &v,
                    Align::Left,
                    0.0,
                );
                y += row;
            }
            y
        };
    let y1 = column(
        &mut ly,
        left,
        l.to,
        &cover.to_name,
        &[(l.company, &cover.to_company), (l.fax, &cover.to_number)],
    );
    let y2 = column(
        &mut ly,
        col2,
        l.from,
        &cover.from_name,
        &[
            (l.company, &cover.from_company),
            (l.fax, &cover.from_number),
            (l.email, &cover.from_email),
        ],
    );
    let mut y = y1.max(y2).max(block_top + 20.0) + 2.0;

    // Date / pages bar between two thin rules.
    ly.rule(left, y, content_w, 0.35);
    y += 4.6;
    let bar_base = y + 4.0;
    ly.label(left, y + 1.2, l.date);
    ly.label(col2, y + 1.2, l.pages);
    let date = if cover.date.trim().is_empty() {
        "—"
    } else {
        cover.date.trim()
    };
    ly.text(
        FontKind::Regular,
        10.5,
        left,
        bar_base + 2.4,
        date,
        Align::Left,
        0.0,
    );
    let pages = if cover.total_pages > 0 {
        cover.total_pages.to_string()
    } else {
        "—".into()
    };
    ly.text(
        FontKind::Regular,
        10.5,
        col2,
        bar_base + 2.4,
        &pages,
        Align::Left,
        0.0,
    );
    y = bar_base + 7.2;
    ly.rule(left, y, content_w, 0.35);
    y += 11.0;

    // Subject.
    let footer_rule = page_h_mm - 22.0;
    if !cover.subject.trim().is_empty() {
        ly.label(left, y, l.subject);
        y += 7.0;
        let lines = wrap_paragraph(
            FontKind::SemiBold,
            14.0,
            &collapse(&cover.subject),
            content_w * PT_PER_MM,
        );
        for (i, line) in lines.iter().take(3).enumerate() {
            let t = if i == 2 && lines.len() > 3 {
                ellipsize(
                    FontKind::SemiBold,
                    14.0,
                    &format!("{line} …"),
                    content_w * PT_PER_MM,
                )
            } else {
                line.clone()
            };
            ly.text(FontKind::SemiBold, 14.0, left, y, &t, Align::Left, 0.0);
            y += 6.6;
        }
        y += 6.0;
    }

    // Message.
    if !cover.message.trim().is_empty() {
        ly.label(left, y, l.message);
        y += 7.5;
        let size = 11.0;
        let line_h = 5.4;
        let limit = footer_rule - 6.0;
        let text = cover.message.replace("\r\n", "\n").replace('\r', "\n");
        let paragraphs: Vec<&str> = text.trim_matches('\n').split("\n\n").collect();
        let mut lines: Vec<Option<String>> = Vec::new(); // None = paragraph gap
        for (pi, p) in paragraphs.iter().enumerate() {
            if pi > 0 {
                lines.push(None);
            }
            for raw in p.trim_matches('\n').split('\n') {
                for wl in wrap_paragraph(
                    FontKind::Regular,
                    size,
                    &collapse(raw),
                    content_w * PT_PER_MM,
                ) {
                    lines.push(Some(wl));
                }
            }
        }
        let mut iter = lines.iter().peekable();
        while let Some(line) = iter.next() {
            match line {
                None => y += line_h * 0.6,
                Some(t) => {
                    if y + line_h > limit && iter.peek().is_some() {
                        let t = ellipsize(
                            FontKind::Regular,
                            size,
                            &format!("{t} …"),
                            content_w * PT_PER_MM,
                        );
                        ly.text(FontKind::Regular, size, left, y, &t, Align::Left, 0.0);
                        break;
                    }
                    ly.text(FontKind::Regular, size, left, y, t, Align::Left, 0.0);
                    y += line_h;
                }
            }
        }
    }

    // Footer.
    ly.rule(left, footer_rule, content_w, 0.35);
    let mut fy = footer_rule + 5.5;
    for line in wrap_paragraph(FontKind::Regular, 8.0, l.footer, content_w * PT_PER_MM) {
        ly.text(FontKind::Regular, 8.0, left, fy, &line, Align::Left, 0.0);
        fy += 3.8;
    }

    let mut page = Bitmap::new(w, h, resolution);
    ly.c.paint_into(&mut page, 0, 112);

    if let Some(logo) = &cover.logo {
        draw_logo(&mut page, logo, logo_box);
    }
    page
}

/// Collapse whitespace runs (including tabs) to single spaces.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Draw a logo right-aligned at `right_mm`, top at `top_mm`, fitting into
/// `max_w_mm × max_h_mm`.
fn draw_logo(
    page: &mut Bitmap,
    data: &[u8],
    (right_mm, top_mm, max_w_mm, max_h_mm): (f32, f32, f32, f32),
) {
    let Some(format) = images::sniff(data) else {
        return;
    };
    let Ok((gray, _)) = images::decode(data, format) else {
        return;
    };
    let gray = trim_white(&gray);
    if gray.w == 0 || gray.h == 0 {
        return;
    }
    let res = page.resolution;
    let px_x = res.dpi_x() / 25.4;
    let px_y = res.dpi_y() / 25.4;
    let aspect = gray.w as f32 / gray.h as f32;
    let (mut w_mm, mut h_mm) = (max_w_mm, max_w_mm / aspect);
    if h_mm > max_h_mm {
        h_mm = max_h_mm;
        w_mm = h_mm * aspect;
    }
    let tw = (w_mm * px_x).round().max(1.0) as u32;
    let th = (h_mm * px_y).round().max(1.0) as u32;
    let scaled = gray.resample(tw, th);
    // Line art (few mid tones) is thresholded, photos are dithered.
    let mid = scaled
        .data
        .iter()
        .filter(|&&v| (48..208).contains(&v))
        .count();
    let dither = if mid * 6 < scaled.data.len() {
        Dither::Threshold
    } else {
        Dither::FloydSteinberg
    };
    let opts = RasterOptions {
        dither,
        threshold: 128,
        ..Default::default()
    };
    let x0 = (right_mm * px_x).round() as i64 - tw as i64;
    // Vertically centred in the box.
    let y0 = ((top_mm + (max_h_mm - h_mm) / 2.0) * px_y).round() as i64;
    gray::dither_into(&scaled, &opts, page, x0, y0);
}

/// Remove uniform white borders around an image.
fn trim_white(g: &Gray) -> Gray {
    let white = |v: u8| v > 245;
    let (mut x0, mut x1, mut y0, mut y1) = (g.w, 0, g.h, 0);
    for y in 0..g.h {
        for (x, &v) in g.row(y).iter().enumerate() {
            if !white(v) {
                x0 = x0.min(x as u32);
                x1 = x1.max(x as u32 + 1);
                y0 = y0.min(y);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return Gray::new(0, 0, 255);
    }
    let mut out = Gray::new(x1 - x0, y1 - y0, 255);
    for y in y0..y1 {
        let src = &g.row(y)[x0 as usize..x1 as usize];
        let w = out.w as usize;
        out.data[(y - y0) as usize * w..(y - y0 + 1) as usize * w].copy_from_slice(src);
    }
    out
}
