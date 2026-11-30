//! Periodic cleanup: orphaned uploads/drafts, retention of received faxes and sent
//! documents, preview cache, expired sessions.

use std::collections::HashSet;
use std::time::Duration;

use jiff::SignedDuration;

use crate::models::{Draft, Job};
use crate::state::AppState;
use crate::{inbox, jobs, params, util};

pub fn spawn(st: AppState) {
    tokio::spawn(async move {
        // First run shortly after start, then hourly.
        let mut delay = Duration::from_secs(30);
        loop {
            tokio::select! {
                _ = st.shutdown.cancelled() => return,
                _ = tokio::time::sleep(delay) => {}
            }
            if let Err(e) = run_once(&st).await {
                tracing::error!("maintenance: {e:#}");
            }
            delay = Duration::from_secs(3600);
        }
    });
}

pub async fn run_once(st: &AppState) -> anyhow::Result<()> {
    let s = st.settings();
    let now = util::now();
    let ago = |days: u32| util::fmt_ts(now - SignedDuration::from_hours(24 * days as i64));

    // Drafts untouched for N days.
    let cutoff = ago(st.cfg.draft_retention_days.max(1));
    let n = st
        .db
        .execute(
            "DELETE FROM drafts WHERE updated_at < ?",
            params![cutoff.clone()],
        )
        .await?;
    if n > 0 {
        tracing::info!(count = n, "removed stale drafts");
    }

    // Sent documents retention.
    if s.storage.keep_sent_documents_days > 0 {
        let cut = ago(s.storage.keep_sent_documents_days);
        let rows = st.db.query("SELECT data FROM jobs WHERE status IN ('sent', 'failed', 'cancelled') AND updated_at < ?", params![cut]).await?;
        for r in rows {
            let mut j: Job = r.json(0)?;
            if j.documents_deleted {
                continue;
            }
            let _ = tokio::fs::remove_dir_all(st.job_dir(&j.id)).await;
            j.documents_deleted = true;
            j.source = None;
            jobs::save_job(st, &j).await?;
        }
    }

    // Uploads older than the draft retention and not referenced by drafts or jobs.
    let mut referenced = HashSet::new();
    for r in st.db.query("SELECT data FROM drafts", vec![]).await? {
        if let Ok(d) = r.json::<Draft>(0) {
            referenced.extend(d.items.into_iter().map(|i| i.upload_id));
        }
    }
    for r in st.db.query("SELECT data FROM jobs", vec![]).await? {
        if let Ok(j) = r.json::<Job>(0)
            && let Some(src) = j.source
        {
            referenced.extend(src.items.into_iter().map(|i| i.upload_id));
        }
    }
    for r in st
        .db
        .query(
            "SELECT id FROM uploads WHERE created_at < ?",
            params![cutoff],
        )
        .await?
    {
        let id = r.text(0);
        if !referenced.contains(&id) {
            st.db
                .execute("DELETE FROM uploads WHERE id = ?", params![id.clone()])
                .await?;
            let _ = tokio::fs::remove_file(st.upload_path(&id)).await;
        }
    }

    // Received fax retention.
    if s.receive.retention_days > 0 {
        let cut = ago(s.receive.retention_days);
        for r in st
            .db
            .query(
                "SELECT id FROM faxes WHERE received_at < ? AND starred = 0",
                params![cut],
            )
            .await?
        {
            inbox::delete_fax(st, &r.text(0)).await?;
        }
    }

    // Expired sessions.
    st.db
        .execute(
            "DELETE FROM sessions WHERE expires_at < ?",
            params![now.as_second()],
        )
        .await?;

    // Preview/raster cache: files unused for 30 days.
    let cache = st.cache_dir();
    tokio::task::spawn_blocking(move || prune_dir(&cache, Duration::from_secs(30 * 86400))).await?;
    Ok(())
}

fn prune_dir(dir: &std::path::Path, max_age: Duration) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            prune_dir(&p, max_age);
        } else if let Ok(m) = e.metadata() {
            let old = m
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > max_age);
            if old {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}
