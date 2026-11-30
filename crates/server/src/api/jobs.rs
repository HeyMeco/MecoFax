//! Outgoing jobs.

use axum::Json;
use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{Value, json};

use super::{
    Q, date_range, file_response, list as list_json, no_content, paging, png_response, q_str,
};
use crate::auth::Auth;
use crate::db::V;
use crate::error::{ApiError, ApiResult};
use crate::models::{Draft, Job};
use crate::state::AppState;
use crate::{compose, jobs, util};

pub async fn list(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Json<Value>> {
    let (limit, offset) = paging(&q);
    let mut where_ = vec!["1 = 1".to_string()];
    let mut params: Vec<V> = vec![];
    if let Some(s) = q_str(&q, "status") {
        let statuses: Vec<&str> = s
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let valid = [
            "scheduled",
            "queued",
            "sending",
            "retry_wait",
            "sent",
            "failed",
            "cancelled",
        ];
        if statuses.iter().any(|s| !valid.contains(s)) {
            return Err(ApiError::validation(&[("status", "invalid")]));
        }
        where_.push(format!(
            "status IN ({})",
            vec!["?"; statuses.len()].join(",")
        ));
        params.extend(statuses.iter().map(|s| V::from(*s)));
    }
    if let Some(term) = q_str(&q, "q") {
        let p = util::like_pattern(term);
        let pn = util::like_pattern(&crate::phone::normalize(term));
        where_.push("(number LIKE ? ESCAPE '\\' OR name LIKE ? ESCAPE '\\' OR subject LIKE ? ESCAPE '\\' OR (? <> '%%' AND number LIKE ? ESCAPE '\\'))".into());
        params.extend([
            V::from(p.clone()),
            V::from(p.clone()),
            V::from(p),
            V::from(pn.clone()),
            V::from(pn),
        ]);
    }
    let (from, to) = date_range(&q)?;
    if let Some(f) = from {
        where_.push("created_at >= ?".into());
        params.push(f.into());
    }
    if let Some(t) = to {
        where_.push("created_at <= ?".into());
        params.push(t.into());
    }
    let w = where_.join(" AND ");
    let total = st
        .db
        .query_int_dyn(
            format!("SELECT COUNT(*) FROM jobs WHERE {w}"),
            params.clone(),
        )
        .await?;
    params.push(limit.into());
    params.push(offset.into());
    let rows = st
        .db
        .query_dyn(
            format!(
                "SELECT data FROM jobs WHERE {w} ORDER BY created_at DESC, id LIMIT ? OFFSET ?"
            ),
            params,
        )
        .await?;
    let items: Vec<Value> = rows
        .iter()
        .filter_map(|r| r.json::<Job>(0).ok())
        .map(|j| jobs::job_api(&st, &j))
        .collect();
    Ok(list_json(items, total))
}

async fn load(st: &AppState, id: &str) -> ApiResult<Job> {
    jobs::load_job(st, id)
        .await?
        .ok_or_else(|| ApiError::not_found("job"))
}

pub async fn get(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = load(&st, &id).await?;
    Ok(Json(jobs::job_api(&st, &j)))
}

pub async fn cancel(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = jobs::cancel(&st, &id).await?;
    Ok(Json(jobs::job_api(&st, &j)))
}

pub async fn retry(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = jobs::retry(&st, &id).await?;
    Ok(Json(jobs::job_api(&st, &j)))
}

pub async fn resend(
    State(st): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Draft>> {
    let j = load(&st, &id).await?;
    let Some(src) = j.source.clone().filter(|_| !j.documents_deleted) else {
        return Err(ApiError::conflict(
            "documents_deleted",
            "the documents of this job were deleted",
        ));
    };
    for it in &src.items {
        if compose::get_upload(&st, &it.upload_id).await?.is_none() {
            return Err(ApiError::conflict(
                "documents_deleted",
                "the documents of this job were deleted",
            ));
        }
    }
    let now = util::now_str();
    let d = Draft {
        id: util::new_id(),
        created_at: now.clone(),
        updated_at: now,
        recipients: vec![j.recipient.clone()],
        from_number_id: j.from_number_id.clone(),
        subject: j.subject.clone(),
        cover: src.cover,
        items: src.items,
        options: src.options,
        schedule_at: None,
    };
    super::docs::save_draft(&st, &d, Some(&a.user.id)).await?;
    Ok(Json(d))
}

pub async fn delete(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let j = load(&st, &id).await?;
    if j.is_active() {
        return Err(ApiError::conflict(
            "conflict",
            "cancel the job before deleting it",
        ));
    }
    st.db
        .execute("DELETE FROM jobs WHERE id = ?", crate::params![id.clone()])
        .await?;
    let _ = tokio::fs::remove_dir_all(st.job_dir(&id)).await;
    st.events.send("job_deleted", json!({"id": id}));
    Ok(no_content())
}

fn file_stem(j: &Job) -> String {
    let date = j.created_at.get(..10).unwrap_or("fax").to_string();
    crate::templates::sanitize_component(&format!(
        "Fax_{}_{}",
        date,
        crate::phone::normalize(&j.recipient.number)
    ))
}

pub async fn pdf(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    q: Q,
) -> ApiResult<Response> {
    let j = load(&st, &id).await?;
    let pages = jobs::job_pages(&st, &j).await?;
    let title = if j.subject.is_empty() {
        format!("Fax {}", j.recipient.number)
    } else {
        j.subject.clone()
    };
    let pdf = compose::to_pdf(&st, pages, title).await?;
    Ok(file_response(
        "application/pdf",
        pdf,
        Some(&format!("{}.pdf", file_stem(&j))),
        super::q_bool(&q, "download").unwrap_or(false),
    ))
}

pub async fn preview(
    State(st): State<AppState>,
    _a: Auth,
    Path((id, i)): Path<(String, usize)>,
    q: Q,
) -> ApiResult<Response> {
    let j = load(&st, &id).await?;
    let mut pages = jobs::job_pages(&st, &j).await?;
    if i >= pages.len() {
        return Err(ApiError::not_found("page"));
    }
    let w = q_str(&q, "w").and_then(|w| w.parse().ok()).unwrap_or(300);
    let key = format!(
        "job:{id}:{i}:{}",
        j.attempts
            .last()
            .map(|a| a.started_at.clone())
            .unwrap_or_default()
    );
    Ok(png_response(
        compose::preview(&st, &key, pages.swap_remove(i), w).await?,
    ))
}

pub async fn report(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    q: Q,
) -> ApiResult<Response> {
    let j = load(&st, &id).await?;
    let pdf = jobs::report_pdf(&st, &j).await?;
    Ok(file_response(
        "application/pdf",
        pdf,
        Some(&format!("{}_report.pdf", file_stem(&j))),
        super::q_bool(&q, "download").unwrap_or(false),
    ))
}
