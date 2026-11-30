//! Text templates: header line, forwarding filenames/subjects, date formatting.

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::render::HeaderLine;

pub fn tz(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

/// Format with tokens `yyyy yy MM dd HH mm ss` (everything else is literal).
pub fn format_date(ts: Timestamp, time_zone: &str, fmt: &str) -> String {
    let z = ts.to_zoned(tz(time_zone));
    let mut out = String::new();
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    let starts = |i: usize, tok: &str| fmt_starts(&chars, i, tok);
    while i < chars.len() {
        if starts(i, "yyyy") {
            out.push_str(&format!("{:04}", z.year()));
            i += 4;
        } else if starts(i, "yy") {
            out.push_str(&format!("{:02}", z.year() % 100));
            i += 2;
        } else if starts(i, "MM") {
            out.push_str(&format!("{:02}", z.month()));
            i += 2;
        } else if starts(i, "dd") {
            out.push_str(&format!("{:02}", z.day()));
            i += 2;
        } else if starts(i, "HH") {
            out.push_str(&format!("{:02}", z.hour()));
            i += 2;
        } else if starts(i, "mm") {
            out.push_str(&format!("{:02}", z.minute()));
            i += 2;
        } else if starts(i, "ss") {
            out.push_str(&format!("{:02}", z.second()));
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn fmt_starts(chars: &[char], i: usize, tok: &str) -> bool {
    let t: Vec<char> = tok.chars().collect();
    chars.len() >= i + t.len() && chars[i..i + t.len()] == t[..]
}

/// Replace `{name}` / `{name:arg}` placeholders using `f`. Unknown placeholders stay as-is.
pub fn render(tpl: &str, f: &dyn Fn(&str, Option<&str>) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                let inner = &after[..end];
                let (name, arg) = match inner.split_once(':') {
                    Some((n, a)) => (n, Some(a)),
                    None => (inner, None),
                };
                match f(name.trim(), arg) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('{');
                        out.push_str(inner);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Values for the header line.
#[derive(Debug, Clone, Default)]
pub struct HeaderCtx {
    pub date: String,
    pub station_name: String,
    pub station_id: String,
    pub recipient: String,
    pub recipient_number: String,
    pub subject: String,
    pub language: String,
}

pub fn header_line(template: &str, ctx: &HeaderCtx, page: u32, pages: u32) -> HeaderLine {
    let page_label = if ctx.language == "en" {
        "Page"
    } else {
        "Seite"
    };
    let f = |name: &str, _arg: Option<&str>| -> Option<String> {
        Some(match name {
            "date" => ctx.date.clone(),
            "station_name" => ctx.station_name.clone(),
            "station_id" => ctx.station_id.clone(),
            "recipient" => ctx.recipient.clone(),
            "recipient_number" => ctx.recipient_number.clone(),
            "subject" => ctx.subject.clone(),
            "page" => page.to_string(),
            "pages" => pages.to_string(),
            "page_label" => page_label.to_string(),
            _ => return None,
        })
    };
    let parts: Vec<String> = template
        .split('|')
        .map(|p| render(p, &f).trim().to_string())
        .collect();
    match parts.len() {
        0 => HeaderLine {
            left: String::new(),
            center: String::new(),
            right: String::new(),
        },
        1 => HeaderLine {
            left: parts[0].clone(),
            center: String::new(),
            right: String::new(),
        },
        2 => HeaderLine {
            left: parts[0].clone(),
            center: String::new(),
            right: parts[1].clone(),
        },
        _ => HeaderLine {
            left: parts[0].clone(),
            center: parts[1].clone(),
            right: parts[2..].join(" "),
        },
    }
}

/// Sanitize one path component (file or directory name).
pub fn sanitize_component(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            out.push('_');
        } else {
            out.push(c);
        }
    }
    let out = out.trim().trim_matches('.').trim().to_string();
    let out: String = out.chars().take(150).collect();
    if out.is_empty() || out == "." || out == ".." {
        "fax".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let ts: Timestamp = "2026-11-30T14:05:09Z".parse().unwrap();
        assert_eq!(
            format_date(ts, "Europe/Berlin", "dd.MM.yyyy HH:mm"),
            "30.11.2026 15:05"
        );
        assert_eq!(
            format_date(ts, "UTC", "yyyy-MM-dd_HH-mm-ss"),
            "2026-11-30_14-05-09"
        );
        assert_eq!(
            format_date(ts, "America/New_York", "yy/MM/dd HH"),
            "26/11/30 09"
        );
    }

    #[test]
    fn header() {
        let ctx = HeaderCtx {
            date: "30.11.2026 15:05".into(),
            station_name: "ACME".into(),
            station_id: "+49 30 1".into(),
            subject: "Hi".into(),
            language: "de".into(),
            ..Default::default()
        };
        let h = header_line(
            "{date}  {station_name}  {station_id}|{subject}|{page_label} {page}/{pages}",
            &ctx,
            1,
            3,
        );
        assert_eq!(h.left, "30.11.2026 15:05  ACME  +49 30 1");
        assert_eq!(h.center, "Hi");
        assert_eq!(h.right, "Seite 1/3");
        let h = header_line("{unknown} x", &ctx, 1, 1);
        assert_eq!(h.left, "{unknown} x");
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_component("a/b:c*?"), "a_b_c__");
        assert_eq!(sanitize_component(".."), "fax");
        assert_eq!(sanitize_component("  x. "), "x");
    }
}
