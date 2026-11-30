//! HTTP routing (docs/API.md) and shared handler helpers.

mod contacts;
mod docs;
mod faxes;
mod forward;
mod jobs;
mod settings;
mod system;

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router, middleware};
use serde_json::{Value, json};

use crate::auth;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub use settings::account_statuses;

pub fn router(st: AppState) -> Router {
    let api = Router::new()
        // auth & users
        .route("/auth/state", get(auth::auth_state))
        .route("/auth/setup", post(auth::setup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/me", get(auth::me).put(auth::update_me))
        .route("/auth/me/password", post(auth::change_password))
        .route("/users", get(auth::list_users).post(auth::create_user_h))
        .route(
            "/users/{id}",
            axum::routing::put(auth::update_user_h).delete(auth::delete_user_h),
        )
        .route("/tokens", get(auth::list_tokens).post(auth::create_token))
        .route("/tokens/{id}", axum::routing::delete(auth::delete_token))
        // settings & SIP
        .route(
            "/settings",
            get(settings::get_settings).patch(settings::patch_settings),
        )
        .route("/settings/managed", get(settings::managed))
        .route("/settings/smtp/test", post(settings::smtp_test))
        .route(
            "/settings/cover-logo",
            get(settings::get_logo)
                .post(settings::upload_logo)
                .delete(settings::delete_logo),
        )
        .route(
            "/sip/accounts",
            get(settings::list_accounts).post(settings::create_account),
        )
        .route(
            "/sip/accounts/{id}",
            get(settings::get_account)
                .put(settings::put_account)
                .delete(settings::delete_account),
        )
        .route("/sip/status", get(settings::sip_status))
        .route("/sip/presets", get(settings::presets))
        .route("/numbers", get(settings::list_numbers))
        // uploads & drafts
        .route("/uploads", post(docs::upload))
        .route("/uploads/{id}", get(docs::get_upload))
        .route(
            "/uploads/{id}/pages/{n}/preview.png",
            get(docs::upload_preview),
        )
        .route("/uploads/{id}/original", get(docs::upload_original))
        .route("/drafts", get(docs::list_drafts).post(docs::create_draft))
        .route(
            "/drafts/{id}",
            get(docs::get_draft)
                .put(docs::put_draft)
                .delete(docs::delete_draft),
        )
        .route("/drafts/{id}/uploads", post(docs::draft_upload))
        .route("/drafts/{id}/render", get(docs::draft_render))
        .route(
            "/drafts/{id}/pages/{i}/preview.png",
            get(docs::draft_preview),
        )
        .route("/drafts/{id}/pdf", get(docs::draft_pdf))
        .route("/drafts/{id}/send", post(docs::draft_send))
        .route("/send", post(docs::simple_send))
        // jobs
        .route("/jobs", get(jobs::list))
        .route("/jobs/{id}", get(jobs::get).delete(jobs::delete))
        .route("/jobs/{id}/cancel", post(jobs::cancel))
        .route("/jobs/{id}/retry", post(jobs::retry))
        .route("/jobs/{id}/resend", post(jobs::resend))
        .route("/jobs/{id}/pdf", get(jobs::pdf))
        .route("/jobs/{id}/pages/{i}/preview.png", get(jobs::preview))
        .route("/jobs/{id}/report.pdf", get(jobs::report))
        // inbox
        .route("/faxes", get(faxes::list))
        .route("/faxes/bulk", post(faxes::bulk))
        .route(
            "/faxes/{id}",
            get(faxes::get).patch(faxes::patch).delete(faxes::delete),
        )
        .route("/faxes/{id}/pdf", get(faxes::pdf))
        .route("/faxes/{id}/tiff", get(faxes::tiff))
        .route("/faxes/{id}/pages/{i}/preview.png", get(faxes::preview))
        .route("/faxes/{id}/forward", post(faxes::forward))
        .route("/faxes/{id}/reply", post(faxes::reply))
        // phonebook
        .route("/contacts", get(contacts::list).post(contacts::create))
        .route("/contacts/lookup", get(contacts::lookup))
        .route("/contacts/search", get(contacts::search))
        .route("/contacts/import", post(contacts::import))
        .route("/contacts/export", get(contacts::export))
        .route(
            "/contacts/{id}",
            get(contacts::get)
                .put(contacts::put)
                .delete(contacts::delete),
        )
        // forwarding
        .route("/forwarding", get(forward::list).post(forward::create))
        .route("/forwarding/folders", get(forward::folders))
        .route(
            "/forwarding/{id}",
            get(forward::get).put(forward::put).delete(forward::delete),
        )
        .route("/forwarding/{id}/test", post(forward::test))
        // journal, dashboard, system, events
        .route("/journal", get(system::journal))
        .route("/journal/export.csv", get(system::journal_csv))
        .route("/dashboard", get(system::dashboard))
        .route("/system", get(system::system))
        .route("/system/logs", get(system::logs))
        .route("/system/test-call", post(system::test_call))
        .route("/system/simulate/incoming", post(system::simulate_incoming))
        .route("/events", get(system::events))
        .fallback(|| async { ApiError::not_found("endpoint") })
        .layer(middleware::from_fn(auth::csrf_middleware))
        .layer(DefaultBodyLimit::max(
            st.cfg.max_upload_bytes.saturating_mul(4).max(1 << 20),
        ));
    Router::new()
        .nest("/api/v1", api)
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .fallback(crate::web::static_handler)
        .with_state(st)
}

// ------------------------------------------------------------------ helpers

pub type Q = axum::extract::Query<HashMap<String, String>>;

pub fn q_str<'a>(q: &'a HashMap<String, String>, k: &str) -> Option<&'a str> {
    q.get(k)
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn q_bool(q: &HashMap<String, String>, k: &str) -> Option<bool> {
    q_str(q, k).map(|v| matches!(v, "1" | "true" | "yes"))
}

pub fn paging(q: &HashMap<String, String>) -> (i64, i64) {
    let limit = q_str(q, "limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(50)
        .clamp(1, 500);
    let offset = q_str(q, "offset")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);
    (limit, offset)
}

/// `from`/`to` query timestamps (RFC 3339 or YYYY-MM-DD; `to` dates are inclusive).
pub fn date_range(q: &HashMap<String, String>) -> ApiResult<(Option<String>, Option<String>)> {
    let from = match q_str(q, "from") {
        Some(s) => Some(
            crate::util::parse_ts(s)
                .map(crate::util::fmt_ts)
                .ok_or_else(|| ApiError::validation(&[("from", "invalid")]))?,
        ),
        None => None,
    };
    let to = match q_str(q, "to") {
        Some(s) => {
            let t = crate::util::parse_ts(s)
                .ok_or_else(|| ApiError::validation(&[("to", "invalid")]))?;
            let t = if s.len() == 10 {
                t + jiff::SignedDuration::from_secs(86399)
            } else {
                t
            };
            Some(crate::util::fmt_ts(t))
        }
        None => None,
    };
    Ok((from, to))
}

pub fn list(items: Vec<Value>, total: i64) -> Json<Value> {
    Json(json!({"items": items, "total": total}))
}

/// Binary response; `download` = attachment with filename, else inline.
pub fn file_response(
    content_type: &str,
    data: Vec<u8>,
    filename: Option<&str>,
    download: bool,
) -> Response {
    let mut r = Response::new(Body::from(data));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(content_type)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    if let Some(f) = filename {
        let ascii: String = f
            .chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    if c == '"' { '_' } else { c }
                } else {
                    '_'
                }
            })
            .collect();
        let enc: String = f
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        let kind = if download { "attachment" } else { "inline" };
        if let Ok(v) = HeaderValue::from_str(&format!(
            "{kind}; filename=\"{ascii}\"; filename*=UTF-8''{enc}"
        )) {
            r.headers_mut().insert(header::CONTENT_DISPOSITION, v);
        }
    }
    r
}

pub fn png_response(data: Vec<u8>) -> Response {
    let mut r = file_response("image/png", data, None, false);
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    r
}

pub fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// Parsed multipart form.
#[derive(Default)]
pub struct Form {
    pub files: Vec<(String, Vec<u8>)>,
    pub fields: HashMap<String, Vec<String>>,
}

impl Form {
    pub fn field(&self, k: &str) -> Option<&str> {
        self.fields
            .get(k)
            .and_then(|v| v.first())
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

pub async fn read_form(st: &AppState, mut mp: Multipart, file_field: &str) -> ApiResult<Form> {
    let mut form = Form::default();
    loop {
        let field = match mp.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                let status = e.status();
                if status == StatusCode::PAYLOAD_TOO_LARGE {
                    return Err(ApiError::new(
                        status,
                        "payload_too_large",
                        "upload too large",
                    ));
                }
                return Err(ApiError::bad_request(format!(
                    "invalid multipart body: {e}"
                )));
            }
        };
        let name = field.name().unwrap_or("").to_string();
        let filename = field.file_name().map(str::to_string);
        let data = field.bytes().await.map_err(|e| {
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "payload_too_large",
                    "upload too large",
                )
            } else {
                ApiError::bad_request(format!("invalid multipart body: {e}"))
            }
        })?;
        if name == file_field || (filename.is_some() && name.is_empty()) {
            if data.len() > st.cfg.max_upload_bytes {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "payload_too_large",
                    "file too large (max 50 MB)",
                ));
            }
            form.files
                .push((filename.unwrap_or_else(|| "document".into()), data.to_vec()));
        } else {
            form.fields
                .entry(name)
                .or_default()
                .push(String::from_utf8_lossy(&data).into_owned());
        }
    }
    Ok(form)
}
