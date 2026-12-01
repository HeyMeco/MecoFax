//! Inbox (received faxes).

use axum::Json;
use axum::extract::{Path, State};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Q, date_range, file_response, no_content, paging, png_response, q_bool, q_str};
use crate::auth::Auth;
use crate::db::V;
use crate::error::{ApiError, ApiResult};
use crate::models::{Draft, Fax, Recipient};
use crate::state::AppState;
use crate::{compose, forwarding, inbox, util};

pub async fn list(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Json<Value>> {
    let (limit, offset) = paging(&q);
    let mut w = vec!["1 = 1".to_string()];
    let mut p: Vec<V> = vec![];
    match q_str(&q, "folder").unwrap_or("inbox") {
        "inbox" => w.push("archived = 0".into()),
        "archive" => w.push("archived = 1".into()),
        "all" => {}
        _ => return Err(ApiError::validation(&[("folder", "invalid")])),
    }
    if q_bool(&q, "unread") == Some(true) {
        w.push("is_read = 0".into());
    }
    if q_bool(&q, "starred") == Some(true) {
        w.push("starred = 1".into());
    }
    if let Some(n) = q_str(&q, "number_id") {
        w.push("number_id = ?".into());
        p.push(n.into());
    }
    if let Some(term) = q_str(&q, "q") {
        let pat = util::like_pattern(term);
        let pn = util::like_pattern(&crate::phone::normalize(term));
        w.push("(caller LIKE ? ESCAPE '\\' OR caller_name LIKE ? ESCAPE '\\' OR remote_id LIKE ? ESCAPE '\\' OR note LIKE ? ESCAPE '\\' OR (? <> '%%' AND caller LIKE ? ESCAPE '\\'))".into());
        p.extend([
            V::from(pat.clone()),
            V::from(pat.clone()),
            V::from(pat.clone()),
            V::from(pat),
            V::from(pn.clone()),
            V::from(pn),
        ]);
    }
    let (from, to) = date_range(&q)?;
    if let Some(f) = from {
        w.push("received_at >= ?".into());
        p.push(f.into());
    }
    if let Some(t) = to {
        w.push("received_at <= ?".into());
        p.push(t.into());
    }
    let wh = w.join(" AND ");
    let total = st
        .db
        .query_int_dyn(format!("SELECT COUNT(*) FROM faxes WHERE {wh}"), p.clone())
        .await?;
    p.push(limit.into());
    p.push(offset.into());
    let rows = st
        .db
        .query_dyn(
            format!(
                "SELECT data FROM faxes WHERE {wh} ORDER BY received_at DESC, id LIMIT ? OFFSET ?"
            ),
            p,
        )
        .await?;
    let mut items: Vec<Value> = rows.iter().filter_map(|r| r.json(0).ok()).collect();
    // The protocol log and per-page details are only returned by `GET /faxes/{id}`.
    for it in &mut items {
        if let Some(info) = it.get_mut("info").and_then(Value::as_object_mut) {
            info.remove("log");
            info.remove("pages");
        }
    }
    let unread = st
        .db
        .query_int_dyn(
            "SELECT COUNT(*) FROM faxes WHERE is_read = 0 AND archived = 0".into(),
            vec![],
        )
        .await?;
    Ok(Json(
        json!({"items": items, "total": total, "unread_count": unread}),
    ))
}

async fn load(st: &AppState, id: &str) -> ApiResult<Fax> {
    inbox::load_fax(st, id)
        .await?
        .ok_or_else(|| ApiError::not_found("fax"))
}

pub async fn get(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    q: Q,
) -> ApiResult<Json<Fax>> {
    let mut f = load(&st, &id).await?;
    if !f.read && st.settings().receive.mark_read_on_open && q_bool(&q, "peek") != Some(true) {
        f.read = true;
        inbox::save_fax(&st, &f).await?;
        inbox::emit_fax(&st, "fax_updated", &f);
        st.emit_counts().await;
    }
    Ok(Json(f))
}

#[derive(Deserialize)]
pub struct PatchBody {
    read: Option<bool>,
    archived: Option<bool>,
    starred: Option<bool>,
    #[serde(default, deserialize_with = "nullable")]
    label: Option<Option<String>>,
    note: Option<String>,
}

fn nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::deserialize(d)?))
}

pub async fn patch(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    Json(b): Json<PatchBody>,
) -> ApiResult<Json<Fax>> {
    let mut f = load(&st, &id).await?;
    if let Some(v) = b.read {
        f.read = v;
    }
    if let Some(v) = b.archived {
        f.archived = v;
    }
    if let Some(v) = b.starred {
        f.starred = v;
    }
    if let Some(l) = b.label {
        f.label = l.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if f.label.as_deref().is_some_and(|l| l.chars().count() > 64) {
            return Err(ApiError::validation(&[("label", "too_long")]));
        }
    }
    if let Some(n) = b.note {
        if n.chars().count() > 10_000 {
            return Err(ApiError::validation(&[("note", "too_long")]));
        }
        f.note = n;
    }
    inbox::save_fax(&st, &f).await?;
    inbox::emit_fax(&st, "fax_updated", &f);
    st.emit_counts().await;
    Ok(Json(f))
}

#[derive(Deserialize)]
pub struct BulkBody {
    ids: Vec<String>,
    action: String,
}

pub async fn bulk(
    State(st): State<AppState>,
    _a: Auth,
    Json(b): Json<BulkBody>,
) -> ApiResult<Json<Value>> {
    if ![
        "read",
        "unread",
        "archive",
        "unarchive",
        "delete",
        "star",
        "unstar",
    ]
    .contains(&b.action.as_str())
    {
        return Err(ApiError::validation(&[("action", "invalid")]));
    }
    let mut n = 0;
    for id in &b.ids {
        let Some(mut f) = inbox::load_fax(&st, id).await? else {
            continue;
        };
        match b.action.as_str() {
            "delete" => {
                inbox::delete_fax(&st, id).await?;
                st.events.send("fax_deleted", json!({"id": id}));
                n += 1;
                continue;
            }
            "read" => f.read = true,
            "unread" => f.read = false,
            "archive" => f.archived = true,
            "unarchive" => f.archived = false,
            "star" => f.starred = true,
            _ => f.starred = false,
        }
        inbox::save_fax(&st, &f).await?;
        inbox::emit_fax(&st, "fax_updated", &f);
        n += 1;
    }
    st.emit_counts().await;
    Ok(Json(json!({"ok": true, "affected": n})))
}

pub async fn delete(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    if !inbox::delete_fax(&st, &id).await? {
        return Err(ApiError::not_found("fax"));
    }
    st.events.send("fax_deleted", json!({"id": id}));
    st.emit_counts().await;
    Ok(no_content())
}

async fn filename(st: &AppState, f: &Fax, ext: &str) -> String {
    // Use the filename template of the first folder rule, else a default.
    let tpl = forwarding::load_rules(st)
        .await
        .ok()
        .and_then(|rules| {
            rules.into_iter().find_map(|r| match r.action {
                crate::models::ForwardAction::Folder {
                    filename_template, ..
                } => Some(filename_template),
                _ => None,
            })
        })
        .unwrap_or_else(|| "Fax_{date:yyyy-MM-dd_HH-mm}_{caller}".into());
    let ctx = forwarding::FaxCtx {
        fax: f,
        number_label: String::new(),
        tz: st.settings().general.time_zone,
    };
    format!(
        "{}.{ext}",
        crate::templates::sanitize_component(&ctx.render(&tpl))
    )
}

pub async fn pdf(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    q: Q,
) -> ApiResult<Response> {
    let f = load(&st, &id).await?;
    let pdf = inbox::fax_pdf(&st, &f)
        .await
        .map_err(|_| ApiError::not_found("fax document"))?;
    let name = filename(&st, &f, "pdf").await;
    Ok(file_response(
        "application/pdf",
        pdf,
        Some(&name),
        q_bool(&q, "download").unwrap_or(false),
    ))
}

pub async fn tiff(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let f = load(&st, &id).await?;
    let tiff = inbox::fax_tiff(&st, &f)
        .await
        .map_err(|_| ApiError::not_found("fax document"))?;
    let name = filename(&st, &f, "tiff").await;
    Ok(file_response("image/tiff", tiff, Some(&name), true))
}

pub async fn preview(
    State(st): State<AppState>,
    _a: Auth,
    Path((id, i)): Path<(String, usize)>,
    q: Q,
) -> ApiResult<Response> {
    let _ = load(&st, &id).await?;
    let mut pages = inbox::fax_pages(&st, &id).await?;
    if i >= pages.len() {
        return Err(ApiError::not_found("page"));
    }
    let w = q_str(&q, "w").and_then(|w| w.parse().ok()).unwrap_or(300);
    Ok(png_response(
        compose::preview(&st, &format!("fax:{id}:{i}"), pages.swap_remove(i), w).await?,
    ))
}

#[derive(Deserialize)]
pub struct ForwardBody {
    rule_id: Option<String>,
    email: Option<String>,
}

pub async fn forward(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    Json(b): Json<ForwardBody>,
) -> ApiResult<Json<Value>> {
    let f = load(&st, &id).await?;
    let pages = inbox::fax_pages(&st, &id).await?;
    if let Some(rid) = b.rule_id {
        let rule = forwarding::load_rules(&st)
            .await?
            .into_iter()
            .find(|r| r.id == rid)
            .ok_or_else(|| ApiError::not_found("rule"))?;
        let res = forwarding::run_rule_once(&st, &rule, &f, &pages).await;
        forwarding::record_manual(&st, &id, &rule, &res).await;
        return Ok(Json(match res {
            Ok(m) => json!({"ok": true, "message": m}),
            Err(m) => json!({"ok": false, "message": m}),
        }));
    }
    if let Some(email) = b.email {
        if !crate::settings::looks_like_email(&email) {
            return Err(ApiError::validation(&[("email", "invalid_email")]));
        }
        let ctx = forwarding::FaxCtx {
            fax: &f,
            number_label: String::new(),
            tz: st.settings().general.time_zone,
        };
        let de = st.settings().general.language != "en";
        let subject = ctx.render(if de {
            "Fax von {caller_display} ({pages} Seiten)"
        } else {
            "Fax from {caller_display} ({pages} pages)"
        });
        let res = forwarding::email_fax(&st, &ctx, &pages, vec![email], subject, "pdf", true).await;
        return Ok(Json(match res {
            Ok(m) => json!({"ok": true, "message": m}),
            Err(e) => json!({"ok": false, "message": e.message}),
        }));
    }
    Err(ApiError::validation(&[("rule_id", "required")]))
}

pub async fn reply(
    State(st): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Draft>> {
    let f = load(&st, &id).await?;
    if crate::phone::is_anonymous(&f.caller_number) {
        return Err(ApiError::conflict(
            "anonymous_caller",
            "the caller number is unknown",
        ));
    }
    let s = st.settings();
    let now = util::now_str();
    let d = Draft {
        id: util::new_id(),
        created_at: now.clone(),
        updated_at: now,
        recipients: vec![Recipient {
            number: f.caller_number.clone(),
            name: f
                .contact
                .as_ref()
                .map(|c| c.name.clone())
                .or(f.caller_name.clone())
                .unwrap_or_default(),
            company: f
                .contact
                .as_ref()
                .map(|c| c.company.clone())
                .unwrap_or_default(),
            contact_id: f.contact.as_ref().map(|c| c.id.clone()),
        }],
        from_number_id: f.number_id.clone(),
        subject: String::new(),
        cover: crate::models::CoverOptions {
            enabled: s.fax.cover_page_default,
            message: String::new(),
        },
        items: vec![],
        options: compose::default_options(&s),
        schedule_at: None,
    };
    super::docs::save_draft(&st, &d, Some(&a.user.id)).await?;
    Ok(Json(d))
}
