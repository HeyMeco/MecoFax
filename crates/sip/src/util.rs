//! Number matching and small SIP text helpers.

use std::net::SocketAddr;

/// Keep digits, '*' and '#'.
pub fn normalize_number(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_digit() || *c == '*' || *c == '#')
        .collect()
}

/// True if `s` looks like a phone number (digits and +*#-./() space only, at least
/// one digit or '*').
pub fn looks_like_number(s: &str) -> bool {
    !s.is_empty()
        && s.chars().any(|c| c.is_ascii_digit() || c == '*')
        && s.chars()
            .all(|c| c.is_ascii_digit() || "+*#-./() ".contains(c))
}

/// Compare two phone numbers ignoring formatting. National/international forms match by
/// suffix after stripping leading zeros/'+' (030123 = 4930123 = +4930123 = 004930123).
/// Numbers containing '*' or '#' (FRITZ!Box internal numbers) must match exactly.
pub fn numbers_match(a: &str, b: &str) -> bool {
    let (na, nb) = (normalize_number(a), normalize_number(b));
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    if na.contains(['*', '#']) || nb.contains(['*', '#']) {
        return false;
    }
    let (sa, sb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
    if sa.is_empty() || sb.is_empty() {
        return false;
    }
    let (short, long) = if sa.len() <= sb.len() {
        (sa, sb)
    } else {
        (sb, sa)
    };
    short.len() >= 4 && long.ends_with(short)
}

/// Parse a name-addr / addr-spec header value into (display name, URI text).
pub fn split_name_addr(v: &str) -> (Option<String>, String) {
    let v = v.trim();
    if let Some(lt) = v.find('<') {
        let disp = v[..lt].trim().trim_matches('"').trim();
        let rest = &v[lt + 1..];
        let uri = rest.split('>').next().unwrap_or(rest);
        let disp = (!disp.is_empty()).then(|| disp.to_string());
        (disp, uri.trim().to_string())
    } else {
        // addr-spec: parameters after ';' belong to the header
        (None, v.split(';').next().unwrap_or(v).trim().to_string())
    }
}

/// The user part of a SIP/tel URI text (percent-decoding not needed for numbers).
pub fn uri_user(uri: &str) -> Option<String> {
    let u = uri.trim();
    let rest = if let Some(r) = u.strip_prefix("sip:").or_else(|| u.strip_prefix("sips:")) {
        r
    } else if let Some(r) = u.strip_prefix("tel:") {
        return Some(r.split(';').next().unwrap_or(r).to_string());
    } else {
        u
    };
    let (user, _) = rest.split_once('@')?;
    let user = user.split(';').next().unwrap_or(user);
    let user = user.split(':').next().unwrap_or(user);
    Some(percent_decode(user))
}

/// Decode %XX escapes.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse "host[:port]" (optionally with a "sip:" prefix) into (host, port).
pub fn split_host_port(s: &str, default_port: u16) -> (String, u16) {
    let s = s.trim();
    let s = s.strip_prefix("sip:").unwrap_or(s);
    let s = s.split(';').next().unwrap_or(s);
    if let Some(rest) = s.strip_prefix('[')
        && let Some((h, after)) = rest.split_once(']')
    {
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse().ok())
            .unwrap_or(default_port);
        return (h.to_string(), port);
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => match p.parse() {
            Ok(p) => (h.to_string(), p),
            Err(_) => (s.to_string(), default_port),
        },
        _ => (s.to_string(), default_port),
    }
}

/// Resolve "host[:port]" to an IPv4 socket address (IPv6 if nothing else).
pub async fn resolve(s: &str, default_port: u16) -> Option<SocketAddr> {
    let (h, p) = split_host_port(s, default_port);
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return Some(SocketAddr::new(ip, p));
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((h.as_str(), p))
        .await
        .ok()?
        .collect();
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or(addrs.first())
        .copied()
}

/// Short stable hash (FNV-1a) as 6 hex chars.
pub fn short_hash(s: &str) -> String {
    let mut h: u32 = 0x811c9dc5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    format!("{:06x}", h & 0xFFFFFF)
}

/// Make a string safe as a SIP URI user part.
pub fn sanitize_user(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.!~*'()&=+$,;?/".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_matching() {
        assert!(numbers_match("030123456", "4930123456"));
        assert!(numbers_match("+49 30 123456", "030/123456"));
        assert!(numbers_match("004930123456", "+4930123456"));
        assert!(numbers_match("123456", "4930123456"));
        assert!(numbers_match("**620", "**620"));
        assert!(!numbers_match("**620", "620"));
        assert!(!numbers_match("456", "4930123456"));
        assert!(!numbers_match("030123457", "4930123456"));
        assert!(!numbers_match("", "1"));
        assert!(looks_like_number("+49 (30) 123-456"));
        assert!(looks_like_number("**620"));
        assert!(!looks_like_number("mecofax"));
        assert!(!looks_like_number("+"));
    }

    #[test]
    fn header_helpers() {
        assert_eq!(
            split_name_addr("\"Max Mustermann\" <sip:+4930123@fritz.box;user=phone>;tag=1"),
            (
                Some("Max Mustermann".into()),
                "sip:+4930123@fritz.box;user=phone".into()
            )
        );
        assert_eq!(
            split_name_addr("sip:620@fritz.box;tag=x"),
            (None, "sip:620@fritz.box".into())
        );
        assert_eq!(
            uri_user("sip:+4930123@fritz.box;user=phone").as_deref(),
            Some("+4930123")
        );
        assert_eq!(uri_user("sip:alice:pw@host").as_deref(), Some("alice"));
        assert_eq!(
            uri_user("tel:+4930123;phone-context=x").as_deref(),
            Some("+4930123")
        );
        assert_eq!(uri_user("sip:host.example"), None);
        assert_eq!(
            uri_user("sip:*7%23030@fritz.box").as_deref(),
            Some("*7#030")
        );
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(
            split_host_port("fritz.box", 5060),
            ("fritz.box".into(), 5060)
        );
        assert_eq!(
            split_host_port("sip:10.0.0.1:5070", 5060),
            ("10.0.0.1".into(), 5070)
        );
        assert_eq!(split_host_port("[::1]:5080", 5060), ("::1".into(), 5080));
        assert_eq!(short_hash("abc").len(), 6);
    }
}
