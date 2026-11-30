//! Forwarding rules.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};

use super::no_content;
use crate::auth::{Admin, Auth};
use crate::error::{ApiError, ApiResult};
use crate::models::{ForwardAction, ForwardRule};
use crate::state::AppState;
use crate::{forwarding, params, util};

async fn validate(st: &AppState, r: &mut ForwardRule) -> ApiResult<()> {
    let mut e: Vec<(String, &str)> = vec![];
    r.name = r.name.trim().to_string();
    if r.name.is_empty() {
        e.push(("name".into(), "required"));
    }
    if !["all", "numbers"].contains(&r.applies_to.as_str()) {
        e.push(("applies_to".into(), "invalid"));
    }
    let numbers = st.numbers().await?;
    for (i, id) in r.number_ids.iter().enumerate() {
        if !numbers.iter().any(|(_, n)| &n.id == id) {
            e.push((format!("number_ids.{i}"), "not_found"));
        }
    }
    match &mut r.action {
        ForwardAction::Folder {
            path,
            format,
            filename_template,
            ..
        } => {
            if let Err(msg) = forwarding::check_folder(&st.cfg.forward_roots, path) {
                tracing::info!("forward folder rejected: {msg}");
                e.push((
                    "action.path".into(),
                    if std::path::Path::new(path.as_str()).exists() {
                        "outside_roots"
                    } else {
                        "not_found"
                    },
                ));
            }
            if !["pdf", "tiff", "both"].contains(&format.as_str()) {
                e.push(("action.format".into(), "invalid"));
            }
            if filename_template.trim().is_empty() {
                e.push(("action.filename_template".into(), "required"));
            }
        }
        ForwardAction::Email { to, attach, .. } => {
            to.retain(|t| !t.trim().is_empty());
            if to.is_empty() {
                e.push(("action.to".into(), "required"));
            }
            for (i, t) in to.iter().enumerate() {
                if !crate::settings::looks_like_email(t) {
                    e.push((format!("action.to.{i}"), "invalid_email"));
                }
            }
            if !["pdf", "tiff", "none", "both"].contains(&attach.as_str()) {
                e.push(("action.attach".into(), "invalid"));
            }
        }
        ForwardAction::Webhook {
            url,
            method,
            include_document,
            ..
        } => {
            match reqwest::Url::parse(url) {
                Ok(u) if matches!(u.scheme(), "http" | "https") => {}
                _ => e.push(("action.url".into(), "invalid")),
            }
            *method = method.to_uppercase();
            if !["POST", "PUT", "PATCH"].contains(&method.as_str()) {
                e.push(("action.method".into(), "invalid"));
            }
            if !["none", "base64", "multipart"].contains(&include_document.as_str()) {
                e.push(("action.include_document".into(), "invalid"));
            }
        }
    }
    if e.is_empty() {
        Ok(())
    } else {
        let f: Vec<(&str, &str)> = e.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        Err(ApiError::validation(&f))
    }
}

async fn save(st: &AppState, r: &ForwardRule) -> anyhow::Result<()> {
    let r = r.clone();
    let data = serde_json::to_string(&r)?;
    st.db
        .call(move |c| {
            c.transaction(|c| {
                let pos = c
                    .query_one(
                        "SELECT position FROM forward_rules WHERE id = ?",
                        params![r.id.clone()],
                    )?
                    .map(|x| x.int(0))
                    .unwrap_or(c.query_int(
                        "SELECT COALESCE(MAX(position), 0) + 1 FROM forward_rules",
                        vec![],
                    )?);
                c.execute(
                    "DELETE FROM forward_rules WHERE id = ?",
                    params![r.id.clone()],
                )?;
                c.execute(
                    "INSERT INTO forward_rules (id, position, data) VALUES (?,?,?)",
                    params![r.id.clone(), pos, data],
                )?;
                Ok(())
            })
        })
        .await
}

fn parse_rule(v: Value) -> ApiResult<ForwardRule> {
    serde_json::from_value(v).map_err(|e| {
        ApiError::unprocessable("validation", format!("invalid rule: {e}"))
            .with_details(json!({"fields": {"action": "invalid"}}))
    })
}

pub async fn list(State(st): State<AppState>, _a: Auth) -> ApiResult<Json<Value>> {
    let rules = forwarding::load_rules(&st).await?;
    let n = rules.len() as i64;
    Ok(super::list(
        rules
            .into_iter()
            .map(|r| serde_json::to_value(r).unwrap_or_default())
            .collect(),
        n,
    ))
}

pub async fn create(
    State(st): State<AppState>,
    _a: Admin,
    Json(v): Json<Value>,
) -> ApiResult<(StatusCode, Json<ForwardRule>)> {
    let mut r = parse_rule(v)?;
    r.id = util::new_id();
    validate(&st, &mut r).await?;
    save(&st, &r).await?;
    Ok((StatusCode::CREATED, Json(r)))
}

async fn load(st: &AppState, id: &str) -> ApiResult<ForwardRule> {
    forwarding::load_rules(st)
        .await?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| ApiError::not_found("rule"))
}

pub async fn get(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<ForwardRule>> {
    Ok(Json(load(&st, &id).await?))
}

pub async fn put(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
    Json(v): Json<Value>,
) -> ApiResult<Json<ForwardRule>> {
    load(&st, &id).await?;
    let mut r = parse_rule(v)?;
    r.id = id;
    validate(&st, &mut r).await?;
    save(&st, &r).await?;
    Ok(Json(r))
}

pub async fn delete(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    if st
        .db
        .execute("DELETE FROM forward_rules WHERE id = ?", params![id])
        .await?
        == 0
    {
        return Err(ApiError::not_found("rule"));
    }
    Ok(no_content())
}

pub async fn test(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let rule = load(&st, &id).await?;
    let fax = forwarding::sample_fax();
    let st2 = st.clone();
    let pages = tokio::task::spawn_blocking(move || forwarding::sample_pages(&st2))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(
        match forwarding::run_rule_once(&st, &rule, &fax, &pages).await {
            Ok(m) => json!({"ok": true, "message": m}),
            Err(m) => json!({"ok": false, "message": m}),
        },
    ))
}

pub async fn folders(State(st): State<AppState>, _a: Auth) -> Json<Value> {
    let roots = st.cfg.forward_roots.clone();
    let v = tokio::task::spawn_blocking(move || forwarding::list_folders(&roots))
        .await
        .unwrap_or_default();
    Json(json!(v))
}
