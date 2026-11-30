//! Plain text documents: monospace typesetting on A4 with word wrap, tabs and form feeds.

use crate::canvas::{Align, Canvas, FontKind, metrics};
use crate::gray::Gray;

pub(crate) const A4_W_PT: f32 = 595.28;
pub(crate) const A4_H_PT: f32 = 841.89;

const FONT_SIZE: f32 = 10.0;
const LINE_HEIGHT: f32 = 12.4;
/// Monospace advance (JetBrains Mono: 600/1000 em).
const ADVANCE: f32 = FONT_SIZE * 0.6;
const MARGIN_X: f32 = 20.0 * 72.0 / 25.4;
const MARGIN_TOP: f32 = 17.0 * 72.0 / 25.4;
const MARGIN_BOTTOM: f32 = 15.0 * 72.0 / 25.4;
const TAB: usize = 8;

pub(crate) fn columns() -> usize {
    ((A4_W_PT - 2.0 * MARGIN_X) / ADVANCE).floor() as usize
}

pub(crate) fn lines_per_page() -> usize {
    ((A4_H_PT - MARGIN_TOP - MARGIN_BOTTOM) / LINE_HEIGHT).floor() as usize
}

pub(crate) struct TextDoc {
    pub pages: Vec<Vec<String>>,
}

/// Expand tabs, drop control characters and trailing whitespace.
fn clean_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    for c in line.chars() {
        match c {
            '\t' => {
                let n = TAB - col % TAB;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            c if c.is_control() => {}
            '\u{FEFF}' | '\u{200B}' => {}
            c => {
                out.push(c);
                col += 1;
            }
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Wrap a line to `cols` characters, preferring breaks at spaces.
fn wrap(line: &str, cols: usize, out: &mut Vec<String>) {
    let mut chars: Vec<char> = line.chars().collect();
    loop {
        if chars.len() <= cols {
            out.push(chars.iter().collect());
            return;
        }
        let window = &chars[..=cols];
        let brk = window
            .iter()
            .rposition(|&c| c == ' ')
            .filter(|&p| p > cols / 3);
        let (head, rest_start) = match brk {
            Some(p) => (&chars[..p], p + 1),
            None => (&chars[..cols], cols),
        };
        out.push(head.iter().collect::<String>().trim_end().to_string());
        chars = chars[rest_start..].to_vec();
        // Continuation lines do not start with the separating space.
        while chars.first() == Some(&' ') && brk.is_some() {
            chars.remove(0);
        }
    }
}

pub(crate) fn layout(text: &str) -> TextDoc {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let cols = columns();
    let per_page = lines_per_page();
    let mut pages: Vec<Vec<String>> = Vec::new();
    for section in text.split('\u{0C}') {
        let mut lines = Vec::new();
        for raw in section.split('\n') {
            wrap(&clean_line(raw), cols, &mut lines);
        }
        // Drop trailing empty lines of the section.
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        if lines.is_empty() {
            pages.push(Vec::new());
            continue;
        }
        for chunk in lines.chunks(per_page) {
            pages.push(chunk.to_vec());
        }
    }
    // A trailing form feed does not create an empty page; neither do leading/trailing
    // empty sections.
    while pages.last().is_some_and(|p| p.is_empty()) {
        pages.pop();
    }
    TextDoc { pages }
}

impl TextDoc {
    /// Render page `index` as an A4 page into `w × h` pixels.
    pub fn render(&self, index: usize, w: u32, h: u32) -> Gray {
        let sx = w as f32 / A4_W_PT;
        let sy = h as f32 / A4_H_PT;
        let mut c = Canvas::new(w, h, sx, sy);
        let cap = metrics(FontKind::Mono, FONT_SIZE).cap_height;
        for (i, line) in self.pages[index].iter().enumerate() {
            let baseline = MARGIN_TOP + cap + i as f32 * LINE_HEIGHT;
            // Draw character by character on the monospace grid so that columns line up
            // even when glyphs come from a fallback font.
            for (col, ch) in line.chars().enumerate() {
                if ch == ' ' {
                    continue;
                }
                let mut buf = [0u8; 4];
                c.draw_text(
                    FontKind::Mono,
                    FONT_SIZE,
                    MARGIN_X + col as f32 * ADVANCE,
                    baseline,
                    ch.encode_utf8(&mut buf),
                    Align::Left,
                    0.0,
                );
            }
        }
        c.to_gray()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry() {
        assert_eq!(columns(), 80);
        let n = lines_per_page();
        assert!((58..=66).contains(&n), "{n}");
    }

    #[test]
    fn wrapping_tabs_and_form_feeds() {
        let long = "word ".repeat(40);
        let doc = layout(&format!("a\tb\n{long}\n\u{0C}second page\u{0C}"));
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0][0], format!("a{}b", " ".repeat(7)));
        assert!(doc.pages[0].len() >= 3);
        assert!(doc.pages[0].iter().all(|l| l.chars().count() <= 80));
        assert_eq!(doc.pages[1], vec!["second page".to_string()]);
        let many: String = (0..200).map(|i| format!("line {i}\n")).collect();
        let doc = layout(&many);
        assert_eq!(doc.pages.len(), 200usize.div_ceil(lines_per_page()));
        let hard = layout(&"x".repeat(170));
        assert_eq!(hard.pages[0].len(), 3);
        assert!(layout("   \n\n\u{0C}").pages.is_empty());
    }
}
