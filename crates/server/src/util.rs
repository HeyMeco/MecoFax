//! Small helpers: timestamps, ids, hashing, random tokens.

use base64::Engine as _;
use jiff::Timestamp;
use rand::RngCore;
use sha2::{Digest, Sha256};

pub fn now() -> Timestamp {
    Timestamp::now()
}

/// RFC 3339 in UTC with second precision: `2026-11-30T14:05:00Z`.
pub fn fmt_ts(ts: Timestamp) -> String {
    ts.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn now_str() -> String {
    fmt_ts(now())
}

pub fn parse_ts(s: &str) -> Option<Timestamp> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(t) = s.parse::<Timestamp>() {
        return Some(t);
    }
    // Accept a plain date (YYYY-MM-DD) as midnight UTC.
    s.parse::<jiff::civil::Date>()
        .ok()
        .and_then(|d| d.to_zoned(jiff::tz::TimeZone::UTC).ok())
        .map(|z| z.timestamp())
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Stable UUID-shaped id derived from a seed (for config-defined accounts/numbers).
pub fn stable_id(seed: &str) -> String {
    let h = Sha256::digest(seed.as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&h[..16]);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).to_string()
}

/// 256-bit random token, base64url without padding.
pub fn random_token() -> String {
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// Random human-friendly password (letters/digits, no ambiguous chars).
pub fn random_password(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..len)
        .map(|_| CHARS[(rng.next_u32() as usize) % CHARS.len()] as char)
        .collect()
}

pub fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let s = s
        .split_once("base64,")
        .map(|(_, d)| d.to_string())
        .unwrap_or(s);
    base64::engine::general_purpose::STANDARD
        .decode(&s)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&s))
        .ok()
}

/// Free bytes on the file system holding `path` (None if unavailable).
pub fn disk_free(path: &std::path::Path) -> Option<u64> {
    let st = rustix::fs::statvfs(path).ok()?;
    Some(st.f_bavail.saturating_mul(st.f_frsize))
}

/// Recursive directory size.
pub fn dir_size(path: &std::path::Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => total += dir_size(&e.path()),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

/// Escape for LIKE patterns used with `ESCAPE '\'`.
pub fn like_pattern(q: &str) -> String {
    let mut s = String::from("%");
    for c in q.to_lowercase().chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('%');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        let t = parse_ts("2026-11-30T14:05:00Z").unwrap();
        assert_eq!(fmt_ts(t), "2026-11-30T14:05:00Z");
        let t = parse_ts("2026-11-30T15:05:00+01:00").unwrap();
        assert_eq!(fmt_ts(t), "2026-11-30T14:05:00Z");
        assert_eq!(
            fmt_ts(parse_ts("2026-01-02").unwrap()),
            "2026-01-02T00:00:00Z"
        );
        assert!(parse_ts("nope").is_none());
    }

    #[test]
    fn ids() {
        assert_eq!(stable_id("a"), stable_id("a"));
        assert_ne!(stable_id("a"), stable_id("b"));
        assert!(uuid::Uuid::parse_str(&stable_id("x")).is_ok());
        assert_eq!(random_token().len(), 43);
    }
}
