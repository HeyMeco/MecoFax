//! Journal, dashboard, system info, logs, test call, simulator trigger, live events.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::Response;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use super::{Q, date_range, file_response, paging, q_str};
use crate::auth::{Admin, Auth};
use crate::backend::SimIncoming;
use crate::db::V;
use crate::error::{ApiError, ApiResult};
use crate::models::{Job, JournalEntry};
use crate::state::AppState;
use crate::{jobs, templates, util};

async fn journal_query(
    st: &AppState,
    q: &std::collections::HashMap<String, String>,
    paged: bool,
) -> ApiResult<(Vec<JournalEntry>, i64)> {
    let mut w = vec!["1 = 1".to_string()];
    let mut p: Vec<V> = vec![];
    if let Some(d) = q_str(q, "direction") {
        if d != "in" && d != "out" {
            return Err(ApiError::validation(&[("direction", "invalid")]));
        }
        w.push("direction = ?".into());
        p.push(d.into());
    }
    match q_str(q, "result") {
        Some("ok") => w.push("result = 'ok'".into()),
        Some("failed") => w.push("result <> 'ok'".into()),
        Some(r @ ("rejected" | "blocked" | "partial")) => {
            w.push("result = ?".into());
            p.push(r.into());
        }
        Some(_) => return Err(ApiError::validation(&[("result", "invalid")])),
        None => {}
    }
    if let Some(term) = q_str(q, "q") {
        w.push("search LIKE ? ESCAPE '\\'".into());
        p.push(util::like_pattern(term).into());
    }
    let (from, to) = date_range(q)?;
    if let Some(f) = from {
        w.push("at >= ?".into());
        p.push(f.into());
    }
    if let Some(t) = to {
        w.push("at <= ?".into());
        p.push(t.into());
    }
    let wh = w.join(" AND ");
    let total = st
        .db
        .query_int_dyn(
            format!("SELECT COUNT(*) FROM journal WHERE {wh}"),
            p.clone(),
        )
        .await?;
    let sql = if paged {
        let (limit, offset) = paging(q);
        p.push(limit.into());
        p.push(offset.into());
        format!("SELECT data FROM journal WHERE {wh} ORDER BY at DESC, id LIMIT ? OFFSET ?")
    } else {
        format!("SELECT data FROM journal WHERE {wh} ORDER BY at DESC, id LIMIT 100000")
    };
    let rows = st.db.query_dyn(sql, p).await?;
    Ok((rows.iter().filter_map(|r| r.json(0).ok()).collect(), total))
}

pub async fn journal(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Json<Value>> {
    let (items, total) = journal_query(&st, &q, true).await?;
    Ok(super::list(
        items
            .into_iter()
            .map(|e| serde_json::to_value(e).unwrap_or_default())
            .collect(),
        total,
    ))
}

pub async fn journal_csv(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Response> {
    let (items, _) = journal_query(&st, &q, false).await?;
    let mut w = csv::Writer::from_writer(Vec::new());
    let _ = w.write_record([
        "at",
        "direction",
        "number",
        "name",
        "local_number",
        "pages",
        "duration_secs",
        "result",
        "detail",
        "remote_id",
        "bit_rate",
        "transport",
        "job_id",
        "fax_id",
    ]);
    for e in items {
        let _ = w.write_record([
            e.at,
            e.direction,
            e.number,
            e.name.unwrap_or_default(),
            e.local_number.unwrap_or_default(),
            e.pages.to_string(),
            e.duration_secs.to_string(),
            e.result,
            e.detail.unwrap_or_default(),
            e.info.remote_id.unwrap_or_default(),
            e.info.bit_rate.map(|b| b.to_string()).unwrap_or_default(),
            e.info.transport.unwrap_or_default(),
            e.job_id.unwrap_or_default(),
            e.fax_id.unwrap_or_default(),
        ]);
    }
    let data = w.into_inner().unwrap_or_default();
    Ok(file_response(
        "text/csv; charset=utf-8",
        data,
        Some("mecofax-journal.csv"),
        true,
    ))
}

fn local_midnight(tz: &str) -> jiff::Timestamp {
    let z = util::now().to_zoned(templates::tz(tz));
    z.date()
        .to_zoned(templates::tz(tz))
        .map(|d| d.timestamp())
        .unwrap_or_else(|_| util::now())
}

pub async fn dashboard(State(st): State<AppState>, _a: Auth) -> ApiResult<Json<Value>> {
    let s = st.settings();
    let today = util::fmt_ts(local_midnight(&s.general.time_zone));
    let counts = st.counts().await;
    let int = |sql: &'static str, p: Vec<V>| {
        let st = st.clone();
        async move { st.db.query_int_dyn(sql.into(), p).await.unwrap_or(0) }
    };
    let inbox_today = int(
        "SELECT COUNT(*) FROM faxes WHERE received_at >= ?",
        vec![today.clone().into()],
    )
    .await;
    let sent_today = int(
        "SELECT COUNT(*) FROM journal WHERE direction = 'out' AND result = 'ok' AND at >= ?",
        vec![today.clone().into()],
    )
    .await;
    let failed_today = int(
        "SELECT COUNT(*) FROM jobs WHERE status = 'failed' AND updated_at >= ?",
        vec![today.clone().into()],
    )
    .await;
    let active: Vec<Value> = st
        .db
        .query(
            "SELECT data FROM jobs WHERE status = 'sending' ORDER BY created_at",
            vec![],
        )
        .await?
        .iter()
        .filter_map(|r| r.json::<Job>(0).ok())
        .map(|j| jobs::job_api(&st, &j))
        .collect();
    let recent_faxes: Vec<Value> = st
        .db
        .query(
            "SELECT data FROM faxes ORDER BY received_at DESC LIMIT 5",
            vec![],
        )
        .await?
        .iter()
        .filter_map(|r| r.json(0).ok())
        .collect();
    let recent_jobs: Vec<Value> = st
        .db
        .query(
            "SELECT data FROM jobs ORDER BY created_at DESC LIMIT 5",
            vec![],
        )
        .await?
        .iter()
        .filter_map(|r| r.json::<Job>(0).ok())
        .map(|j| jobs::job_api(&st, &j))
        .collect();
    // 30-day stats from the journal, bucketed by local date.
    let tz = templates::tz(&s.general.time_zone);
    let start = local_midnight(&s.general.time_zone) - jiff::SignedDuration::from_hours(24 * 29);
    let rows = st
        .db
        .query(
            "SELECT data FROM journal WHERE at >= ?",
            crate::params![util::fmt_ts(start)],
        )
        .await?;
    let mut days: Vec<(String, i64, i64, i64)> = (0..30)
        .map(|i| {
            let d = (start + jiff::SignedDuration::from_hours(24 * i + 12))
                .to_zoned(tz.clone())
                .date();
            (d.to_string(), 0, 0, 0)
        })
        .collect();
    for r in rows {
        let Ok(e) = r.json::<JournalEntry>(0) else {
            continue;
        };
        let Some(ts) = util::parse_ts(&e.at) else {
            continue;
        };
        let d = ts.to_zoned(tz.clone()).date().to_string();
        if let Some(day) = days.iter_mut().find(|x| x.0 == d) {
            match (e.direction.as_str(), e.result.as_str()) {
                ("in", "ok" | "partial") => day.1 += 1,
                ("out", "ok") => day.2 += 1,
                ("out", _) => day.3 += 1,
                _ => {}
            }
        }
    }
    let regs = super::account_statuses(&st, &st.backend().status()).await;
    Ok(Json(json!({
        "unread": counts["unread"],
        "inbox_today": inbox_today,
        "sent_today": sent_today,
        "failed_today": failed_today,
        "active": active,
        "queued": counts["queued"],
        "registrations": regs,
        "recent_faxes": recent_faxes,
        "recent_jobs": recent_jobs,
        "stats_30d": days.into_iter().map(|(date, received, sent, failed)| json!({"date": date, "received": received, "sent": sent, "failed": failed})).collect::<Vec<_>>(),
    })))
}

pub async fn system(State(st): State<AppState>, _a: Auth) -> ApiResult<Json<Value>> {
    let db_path = st.data_dir().join("mecofax.db");
    let db_size = ["", "-wal"]
        .iter()
        .filter_map(|s| std::fs::metadata(format!("{}{s}", db_path.display())).ok())
        .map(|m| m.len())
        .sum::<u64>();
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_secs": st.started.elapsed().as_secs(),
        "data_dir": std::fs::canonicalize(st.data_dir()).unwrap_or_else(|_| st.data_dir().clone()).display().to_string(),
        "disk_free_bytes": util::disk_free(st.data_dir()),
        "db_size_bytes": db_size,
        "active_calls": st.backend().active_calls(),
        "config_file": st.cfg.config_file.as_ref().map(|p| p.display().to_string()),
        "simulated": st.backend().is_simulated(),
        "forward_roots": st.cfg.forward_roots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    })))
}

pub async fn logs(State(st): State<AppState>, _a: Admin, q: Q) -> Json<Value> {
    let level = crate::logs::parse_level(q_str(&q, "level").unwrap_or("info"));
    let limit = q_str(&q, "limit")
        .and_then(|l| l.parse().ok())
        .unwrap_or(500usize)
        .clamp(1, 2000);
    Json(json!(st.logs.recent(level, limit)))
}

#[derive(Deserialize)]
pub struct TestCall {
    account_id: String,
    number: String,
}

pub async fn test_call(
    State(st): State<AppState>,
    _a: Admin,
    Json(b): Json<TestCall>,
) -> ApiResult<Json<Value>> {
    let accounts = st.accounts().await?;
    let Some(acc) = accounts.iter().find(|a| a.id == b.account_id) else {
        return Err(ApiError::validation(&[("account_id", "not_found")]));
    };
    if !crate::phone::is_valid_destination(&b.number) {
        return Err(ApiError::validation(&[("number", "invalid_number")]));
    }
    let s = st.settings();
    let job_id = format!("testcall-{}", util::new_id());
    let (tx, rx) = tokio::sync::oneshot::channel();
    st.test_calls.lock().unwrap().insert(job_id.clone(), tx);
    let page = crate::render::Bitmap::new(
        crate::render::WIDTH_A4,
        crate::render::page_height(crate::render::Resolution::Standard),
        crate::render::Resolution::Standard,
    );
    let number = acc
        .numbers
        .iter()
        .find(|n| n.send)
        .map(|n| n.number.clone());
    st.backend().send(mecofax_engine::SendRequest {
        job_id: job_id.clone(),
        account_id: acc.id.clone(),
        from_number: number,
        destination: crate::phone::normalize(&b.number),
        pages: vec![page],
        options: st.fax_options(None, None, None),
        ring_timeout: Duration::from_secs(s.fax.ring_timeout_seconds as u64),
    });
    let timeout = Duration::from_secs(s.fax.ring_timeout_seconds as u64 + 60);
    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok((ok, message, info))) => {
            Ok(Json(json!({"ok": ok, "message": message, "info": info})))
        }
        _ => {
            st.test_calls.lock().unwrap().remove(&job_id);
            st.backend().cancel(&job_id);
            Ok(Json(json!({"ok": false, "message": "timeout", "info": {}})))
        }
    }
}

pub async fn simulate_incoming(
    State(st): State<AppState>,
    _a: Admin,
    body: Option<Json<SimIncoming>>,
) -> ApiResult<Json<Value>> {
    let req = body.map(|b| b.0).unwrap_or_default();
    match st.backend().simulate_incoming(req) {
        Ok(()) => Ok(Json(json!({"ok": true}))),
        Err(e) => Err(ApiError::conflict("not_simulated", e)),
    }
}

pub async fn events(
    State(st): State<AppState>,
    _a: Auth,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = st.events.subscribe();
    let counts = st.counts().await;
    let regs = super::account_statuses(&st, &st.backend().status()).await;
    let initial = vec![
        SseEvent::default().event("counts").data(counts.to_string()),
        SseEvent::default()
            .event("registration")
            .data(json!(regs).to_string()),
    ];
    let stop = st.shutdown.clone();
    let stream = futures::stream::unfold(
        (initial, rx, stop),
        |(mut initial, mut rx, stop)| async move {
            if !initial.is_empty() {
                let e = initial.remove(0);
                return Some((Ok(e), (initial, rx, stop)));
            }
            loop {
                tokio::select! {
                    _ = stop.cancelled() => return None,
                    r = rx.recv() => match r {
                        Ok(ev) => {
                            let e = SseEvent::default().event(ev.name).data(ev.data.to_string());
                            return Some((Ok(e), (initial, rx, stop)));
                        }
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => return None,
                    }
                }
            }
        },
    );
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}
