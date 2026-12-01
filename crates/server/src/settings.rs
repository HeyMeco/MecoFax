//! Runtime settings (docs/API.md `Settings`), stored in the DB and overlaid by the config
//! file and environment ("managed" paths).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
#[derive(Default)]
pub struct Settings {
    pub general: General,
    pub fax: Fax,
    pub receive: Receive,
    pub sip: Sip,
    pub smtp: Smtp,
    pub notifications: Notifications,
    pub security: Security,
    pub storage: Storage,
    pub ui: Ui,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct General {
    pub language: String,
    pub station_name: String,
    pub station_id: String,
    pub company: String,
    pub email: String,
    pub date_format: String,
    pub time_zone: String,
}
impl Default for General {
    fn default() -> Self {
        General {
            language: "de".into(),
            station_name: "MecoFax".into(),
            station_id: String::new(),
            company: String::new(),
            email: String::new(),
            date_format: "dd.MM.yyyy HH:mm".into(),
            time_zone: "Europe/Berlin".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Fax {
    pub ecm: bool,
    pub max_speed: String,
    pub allow_2d_compression: bool,
    pub default_resolution: String,
    pub header_enabled: bool,
    pub header_template: String,
    pub cover_page_default: bool,
    pub cover_logo: bool,
    pub retries: u32,
    pub retry_interval_minutes: u32,
    pub retry_on: Vec<String>,
    pub ring_timeout_seconds: u32,
    pub max_concurrent_sends: u32,
    pub default_dither: String,
    pub default_threshold: u8,
    pub default_fit: String,
    pub default_auto_rotate: bool,
}
/// Allowed `fax.max_speed` values (Super G3 V.34 down to V.27ter).
pub const VALID_MAX_SPEEDS: &[&str] = &[
    "v34_33600",
    "v34_31200",
    "v34_28800",
    "v34_26400",
    "v34_24000",
    "v34_21600",
    "v34_19200",
    "v34_16800",
    "v34_14400",
    "v17_14400",
    "v17_12000",
    "v29_9600",
    "v29_7200",
    "v27ter4800",
    "v27ter2400",
];

impl Default for Fax {
    fn default() -> Self {
        Fax {
            ecm: true,
            max_speed: "v34_33600".into(),
            allow_2d_compression: true,
            default_resolution: "fine".into(),
            header_enabled: true,
            header_template:
                "{date}  {station_name}  {station_id}|{subject}|{page_label} {page}/{pages}".into(),
            cover_page_default: false,
            cover_logo: false,
            retries: 3,
            retry_interval_minutes: 5,
            retry_on: vec![
                "busy".into(),
                "no_answer".into(),
                "fax_error".into(),
                "network".into(),
            ],
            ring_timeout_seconds: 60,
            max_concurrent_sends: 1,
            default_dither: "threshold".into(),
            default_threshold: 160,
            default_fit: "contain".into(),
            default_auto_rotate: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Receive {
    pub enabled: bool,
    pub answer_delay_seconds: u32,
    /// Play the answer tone (CED) before the fax handshake. Off by default, see
    /// `mecofax_engine::FaxOptions::answer_tone`.
    pub answer_tone: bool,
    pub reject_anonymous: bool,
    pub blocked_numbers: Vec<String>,
    pub retention_days: u32,
    pub mark_read_on_open: bool,
}
impl Default for Receive {
    fn default() -> Self {
        Receive {
            enabled: true,
            answer_delay_seconds: 0,
            answer_tone: false,
            reject_anonymous: false,
            blocked_numbers: vec![],
            retention_days: 0,
            mark_read_on_open: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Sip {
    pub bind: String,
    pub rtp_port_min: u16,
    pub rtp_port_max: u16,
    pub public_ip: Option<String>,
    pub stun_server: Option<String>,
    pub use_rport: bool,
    pub keepalive_secs: u32,
}
impl Default for Sip {
    fn default() -> Self {
        Sip {
            bind: "0.0.0.0:5060".into(),
            rtp_port_min: 40000,
            rtp_port_max: 40100,
            public_ip: None,
            stun_server: None,
            use_rport: true,
            keepalive_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    /// Stored, never returned by the API (`password_set` instead).
    pub password: String,
    pub from: String,
}
impl Default for Smtp {
    fn default() -> Self {
        Smtp {
            host: String::new(),
            port: 587,
            security: "starttls".into(),
            username: String::new(),
            password: String::new(),
            from: "MecoFax <fax@example.com>".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Notifications {
    pub email_on_send_failure: String,
    pub email_on_send_success: String,
    pub browser_notifications: bool,
}
impl Default for Notifications {
    fn default() -> Self {
        Notifications {
            email_on_send_failure: String::new(),
            email_on_send_success: String::new(),
            browser_notifications: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Security {
    pub require_login: bool,
    pub session_days: u32,
}
impl Default for Security {
    fn default() -> Self {
        Security {
            require_login: false,
            session_days: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Storage {
    pub keep_sent_documents_days: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ui {
    pub theme: String,
}
impl Default for Ui {
    fn default() -> Self {
        Ui {
            theme: "system".into(),
        }
    }
}

pub const SECTIONS: &[&str] = &[
    "general",
    "fax",
    "receive",
    "sip",
    "smtp",
    "notifications",
    "security",
    "storage",
    "ui",
];

/// Paths that are write-only secrets (never returned; `<section>.<key>_set` instead).
const SECRETS: &[(&str, &str)] = &[("smtp", "password")];

impl Settings {
    /// JSON for the API: secrets replaced by `password_set`.
    pub fn to_api(&self) -> Value {
        let mut v = serde_json::to_value(self).expect("settings serialize");
        for (section, key) in SECRETS {
            if let Some(obj) = v.get_mut(*section).and_then(Value::as_object_mut) {
                let set = obj
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty());
                obj.remove(*key);
                obj.insert(format!("{key}_set"), json!(set));
            }
        }
        v
    }

    pub fn from_value(v: Value) -> Result<Settings, String> {
        serde_json::from_value(v).map_err(|e| e.to_string())
    }
}

/// Deep merge `patch` into `base` (objects merge recursively; everything else replaces).
pub fn deep_merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => {
                        deep_merge(existing, v)
                    }
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// Dotted leaf paths of an object (arrays and scalars are leaves).
pub fn leaf_paths(v: &Value, prefix: &str, out: &mut Vec<String>) {
    if let Value::Object(m) = v {
        for (k, child) in m {
            let p = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            if child.is_object() {
                leaf_paths(child, &p, out);
            } else {
                out.push(p);
            }
        }
    }
}

pub fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |cur, k| cur.get(k))
}

pub fn set_path(v: &mut Value, path: &str, value: Value) {
    let mut cur = v;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, k) in parts.iter().enumerate() {
        if !cur.is_object() {
            *cur = Value::Object(Map::new());
        }
        let obj = cur.as_object_mut().expect("object");
        if i == parts.len() - 1 {
            obj.insert((*k).to_string(), value);
            return;
        }
        cur = obj
            .entry((*k).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
}

/// Validate settings values. Returns field errors (dotted path → code).
pub fn validate(s: &Settings) -> Vec<(String, &'static str)> {
    let mut errs = Vec::new();
    let mut bad = |p: &str, c: &'static str| errs.push((p.to_string(), c));
    if !matches!(s.general.language.as_str(), "de" | "en") {
        bad("general.language", "invalid");
    }
    if s.general.station_id.chars().count() > 20
        || !s
            .general
            .station_id
            .chars()
            .all(|c| c.is_ascii_digit() || c == '+' || c == ' ')
    {
        bad("general.station_id", "invalid");
    }
    if jiff::tz::TimeZone::get(&s.general.time_zone).is_err() {
        bad("general.time_zone", "invalid");
    }
    if !VALID_MAX_SPEEDS.contains(&s.fax.max_speed.as_str()) {
        bad("fax.max_speed", "invalid");
    }
    if !["standard", "fine", "super_fine"].contains(&s.fax.default_resolution.as_str()) {
        bad("fax.default_resolution", "invalid");
    }
    if !["threshold", "floyd_steinberg", "ordered"].contains(&s.fax.default_dither.as_str()) {
        bad("fax.default_dither", "invalid");
    }
    if !["contain", "width", "actual"].contains(&s.fax.default_fit.as_str()) {
        bad("fax.default_fit", "invalid");
    }
    if s.fax.header_template.split('|').count() > 3 {
        bad("fax.header_template", "invalid");
    }
    if s.fax.retries > 20 {
        bad("fax.retries", "out_of_range");
    }
    if s.fax.retry_interval_minutes == 0 || s.fax.retry_interval_minutes > 24 * 60 {
        bad("fax.retry_interval_minutes", "out_of_range");
    }
    if s.fax
        .retry_on
        .iter()
        .any(|r| !["busy", "no_answer", "fax_error", "network"].contains(&r.as_str()))
    {
        bad("fax.retry_on", "invalid");
    }
    if !(10..=300).contains(&s.fax.ring_timeout_seconds) {
        bad("fax.ring_timeout_seconds", "out_of_range");
    }
    if !(1..=16).contains(&s.fax.max_concurrent_sends) {
        bad("fax.max_concurrent_sends", "out_of_range");
    }
    if s.receive.answer_delay_seconds > 120 {
        bad("receive.answer_delay_seconds", "out_of_range");
    }
    if s.sip.bind.parse::<std::net::SocketAddr>().is_err() {
        bad("sip.bind", "invalid");
    }
    if s.sip.rtp_port_min > s.sip.rtp_port_max || s.sip.rtp_port_min < 1024 {
        bad("sip.rtp_port_min", "out_of_range");
    }
    if let Some(ip) = &s.sip.public_ip
        && !ip.is_empty()
        && ip.parse::<std::net::IpAddr>().is_err()
    {
        bad("sip.public_ip", "invalid");
    }
    if !["starttls", "tls", "none"].contains(&s.smtp.security.as_str()) {
        bad("smtp.security", "invalid");
    }
    for (p, v) in [
        (
            "notifications.email_on_send_failure",
            &s.notifications.email_on_send_failure,
        ),
        (
            "notifications.email_on_send_success",
            &s.notifications.email_on_send_success,
        ),
        ("general.email", &s.general.email),
    ] {
        if !v.is_empty() && !looks_like_email(v) {
            bad(p, "invalid_email");
        }
    }
    if s.security.session_days == 0 || s.security.session_days > 3650 {
        bad("security.session_days", "out_of_range");
    }
    if !["system", "light", "dark"].contains(&s.ui.theme.as_str()) {
        bad("ui.theme", "invalid");
    }
    errs
}

pub fn looks_like_email(s: &str) -> bool {
    let s = s.trim();
    let addr = match (s.find('<'), s.rfind('>')) {
        (Some(a), Some(b)) if a < b => &s[a + 1..b],
        _ => s,
    };
    match addr.split_once('@') {
        Some((l, d)) => {
            !l.is_empty() && d.contains('.') && !d.starts_with('.') && !addr.contains(' ')
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_and_paths() {
        let mut base = serde_json::to_value(Settings::default()).unwrap();
        deep_merge(
            &mut base,
            &json!({"fax": {"retries": 5}, "general": {"language": "en"}}),
        );
        let s = Settings::from_value(base).unwrap();
        assert_eq!(s.fax.retries, 5);
        assert_eq!(s.general.language, "en");
        assert!(s.fax.ecm);
        let mut paths = vec![];
        leaf_paths(
            &json!({"sip": {"bind": "x", "a": {"b": 1}}, "c": [1]}),
            "",
            &mut paths,
        );
        paths.sort();
        assert_eq!(paths, vec!["c", "sip.a.b", "sip.bind"]);
        let api = Settings::default().to_api();
        assert_eq!(api["smtp"]["password_set"], false);
        assert!(api["smtp"].get("password").is_none());
        assert!(validate(&Settings::default()).is_empty());
    }
}
