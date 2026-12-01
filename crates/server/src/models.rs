//! API data types (docs/API.md). Most are stored as JSON in the DB `data` column.

use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------- users

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub role: String,
    pub language: Option<String>,
    pub created_at: String,
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub expires_at: Option<String>,
}

// ---------------------------------------------------------------- SIP

fn default_true() -> bool {
    true
}
fn default_expires() -> u32 {
    300
}
fn default_codecs() -> Vec<String> {
    vec!["pcma".into(), "pcmu".into()]
}
fn default_t38() -> String {
    "accept".into()
}
fn default_udp() -> String {
    "udp".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Number {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub number: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub receive: bool,
    #[serde(default = "default_true")]
    pub send: bool,
    #[serde(default)]
    pub default_send: bool,
    #[serde(default)]
    pub outgoing_caller_id: Option<String>,
    #[serde(default)]
    pub dial_prefix: Option<String>,
    #[serde(default)]
    pub station_id: Option<String>,
    #[serde(default)]
    pub inbox_label: Option<String>,
    #[serde(default)]
    pub forward_rule_ids: Vec<String>,
}

/// Stored SIP account (includes the password).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SipAccount {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub registrar: String,
    #[serde(default)]
    pub outbound_proxy: Option<String>,
    #[serde(default = "default_udp")]
    pub transport: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub auth_username: Option<String>,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default = "default_true")]
    pub register: bool,
    #[serde(default = "default_expires")]
    pub register_expires: u32,
    #[serde(default = "default_codecs")]
    pub codecs: Vec<String>,
    #[serde(default = "default_t38")]
    pub t38: String,
    #[serde(default)]
    pub numbers: Vec<Number>,
    #[serde(default)]
    pub managed: bool,
}

impl SipAccount {
    pub fn to_api(&self) -> Value {
        let mut v = serde_json::to_value(self).expect("serialize");
        let obj = v.as_object_mut().expect("object");
        obj.remove("password");
        obj.insert(
            "password_set".into(),
            Value::Bool(!self.password.is_empty()),
        );
        v
    }
}

// ---------------------------------------------------------------- uploads / drafts

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Upload {
    pub id: String,
    pub filename: String,
    pub kind: String,
    pub size: u64,
    pub source_pages: u32,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Recipient {
    #[serde(default)]
    pub number: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub contact_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CoverOptions {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftItem {
    pub upload_id: String,
    #[serde(default)]
    pub source_page: u32,
    #[serde(default = "default_rotation")]
    pub rotation: String,
}
fn default_rotation() -> String {
    "0".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftOptions {
    pub resolution: String,
    pub dither: String,
    pub threshold: u8,
    #[serde(default)]
    pub brightness: i8,
    #[serde(default)]
    pub contrast: i8,
    pub fit: String,
    pub auto_rotate: bool,
    #[serde(default)]
    pub ecm: Option<bool>,
    #[serde(default)]
    pub max_speed: Option<String>,
    #[serde(default)]
    pub header: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Draft {
    pub id: String,
    pub created_at: String,
    pub updated_at: String,
    pub recipients: Vec<Recipient>,
    pub from_number_id: Option<String>,
    pub subject: String,
    pub cover: CoverOptions,
    pub items: Vec<DraftItem>,
    pub options: DraftOptions,
    pub schedule_at: Option<String>,
}

// ---------------------------------------------------------------- jobs

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct AttemptInfo {
    pub remote_id: Option<String>,
    pub bit_rate: Option<u32>,
    pub ecm: Option<bool>,
    pub compression: Option<String>,
    pub resolution: Option<String>,
    pub transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modulation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t38: Option<mecofax_engine::T38Info>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_caps: Option<mecofax_engine::RemoteCaps>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v34: Option<mecofax_engine::V34Status>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<mecofax_engine::PageDetail>,
    /// Protocol log. Stored, but only returned where one fax is read (`GET /faxes/{id}`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<mecofax_engine::LogLine>,
}

impl AttemptInfo {
    /// Without the bulky per-call parts (protocol log, per-page details): for lists,
    /// the journal and live progress.
    pub fn summary(&self) -> AttemptInfo {
        AttemptInfo { log: Vec::new(), pages: Vec::new(), ..self.clone() }
    }
}

impl From<&mecofax_engine::SessionInfo> for AttemptInfo {
    fn from(i: &mecofax_engine::SessionInfo) -> Self {
        AttemptInfo {
            remote_id: i.remote_id.clone(),
            bit_rate: i.bit_rate,
            ecm: i.ecm,
            compression: i.compression.clone(),
            resolution: i.resolution.clone(),
            transport: i.transport.map(|t| match t {
                mecofax_engine::Transport::G711 => "g711".to_string(),
                mecofax_engine::Transport::T38 => "t38".to_string(),
            }),
            modulation: i.modulation.clone(),
            codec: i.codec.clone(),
            t38: i.t38.clone(),
            remote_caps: i.remote_caps.clone(),
            v34: i.v34,
            fallbacks: i.fallbacks.clone(),
            pages: i.pages.clone(),
            log: i.log.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AttemptDetail {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub sip_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fax_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Attempt {
    pub number: u32,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub result: Option<String>,
    pub detail: AttemptDetail,
    pub info: AttemptInfo,
    pub pages_sent: u32,
    pub duration_secs: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Progress {
    pub phase: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub total_pages: Option<u32>,
    #[serde(default)]
    pub info: AttemptInfo,
}

impl Progress {
    pub fn from_phase(phase: &mecofax_engine::Phase, info: &mecofax_engine::SessionInfo) -> Self {
        use mecofax_engine::Phase;
        let (name, page, total) = match phase {
            Phase::Dialing => ("dialing", None, None),
            Phase::Ringing => ("ringing", None, None),
            Phase::Connected => ("connected", None, None),
            Phase::Negotiating => ("negotiating", None, None),
            Phase::Transferring { page, total_pages } => {
                ("transferring", Some(*page), *total_pages)
            }
            Phase::Finishing => ("finishing", None, None),
        };
        Progress {
            phase: name.into(),
            page,
            total_pages: total,
            info: AttemptInfo::from(info).summary(),
        }
    }
}

/// What a job sends: kept so that a job can be resent as a new draft.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobSource {
    pub items: Vec<DraftItem>,
    pub options: DraftOptions,
    pub cover: CoverOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub id: String,
    pub created_at: String,
    pub updated_at: String,
    pub created_by: Option<String>,
    pub recipient: Recipient,
    pub from_number_id: Option<String>,
    pub subject: String,
    pub pages: u32,
    pub status: String,
    pub scheduled_at: Option<String>,
    pub next_attempt_at: Option<String>,
    pub attempts: Vec<Attempt>,
    pub progress: Option<Progress>,
    pub pages_sent: u32,
    pub completed_at: Option<String>,
    /// Internal (not part of the API output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<JobSource>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub documents_deleted: bool,
    /// Attempts made before the last manual retry (automatic retries count from here).
    #[serde(default)]
    pub retry_base: u32,
}

impl Job {
    pub fn to_api(&self) -> Value {
        let mut v = serde_json::to_value(self).expect("serialize");
        if let Some(o) = v.as_object_mut() {
            o.remove("source");
            o.remove("documents_deleted");
            o.remove("retry_base");
        }
        v
    }
    pub fn is_active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "scheduled" | "queued" | "sending" | "retry_wait"
        )
    }
}

// ---------------------------------------------------------------- faxes

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ContactRef {
    pub id: String,
    pub name: String,
    pub company: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Failure {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ForwardStatus {
    pub rule_id: String,
    pub rule_name: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub message: Option<String>,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fax {
    pub id: String,
    pub received_at: String,
    pub account_id: String,
    pub number_id: Option<String>,
    pub called_number: String,
    pub caller_number: String,
    pub caller_name: Option<String>,
    pub contact: Option<ContactRef>,
    pub remote_id: Option<String>,
    pub pages: u32,
    pub status: String,
    pub failure: Option<Failure>,
    pub info: AttemptInfo,
    pub duration_secs: u32,
    pub read: bool,
    pub archived: bool,
    pub starred: bool,
    pub label: Option<String>,
    pub note: String,
    pub forwarding: Vec<ForwardStatus>,
}

// ---------------------------------------------------------------- contacts

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FaxNumber {
    #[serde(default)]
    pub label: String,
    pub number: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Contact {
    pub id: String,
    pub name: String,
    pub company: String,
    pub fax_numbers: Vec<FaxNumber>,
    pub phone: String,
    pub email: String,
    pub notes: String,
    pub favorite: bool,
    pub created_at: String,
    pub updated_at: String,
    pub last_used_at: Option<String>,
}

impl Contact {
    pub fn search_text(&self) -> String {
        let mut s = format!(
            "{} {} {} {} {}",
            self.name, self.company, self.email, self.phone, self.notes
        );
        for n in &self.fax_numbers {
            s.push(' ');
            s.push_str(&n.number);
            s.push(' ');
            s.push_str(&crate::phone::normalize(&n.number));
        }
        s.to_lowercase()
    }
}

// ---------------------------------------------------------------- forwarding

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ForwardAction {
    Folder {
        path: String,
        #[serde(default = "default_filename_template")]
        filename_template: String,
        #[serde(default = "default_pdf")]
        format: String,
        #[serde(default)]
        create_subdirs: String,
    },
    Email {
        #[serde(default)]
        to: Vec<String>,
        #[serde(default = "default_subject_template")]
        subject_template: String,
        #[serde(default = "default_pdf")]
        attach: String,
        #[serde(default = "default_true")]
        include_preview: bool,
    },
    Webhook {
        url: String,
        #[serde(default = "default_post")]
        method: String,
        #[serde(default = "default_none")]
        include_document: String,
        #[serde(default)]
        headers: std::collections::BTreeMap<String, String>,
    },
}
fn default_filename_template() -> String {
    "{date:yyyy-MM-dd_HH-mm}_{caller}_{pages}p".into()
}
fn default_subject_template() -> String {
    "Fax {caller_display} ({pages})".into()
}
fn default_pdf() -> String {
    "pdf".into()
}
fn default_post() -> String {
    "POST".into()
}
fn default_none() -> String {
    "none".into()
}
fn default_all() -> String {
    "all".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ForwardRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_all")]
    pub applies_to: String,
    #[serde(default)]
    pub number_ids: Vec<String>,
    #[serde(default)]
    pub only_successful: bool,
    pub action: ForwardAction,
    #[serde(default)]
    pub delete_after_forward: bool,
    #[serde(default)]
    pub mark_read: bool,
}

// ---------------------------------------------------------------- journal

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JournalEntry {
    pub id: String,
    pub at: String,
    pub direction: String,
    pub number: String,
    pub name: Option<String>,
    pub contact_id: Option<String>,
    pub local_number: Option<String>,
    pub pages: u32,
    pub duration_secs: u32,
    pub result: String,
    pub detail: Option<String>,
    pub info: AttemptInfo,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fax_id: Option<String>,
}
