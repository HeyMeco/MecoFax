//! Phonebook import/export: vCard 3/4, CSV (with header detection, German headers too) and
//! FRITZ!Box phonebook XML.

use std::collections::HashMap;

/// A contact as read from / written to a phonebook file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactRecord {
    pub name: String,
    pub company: String,
    /// (label, number)
    pub fax_numbers: Vec<(String, String)>,
    pub phone: String,
    pub email: String,
    pub notes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    VCard,
    Csv,
    FritzXml,
}

/// Detect the file format: by content first, then by file extension, else CSV.
/// Returns `None` for empty or binary input.
pub fn detect_format(bytes: &[u8], filename: Option<&str>) -> Option<ImportFormat> {
    let b = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let start = b.iter().position(|c| !c.is_ascii_whitespace())?;
    let head: Vec<u8> = b[start..]
        .iter()
        .take(512)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if head.starts_with(b"begin:vcard") {
        return Some(ImportFormat::VCard);
    }
    if head.starts_with(b"<?xml") || head.starts_with(b"<phonebook") {
        return Some(ImportFormat::FritzXml);
    }
    if let Some(name) = filename {
        let lower = name.to_ascii_lowercase();
        let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        match ext {
            "vcf" | "vcard" => return Some(ImportFormat::VCard),
            "xml" => return Some(ImportFormat::FritzXml),
            "csv" | "txt" | "tsv" => return Some(ImportFormat::Csv),
            _ => {}
        }
    }
    if b.contains(&0) {
        return None;
    }
    Some(ImportFormat::Csv)
}

/// Parse a phonebook file. Records without a name get the company or first number as name;
/// records with neither name, company nor any number are dropped.
pub fn parse(bytes: &[u8], filename: Option<&str>) -> Result<Vec<ContactRecord>, String> {
    let format =
        detect_format(bytes, filename).ok_or_else(|| "empty or unsupported file".to_string())?;
    let text = decode_text(bytes);
    let records = match format {
        ImportFormat::VCard => parse_vcard(&text),
        ImportFormat::Csv => parse_csv(&text)?,
        ImportFormat::FritzXml => parse_fritz(&text)?,
    };
    Ok(records.into_iter().filter_map(finalize).collect())
}

fn finalize(mut r: ContactRecord) -> Option<ContactRecord> {
    r.name = r.name.trim().to_string();
    r.company = r.company.trim().to_string();
    r.phone = r.phone.trim().to_string();
    r.email = r.email.trim().to_string();
    r.notes = r.notes.trim().to_string();
    r.fax_numbers = r
        .fax_numbers
        .into_iter()
        .map(|(l, n)| (l.trim().to_string(), n.trim().to_string()))
        .filter(|(_, n)| !n.is_empty())
        .collect();
    if r.name.is_empty() {
        r.name = if !r.company.is_empty() {
            r.company.clone()
        } else if let Some((_, n)) = r.fax_numbers.first() {
            n.clone()
        } else {
            r.phone.clone()
        };
    }
    if r.name.is_empty() && r.company.is_empty() && r.fax_numbers.is_empty() && r.phone.is_empty() {
        return None;
    }
    Some(r)
}

/// UTF-8 (BOM stripped), falling back to Windows-1252 / Latin-1.
fn decode_text(bytes: &[u8]) -> String {
    let b = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| cp1252(c)).collect(),
    }
}

fn cp1252(c: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&c) {
        HIGH[(c - 0x80) as usize]
    } else {
        c as char
    }
}

fn latin1_lossy(bytes: &[u8]) -> String {
    bytes.iter().map(|&c| cp1252(c)).collect()
}

// ---------------------------------------------------------------------------------------------
// vCard
// ---------------------------------------------------------------------------------------------

struct VLine {
    group: Option<String>,
    name: String,
    /// Lowercased TYPE values and bare params.
    types: Vec<String>,
    params: HashMap<String, String>,
    raw_value: String,
}

/// Split at `sep` outside double quotes.
fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_q = false;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if c == '"' {
            in_q = !in_q;
        } else if c == sep && !in_q {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&s[start..]);
    out
}

fn unfold_vcard(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(prev) = lines.last_mut() {
            if line.starts_with(' ') || line.starts_with('\t') {
                prev.push_str(&line[1..]);
                continue;
            }
            // Quoted-printable soft line break.
            let is_qp = prev
                .split_once(':')
                .map(|(n, _)| n.to_ascii_uppercase().contains("QUOTED-PRINTABLE"))
                .unwrap_or(false);
            if is_qp && prev.ends_with('=') {
                prev.pop();
                prev.push_str(line);
                continue;
            }
        }
        lines.push(line.to_string());
    }
    lines
}

fn parse_vline(line: &str) -> Option<VLine> {
    // The first ':' outside quotes separates name/params from value.
    let mut in_q = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        if c == '"' {
            in_q = !in_q;
        } else if c == ':' && !in_q {
            colon = Some(i);
            break;
        }
    }
    let colon = colon?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let parts = split_unquoted(head, ';');
    let full_name = parts[0].trim();
    let (group, name) = match full_name.rsplit_once('.') {
        Some((g, n)) => (Some(g.to_ascii_lowercase()), n.to_ascii_uppercase()),
        None => (None, full_name.to_ascii_uppercase()),
    };
    let mut types = Vec::new();
    let mut params = HashMap::new();
    for p in &parts[1..] {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        match p.split_once('=') {
            Some((k, v)) => {
                let k = k.trim().to_ascii_uppercase();
                let v = v.trim();
                if k == "TYPE" {
                    for t in split_unquoted(v, ',') {
                        let t = t.trim().trim_matches('"');
                        for t2 in t.split(',') {
                            let t2 = t2.trim();
                            if !t2.is_empty() {
                                types.push(t2.to_ascii_lowercase());
                            }
                        }
                    }
                } else {
                    params.insert(k, v.trim_matches('"').to_string());
                }
            }
            None => {
                let up = p.to_ascii_uppercase();
                if up == "QUOTED-PRINTABLE" || up == "BASE64" || up == "8BIT" {
                    params.insert("ENCODING".into(), up);
                } else {
                    types.push(p.to_ascii_lowercase());
                }
            }
        }
    }
    let mut raw_value = value.to_string();
    if params
        .get("ENCODING")
        .map(|e| e.eq_ignore_ascii_case("QUOTED-PRINTABLE"))
        .unwrap_or(false)
    {
        let bytes = decode_qp(value);
        let charset = params
            .get("CHARSET")
            .map(|c| c.to_ascii_lowercase())
            .unwrap_or_default();
        raw_value = if charset.is_empty() || charset == "utf-8" || charset == "utf8" {
            match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(e) => latin1_lossy(e.as_bytes()),
            }
        } else {
            latin1_lossy(&bytes)
        };
    }
    Some(VLine {
        group,
        name,
        types,
        params,
        raw_value,
    })
}

fn decode_qp(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (
                b.get(i + 1).and_then(|&c| hex(c)),
                b.get(i + 2).and_then(|&c| hex(c)),
            ) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Unescape a vCard text value (`\n`, `\,`, `\;`, `\\`).
fn vunescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Split a structured value at unescaped `;`.
fn split_structured(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                cur.push('\\');
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ';' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().map(|p| vunescape(&p)).collect()
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

/// Label from an X-ABLabel value (Apple wraps standard labels as `_$!<WorkFax>!$_`).
fn ab_label(raw: &str) -> String {
    let l = raw.trim();
    if let Some(inner) = l.strip_prefix("_$!<").and_then(|x| x.strip_suffix(">!$_")) {
        let low = inner.to_ascii_lowercase();
        return if low.contains("work") {
            "Work".into()
        } else if low.contains("home") {
            "Home".into()
        } else if low.contains("fax") || low.contains("other") {
            String::new()
        } else {
            inner.to_string()
        };
    }
    l.to_string()
}

fn label_from_types(types: &[String]) -> String {
    for t in types {
        if t.contains("fax")
            || matches!(t.as_str(), "pref" | "voice" | "internet" | "text" | "uri")
            || t.starts_with("x-")
        {
            continue;
        }
        return match t.as_str() {
            "work" => "Work".into(),
            "home" => "Home".into(),
            other => capitalize(other),
        };
    }
    String::new()
}

fn parse_vcard(text: &str) -> Vec<ContactRecord> {
    struct Tel {
        group: Option<String>,
        types: Vec<String>,
        number: String,
    }
    let mut out = Vec::new();
    /// Record, TEL lines, group labels (X-ABLabel), name built from N.
    type Card = (ContactRecord, Vec<Tel>, HashMap<String, String>, String);
    let mut cur: Option<Card> = None;
    for line in unfold_vcard(text) {
        if line.trim().is_empty() {
            continue;
        }
        let Some(v) = parse_vline(&line) else {
            continue;
        };
        match v.name.as_str() {
            "BEGIN" if v.raw_value.trim().eq_ignore_ascii_case("VCARD") => {
                cur = Some((
                    ContactRecord::default(),
                    Vec::new(),
                    HashMap::new(),
                    String::new(),
                ));
            }
            "END" if v.raw_value.trim().eq_ignore_ascii_case("VCARD") => {
                if let Some((mut rec, tels, labels, n_name)) = cur.take() {
                    if rec.name.trim().is_empty() {
                        rec.name = n_name;
                    }
                    for t in tels {
                        let is_fax = t.types.iter().any(|x| x.contains("fax"));
                        if is_fax {
                            let label = t
                                .group
                                .as_ref()
                                .and_then(|g| labels.get(g))
                                .map(|l| ab_label(l))
                                .unwrap_or_else(|| label_from_types(&t.types));
                            rec.fax_numbers.push((label, t.number));
                        } else if rec.phone.is_empty() {
                            rec.phone = t.number;
                        }
                    }
                    out.push(rec);
                }
            }
            _ => {
                let Some((rec, tels, labels, n_name)) = cur.as_mut() else {
                    continue;
                };
                match v.name.as_str() {
                    "FN" => rec.name = vunescape(&v.raw_value).trim().to_string(),
                    "N" => {
                        let p = split_structured(&v.raw_value);
                        let get =
                            |i: usize| p.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
                        let parts = [get(3), get(1), get(2), get(0), get(4)];
                        *n_name = parts
                            .iter()
                            .filter(|s| !s.is_empty())
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(" ");
                    }
                    "ORG" => {
                        if rec.company.is_empty() {
                            rec.company = split_structured(&v.raw_value)
                                .into_iter()
                                .next()
                                .unwrap_or_default()
                                .trim()
                                .to_string();
                        }
                    }
                    "TEL" => {
                        let mut num = vunescape(&v.raw_value).trim().to_string();
                        if num.len() >= 4 && num[..4].eq_ignore_ascii_case("tel:") {
                            num = num[4..].to_string();
                        }
                        if let Some((n, _)) = num.split_once(";ext=") {
                            num = n.to_string();
                        }
                        let num = num.trim().to_string();
                        if !num.is_empty() {
                            let mut types = v.types.clone();
                            if v.params.contains_key("X-FAX") {
                                types.push("fax".into());
                            }
                            tels.push(Tel {
                                group: v.group.clone(),
                                types,
                                number: num,
                            });
                        }
                    }
                    "EMAIL" => {
                        if rec.email.is_empty() {
                            let mut e = vunescape(&v.raw_value).trim().to_string();
                            if e.len() >= 7 && e[..7].eq_ignore_ascii_case("mailto:") {
                                e = e[7..].to_string();
                            }
                            rec.email = e;
                        }
                    }
                    "NOTE" => {
                        let n = vunescape(&v.raw_value);
                        if !rec.notes.is_empty() {
                            rec.notes.push('\n');
                        }
                        rec.notes.push_str(n.trim());
                    }
                    "X-ABLABEL" => {
                        if let Some(g) = &v.group {
                            labels.insert(g.clone(), vunescape(&v.raw_value));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

fn vescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Fold a content line at 75 octets (at char boundaries), CRLF terminated.
fn fold_line(out: &mut String, line: &str) {
    let mut width = 0;
    for c in line.chars() {
        let l = c.len_utf8();
        if width + l > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += l;
    }
    out.push_str("\r\n");
}

/// Export contacts as vCard 3.0.
pub fn export_vcard(contacts: &[ContactRecord]) -> String {
    let mut out = String::new();
    for c in contacts {
        fold_line(&mut out, "BEGIN:VCARD");
        fold_line(&mut out, "VERSION:3.0");
        fold_line(&mut out, &format!("FN:{}", vescape(&c.name)));
        fold_line(&mut out, &format!("N:{};;;;", vescape(&c.name)));
        if !c.company.is_empty() {
            fold_line(&mut out, &format!("ORG:{}", vescape(&c.company)));
        }
        let mut item = 0;
        for (label, number) in &c.fax_numbers {
            match label.to_ascii_lowercase().as_str() {
                "work" | "büro" | "buero" | "office" | "geschäftlich" => {
                    fold_line(&mut out, &format!("TEL;TYPE=WORK,FAX:{number}"));
                }
                "home" | "privat" | "private" => {
                    fold_line(&mut out, &format!("TEL;TYPE=HOME,FAX:{number}"))
                }
                "" | "fax" => fold_line(&mut out, &format!("TEL;TYPE=FAX:{number}")),
                _ => {
                    item += 1;
                    fold_line(&mut out, &format!("item{item}.TEL;TYPE=FAX:{number}"));
                    fold_line(
                        &mut out,
                        &format!("item{item}.X-ABLabel:{}", vescape(label)),
                    );
                }
            }
        }
        if !c.phone.is_empty() {
            fold_line(&mut out, &format!("TEL;TYPE=VOICE:{}", c.phone));
        }
        if !c.email.is_empty() {
            fold_line(
                &mut out,
                &format!("EMAIL;TYPE=INTERNET:{}", vescape(&c.email)),
            );
        }
        if !c.notes.is_empty() {
            fold_line(&mut out, &format!("NOTE:{}", vescape(&c.notes)));
        }
        fold_line(&mut out, "END:VCARD");
    }
    out
}

// ---------------------------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Col {
    Name,
    First,
    Last,
    Company,
    /// Fax column with a label derived from the header.
    Fax(String),
    FaxLabel,
    Phone,
    Email,
    Notes,
    Ignore,
}

fn classify_header(h: &str) -> Col {
    let n: String = h
        .trim()
        .trim_matches('"')
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let n = n.as_str();
    match n {
        "name"
        | "full name"
        | "fullname"
        | "display name"
        | "anzeigename"
        | "vollständiger name"
        | "kontakt"
        | "contact" => {
            return Col::Name;
        }
        "first name" | "firstname" | "given name" | "vorname" => return Col::First,
        "last name" | "lastname" | "family name" | "surname" | "nachname" | "familienname" => {
            return Col::Last;
        }
        "company" | "firma" | "organisation" | "organization" | "unternehmen" | "org" => {
            return Col::Company;
        }
        "fax_label" | "fax label" | "faxlabel" | "fax-label" | "fax bezeichnung" => {
            return Col::FaxLabel;
        }
        "fax" | "telefax" | "faxnummer" | "fax number" | "fax_number" | "faxnumber" => {
            return Col::Fax(String::new());
        }
        "phone" | "telefon" | "telefonnummer" | "phone number" | "mobile" | "handy" | "tel" => {
            return Col::Phone;
        }
        "email" | "e-mail" | "mail" | "e-mail-adresse" | "email address" | "e-mail address" => {
            return Col::Email;
        }
        "notes" | "notiz" | "notizen" | "note" | "bemerkung" | "bemerkungen" | "kommentar" => {
            return Col::Notes;
        }
        _ => {}
    }
    if n.contains("fax") {
        let label = if [
            "gesch", "business", "work", "büro", "buero", "office", "dienst",
        ]
        .iter()
        .any(|k| n.contains(k))
        {
            "Work"
        } else if ["privat", "home", "private"].iter().any(|k| n.contains(k)) {
            "Home"
        } else {
            ""
        };
        return Col::Fax(label.to_string());
    }
    if n.contains("e-mail") || n.contains("email") {
        return Col::Email;
    }
    if ["telefon", "phone", "mobil", "handy"]
        .iter()
        .any(|k| n.contains(k))
    {
        return Col::Phone;
    }
    Col::Ignore
}

fn detect_delimiter(header: &str) -> u8 {
    let (mut comma, mut semi, mut tab) = (0, 0, 0);
    let mut in_q = false;
    for c in header.chars() {
        match c {
            '"' => in_q = !in_q,
            ',' if !in_q => comma += 1,
            ';' if !in_q => semi += 1,
            '\t' if !in_q => tab += 1,
            _ => {}
        }
    }
    if tab > 0 && tab >= semi && tab >= comma {
        b'\t'
    } else if semi > comma {
        b';'
    } else {
        b','
    }
}

fn split_multi(cell: &str, delim: u8) -> Vec<String> {
    cell.split(|c: char| c == '|' || (c == ';' && delim != b';') || (c == ',' && delim != b','))
        .map(|s| s.trim().to_string())
        .collect()
}

fn parse_csv(text: &str) -> Result<Vec<ContactRecord>, String> {
    let body = text.trim_start_matches(['\r', '\n']);
    let header_line = body
        .lines()
        .next()
        .ok_or_else(|| "empty CSV file".to_string())?;
    let delim = detect_delimiter(header_line);
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(body.as_bytes());
    let mut rows = rdr.records();
    let header = match rows.next() {
        Some(Ok(h)) => h,
        Some(Err(e)) => return Err(format!("invalid CSV: {e}")),
        None => return Err("empty CSV file".into()),
    };
    let cols: Vec<Col> = header.iter().map(classify_header).collect();
    let recognized = cols.iter().any(|c| {
        matches!(
            c,
            Col::Name | Col::First | Col::Last | Col::Company | Col::Fax(_)
        )
    });
    if !recognized {
        return Err("CSV header not recognized (expected columns like name, company, fax)".into());
    }
    let mut out = Vec::new();
    for row in rows {
        let row = row.map_err(|e| format!("invalid CSV: {e}"))?;
        if row.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let mut rec = ContactRecord::default();
        let (mut first, mut last) = (String::new(), String::new());
        let mut fax_labels: Vec<String> = Vec::new();
        for (i, cell) in row.iter().enumerate() {
            let cell = cell.trim();
            if cell.is_empty() {
                continue;
            }
            match cols.get(i).unwrap_or(&Col::Ignore) {
                Col::Name => {
                    if rec.name.is_empty() {
                        rec.name = cell.to_string()
                    }
                }
                Col::First => first = cell.to_string(),
                Col::Last => last = cell.to_string(),
                Col::Company => {
                    if rec.company.is_empty() {
                        rec.company = cell.to_string()
                    }
                }
                Col::Fax(label) => {
                    for n in split_multi(cell, delim) {
                        if !n.is_empty() {
                            rec.fax_numbers.push((label.clone(), n));
                        }
                    }
                }
                Col::FaxLabel => fax_labels = split_multi(cell, delim),
                Col::Phone => {
                    if rec.phone.is_empty() {
                        rec.phone = cell.to_string()
                    }
                }
                Col::Email => {
                    if rec.email.is_empty() {
                        rec.email = cell.to_string()
                    }
                }
                Col::Notes => {
                    if !rec.notes.is_empty() {
                        rec.notes.push('\n');
                    }
                    rec.notes.push_str(cell);
                }
                Col::Ignore => {}
            }
        }
        if rec.name.is_empty() {
            rec.name = [first, last]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
        }
        for (i, l) in fax_labels.into_iter().enumerate() {
            if let Some(f) = rec.fax_numbers.get_mut(i)
                && f.0.is_empty()
            {
                f.0 = l;
            }
        }
        out.push(rec);
    }
    Ok(out)
}

/// Export contacts as CSV: `name,company,fax,fax_label,phone,email,notes`.
pub fn export_csv(contacts: &[ContactRecord]) -> String {
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(Vec::new());
    let _ = w.write_record([
        "name",
        "company",
        "fax",
        "fax_label",
        "phone",
        "email",
        "notes",
    ]);
    for c in contacts {
        let fax = c
            .fax_numbers
            .iter()
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        let labels = if c.fax_numbers.iter().all(|(l, _)| l.is_empty()) {
            String::new()
        } else {
            c.fax_numbers
                .iter()
                .map(|(l, _)| l.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        };
        let _ = w.write_record([
            &c.name, &c.company, &fax, &labels, &c.phone, &c.email, &c.notes,
        ]);
    }
    String::from_utf8(w.into_inner().unwrap_or_default()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// FRITZ!Box phonebook XML
// ---------------------------------------------------------------------------------------------

fn parse_fritz(text: &str) -> Result<Vec<ContactRecord>, String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut cur: Option<ContactRecord> = None;
    let mut number_type = String::new();
    let mut saw_root = false;
    loop {
        let ev = reader
            .read_event()
            .map_err(|e| format!("invalid XML: {e}"))?;
        let text_val: Option<String> = match &ev {
            Event::Start(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
                if name == "phonebook" || name == "phonebooks" {
                    saw_root = true;
                }
                if name == "contact" {
                    cur = Some(ContactRecord::default());
                }
                if name == "number" {
                    number_type.clear();
                    for a in e.attributes().flatten() {
                        if a.key.as_ref().eq_ignore_ascii_case(b"type") {
                            number_type = a
                                .unescape_value()
                                .map(|v| v.to_string())
                                .unwrap_or_default()
                                .to_ascii_lowercase();
                        }
                    }
                }
                stack.push(name);
                None
            }
            Event::End(_) => {
                if stack.pop().as_deref() == Some("contact")
                    && let Some(r) = cur.take()
                {
                    out.push(r);
                }
                None
            }
            Event::Text(t) => Some(match t.unescape() {
                Ok(s) => s.to_string(),
                Err(_) => String::from_utf8_lossy(t.as_ref()).to_string(),
            }),
            Event::CData(c) => Some(String::from_utf8_lossy(c.as_ref()).to_string()),
            Event::Eof => break,
            _ => None,
        };
        let (Some(value), Some(rec)) = (text_val, cur.as_mut()) else {
            continue;
        };
        let value = value.trim().to_string();
        if value.is_empty() {
            continue;
        }
        let Some(el) = stack.last() else { continue };
        match el.as_str() {
            "realname" => rec.name = value,
            "number" => {
                if number_type.contains("fax") {
                    let label = if number_type.contains("work") || number_type.contains("business")
                    {
                        "Work"
                    } else if number_type.contains("home") || number_type.contains("private") {
                        "Home"
                    } else {
                        ""
                    };
                    rec.fax_numbers.push((label.to_string(), value));
                } else if rec.phone.is_empty() {
                    rec.phone = value;
                }
            }
            "email" => {
                if rec.email.is_empty() {
                    rec.email = value;
                }
            }
            "company" | "organization" => {
                if rec.company.is_empty() {
                    rec.company = value;
                }
            }
            "note" | "notes" => rec.notes = value,
            _ => {}
        }
    }
    if !saw_root {
        return Err("not a FRITZ!Box phonebook (missing <phonebook> element)".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fax(l: &str, n: &str) -> (String, String) {
        (l.to_string(), n.to_string())
    }

    #[test]
    fn detects_formats() {
        assert_eq!(
            detect_format(b"\xEF\xBB\xBF  begin:VCARD\r\n", None),
            Some(ImportFormat::VCard)
        );
        assert_eq!(
            detect_format(b"<?xml version=\"1.0\"?><phonebooks/>", None),
            Some(ImportFormat::FritzXml)
        );
        assert_eq!(
            detect_format(b"<phonebook></phonebook>", None),
            Some(ImportFormat::FritzXml)
        );
        assert_eq!(
            detect_format(b"name,fax\n", Some("x.txt")),
            Some(ImportFormat::Csv)
        );
        assert_eq!(
            detect_format(b"whatever", Some("book.vcf")),
            Some(ImportFormat::VCard)
        );
        assert_eq!(
            detect_format(b"whatever", Some("book.XML")),
            Some(ImportFormat::FritzXml)
        );
        assert_eq!(detect_format(b"name;fax", None), Some(ImportFormat::Csv));
        assert_eq!(detect_format(b"   \n", None), None);
        assert_eq!(detect_format(b"ab\0cd", None), None);
    }

    #[test]
    fn vcard3_and_variants() {
        let v = "\u{feff}BEGIN:VCARD\r\nVERSION:3.0\r\nN:Muster;Max;;Dr.;\r\nORG:Muster GmbH;Vertrieb\r\n\
TEL;TYPE=work,fax:+49 30 1234567\r\nTEL;TYPE=\"home,fax\":030 7654321\r\nTEL;TYPE=CELL:0171 12345\r\n\
TEL;TYPE=fax:0301111\r\nEMAIL;TYPE=INTERNET:max@example.com\r\nEMAIL:other@example.com\r\n\
NOTE:Line one\\nLine two\\, with comma\\; and semicolon\r\n  continued\r\nEND:VCARD\r\n\
BEGIN:VCARD\nVERSION:2.1\nFN:Alte Firma\nTEL;WORK;FAX:0899999\nTEL;FAX:0898888\nTEL;VOICE:089111\nEND:VCARD\n";
        let r = parse(v.as_bytes(), None).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "Dr. Max Muster");
        assert_eq!(r[0].company, "Muster GmbH");
        assert_eq!(
            r[0].fax_numbers,
            vec![
                fax("Work", "+49 30 1234567"),
                fax("Home", "030 7654321"),
                fax("", "0301111")
            ]
        );
        assert_eq!(r[0].phone, "0171 12345");
        assert_eq!(r[0].email, "max@example.com");
        assert_eq!(
            r[0].notes,
            "Line one\nLine two, with comma; and semicolon continued"
        );
        assert_eq!(r[1].name, "Alte Firma");
        assert_eq!(
            r[1].fax_numbers,
            vec![fax("Work", "0899999"), fax("", "0898888")]
        );
        assert_eq!(r[1].phone, "089111");
    }

    #[test]
    fn vcard4_uri_groups_qp() {
        let v = "BEGIN:VCARD\nVERSION:4.0\nFN:Erika Mustermann\n\
TEL;VALUE=uri;TYPE=\"fax,work\":tel:+49-221-9999123\n\
item1.TEL;TYPE=X-WORKFAX:+49 221 5555\nitem1.X-ABLabel:Büro\n\
item2.TEL:+49 221 6666\nitem2.X-ABLabel:_$!<HomeFax>!$_\n\
TEL;TYPE=X-FAX:0221 777\nEND:VCARD\n\
BEGIN:VCARD\nVERSION:2.1\nFN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:J=C3=BCrgen M=C3=BC=\nller\n\
ORG;CHARSET=ISO-8859-1;ENCODING=QUOTED-PRINTABLE:B=E4ckerei\nTEL;FAX:0301\nEND:VCARD\n\
BEGIN:VCARD\nVERSION:3.0\nEMAIL:nobody@example.com\nEND:VCARD\n";
        let r = parse(v.as_bytes(), None).unwrap();
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!(
            r[0].fax_numbers,
            vec![
                fax("Work", "+49-221-9999123"),
                fax("Büro", "+49 221 5555"),
                fax("", "0221 777")
            ]
        );
        // item2 has no TYPE=fax: it's the phone even though its label says HomeFax
        assert_eq!(r[0].phone, "+49 221 6666");
        assert_eq!(r[1].name, "Jürgen Müller");
        assert_eq!(r[1].company, "Bäckerei");
        assert_eq!(r[1].fax_numbers, vec![fax("", "0301")]);
    }

    #[test]
    fn vcard_round_trip() {
        let c = vec![
            ContactRecord {
                name: "Müller, Hans; Sohn".into(),
                company: "Hans Müller & Söhne GmbH und eine sehr lange Firmenbezeichnung, die gefaltet werden muss".into(),
                fax_numbers: vec![fax("Work", "+49 30 1"), fax("Home", "+49 30 2"), fax("", "+49 30 3"), fax("Lager", "+49 30 4")],
                phone: "+49 30 5".into(),
                email: "hans@example.com".into(),
                notes: "a\nb\\c".into(),
            },
            ContactRecord { name: "Nur Fax".into(), fax_numbers: vec![fax("", "0301")], ..Default::default() },
        ];
        let s = export_vcard(&c);
        assert!(s.lines().all(|l| l.len() <= 76), "{s}");
        assert!(s.contains("\r\n"));
        let back = parse(s.as_bytes(), Some("export.vcf")).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn csv_english_and_round_trip() {
        let csv = "name,company,fax,phone,email,notes\nAlice,ACME,\"+1 555 1; +1 555 2\",+1 555 3,a@acme.test,hello\n,,,,,\n,Bob Corp,+1 777,,,\n";
        let r = parse(csv.as_bytes(), Some("c.csv")).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(
            r[0].fax_numbers,
            vec![fax("", "+1 555 1"), fax("", "+1 555 2")]
        );
        assert_eq!(r[0].phone, "+1 555 3");
        assert_eq!(r[1].name, "Bob Corp");

        let c = vec![
            ContactRecord {
                name: "Alice \"Al\" Smith".into(),
                company: "ACME, Inc.".into(),
                fax_numbers: vec![fax("Work", "+1 555 1"), fax("Home", "+1 555 2")],
                phone: "+1 555 3".into(),
                email: "a@acme.test".into(),
                notes: "multi\nline".into(),
            },
            ContactRecord {
                name: "Bob".into(),
                fax_numbers: vec![fax("", "+1 777")],
                ..Default::default()
            },
        ];
        let s = export_csv(&c);
        assert!(s.starts_with("name,company,fax,fax_label,phone,email,notes\r\n"));
        assert_eq!(parse(s.as_bytes(), Some("x.csv")).unwrap(), c);
    }

    #[test]
    fn csv_german_outlook_latin1() {
        let text = "\"Vorname\";\"Nachname\";\"Firma\";\"Fax geschäftlich\";\"Fax privat\";\"Telefon geschäftlich\";\"Mobiltelefon\";\"E-Mail-Adresse\";\"Notizen\"\r\n\
\"Jürgen\";\"Größe\";\"Bäckerei Größe\";\"+49 89 123, +49 89 124\";\"\";\"+49 89 100\";\"0171 1\";\"j@example.de\";\"Kunde\"\r\n\
\"\";\"\";\"Nur Firma AG\";\"\";\"089 5\";\"\";\"\";\"\";\"\"\r\n";
        // encode as Latin-1
        let bytes: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
        assert!(std::str::from_utf8(&bytes).is_err());
        let r = parse(&bytes, Some("outlook.csv")).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "Jürgen Größe");
        assert_eq!(r[0].company, "Bäckerei Größe");
        assert_eq!(
            r[0].fax_numbers,
            vec![fax("Work", "+49 89 123"), fax("Work", "+49 89 124")]
        );
        assert_eq!(r[0].phone, "+49 89 100");
        assert_eq!(r[0].email, "j@example.de");
        assert_eq!(r[0].notes, "Kunde");
        assert_eq!(r[1].name, "Nur Firma AG");
        assert_eq!(r[1].fax_numbers, vec![fax("Home", "089 5")]);
    }

    #[test]
    fn csv_tab_and_german_simple_headers() {
        let csv = "Name\tFirma\tFax\tTelefon\tE-Mail\tNotiz\nPeter\tP AG\t030 1|030 2\t030 3\tp@x.de\tn\n";
        let r = parse(csv.as_bytes(), None).unwrap();
        assert_eq!(r[0].fax_numbers, vec![fax("", "030 1"), fax("", "030 2")]);
        assert_eq!(r[0].company, "P AG");
        assert_eq!(r[0].email, "p@x.de");
    }

    #[test]
    fn csv_unrecognized_header() {
        assert!(parse(b"foo,bar\n1,2\n", Some("a.csv")).is_err());
    }

    #[test]
    fn fritz_xml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<phonebooks><phonebook name="Telefonbuch" owner="0">
<contact><category>0</category><person><realName>Kanzlei M&#252;ller &amp; Partner</realName></person>
<telephony nid="4"><number type="fax_work" prio="0" id="0">030123456</number>
<number type="work" prio="1" id="1">030123450</number><number type="home" id="2">030999</number>
<number type="mobile" id="3"/></telephony>
<services nid="1"><email classifier="private" id="0">info@kanzlei.example</email></services>
<setup /><uniqueid>12</uniqueid></contact>
<contact><person><realName>Privat</realName></person><telephony><number type="fax_home">089 1</number><number type="fax">089 2</number></telephony></contact>
<contact><person><realName></realName></person><telephony></telephony></contact>
</phonebook></phonebooks>"#;
        let r = parse(xml.as_bytes(), None).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "Kanzlei Müller & Partner");
        assert_eq!(r[0].fax_numbers, vec![fax("Work", "030123456")]);
        assert_eq!(r[0].phone, "030123450");
        assert_eq!(r[0].email, "info@kanzlei.example");
        assert_eq!(
            r[1].fax_numbers,
            vec![fax("Home", "089 1"), fax("", "089 2")]
        );

        let bare = "<phonebook><contact><person><realName>A</realName></person><telephony><number type=\"fax_work\">1</number></telephony></contact></phonebook>";
        assert_eq!(parse(bare.as_bytes(), Some("pb.xml")).unwrap().len(), 1);
        assert!(parse(b"<?xml version=\"1.0\"?><other/>", None).is_err());
    }
}
