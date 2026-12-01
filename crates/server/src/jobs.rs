//! Outgoing fax jobs: persistence, scheduler, retries, backend events, notifications.

use std::time::Duration;

use mecofax_engine::{EngineEvent, Failure, SendRequest, SendResult};
use serde_json::{Value, json};

use crate::compose::{self, ComposeInput};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    Attempt, AttemptDetail, AttemptInfo, Draft, Job, JobSource, JournalEntry, Progress, Recipient,
};
use crate::state::AppState;
use crate::{inbox, mail, params, phone, util};

// ------------------------------------------------------------------ persistence

fn due_secs(job: &Job) -> Option<i64> {
    let t = match job.status.as_str() {
        "scheduled" => job.scheduled_at.as_deref(),
        "retry_wait" => job.next_attempt_at.as_deref(),
        _ => None,
    }?;
    util::parse_ts(t).map(|t| t.as_second())
}

pub async fn save_job(st: &AppState, job: &Job) -> anyhow::Result<()> {
    let j = job.clone();
    let data = serde_json::to_string(&j)?;
    let due = due_secs(&j);
    st.db
        .call(move |c| {
            c.transaction(|c| {
                c.execute("DELETE FROM jobs WHERE id = ?", params![j.id.clone()])?;
                c.execute(
                    "INSERT INTO jobs (id, status, created_at, updated_at, created_by, number, name, subject, due_at, data) VALUES (?,?,?,?,?,?,?,?,?,?)",
                    params![
                        j.id.clone(),
                        j.status.clone(),
                        j.created_at.clone(),
                        j.updated_at.clone(),
                        j.created_by.clone(),
                        format!("{} {}", j.recipient.number, phone::normalize(&j.recipient.number)),
                        format!("{} {}", j.recipient.name, j.recipient.company).to_lowercase(),
                        j.subject.to_lowercase(),
                        due,
                        data
                    ],
                )?;
                Ok(())
            })
        })
        .await
}

pub async fn load_job(st: &AppState, id: &str) -> anyhow::Result<Option<Job>> {
    let r = st
        .db
        .query_one("SELECT data FROM jobs WHERE id = ?", params![id])
        .await?;
    match r {
        Some(r) => Ok(Some(r.json(0)?)),
        None => Ok(None),
    }
}

/// API JSON of a job with live progress.
pub fn job_api(st: &AppState, job: &Job) -> Value {
    let mut j = job.clone();
    if j.status == "sending" {
        j.progress = st
            .jobs
            .progress
            .lock()
            .unwrap()
            .get(&j.id)
            .cloned()
            .or(j.progress);
    } else {
        j.progress = None;
    }
    // Attempts keep their protocol log in the DB; lists and live updates go without it.
    for a in &mut j.attempts {
        a.info = a.info.summary();
    }
    j.to_api()
}

pub fn emit_job(st: &AppState, job: &Job) {
    st.events.send("job", job_api(st, job));
}

// ------------------------------------------------------------------ creation

/// Create one job per recipient from a draft (renders the pages now).
pub async fn create_jobs_from_draft(
    st: &AppState,
    draft: &Draft,
    user_id: Option<String>,
) -> ApiResult<Vec<Job>> {
    // Validation.
    let mut errs: Vec<(String, &'static str)> = Vec::new();
    if draft.recipients.is_empty() {
        errs.push(("recipients".into(), "required"));
    }
    for (i, r) in draft.recipients.iter().enumerate() {
        if !phone::is_valid_destination(&r.number) {
            errs.push((format!("recipients.{i}.number"), "invalid_number"));
        }
    }
    if draft.items.is_empty() && !draft.cover.enabled {
        errs.push(("items".into(), "required"));
    }
    let schedule = match draft.schedule_at.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => match util::parse_ts(s) {
            Some(t) => Some(t),
            None => {
                errs.push(("schedule_at".into(), "invalid"));
                None
            }
        },
        None => None,
    };
    let sender = st.resolve_sender(draft.from_number_id.as_deref()).await?;
    if let Some(id) = &draft.from_number_id
        && sender
            .as_ref()
            .and_then(|(_, n)| n.as_ref())
            .is_none_or(|n| &n.id != id)
    {
        errs.push(("from_number_id".into(), "not_found"));
    }
    if !errs.is_empty() {
        let f: Vec<(&str, &str)> = errs.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        return Err(ApiError::validation(&f));
    }
    let mut jobs = Vec::new();
    for r in &draft.recipients {
        let input = ComposeInput {
            recipient: r,
            subject: &draft.subject,
            cover: &draft.cover,
            items: &draft.items,
            options: &draft.options,
            sender: sender.as_ref(),
        };
        let composed = compose::compose(st, &input).await?;
        if composed.pages.is_empty() {
            return Err(ApiError::validation(&[("items", "required")]));
        }
        let id = util::new_id();
        compose::write_pages(st.job_dir(&id).join("pages.mfxb"), composed.pages.clone()).await?;
        let now = util::now_str();
        let scheduled = schedule.filter(|t| *t > util::now());
        let job = Job {
            id,
            created_at: now.clone(),
            updated_at: now,
            created_by: user_id.clone(),
            recipient: Recipient {
                number: r.number.trim().to_string(),
                ..r.clone()
            },
            from_number_id: sender
                .as_ref()
                .and_then(|(_, n)| n.as_ref().map(|n| n.id.clone())),
            subject: draft.subject.clone(),
            pages: composed.pages.len() as u32,
            status: if scheduled.is_some() {
                "scheduled".into()
            } else {
                "queued".into()
            },
            scheduled_at: scheduled.map(util::fmt_ts),
            next_attempt_at: None,
            attempts: vec![],
            progress: None,
            pages_sent: 0,
            completed_at: None,
            source: Some(JobSource {
                items: draft.items.clone(),
                options: draft.options.clone(),
                cover: draft.cover.clone(),
            }),
            documents_deleted: false,
            retry_base: 0,
        };
        save_job(st, &job).await?;
        if let Some(cid) = &r.contact_id {
            touch_contact(st, cid).await;
        }
        emit_job(st, &job);
        jobs.push(job);
    }
    st.jobs.wake.notify_one();
    st.emit_counts().await;
    Ok(jobs)
}

async fn touch_contact(st: &AppState, id: &str) {
    if let Ok(Some(r)) = st
        .db
        .query_one("SELECT data FROM contacts WHERE id = ?", params![id])
        .await
        && let Ok(mut c) = r.json::<crate::models::Contact>(0)
    {
        c.last_used_at = Some(util::now_str());
        if let Ok(data) = serde_json::to_string(&c) {
            let _ = st
                .db
                .execute(
                    "UPDATE contacts SET data = ? WHERE id = ?",
                    params![data, id],
                )
                .await;
        }
    }
}

// ------------------------------------------------------------------ scheduler

pub fn spawn_scheduler(st: AppState) {
    tokio::spawn(async move {
        loop {
            if let Err(e) = tick(&st).await {
                tracing::error!("scheduler: {e:#}");
            }
            tokio::select! {
                _ = st.shutdown.cancelled() => return,
                _ = st.jobs.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    });
}

async fn tick(st: &AppState) -> anyhow::Result<()> {
    if st.shutdown.is_cancelled() {
        return Ok(());
    }
    let _g = st.jobs.lock.lock().await;
    let now = util::now().as_second();
    let due = st
        .db
        .query(
            "SELECT data FROM jobs WHERE status IN ('scheduled', 'retry_wait') AND due_at <= ?",
            params![now],
        )
        .await?;
    for r in due {
        let mut job: Job = r.json(0)?;
        job.status = "queued".into();
        job.updated_at = util::now_str();
        save_job(st, &job).await?;
        emit_job(st, &job);
    }
    let max = st.settings().fax.max_concurrent_sends.max(1) as usize;
    let running = st.jobs.running.lock().unwrap().len();
    if running >= max {
        return Ok(());
    }
    let rows = st
        .db
        .query_dyn(
            format!(
                "SELECT data FROM jobs WHERE status = 'queued' ORDER BY created_at, id LIMIT {}",
                max - running
            ),
            vec![],
        )
        .await?;
    let status = st.backend().status();
    for r in rows {
        let job: Job = r.json(0)?;
        // Wait while the sending account is still registering (e.g. right after start).
        if let Some((acc, _)) = st.resolve_sender(job.from_number_id.as_deref()).await?
            && status.iter().any(|s| {
                s.account_id == acc.id
                    && matches!(
                        s.registration,
                        mecofax_engine::RegistrationState::Registering
                    )
            })
        {
            continue;
        }
        start_attempt(st, job).await?;
    }
    Ok(())
}

async fn start_attempt(st: &AppState, mut job: Job) -> anyhow::Result<()> {
    let now = util::now();
    job.attempts.push(Attempt {
        number: job.attempts.len() as u32 + 1,
        started_at: util::fmt_ts(now),
        ended_at: None,
        result: None,
        detail: AttemptDetail::default(),
        info: AttemptInfo::default(),
        pages_sent: 0,
        duration_secs: 0,
    });
    job.status = "sending".into();
    job.next_attempt_at = None;
    job.updated_at = util::fmt_ts(now);
    let progress = Progress {
        phase: "dialing".into(),
        page: None,
        total_pages: Some(job.pages),
        info: Default::default(),
    };
    job.progress = Some(progress.clone());
    let sender = st.resolve_sender(job.from_number_id.as_deref()).await?;
    let pages = compose::read_pages(st.job_dir(&job.id).join("pages.mfxb")).await;
    st.jobs.running.lock().unwrap().insert(job.id.clone());
    st.jobs
        .progress
        .lock()
        .unwrap()
        .insert(job.id.clone(), progress);
    save_job(st, &job).await?;
    emit_job(st, &job);
    st.emit_counts().await;

    let fail_now = |msg: &str, failure: Failure| {
        SendResult {
            success: false,
            pages_sent: 0,
            info: Default::default(),
            failure: Some(failure),
            duration_secs: 0,
        }
        .with_message(msg)
    };
    let Some((account, number)) = sender else {
        let (r, m) = fail_now("no SIP account configured", Failure::NotRegistered);
        spawn_finish(st, &job.id, r, m);
        return Ok(());
    };
    let pages = match pages {
        Ok(p) => p,
        Err(e) => {
            let (r, m) = fail_now(
                &format!("documents missing: {e:#}"),
                Failure::Network {
                    message: "documents missing".into(),
                },
            );
            spawn_finish(st, &job.id, r, m);
            return Ok(());
        }
    };
    let s = st.settings();
    let opts = job.source.as_ref().map(|s| s.options.clone());
    let header = opts.as_ref().and_then(|o| o.header);
    let ctx = compose::header_ctx(
        &s,
        &job.recipient,
        &job.subject,
        Some(&(account.clone(), number.clone())),
        now,
    );
    let pages = compose::apply_headers(&st.renderer, &s, header, ctx, pages)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let options = st.fax_options(
        number.as_ref().and_then(|n| n.station_id.as_deref()),
        opts.as_ref().and_then(|o| o.ecm),
        opts.as_ref().and_then(|o| o.max_speed.as_deref()),
    );
    tracing::info!(
        job = job.id,
        to = job.recipient.number,
        account = account.id,
        "sending fax"
    );
    st.backend().send(SendRequest {
        job_id: job.id.clone(),
        account_id: account.id.clone(),
        from_number: number.map(|n| n.number),
        destination: phone::normalize(&job.recipient.number),
        pages,
        options,
        ring_timeout: Duration::from_secs(s.fax.ring_timeout_seconds as u64),
    });
    Ok(())
}

/// Finish later (the scheduler holds the job lock while starting attempts).
fn spawn_finish(st: &AppState, job_id: &str, r: SendResult, m: String) {
    let st = st.clone();
    let id = job_id.to_string();
    tokio::spawn(async move {
        if let Err(e) = finish(&st, &id, r, Some(m)).await {
            tracing::error!("finishing job {id}: {e:#}");
        }
    });
}

trait WithMessage {
    fn with_message(self, m: &str) -> (SendResult, String);
}
impl WithMessage for SendResult {
    fn with_message(self, m: &str) -> (SendResult, String) {
        (self, m.to_string())
    }
}

/// Attempt result string, retry category and detail for a failure.
pub fn classify(f: &Failure) -> (&'static str, Option<&'static str>, AttemptDetail) {
    let mut d = AttemptDetail::default();
    let (result, cat) = match f {
        Failure::Busy => ("busy", Some("busy")),
        Failure::NoAnswer => ("no_answer", Some("no_answer")),
        Failure::Rejected { code, reason } => {
            d.sip_code = Some(*code);
            d.message = Some(reason.clone());
            let cat = match code {
                486 | 600 => Some("busy"),
                480 | 408 => Some("no_answer"),
                _ if !f.retryable() => None,
                500..=599 => Some("network"),
                _ => None,
            };
            ("rejected", cat)
        }
        Failure::NotRegistered => ("not_registered", Some("network")),
        Failure::Network { message } => {
            d.message = Some(message.clone());
            ("network", Some("network"))
        }
        Failure::Fax { error } => {
            let code = match serde_json::to_value(error) {
                Ok(Value::String(s)) => s,
                Ok(Value::Object(m)) => m
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| "protocol".into()),
                _ => "protocol".into(),
            };
            d.fax_error = Some(code);
            d.message = Some(error.to_string());
            ("fax_error", Some("fax_error"))
        }
        Failure::HungUp => ("hung_up", Some("fax_error")),
        Failure::Cancelled => ("cancelled", None),
    };
    (result, cat, d)
}

/// Finish the running attempt of a job.
async fn finish(
    st: &AppState,
    job_id: &str,
    result: SendResult,
    message: Option<String>,
) -> anyhow::Result<()> {
    let _g = st.jobs.lock.lock().await;
    st.jobs.running.lock().unwrap().remove(job_id);
    st.jobs.progress.lock().unwrap().remove(job_id);
    let cancel_requested = st.jobs.cancel_requested.lock().unwrap().remove(job_id);
    let Some(mut job) = load_job(st, job_id).await? else {
        return Ok(());
    };
    let now = util::now();
    let s = st.settings();
    let (res, cat, mut detail) = match &result.failure {
        None if result.success => ("success", None, AttemptDetail::default()),
        None => ("fax_error", Some("fax_error"), AttemptDetail::default()),
        Some(f) => classify(f),
    };
    if message.is_some() {
        detail.message = message;
    }
    let shutting_down = st.shutdown.is_cancelled() && res == "cancelled" && !cancel_requested;
    if shutting_down {
        detail.message = Some("server shutdown".into());
    }
    if let Some(a) = job.attempts.last_mut() {
        a.ended_at = Some(util::fmt_ts(now));
        a.result = Some(res.into());
        a.detail = detail.clone();
        a.info = (&result.info).into();
        a.pages_sent = result.pages_sent;
        a.duration_secs = result.duration_secs;
    }
    job.pages_sent = job.pages_sent.max(result.pages_sent);
    job.progress = None;
    job.updated_at = util::fmt_ts(now);
    let attempts_since = job.attempts.len() as u32 - job.retry_base;
    if shutting_down {
        job.status = "queued".into();
    } else if cancel_requested || job.status == "cancelled" {
        job.status = "cancelled".into();
        job.completed_at.get_or_insert_with(|| util::fmt_ts(now));
    } else if res == "success" {
        job.status = "sent".into();
        job.completed_at = Some(util::fmt_ts(now));
    } else if cat.is_some_and(|c| s.fax.retry_on.iter().any(|r| r == c))
        && attempts_since <= s.fax.retries
    {
        job.status = "retry_wait".into();
        let next = now + jiff::SignedDuration::from_secs(s.fax.retry_interval_minutes as i64 * 60);
        job.next_attempt_at = Some(util::fmt_ts(next));
    } else {
        job.status = "failed".into();
        job.completed_at = Some(util::fmt_ts(now));
    }
    save_job(st, &job).await?;
    tracing::info!(
        job = job.id,
        result = res,
        status = job.status,
        "send attempt finished"
    );
    let sender = st
        .resolve_sender(job.from_number_id.as_deref())
        .await
        .ok()
        .flatten();
    st.journal(JournalEntry {
        id: util::new_id(),
        at: util::fmt_ts(now),
        direction: "out".into(),
        number: job.recipient.number.clone(),
        name: Some(job.recipient.name.clone()).filter(|n| !n.is_empty()),
        contact_id: job.recipient.contact_id.clone(),
        local_number: sender.and_then(|(_, n)| n.map(|n| n.number)),
        pages: result.pages_sent,
        duration_secs: result.duration_secs,
        result: if res == "success" {
            "ok".into()
        } else {
            "failed".into()
        },
        detail: Some(res.to_string()),
        info: AttemptInfo::from(&result.info).summary(),
        job_id: Some(job.id.clone()),
        fax_id: None,
    })
    .await;
    emit_job(st, &job);
    drop(_g);
    st.emit_counts().await;
    st.jobs.wake.notify_one();
    if matches!(job.status.as_str(), "sent" | "failed") {
        let st2 = st.clone();
        let job2 = job.clone();
        tokio::spawn(async move { notify_result(&st2, &job2).await });
    }
    Ok(())
}

async fn notify_result(st: &AppState, job: &Job) {
    let s = st.settings();
    let to = if job.status == "sent" {
        &s.notifications.email_on_send_success
    } else {
        &s.notifications.email_on_send_failure
    };
    if to.is_empty() || s.smtp.host.is_empty() {
        return;
    }
    let de = s.general.language != "en";
    let who = if job.recipient.name.is_empty() {
        job.recipient.number.clone()
    } else {
        format!("{} ({})", job.recipient.name, job.recipient.number)
    };
    let last = job
        .attempts
        .last()
        .and_then(|a| a.result.clone())
        .unwrap_or_default();
    let (subject, text) = match (job.status.as_str(), de) {
        ("sent", true) => (
            format!("Fax an {who} gesendet"),
            format!(
                "Das Fax an {who} wurde erfolgreich gesendet ({} Seiten).",
                job.pages_sent
            ),
        ),
        ("sent", false) => (
            format!("Fax to {who} sent"),
            format!(
                "The fax to {who} was sent successfully ({} pages).",
                job.pages_sent
            ),
        ),
        (_, true) => (
            format!("Fax an {who} fehlgeschlagen"),
            format!(
                "Das Fax an {who} konnte nicht gesendet werden ({last}, {} Versuche).",
                job.attempts.len()
            ),
        ),
        (_, false) => (
            format!("Fax to {who} failed"),
            format!(
                "The fax to {who} could not be sent ({last}, {} attempts).",
                job.attempts.len()
            ),
        ),
    };
    let subject = if job.subject.is_empty() {
        subject
    } else {
        format!("{subject}: {}", job.subject)
    };
    let mut attachments = vec![];
    if let Ok(pdf) = report_pdf(st, job).await {
        attachments.push(mail::Attachment {
            filename: "report.pdf".into(),
            content_type: "application/pdf".into(),
            data: pdf,
        });
    }
    let m = mail::OutgoingMail {
        to: vec![to.clone()],
        subject,
        text,
        html: None,
        inline_png: None,
        attachments,
    };
    if let Err(e) = mail::send_mail(&inbox::smtp_config(&s), m).await {
        tracing::warn!("notification email failed: {e}");
    }
}

/// Route a backend event.
pub async fn handle_event(st: &AppState, ev: EngineEvent) {
    match ev {
        EngineEvent::RegistrationChanged(list) => {
            st.events.send(
                "registration",
                serde_json::to_value(crate::api::account_statuses(st, &list).await)
                    .unwrap_or(json!([])),
            );
        }
        EngineEvent::SendProgress {
            job_id,
            phase,
            info,
        } => {
            let p = Progress::from_phase(&phase, &info);
            if job_id.starts_with("testcall-") {
                if (matches!(p.phase.as_str(), "negotiating" | "transferring")
                    && info.remote_id.is_some()
                    || p.phase == "transferring")
                    && let Some(tx) = st.test_calls.lock().unwrap().remove(&job_id)
                {
                    let _ = tx.send((
                        true,
                        format!(
                            "fax machine answered ({})",
                            info.remote_id.clone().unwrap_or_default()
                        ),
                        json!(AttemptInfo::from(&info).summary()),
                    ));
                    st.backend().cancel(&job_id);
                }
                return;
            }
            let changed = {
                let mut g = st.jobs.progress.lock().unwrap();
                let prev = g.insert(job_id.clone(), p.clone());
                prev.is_none_or(|o| o.phase != p.phase || o.page != p.page)
            };
            st.events
                .send("job_progress", json!({"job_id": job_id, "progress": p}));
            if changed && let Ok(Some(job)) = load_job(st, &job_id).await {
                emit_job(st, &job);
            }
        }
        EngineEvent::SendFinished { job_id, result } => {
            if job_id.starts_with("testcall-") {
                if let Some(tx) = st.test_calls.lock().unwrap().remove(&job_id) {
                    let msg = match &result.failure {
                        None => "fax machine answered".to_string(),
                        Some(f) => format!("{:?}", classify(f).0),
                    };
                    let _ = tx.send((
                        result.success,
                        msg.trim_matches('"').to_string(),
                        json!(AttemptInfo::from(&result.info).summary()),
                    ));
                }
                return;
            }
            if let Err(e) = finish(st, &job_id, result, None).await {
                tracing::error!("finishing job {job_id}: {e:#}");
            }
        }
        other => inbox::handle_event(st, other).await,
    }
}

/// After a restart: jobs that were sending are requeued (their attempt is closed).
pub async fn recover(st: &AppState) -> anyhow::Result<()> {
    let rows = st
        .db
        .query("SELECT data FROM jobs WHERE status = 'sending'", vec![])
        .await?;
    for r in rows {
        let mut job: Job = r.json(0)?;
        if let Some(a) = job.attempts.last_mut()
            && a.ended_at.is_none()
        {
            a.ended_at = Some(util::now_str());
            a.result = Some("hung_up".into());
            a.detail.message = Some("interrupted by server restart".into());
        }
        job.status = "queued".into();
        job.progress = None;
        job.updated_at = util::now_str();
        save_job(st, &job).await?;
        tracing::info!(job = job.id, "requeued job interrupted by restart");
    }
    Ok(())
}

/// Graceful shutdown: cancel running sends (they are requeued when the backend reports).
pub async fn shutdown(st: &AppState) {
    let running: Vec<String> = st.jobs.running.lock().unwrap().iter().cloned().collect();
    for id in &running {
        st.backend().cancel(id);
    }
    for _ in 0..40 {
        if st.jobs.running.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Anything still marked running is requeued on the next start (recover()).
}

// ------------------------------------------------------------------ actions

pub async fn cancel(st: &AppState, id: &str) -> ApiResult<Job> {
    let _g = st.jobs.lock.lock().await;
    let mut job = load_job(st, id)
        .await?
        .ok_or_else(|| ApiError::not_found("job"))?;
    match job.status.as_str() {
        "scheduled" | "queued" | "retry_wait" => {
            job.status = "cancelled".into();
            job.next_attempt_at = None;
            job.completed_at = Some(util::now_str());
        }
        "sending" => {
            st.jobs
                .cancel_requested
                .lock()
                .unwrap()
                .insert(id.to_string());
            st.backend().cancel(id);
            job.status = "cancelled".into();
            job.completed_at = Some(util::now_str());
        }
        _ => {
            return Err(ApiError::conflict(
                "conflict",
                format!("job is {}", job.status),
            ));
        }
    }
    job.updated_at = util::now_str();
    save_job(st, &job).await?;
    emit_job(st, &job);
    drop(_g);
    st.emit_counts().await;
    Ok(job)
}

pub async fn retry(st: &AppState, id: &str) -> ApiResult<Job> {
    let _g = st.jobs.lock.lock().await;
    let mut job = load_job(st, id)
        .await?
        .ok_or_else(|| ApiError::not_found("job"))?;
    if !matches!(job.status.as_str(), "failed" | "cancelled")
        || st.jobs.running.lock().unwrap().contains(id)
    {
        return Err(ApiError::conflict(
            "conflict",
            format!("job is {}", job.status),
        ));
    }
    if job.documents_deleted {
        return Err(ApiError::conflict(
            "documents_deleted",
            "the documents of this job were deleted",
        ));
    }
    job.status = "queued".into();
    job.completed_at = None;
    job.next_attempt_at = None;
    job.scheduled_at = None;
    job.retry_base = job.attempts.len() as u32;
    job.updated_at = util::now_str();
    save_job(st, &job).await?;
    emit_job(st, &job);
    drop(_g);
    st.jobs.wake.notify_one();
    st.emit_counts().await;
    Ok(job)
}

/// Final pages of a job as sent (headers drawn with the last attempt's time).
pub async fn job_pages(st: &AppState, job: &Job) -> ApiResult<Vec<crate::render::Bitmap>> {
    if job.documents_deleted {
        return Err(ApiError::new(
            axum::http::StatusCode::GONE,
            "documents_deleted",
            "the documents of this job were deleted",
        ));
    }
    let pages = compose::read_pages(st.job_dir(&job.id).join("pages.mfxb"))
        .await
        .map_err(|_| ApiError::not_found("job documents"))?;
    let s = st.settings();
    let at = job
        .attempts
        .last()
        .and_then(|a| util::parse_ts(&a.started_at))
        .unwrap_or_else(util::now);
    let sender = st.resolve_sender(job.from_number_id.as_deref()).await?;
    let header = job.source.as_ref().and_then(|s| s.options.header);
    let ctx = compose::header_ctx(&s, &job.recipient, &job.subject, sender.as_ref(), at);
    compose::apply_headers(&st.renderer, &s, header, ctx, pages).await
}

/// Human-readable, translated label for an attempt result code (transmission report).
fn result_label(code: &str, lang: &str) -> String {
    let de = lang != "en";
    let (d, e) = match code {
        "success" => ("Erfolgreich gesendet", "Sent successfully"),
        "busy" => ("Besetzt", "Busy"),
        "no_answer" => ("Keine Antwort", "No answer"),
        "rejected" => ("Abgewiesen", "Rejected"),
        "not_registered" => ("Leitung nicht angemeldet", "Line not registered"),
        "network" => ("Netzwerkfehler", "Network error"),
        "fax_error" => ("Faxübertragung fehlgeschlagen", "Fax transmission failed"),
        "hung_up" => ("Verbindung abgebrochen", "Call dropped"),
        "cancelled" => ("Abgebrochen", "Cancelled"),
        "pending" => ("Läuft", "In progress"),
        other => return other.to_string(),
    };
    if de { d } else { e }.to_string()
}

pub async fn report_pdf(st: &AppState, job: &Job) -> ApiResult<Vec<u8>> {
    let s = st.settings();
    let tz = s.general.time_zone.clone();
    let fmt = |t: &str| {
        util::parse_ts(t)
            .map(|t| crate::templates::format_date(t, &tz, "dd.MM.yyyy HH:mm:ss"))
            .unwrap_or_default()
    };
    let first = job_pages(st, job).await.ok().and_then(|mut p| {
        if p.is_empty() {
            None
        } else {
            Some(p.swap_remove(0))
        }
    });
    let last = job.attempts.last();
    let status_ok = job.status == "sent";
    let result_text = last
        .map(|a| {
            let mut t = result_label(a.result.as_deref().unwrap_or("pending"), &s.general.language);
            if let Some(m) = &a.detail.message {
                t.push_str(&format!(" — {m}"));
            }
            t
        })
        .unwrap_or_else(|| job.status.clone());
    let data = crate::report::ReportData {
        language: s.general.language.clone(),
        station_name: s.general.station_name.clone(),
        station_id: s.general.station_id.clone(),
        job_id: job.id.clone(),
        recipient_number: job.recipient.number.clone(),
        recipient_name: job.recipient.name.clone(),
        recipient_company: job.recipient.company.clone(),
        subject: job.subject.clone(),
        status: job.status.clone(),
        status_ok,
        result_text,
        created_at: fmt(&job.created_at),
        completed_at: job.completed_at.as_deref().map(fmt),
        pages_total: job.pages,
        pages_sent: job.pages_sent,
        remote_id: job
            .attempts
            .iter()
            .rev()
            .find_map(|a| a.info.remote_id.clone()),
        attempts: job
            .attempts
            .iter()
            .map(|a| crate::report::ReportAttempt {
                number: a.number,
                started: fmt(&a.started_at),
                duration_secs: a.duration_secs,
                result: a
                    .result
                    .as_deref()
                    .map(|r| result_label(r, &s.general.language))
                    .unwrap_or_else(|| "…".into()),
                remote_id: a.info.remote_id.clone(),
                bit_rate: a.info.bit_rate,
                transport: a.info.transport.clone(),
                pages_sent: a.pages_sent,
            })
            .collect(),
        generated_at: crate::templates::format_date(util::now(), &tz, "dd.MM.yyyy HH:mm:ss"),
    };
    tokio::task::spawn_blocking(move || crate::report::render_report(&data, first.as_ref()))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))
}
