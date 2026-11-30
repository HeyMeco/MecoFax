//! Startup configuration: TOML config file + `MECOFAX_*` environment variables + CLI flags.
//!
//! Precedence for settings: env > file > DB (the web UI). Settings paths given by the file or
//! the environment are "managed": read-only in the UI. The file can also define SIP accounts
//! (`[[sip.accounts]]`), which then appear with `managed: true`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::models::SipAccount;
use crate::settings::{self, SECTIONS};

/// Simulator tuning (`[simulator]` in the config file).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SimulatorConfig {
    /// Seconds between fake incoming faxes (0 = never; trigger manually).
    pub incoming_interval_secs: u64,
    /// Probability that a simulated send succeeds.
    pub success_rate: f64,
    /// Seconds per transferred page.
    pub seconds_per_page: f64,
    /// Delay before simulated accounts become registered (ms).
    pub register_delay_ms: u64,
    /// Seconds for dialing/ringing/negotiating phases (each).
    pub phase_secs: f64,
}

impl Default for SimulatorConfig {
    fn default() -> Self {
        SimulatorConfig {
            incoming_interval_secs: 240,
            success_rate: 0.8,
            seconds_per_page: 2.0,
            register_delay_ms: 1000,
            phase_secs: 1.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
    pub simulate: bool,
    pub admin_password: Option<String>,
    pub forward_roots: Vec<PathBuf>,
    pub log: String,
    pub config_file: Option<PathBuf>,
    pub simulator: SimulatorConfig,
    /// Settings fixed by file/env (partial `Settings` JSON object).
    pub settings_overlay: Value,
    /// Dotted settings paths in `settings_overlay`.
    pub managed_paths: Vec<String>,
    /// SIP accounts defined in the config file.
    pub accounts: Vec<SipAccount>,
    /// Use the built-in simple renderer instead of mecofax-render (development only).
    pub simple_renderer: bool,
    /// Max upload size per file in bytes.
    pub max_upload_bytes: usize,
    /// Days after which unused uploads/drafts are removed.
    pub draft_retention_days: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "0.0.0.0:8080".parse().unwrap(),
            data_dir: PathBuf::from("./data"),
            simulate: false,
            admin_password: None,
            forward_roots: vec![PathBuf::from("/mnt")],
            log: "info".into(),
            config_file: None,
            simulator: SimulatorConfig::default(),
            settings_overlay: Value::Object(Map::new()),
            managed_paths: vec![],
            accounts: vec![],
            simple_renderer: false,
            max_upload_bytes: 50 * 1024 * 1024,
            draft_retention_days: 7,
        }
    }
}

/// Command-line overrides.
#[derive(Debug, Clone, Default)]
pub struct CliOverrides {
    pub config: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub listen: Option<String>,
    pub simulate: bool,
}

/// Top-level keys of the config file that are not settings sections.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileTop {
    listen: Option<String>,
    data_dir: Option<PathBuf>,
    simulate: Option<bool>,
    admin_password: Option<String>,
    forward_roots: Option<Vec<PathBuf>>,
    log: Option<String>,
    max_upload_mb: Option<usize>,
    draft_retention_days: Option<u32>,
    simple_renderer: Option<bool>,
    simulator: Option<SimulatorConfig>,
}

impl Config {
    /// Load from the environment (`std::env::vars`) and CLI overrides.
    pub fn load(cli: &CliOverrides) -> anyhow::Result<Config> {
        let env: Vec<(String, String)> = std::env::vars()
            .filter(|(k, _)| k.starts_with("MECOFAX_"))
            .collect();
        Self::load_from(cli, &env)
    }

    pub fn load_from(cli: &CliOverrides, env: &[(String, String)]) -> anyhow::Result<Config> {
        let getenv = |k: &str| {
            env.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        };
        let mut cfg = Config::default();

        // ---- locate the config file
        let file = cli
            .config
            .clone()
            .or_else(|| getenv("MECOFAX_CONFIG").map(PathBuf::from))
            .or_else(|| {
                let p = PathBuf::from("/data/mecofax.toml");
                p.exists().then_some(p)
            });
        let mut overlay = Value::Object(Map::new());
        if let Some(path) = &file {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("read config file {}", path.display()))?;
            Self::apply_file(&mut cfg, &mut overlay, &text)
                .with_context(|| format!("config file {}", path.display()))?;
            cfg.config_file = Some(std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()));
        } else {
            // Default data dir in containers.
            if Path::new("/data").is_dir() && std::env::var_os("MECOFAX_DOCKER").is_some() {
                cfg.data_dir = PathBuf::from("/data");
            }
        }

        // ---- environment
        if let Some(v) = getenv("MECOFAX_LISTEN") {
            cfg.listen = parse_listen(&v)?;
        }
        if let Some(v) = getenv("MECOFAX_DATA_DIR") {
            cfg.data_dir = PathBuf::from(v);
        }
        if let Some(v) = getenv("MECOFAX_ADMIN_PASSWORD") {
            cfg.admin_password = Some(v);
        }
        if let Some(v) = getenv("MECOFAX_LOG") {
            cfg.log = v;
        }
        if let Some(v) = getenv("MECOFAX_SIMULATE") {
            cfg.simulate = matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        if let Some(v) = getenv("MECOFAX_SIMPLE_RENDERER") {
            cfg.simple_renderer = matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        if let Some(v) = getenv("MECOFAX_FORWARD_ROOTS") {
            cfg.forward_roots = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
        }
        if let Some(v) = getenv("MECOFAX_SIP_BIND") {
            settings::set_path(&mut overlay, "sip.bind", Value::String(v));
        }
        if let Some(v) = getenv("MECOFAX_PUBLIC_IP") {
            settings::set_path(&mut overlay, "sip.public_ip", Value::String(v));
        }
        // Generic: MECOFAX_<SECTION>_<KEY>, e.g. MECOFAX_SMTP_HOST, MECOFAX_SECURITY_REQUIRE_LOGIN.
        let defaults = serde_json::to_value(settings::Settings::default())?;
        for (k, v) in env {
            let Some(rest) = k.strip_prefix("MECOFAX_") else {
                continue;
            };
            let rest = rest.to_lowercase();
            let Some((section, key)) = rest.split_once('_') else {
                continue;
            };
            if !SECTIONS.contains(&section) || (section == "sip" && (key == "bind")) {
                continue;
            }
            let Some(default) = defaults.get(section).and_then(|s| s.get(key)) else {
                continue;
            };
            settings::set_path(
                &mut overlay,
                &format!("{section}.{key}"),
                parse_env_value(v, default),
            );
        }

        // ---- CLI
        if let Some(d) = &cli.data_dir {
            cfg.data_dir = d.clone();
        }
        if let Some(l) = &cli.listen {
            cfg.listen = parse_listen(l)?;
        }
        if cli.simulate {
            cfg.simulate = true;
        }

        // Validate the overlay by merging into defaults.
        let mut merged = defaults;
        settings::deep_merge(&mut merged, &overlay);
        let s = settings::Settings::from_value(merged)
            .map_err(|e| anyhow::anyhow!("invalid settings in config/env: {e}"))?;
        let errs = settings::validate(&s);
        if !errs.is_empty() {
            bail!(
                "invalid settings in config/env: {}",
                errs.iter()
                    .map(|(p, c)| format!("{p}: {c}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let mut paths = Vec::new();
        settings::leaf_paths(&overlay, "", &mut paths);
        // The secret is managed as a whole; expose it as `smtp.password` only.
        paths.sort();
        cfg.managed_paths = paths;
        cfg.settings_overlay = overlay;
        Ok(cfg)
    }

    fn apply_file(cfg: &mut Config, overlay: &mut Value, text: &str) -> anyhow::Result<()> {
        let parsed: toml::Table = toml::from_str(text)?;
        let mut json = serde_json::to_value(&parsed)?;
        let obj = json.as_object_mut().expect("table");
        // SIP accounts live under [sip] but are not settings.
        let accounts = obj
            .get_mut("sip")
            .and_then(|s| s.as_object_mut())
            .and_then(|s| s.remove("accounts"));
        let mut top = Map::new();
        let mut sections = Map::new();
        for (k, v) in std::mem::take(obj) {
            if SECTIONS.contains(&k.as_str()) {
                sections.insert(k, v);
            } else {
                top.insert(k, v);
            }
        }
        let top: FileTop =
            serde_json::from_value(Value::Object(top)).context("unknown top-level key")?;
        if let Some(l) = top.listen {
            cfg.listen = parse_listen(&l)?;
        }
        if let Some(d) = top.data_dir {
            cfg.data_dir = d;
        }
        if let Some(s) = top.simulate {
            cfg.simulate = s;
        }
        cfg.admin_password = top.admin_password.or(cfg.admin_password.take());
        if let Some(r) = top.forward_roots {
            cfg.forward_roots = r;
        }
        if let Some(l) = top.log {
            cfg.log = l;
        }
        if let Some(m) = top.max_upload_mb {
            cfg.max_upload_bytes = m * 1024 * 1024;
        }
        if let Some(d) = top.draft_retention_days {
            cfg.draft_retention_days = d;
        }
        if let Some(s) = top.simple_renderer {
            cfg.simple_renderer = s;
        }
        if let Some(s) = top.simulator {
            cfg.simulator = s;
        }
        // Unknown keys inside sections are rejected early to catch typos.
        let defaults = serde_json::to_value(settings::Settings::default())?;
        let mut paths = Vec::new();
        settings::leaf_paths(&Value::Object(sections.clone()), "", &mut paths);
        for p in &paths {
            let known = settings::get_path(&defaults, p).is_some()
                || p == "sip.public_ip"
                || p == "sip.stun_server";
            if !known {
                bail!("unknown setting `{p}`");
            }
        }
        // Drop empty section tables (e.g. a `[sip]` that only holds accounts).
        sections.retain(|_, v| v.as_object().is_none_or(|o| !o.is_empty()));
        settings::deep_merge(overlay, &Value::Object(sections));

        if let Some(accounts) = accounts {
            let list: Vec<SipAccount> =
                serde_json::from_value(accounts).context("[[sip.accounts]]")?;
            for (i, mut a) in list.into_iter().enumerate() {
                if a.name.is_empty() {
                    a.name = format!("{}@{}", a.username, a.registrar);
                }
                if a.id.is_empty() {
                    a.id = crate::util::stable_id(&format!("config-account:{}", a.name));
                }
                if a.registrar.is_empty() {
                    bail!("sip.accounts[{i}]: registrar is required");
                }
                for n in &mut a.numbers {
                    if n.id.is_empty() {
                        n.id =
                            crate::util::stable_id(&format!("config-number:{}:{}", a.id, n.number));
                    }
                    if n.label.is_empty() {
                        n.label = n.number.clone();
                    }
                }
                a.managed = true;
                cfg.accounts.push(a);
            }
        }
        Ok(())
    }
}

fn parse_listen(s: &str) -> anyhow::Result<SocketAddr> {
    let s = s.trim();
    if let Ok(a) = s.parse() {
        return Ok(a);
    }
    if let Some(port) = s.strip_prefix(':') {
        return Ok(format!("0.0.0.0:{port}").parse()?);
    }
    if let Ok(port) = s.parse::<u16>() {
        return Ok(SocketAddr::from(([0, 0, 0, 0], port)));
    }
    bail!("invalid listen address `{s}`")
}

/// Parse an env var value according to the type of the default.
fn parse_env_value(v: &str, default: &Value) -> Value {
    match default {
        Value::Bool(_) => Value::Bool(matches!(
            v.to_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )),
        Value::Number(_) => serde_json::from_str(v).unwrap_or(Value::String(v.to_string())),
        Value::Array(_) => serde_json::from_str(v).unwrap_or_else(|_| {
            Value::Array(
                v.split(',')
                    .map(|s| Value::String(s.trim().to_string()))
                    .filter(|s| s != "")
                    .collect(),
            )
        }),
        _ => Value::String(v.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_and_env() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        std::fs::write(
            &p,
            r#"
listen = "127.0.0.1:9000"
data_dir = "/tmp/x"
[general]
station_name = "Test"
[sip]
bind = "0.0.0.0:5070"
[[sip.accounts]]
name = "Box"
registrar = "fritz.box"
username = "620"
password = "pw"
[[sip.accounts.numbers]]
number = "4930123"
default_send = true
"#,
        )
        .unwrap();
        let env = vec![
            (
                "MECOFAX_SMTP_HOST".to_string(),
                "mail.example.com".to_string(),
            ),
            (
                "MECOFAX_SECURITY_REQUIRE_LOGIN".to_string(),
                "true".to_string(),
            ),
            ("MECOFAX_FAX_RETRIES".to_string(), "2".to_string()),
            ("MECOFAX_PUBLIC_IP".to_string(), "1.2.3.4".to_string()),
            ("MECOFAX_LISTEN".to_string(), ":8181".to_string()),
        ];
        let cfg = Config::load_from(
            &CliOverrides {
                config: Some(p),
                ..Default::default()
            },
            &env,
        )
        .unwrap();
        assert_eq!(cfg.listen.port(), 8181);
        assert_eq!(cfg.data_dir, PathBuf::from("/tmp/x"));
        assert_eq!(cfg.accounts.len(), 1);
        assert!(cfg.accounts[0].managed);
        assert_eq!(cfg.accounts[0].numbers[0].number, "4930123");
        assert!(!cfg.accounts[0].numbers[0].id.is_empty());
        for p in [
            "general.station_name",
            "sip.bind",
            "smtp.host",
            "security.require_login",
            "fax.retries",
            "sip.public_ip",
        ] {
            assert!(
                cfg.managed_paths.contains(&p.to_string()),
                "{p} missing in {:?}",
                cfg.managed_paths
            );
        }
        assert_eq!(cfg.settings_overlay["fax"]["retries"], 2);
        assert_eq!(cfg.settings_overlay["security"]["require_login"], true);
    }

    #[test]
    fn example_config_parses() {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../config/mecofax.example.toml");
        let cfg = Config::load_from(
            &CliOverrides {
                config: Some(p.clone()),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
        assert!(cfg.managed_paths.is_empty());
        // Uncommenting every option must also give a valid config.
        let text = std::fs::read_to_string(&p).unwrap();
        let mut out = String::new();
        for line in text.lines() {
            let t = line.trim_start();
            let uncomment = t.strip_prefix('#').map(str::trim_start).filter(|r| {
                (r.starts_with('[') && r.trim_end().ends_with(']'))
                    || (r.contains('=') && toml::from_str::<toml::Table>(r).is_ok())
            });
            out.push_str(uncomment.unwrap_or(line));
            out.push('\n');
        }
        let dir = tempfile::tempdir().unwrap();
        let full = dir.path().join("full.toml");
        std::fs::write(&full, out).unwrap();
        let cfg = Config::load_from(
            &CliOverrides {
                config: Some(full),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(cfg.accounts.len(), 1);
        assert_eq!(cfg.accounts[0].numbers.len(), 1);
        assert!(cfg.simulator.success_rate > 0.0);
        assert!(cfg.managed_paths.contains(&"smtp.host".to_string()));
    }

    #[test]
    fn rejects_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        std::fs::write(&p, "[general]\nstation_nam = \"x\"\n").unwrap();
        assert!(
            Config::load_from(
                &CliOverrides {
                    config: Some(p.clone()),
                    ..Default::default()
                },
                &[]
            )
            .is_err()
        );
        std::fs::write(&p, "lissen = 1\n").unwrap();
        assert!(
            Config::load_from(
                &CliOverrides {
                    config: Some(p),
                    ..Default::default()
                },
                &[]
            )
            .is_err()
        );
    }
}
