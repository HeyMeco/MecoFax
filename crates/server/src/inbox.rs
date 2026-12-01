//! Received faxes: storing, persistence, contact lookup, live events.

use mecofax_engine::{EngineEvent, ReceivedFax};
use serde_json::{Value, json};

use crate::compose;
use crate::models::{Contact, ContactRef, Failure, Fax, JournalEntry, Progress};
use crate::settings::Settings;
use crate::state::{AppState, match_number};
use crate::{forwarding, jobs, mail, params, phone, util};

pub fn smtp_config(s: &Settings) -> mail::SmtpConfig {
    mail::SmtpConfig {
        host: s.smtp.host.clone(),
        port: s.smtp.port,
        security: match s.smtp.security.as_str() {
            "tls" => mail::SmtpSecurity::Tls,
            "none" => mail::SmtpSecurity::None,
            _ => mail::SmtpSecurity::StartTls,
        },
        username: s.smtp.username.clone(),
        password: s.smtp.password.clone(),
        from: s.smtp.from.clone(),
    }
}

pub async fn save_fax(st: &AppState, f: &Fax) -> anyhow::Result<()> {
    let f = f.clone();
    let data = serde_json::to_string(&f)?;
    st.db
        .call(move |c| {
            c.transaction(|c| {
                c.execute("DELETE FROM faxes WHERE id = ?", params![f.id.clone()])?;
                c.execute(
                    "INSERT INTO faxes (id, received_at, caller, caller_name, remote_id, note, number_id, is_read, archived, starred, data) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                    params![
                        f.id.clone(),
                        f.received_at.clone(),
                        format!("{} {}", f.caller_number, phone::normalize(&f.caller_number)),
                        format!("{} {}", f.caller_name.clone().unwrap_or_default(), f.contact.as_ref().map(|c| c.name.clone()).unwrap_or_default()).to_lowercase(),
                        f.remote_id.clone().unwrap_or_default().to_lowercase(),
                        f.note.to_lowercase(),
                        f.number_id.clone(),
                        f.read,
                        f.archived,
                        f.starred,
                        data
                    ],
                )?;
                Ok(())
            })
        })
        .await
}

pub async fn load_fax(st: &AppState, id: &str) -> anyhow::Result<Option<Fax>> {
    match st
        .db
        .query_one("SELECT data FROM faxes WHERE id = ?", params![id])
        .await?
    {
        Some(r) => Ok(Some(r.json(0)?)),
        None => Ok(None),
    }
}

pub async fn delete_fax(st: &AppState, id: &str) -> anyhow::Result<bool> {
    let n = st
        .db
        .execute("DELETE FROM faxes WHERE id = ?", params![id])
        .await?;
    let _ = tokio::fs::remove_dir_all(st.fax_dir(id)).await;
    Ok(n > 0)
}

pub async fn all_contacts(st: &AppState) -> anyhow::Result<Vec<Contact>> {
    let rows = st.db.query("SELECT data FROM contacts", vec![]).await?;
    Ok(rows.iter().filter_map(|r| r.json(0).ok()).collect())
}

pub async fn lookup_contact(st: &AppState, number: &str) -> anyhow::Result<Option<Contact>> {
    if phone::is_anonymous(number) {
        return Ok(None);
    }
    let contacts = all_contacts(st).await?;
    // Exact normalized match first, then suffix match.
    let n = phone::normalize(number);
    let exact = contacts.iter().find(|c| {
        c.fax_numbers
            .iter()
            .any(|f| phone::normalize(&f.number) == n)
            || phone::normalize(&c.phone) == n
    });
    if let Some(c) = exact {
        return Ok(Some(c.clone()));
    }
    Ok(contacts.into_iter().find(|c| {
        c.fax_numbers
            .iter()
            .any(|f| phone::numbers_match(&f.number, number))
            || phone::numbers_match(&c.phone, number)
    }))
}

pub fn emit_fax(st: &AppState, name: &'static str, f: &Fax) {
    st.events
        .send(name, serde_json::to_value(f).unwrap_or_default());
}

pub async fn handle_event(st: &AppState, ev: EngineEvent) {
    match ev {
        EngineEvent::ReceiveStarted {
            call_id,
            account_id,
            called_number,
            caller_number,
            caller_name,
        } => {
            let v = json!({
                "call_id": call_id, "account_id": account_id, "caller_number": caller_number,
                "caller_name": caller_name, "called_number": called_number,
                "progress": {"phase": "connected"},
                "started_at": util::now_str(),
            });
            st.receiving.lock().unwrap().insert(call_id, v.clone());
            st.events.send("fax_receiving", v);
        }
        EngineEvent::ReceiveProgress {
            call_id,
            phase,
            info,
        } => {
            let p = Progress::from_phase(&phase, &info);
            let v = {
                let mut g = st.receiving.lock().unwrap();
                let e = g
                    .entry(call_id.clone())
                    .or_insert_with(|| json!({"call_id": call_id}));
                e["progress"] = serde_json::to_value(&p).unwrap_or_default();
                e.clone()
            };
            st.events.send("fax_receiving", v);
        }
        EngineEvent::FaxReceived(rf) => {
            // The entry stays until the fax is stored, so the heartbeat keeps it alive.
            let call_id = rf.call_id.clone();
            let stored = store_received(st, *rf).await;
            st.receiving.lock().unwrap().remove(&call_id);
            match stored {
                Ok(f) => {
                    let st2 = st.clone();
                    tokio::spawn(async move { forwarding::run_rules_for_fax(&st2, &f.id).await });
                }
                Err(e) => tracing::error!("storing received fax failed: {e:#}"),
            }
        }
        // Send/registration events are handled in `jobs`.
        _ => {}
    }
}

pub async fn store_received(st: &AppState, rf: ReceivedFax) -> anyhow::Result<Fax> {
    let id = util::new_id();
    let dir = st.fax_dir(&id);
    tokio::fs::create_dir_all(&dir).await?;
    if !rf.pages.is_empty() {
        compose::write_pages(dir.join("pages.mfxb"), rf.pages.clone()).await?;
        match compose::to_tiff(st, rf.pages.clone()).await {
            Ok(tiff) => tokio::fs::write(dir.join("fax.tiff"), tiff).await?,
            Err(e) => tracing::warn!("TIFF generation failed: {e}"),
        }
    }
    let accounts = st.accounts().await?;
    let number = accounts
        .iter()
        .find(|a| a.id == rf.account_id)
        .and_then(|a| match_number(a, &rf.called_number))
        .cloned();
    let contact = lookup_contact(st, &rf.caller_number).await?;
    let status = match (&rf.failure, rf.pages.len()) {
        (None, n) if n > 0 => "ok",
        (_, 0) => "failed",
        _ => "partial",
    };
    let failure = rf.failure.as_ref().map(|f| {
        let (code, _, d) = jobs::classify(f);
        Failure {
            code: d.fax_error.clone().unwrap_or_else(|| code.to_string()),
            message: d.message.clone().unwrap_or_else(|| code.replace('_', " ")),
        }
    });
    let fax = Fax {
        id: id.clone(),
        received_at: util::now_str(),
        account_id: rf.account_id.clone(),
        number_id: number.as_ref().map(|n| n.id.clone()),
        called_number: rf.called_number.clone(),
        caller_number: rf.caller_number.clone(),
        caller_name: rf.caller_name.clone().filter(|n| !n.is_empty()),
        contact: contact.as_ref().map(|c| ContactRef {
            id: c.id.clone(),
            name: c.name.clone(),
            company: c.company.clone(),
        }),
        remote_id: rf.info.remote_id.clone().filter(|r| !r.trim().is_empty()),
        pages: rf.pages.len() as u32,
        status: status.into(),
        failure,
        info: (&rf.info).into(),
        duration_secs: rf.duration_secs,
        read: false,
        archived: false,
        starred: false,
        label: number
            .as_ref()
            .and_then(|n| n.inbox_label.clone())
            .filter(|l| !l.is_empty()),
        note: String::new(),
        forwarding: vec![],
    };
    save_fax(st, &fax).await?;
    tracing::info!(
        fax = id,
        caller = fax.caller_number,
        pages = fax.pages,
        status,
        "fax received"
    );
    st.journal(JournalEntry {
        id: util::new_id(),
        at: fax.received_at.clone(),
        direction: "in".into(),
        number: fax.caller_number.clone(),
        name: fax
            .contact
            .as_ref()
            .map(|c| c.name.clone())
            .or(fax.caller_name.clone()),
        contact_id: fax.contact.as_ref().map(|c| c.id.clone()),
        local_number: Some(fax.called_number.clone()),
        pages: fax.pages,
        duration_secs: fax.duration_secs,
        result: if status == "ok" {
            "ok".into()
        } else if status == "partial" {
            "partial".into()
        } else {
            "failed".into()
        },
        detail: fax.failure.as_ref().map(|f| f.code.clone()),
        info: fax.info.summary(),
        job_id: None,
        fax_id: Some(id),
    })
    .await;
    // `call_id` lets the UI end exactly this live reception (two calls can come from the
    // same number at once).
    let mut ev = serde_json::to_value(&fax).unwrap_or_default();
    ev["call_id"] = json!(rf.call_id);
    st.events.send("fax_received", ev);
    st.emit_counts().await;
    Ok(fax)
}

/// While a fax is being received, the engine reports progress only at a few points (remote
/// ID, negotiation, page start), and a page can take minutes. Re-announce every active
/// reception regularly so the UI does not take it for stale and drop it mid-transfer;
/// this also restores it in a freshly loaded page. Entries older than an hour are dropped
/// (a reception that ended without a result).
pub fn spawn_receiving_heartbeat(st: AppState) {
    const EVERY: std::time::Duration = std::time::Duration::from_secs(15);
    const MAX_AGE_SECS: i64 = 3600;
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = st.shutdown.cancelled() => break,
                _ = tick.tick() => {}
            }
            let now = util::now();
            let active: Vec<Value> = {
                let mut g = st.receiving.lock().unwrap();
                g.retain(|_, v| {
                    v["started_at"]
                        .as_str()
                        .and_then(util::parse_ts)
                        .is_none_or(|t| now.as_second() - t.as_second() < MAX_AGE_SECS)
                });
                g.values().cloned().collect()
            };
            for v in active {
                st.events.send("fax_receiving", v);
            }
        }
    });
}

/// Pages of a received fax.
pub async fn fax_pages(st: &AppState, id: &str) -> anyhow::Result<Vec<crate::render::Bitmap>> {
    let p = st.fax_dir(id).join("pages.mfxb");
    if !p.exists() {
        return Ok(vec![]);
    }
    compose::read_pages(p).await
}

/// PDF of a received fax (cached).
pub async fn fax_pdf(st: &AppState, f: &Fax) -> anyhow::Result<Vec<u8>> {
    let path = st.fax_dir(&f.id).join("fax.pdf");
    if let Ok(b) = tokio::fs::read(&path).await {
        return Ok(b);
    }
    let pages = fax_pages(st, &f.id).await?;
    anyhow::ensure!(!pages.is_empty(), "fax has no pages");
    let title = format!("Fax {} {}", f.caller_number, f.received_at);
    let pdf = compose::to_pdf(st, pages, title)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let _ = tokio::fs::write(&path, &pdf).await;
    Ok(pdf)
}

pub async fn fax_tiff(st: &AppState, f: &Fax) -> anyhow::Result<Vec<u8>> {
    let path = st.fax_dir(&f.id).join("fax.tiff");
    if let Ok(b) = tokio::fs::read(&path).await {
        return Ok(b);
    }
    let pages = fax_pages(st, &f.id).await?;
    anyhow::ensure!(!pages.is_empty(), "fax has no pages");
    let tiff = compose::to_tiff(st, pages)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let _ = tokio::fs::write(&path, &tiff).await;
    Ok(tiff)
}
