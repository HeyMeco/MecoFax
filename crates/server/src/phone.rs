//! Phone number normalisation and matching (contact lookup, blocked numbers, numbers).

/// Keep `+`, digits, `*` and `#`; a leading `00` becomes `+`. `+` is only kept at the start.
pub fn normalize(n: &str) -> String {
    let n = n.trim();
    let n = n.strip_prefix("tel:").unwrap_or(n);
    let n = n
        .strip_prefix("sip:")
        .map(|s| s.split('@').next().unwrap_or(s))
        .unwrap_or(n);
    let mut out = String::with_capacity(n.len());
    for c in n.chars() {
        match c {
            '0'..='9' | '*' | '#' => out.push(c),
            '+' if out.is_empty() => out.push('+'),
            _ => {}
        }
    }
    if let Some(rest) = out.strip_prefix("00")
        && !rest.is_empty()
        && !rest.starts_with('0')
    {
        return format!("+{rest}");
    }
    out
}

/// Whether the (normalized) number is a valid dialable destination.
pub fn is_valid_destination(n: &str) -> bool {
    let n = normalize(n);
    let digits = n.chars().filter(|c| c.is_ascii_digit()).count();
    (2..=32).contains(&digits)
}

/// Whether a caller number is anonymous / withheld.
pub fn is_anonymous(n: &str) -> bool {
    let l = n.trim().to_lowercase();
    l.is_empty()
        || [
            "anonymous",
            "unknown",
            "restricted",
            "private",
            "unavailable",
            "anonym",
        ]
        .iter()
        .any(|a| l.starts_with(a))
        || normalize(&l).chars().all(|c| !c.is_ascii_digit())
}

/// Digits with leading `+`/zeros removed — the "significant" part used for suffix matching.
fn significant(n: &str) -> String {
    normalize(n)
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>()
        .trim_start_matches('0')
        .to_string()
}

/// Match two numbers: equal after normalisation, or one is a suffix of the other with at
/// least 6 significant digits (so `+49 30 1234567` matches `030 1234567`).
pub fn numbers_match(a: &str, b: &str) -> bool {
    let (na, nb) = (normalize(a), normalize(b));
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    if na.contains(['*', '#']) || nb.contains(['*', '#']) {
        return na.trim_start_matches('+') == nb.trim_start_matches('+');
    }
    let (sa, sb) = (significant(a), significant(b));
    if sa.is_empty() || sb.is_empty() {
        return false;
    }
    let (short, long) = if sa.len() <= sb.len() {
        (&sa, &sb)
    } else {
        (&sb, &sa)
    };
    short.len() >= 6 && long.ends_with(short.as_str())
}

/// Alternative national forms of an international number (unknown country code length).
fn forms(n: &str) -> Vec<String> {
    let n = normalize(n);
    let mut v = vec![n.clone()];
    if let Some(rest) = n.strip_prefix('+') {
        for k in 1..=3 {
            if rest.len() > k + 3 {
                v.push(format!("0{}", &rest[k..]));
            }
        }
        v.push(rest.to_string());
    }
    v
}

/// Match a blocked-number pattern (`*` at the end = prefix wildcard) against a caller.
pub fn pattern_matches(pattern: &str, number: &str) -> bool {
    let p = pattern.trim();
    if p.is_empty() {
        return false;
    }
    if p == "*" {
        return true;
    }
    if let Some(prefix) = p.strip_suffix('*') {
        let prefix = normalize(prefix);
        if prefix.is_empty() {
            return false;
        }
        let pf = forms(&prefix);
        forms(number)
            .iter()
            .any(|c| pf.iter().any(|p| c.starts_with(p.as_str())))
    } else {
        numbers_match(p, number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_numbers() {
        assert_eq!(normalize("+49 (30) 123-4567"), "+49301234567");
        assert_eq!(normalize("0049 30 1234567"), "+49301234567");
        assert_eq!(normalize("**620"), "**620");
        assert_eq!(normalize("tel:+4930"), "+4930");
        assert_eq!(normalize("sip:0301234@fritz.box"), "0301234");
        assert_eq!(normalize("030/123 45#"), "03012345#");
    }

    #[test]
    fn matching() {
        assert!(numbers_match("+49 30 1234567", "030 1234567"));
        assert!(numbers_match("0049301234567", "030-1234567"));
        assert!(!numbers_match("1234567", "7654321"));
        assert!(!numbers_match("12345", "912345")); // too short for suffix matching
        assert!(numbers_match("12345", "12345"));
        assert!(numbers_match("**620", "**620"));
        assert!(!numbers_match("", "123"));
    }

    #[test]
    fn patterns() {
        assert!(pattern_matches("0301234*", "03012345678"));
        assert!(pattern_matches("0301234*", "+49301234999"));
        assert!(pattern_matches("+49301*", "+493019999"));
        assert!(!pattern_matches("0301234*", "0401234"));
        assert!(pattern_matches("030 1234567", "+49301234567"));
        assert!(is_anonymous(""));
        assert!(is_anonymous("anonymous"));
        assert!(!is_anonymous("0301234"));
        assert!(is_valid_destination("+49 30 123"));
        assert!(!is_valid_destination("abc"));
    }
}
