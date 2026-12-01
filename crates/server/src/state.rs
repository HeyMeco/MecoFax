//! Shared application state.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::backend::FaxBackend;
use crate::config::Config;
use crate::db::Db;
use crate::error::{ApiError, ApiResult};
use crate::events::EventHub;
use crate::logs::LogBuffer;
use crate::models::{JournalEntry, Number, Progress, SipAccount};
use crate::render::Renderer;
use crate::settings::{self, Settings};
use crate::{params, phone, util};

/// Reply channel of a running test call: (ok, message, info).
pub type TestCallReply = tokio::sync::oneshot::Sender<(bool, String, Value)>;

pub struct Inner {
    pub cfg: Config,
    pub db: Db,
    pub renderer: Arc<dyn Renderer>,
    /// Memoized rendering work and the CPU limit for it.
    pub render_cache: crate::compose::RenderCache,
    pub events: EventHub,
    pub logs: LogBuffer,
    pub backend: OnceLock<Arc<dyn FaxBackend>>,
    pub policy: Arc<Policy>,
    pub started: Instant,
    pub shutdown: CancellationToken,
    /// Effective settings (DB merged with file/env overlay).
    settings: RwLock<Settings>,
    /// Raw settings JSON as stored in the DB.
    db_settings: tokio::sync::Mutex<Value>,
    pub jobs: JobRuntime,
    pub login_attempts: Mutex<HashMap<String, (u32, Instant)>>,
    pub receiving: Mutex<HashMap<String, Value>>,
    pub test_calls: Mutex<HashMap<String, TestCallReply>>,
    /// Backoff between forwarding retries.
    pub forward_backoff: Vec<Duration>,
    pub accounts_lock: tokio::sync::Mutex<()>,
}

#[derive(Default)]
pub struct JobRuntime {
    pub progress: Mutex<HashMap<String, Progress>>,
    pub running: Mutex<HashSet<String>>,
    pub cancel_requested: Mutex<HashSet<String>>,
    pub wake: Notify,
    pub lock: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub async fn new(
        cfg: Config,
        renderer: Arc<dyn Renderer>,
        logs: LogBuffer,
        forward_backoff: Option<Vec<Duration>>,
    ) -> anyhow::Result<(AppState, mpsc::UnboundedReceiver<JournalEntry>)> {
        for d in ["uploads", "jobs", "faxes", "cache"] {
            std::fs::create_dir_all(cfg.data_dir.join(d))?;
        }
        let db = Db::open(&cfg.data_dir.join("mecofax.db")).await?;
        let stored: Value = match db.kv_get("settings").await? {
            Some(s) => serde_json::from_str(&s).unwrap_or_else(|_| json!({})),
            None => json!({}),
        };
        let effective = compute_effective(&stored, &cfg.settings_overlay);
        let (jtx, jrx) = mpsc::unbounded_channel();
        let policy = Arc::new(Policy {
            snapshot: RwLock::new(PolicySnapshot::default()),
            journal: jtx,
        });
        let st = AppState(Arc::new(Inner {
            cfg,
            db,
            renderer,
            events: EventHub::new(),
            logs,
            backend: OnceLock::new(),
            policy,
            started: Instant::now(),
            shutdown: CancellationToken::new(),
            settings: RwLock::new(effective),
            db_settings: tokio::sync::Mutex::new(stored),
            jobs: JobRuntime::default(),
            login_attempts: Mutex::new(HashMap::new()),
            receiving: Mutex::new(HashMap::new()),
            test_calls: Mutex::new(HashMap::new()),
            forward_backoff: forward_backoff.unwrap_or_else(|| {
                vec![
                    Duration::from_secs(2),
                    Duration::from_secs(10),
                    Duration::from_secs(30),
                ]
            }),
            accounts_lock: tokio::sync::Mutex::new(()),
            render_cache: crate::compose::RenderCache::new(),
        }));
        st.refresh_policy().await?;
        Ok((st, jrx))
    }

    pub fn backend(&self) -> &Arc<dyn FaxBackend> {
        self.backend.get().expect("backend initialized")
    }

    // ---------------------------------------------------------------- paths

    pub fn data_dir(&self) -> &PathBuf {
        &self.cfg.data_dir
    }
    pub fn upload_path(&self, id: &str) -> PathBuf {
        self.cfg.data_dir.join("uploads").join(id)
    }
    pub fn job_dir(&self, id: &str) -> PathBuf {
        self.cfg.data_dir.join("jobs").join(id)
    }
    pub fn fax_dir(&self, id: &str) -> PathBuf {
        self.cfg.data_dir.join("faxes").join(id)
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.cfg.data_dir.join("cache")
    }
    pub fn logo_path(&self) -> PathBuf {
        self.cfg.data_dir.join("cover-logo")
    }

    // ---------------------------------------------------------------- settings

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn managed_paths(&self) -> &[String] {
        &self.cfg.managed_paths
    }

    pub fn is_managed(&self, path: &str) -> bool {
        self.cfg.managed_paths.iter().any(|p| {
            p == path || p.starts_with(&format!("{path}.")) || path.starts_with(&format!("{p}."))
        })
    }

    /// Apply a partial settings patch (deep merge). Managed paths may only be "written"
    /// with their current value.
    pub async fn patch_settings(&self, mut patch: Value) -> ApiResult<Settings> {
        if !patch.is_object() {
            return Err(ApiError::validation(&[("body", "invalid")]));
        }
        // Read-only/computed fields the UI may echo back.
        if let Some(smtp) = patch.get_mut("smtp").and_then(Value::as_object_mut) {
            smtp.remove("password_set");
            if smtp.get("password").is_some_and(Value::is_null) {
                smtp.remove("password");
            }
        }
        if let Some(fax) = patch.get_mut("fax").and_then(Value::as_object_mut) {
            fax.remove("cover_logo");
        }
        let current = serde_json::to_value(self.settings()).expect("serialize");
        let mut paths = Vec::new();
        settings::leaf_paths(&patch, "", &mut paths);
        for p in &paths {
            let top = p.split('.').next().unwrap_or("");
            if !settings::SECTIONS.contains(&top)
                || settings::get_path(&current, p).is_none()
                    && !p.ends_with("public_ip")
                    && !p.ends_with("stun_server")
            {
                return Err(ApiError::validation(&[(p.as_str(), "unknown")]));
            }
            if self.is_managed(p) {
                let new = settings::get_path(&patch, p);
                if new != settings::get_path(&current, p) {
                    return Err(ApiError::managed(p));
                }
            }
        }
        // Remove managed paths from what we store (they keep coming from the config).
        for p in &paths {
            if self.is_managed(p) {
                remove_path(&mut patch, p);
            }
        }
        let mut stored = self.db_settings.lock().await;
        let mut new_stored = stored.clone();
        settings::deep_merge(&mut new_stored, &patch);
        // Validate the result.
        let mut base = serde_json::to_value(Settings::default()).expect("serialize");
        settings::deep_merge(&mut base, &new_stored);
        let candidate = Settings::from_value(base).map_err(|e| {
            ApiError::unprocessable("validation", format!("invalid settings: {e}"))
                .with_details(json!({"fields": {}}))
        })?;
        let errs = settings::validate(&candidate);
        if !errs.is_empty() {
            let fields: Vec<(&str, &str)> = errs.iter().map(|(p, c)| (p.as_str(), *c)).collect();
            return Err(ApiError::validation(&fields));
        }
        self.db.kv_set("settings", new_stored.to_string()).await?;
        *stored = new_stored;
        let effective = compute_effective(&stored, &self.cfg.settings_overlay);
        *self.settings.write().unwrap() = effective.clone();
        drop(stored);
        self.refresh_policy().await?;
        Ok(effective)
    }

    /// Set a settings value internally (bypasses managed checks), e.g. `fax.cover_logo`.
    pub async fn set_setting_internal(&self, path: &str, value: Value) -> anyhow::Result<()> {
        let mut stored = self.db_settings.lock().await;
        settings::set_path(&mut stored, path, value);
        self.db.kv_set("settings", stored.to_string()).await?;
        *self.settings.write().unwrap() = compute_effective(&stored, &self.cfg.settings_overlay);
        Ok(())
    }

    // ---------------------------------------------------------------- SIP accounts

    /// All accounts: config-defined (managed) first, then DB.
    pub async fn accounts(&self) -> anyhow::Result<Vec<SipAccount>> {
        let mut list = self.cfg.accounts.clone();
        let rows = self
            .db
            .query(
                "SELECT data FROM sip_accounts ORDER BY position, id",
                vec![],
            )
            .await?;
        for r in rows {
            if let Ok(a) = r.json::<SipAccount>(0) {
                list.push(a);
            }
        }
        Ok(list)
    }

    /// All numbers with their account.
    pub async fn numbers(&self) -> anyhow::Result<Vec<(SipAccount, Number)>> {
        let accs = self.accounts().await?;
        Ok(accs
            .iter()
            .flat_map(|a| a.numbers.iter().map(move |n| (a.clone(), n.clone())))
            .collect())
    }

    /// The default sender: explicitly flagged number, else first send-capable number of an
    /// enabled account.
    pub async fn resolve_sender(
        &self,
        number_id: Option<&str>,
    ) -> anyhow::Result<Option<(SipAccount, Option<Number>)>> {
        let accs = self.accounts().await?;
        if let Some(id) = number_id {
            for a in &accs {
                if let Some(n) = a.numbers.iter().find(|n| n.id == id) {
                    return Ok(Some((a.clone(), Some(n.clone()))));
                }
            }
        }
        let enabled: Vec<&SipAccount> = accs.iter().filter(|a| a.enabled).collect();
        for a in &enabled {
            if let Some(n) = a.numbers.iter().find(|n| n.default_send && n.send) {
                return Ok(Some(((*a).clone(), Some(n.clone()))));
            }
        }
        for a in &enabled {
            if let Some(n) = a.numbers.iter().find(|n| n.send) {
                return Ok(Some(((*a).clone(), Some(n.clone()))));
            }
        }
        Ok(enabled.first().map(|a| ((*a).clone(), None)))
    }

    pub async fn engine_accounts(&self) -> anyhow::Result<Vec<mecofax_engine::AccountConfig>> {
        Ok(self
            .accounts()
            .await?
            .iter()
            .filter_map(to_engine_account)
            .collect())
    }

    /// Push the account list to the backend and the incoming policy.
    pub async fn apply_accounts(&self) -> anyhow::Result<()> {
        let _g = self.accounts_lock.lock().await;
        let accounts = self.engine_accounts().await?;
        if let Some(b) = self.backend.get() {
            b.set_accounts(accounts).await;
        }
        self.refresh_policy().await?;
        Ok(())
    }

    pub async fn refresh_policy(&self) -> anyhow::Result<()> {
        let accounts = self.accounts().await?;
        let s = self.settings();
        *self.policy.snapshot.write().unwrap() = PolicySnapshot {
            settings: s,
            accounts,
        };
        Ok(())
    }

    pub fn engine_sip_config(&self) -> anyhow::Result<mecofax_engine::SipConfig> {
        let s = self.settings().sip;
        let public_ip = s.public_ip.filter(|p| !p.is_empty());
        let stun = s.stun_server.filter(|p| !p.is_empty());
        Ok(serde_json::from_value(json!({
            "bind": s.bind,
            "rtp_port_min": s.rtp_port_min,
            "rtp_port_max": s.rtp_port_max,
            "nat": {"public_ip": public_ip, "stun_server": stun, "use_rport": s.use_rport, "keepalive_secs": s.keepalive_secs},
            "user_agent": concat!("MecoFax/", env!("CARGO_PKG_VERSION")),
        }))?)
    }

    pub fn fax_options(
        &self,
        station_id: Option<&str>,
        ecm: Option<bool>,
        max_speed: Option<&str>,
    ) -> mecofax_engine::FaxOptions {
        fax_options(&self.settings(), station_id, ecm, max_speed)
    }

    // ---------------------------------------------------------------- misc

    pub async fn counts(&self) -> Value {
        let unread = self
            .db
            .query_int_dyn(
                "SELECT COUNT(*) FROM faxes WHERE is_read = 0 AND archived = 0".into(),
                vec![],
            )
            .await
            .unwrap_or(0);
        let queued = self
            .db
            .query_int_dyn(
                "SELECT COUNT(*) FROM jobs WHERE status IN ('queued','scheduled','retry_wait')"
                    .into(),
                vec![],
            )
            .await
            .unwrap_or(0);
        let active = self.jobs.running.lock().unwrap().len();
        json!({"unread": unread, "queued": queued, "active": active})
    }

    pub async fn emit_counts(&self) {
        let c = self.counts().await;
        self.events.send("counts", c);
    }

    pub async fn journal(&self, e: JournalEntry) {
        if let Err(err) = insert_journal(&self.db, e).await {
            tracing::error!("journal insert failed: {err:#}");
        }
    }
}

pub async fn insert_journal(db: &Db, e: JournalEntry) -> anyhow::Result<()> {
    let search = format!(
        "{} {} {}",
        e.number,
        phone::normalize(&e.number),
        e.name.clone().unwrap_or_default()
    )
    .to_lowercase();
    let data = serde_json::to_string(&e)?;
    db.execute(
        "INSERT INTO journal (id, at, direction, result, search, data) VALUES (?, ?, ?, ?, ?, ?)",
        params![e.id, e.at, e.direction, e.result, search, data],
    )
    .await?;
    Ok(())
}

fn remove_path(v: &mut Value, path: &str) {
    let parts: Vec<&str> = path.split('.').collect();
    let mut cur = v;
    for (i, k) in parts.iter().enumerate() {
        let Some(obj) = cur.as_object_mut() else {
            return;
        };
        if i == parts.len() - 1 {
            obj.remove(*k);
            return;
        }
        match obj.get_mut(*k) {
            Some(n) => cur = n,
            None => return,
        }
    }
}

fn compute_effective(stored: &Value, overlay: &Value) -> Settings {
    let mut base = serde_json::to_value(Settings::default()).expect("serialize");
    settings::deep_merge(&mut base, stored);
    settings::deep_merge(&mut base, overlay);
    Settings::from_value(base.clone()).unwrap_or_else(|e| {
        tracing::error!("stored settings invalid ({e}); using defaults + config");
        let mut b = serde_json::to_value(Settings::default()).expect("serialize");
        settings::deep_merge(&mut b, overlay);
        Settings::from_value(b).unwrap_or_default()
    })
}

pub fn fax_options(
    s: &Settings,
    station_id: Option<&str>,
    ecm: Option<bool>,
    max_speed: Option<&str>,
) -> mecofax_engine::FaxOptions {
    let speed = max_speed.unwrap_or(&s.fax.max_speed);
    mecofax_engine::FaxOptions {
        station_id: station_id
            .filter(|s| !s.is_empty())
            .unwrap_or(&s.general.station_id)
            .chars()
            .take(20)
            .collect(),
        ecm: ecm.unwrap_or(s.fax.ecm),
        max_speed: serde_json::from_value(json!(speed)).unwrap_or_default(),
        allow_2d_compression: s.fax.allow_2d_compression,
        answer_tone: s.receive.answer_tone,
    }
}

pub fn to_engine_account(a: &SipAccount) -> Option<mecofax_engine::AccountConfig> {
    let v = json!({
        "id": a.id,
        "enabled": a.enabled,
        "display_name": if a.name.is_empty() { None } else { Some(a.name.clone()) },
        "registrar": a.registrar,
        "outbound_proxy": a.outbound_proxy.clone().filter(|s| !s.is_empty()),
        "transport": a.transport,
        "username": a.username,
        "auth_username": a.auth_username.clone().filter(|s| !s.is_empty()),
        "password": a.password,
        "domain": a.domain.clone().filter(|s| !s.is_empty()),
        "register": a.register,
        "register_expires": a.register_expires,
        "codecs": a.codecs,
        "t38": a.t38,
        "numbers": a.numbers.iter().map(|n| json!({
            "number": n.number,
            "outgoing_caller_id": n.outgoing_caller_id.clone().filter(|s| !s.is_empty()),
            "dial_prefix": n.dial_prefix.clone().filter(|s| !s.is_empty()),
        })).collect::<Vec<_>>(),
    });
    match serde_json::from_value(v) {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::error!(account = a.id, "invalid account config: {e}");
            None
        }
    }
}

// -------------------------------------------------------------------- incoming policy

#[derive(Default, Clone)]
pub struct PolicySnapshot {
    pub settings: Settings,
    pub accounts: Vec<SipAccount>,
}

/// Decides about incoming calls from the current settings (implements the engine trait).
pub struct Policy {
    pub snapshot: RwLock<PolicySnapshot>,
    journal: mpsc::UnboundedSender<JournalEntry>,
}

/// Find the configured number of an account matching a called number.
pub fn match_number<'a>(acc: &'a SipAccount, called: &str) -> Option<&'a Number> {
    acc.numbers
        .iter()
        .find(|n| phone::normalize(&n.number) == phone::normalize(called))
        .or_else(|| {
            acc.numbers
                .iter()
                .find(|n| phone::numbers_match(&n.number, called))
        })
}

impl mecofax_engine::IncomingPolicy for Policy {
    fn decide(
        &self,
        account_id: &str,
        called_number: &str,
        caller_number: &str,
    ) -> mecofax_engine::IncomingDecision {
        use mecofax_engine::IncomingDecision;
        let snap = self.snapshot.read().unwrap().clone();
        let r = &snap.settings.receive;
        let account = snap.accounts.iter().find(|a| a.id == account_id);
        let number = account.and_then(|a| match_number(a, called_number));
        let reject = |code: u16, result: &str, detail: &str| {
            let _ = self.journal.send(JournalEntry {
                id: util::new_id(),
                at: util::now_str(),
                direction: "in".into(),
                number: caller_number.to_string(),
                name: None,
                contact_id: None,
                local_number: Some(called_number.to_string()),
                pages: 0,
                duration_secs: 0,
                result: result.into(),
                detail: Some(detail.into()),
                info: Default::default(),
                job_id: None,
                fax_id: None,
            });
            tracing::info!(
                caller = caller_number,
                called = called_number,
                detail,
                "incoming call rejected"
            );
            IncomingDecision::Reject { code }
        };
        if !r.enabled {
            return reject(480, "rejected", "receive_disabled");
        }
        if phone::is_anonymous(caller_number) && r.reject_anonymous {
            return reject(603, "blocked", "anonymous");
        }
        if !phone::is_anonymous(caller_number)
            && r.blocked_numbers
                .iter()
                .any(|p| phone::pattern_matches(p, caller_number))
        {
            return reject(603, "blocked", "blocked_number");
        }
        if let Some(n) = number
            && !n.receive
        {
            return reject(480, "rejected", "number_not_receiving");
        }
        IncomingDecision::Answer {
            delay: Duration::from_secs(r.answer_delay_seconds as u64),
            options: fax_options(
                &snap.settings,
                number.and_then(|n| n.station_id.as_deref()),
                None,
                None,
            ),
        }
    }
}
