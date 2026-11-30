//! Forwarding rules for received faxes: folder, email, webhook.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::models::{Fax, ForwardAction, ForwardRule, ForwardStatus};
use crate::render::Bitmap;
use crate::state::AppState;
use crate::{compose, inbox, mail, templates, util};

/// Error with a hint whether retrying could help.
pub struct FwdError {
    pub message: String,
    pub transient: bool,
}

fn perm(m: impl Into<String>) -> FwdError {
    FwdError {
        message: m.into(),
        transient: false,
    }
}
fn trans(m: impl Into<String>) -> FwdError {
    FwdError {
        message: m.into(),
        transient: true,
    }
}

pub async fn load_rules(st: &AppState) -> anyhow::Result<Vec<ForwardRule>> {
    let rows = st
        .db
        .query(
            "SELECT data FROM forward_rules ORDER BY position, id",
            vec![],
        )
        .await?;
    Ok(rows.iter().filter_map(|r| r.json(0).ok()).collect())
}

/// Template values for a fax.
pub struct FaxCtx<'a> {
    pub fax: &'a Fax,
    pub number_label: String,
    pub tz: String,
}

impl FaxCtx<'_> {
    pub fn value(&self, name: &str, arg: Option<&str>) -> Option<String> {
        let f = self.fax;
        Some(match name {
            "date" => {
                let ts = util::parse_ts(&f.received_at).unwrap_or_else(util::now);
                templates::format_date(ts, &self.tz, arg.unwrap_or("yyyy-MM-dd_HH-mm"))
            }
            "caller" => {
                if f.caller_number.is_empty() {
                    "anonymous".into()
                } else {
                    f.caller_number.clone()
                }
            }
            "caller_name" => f.caller_name.clone().unwrap_or_default(),
            "caller_display" => f
                .contact
                .as_ref()
                .map(|c| c.name.clone())
                .filter(|n| !n.is_empty())
                .or_else(|| f.caller_name.clone().filter(|n| !n.is_empty()))
                .unwrap_or_else(|| {
                    if f.caller_number.is_empty() {
                        "anonymous".into()
                    } else {
                        f.caller_number.clone()
                    }
                }),
            "called" => f.called_number.clone(),
            "number_label" => self.number_label.clone(),
            "remote_id" => f.remote_id.clone().unwrap_or_default(),
            "pages" => f.pages.to_string(),
            "id" => f.id.clone(),
            _ => return None,
        })
    }
    pub fn render(&self, tpl: &str) -> String {
        templates::render(tpl, &|n, a| self.value(n, a))
    }
}

async fn fax_ctx<'a>(st: &AppState, fax: &'a Fax) -> FaxCtx<'a> {
    let label = match &fax.number_id {
        Some(id) => st
            .numbers()
            .await
            .ok()
            .and_then(|ns| {
                ns.into_iter()
                    .find(|(_, n)| &n.id == id)
                    .map(|(_, n)| n.label)
            })
            .unwrap_or_default(),
        None => String::new(),
    };
    FaxCtx {
        fax,
        number_label: label,
        tz: st.settings().general.time_zone,
    }
}

// ------------------------------------------------------------------ rules

fn rule_applies(rule: &ForwardRule, fax: &Fax, number_rule_ids: &[String]) -> bool {
    if !rule.enabled || (rule.only_successful && fax.status != "ok") {
        return false;
    }
    rule.applies_to == "all"
        || fax
            .number_id
            .as_ref()
            .is_some_and(|n| rule.number_ids.contains(n))
        || number_rule_ids.contains(&rule.id)
}

/// Run all applicable rules for a freshly received fax.
pub async fn run_rules_for_fax(st: &AppState, fax_id: &str) {
    let Ok(Some(mut fax)) = inbox::load_fax(st, fax_id).await else {
        return;
    };
    let rules = load_rules(st).await.unwrap_or_default();
    let number_rule_ids: Vec<String> = match &fax.number_id {
        Some(id) => st
            .numbers()
            .await
            .ok()
            .and_then(|ns| {
                ns.into_iter()
                    .find(|(_, n)| &n.id == id)
                    .map(|(_, n)| n.forward_rule_ids)
            })
            .unwrap_or_default(),
        None => vec![],
    };
    let rules: Vec<ForwardRule> = rules
        .into_iter()
        .filter(|r| rule_applies(r, &fax, &number_rule_ids))
        .collect();
    if rules.is_empty() {
        return;
    }
    fax.forwarding = rules
        .iter()
        .map(|r| ForwardStatus {
            rule_id: r.id.clone(),
            rule_name: r.name.clone(),
            status: "pending".into(),
            message: None,
            at: util::now_str(),
        })
        .collect();
    let _ = inbox::save_fax(st, &fax).await;
    inbox::emit_fax(st, "fax_updated", &fax);
    let pages = inbox::fax_pages(st, &fax.id).await.unwrap_or_default();
    let mut all_ok = true;
    let mut delete = false;
    let mut mark_read = false;
    for (i, rule) in rules.iter().enumerate() {
        let res = run_with_retries(st, rule, &fax, &pages).await;
        let status = match &res {
            Ok(m) => ForwardStatus {
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                status: "ok".into(),
                message: Some(m.clone()),
                at: util::now_str(),
            },
            Err(e) => {
                all_ok = false;
                tracing::warn!(rule = rule.name, fax = fax.id, "forwarding failed: {e}");
                ForwardStatus {
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    status: "failed".into(),
                    message: Some(e.clone()),
                    at: util::now_str(),
                }
            }
        };
        if res.is_ok() {
            delete |= rule.delete_after_forward;
            mark_read |= rule.mark_read;
        }
        // Re-load to keep user changes (read/star) made meanwhile.
        if let Ok(Some(cur)) = inbox::load_fax(st, &fax.id).await {
            fax = Fax {
                forwarding: fax.forwarding.clone(),
                ..cur
            };
        } else {
            return; // deleted meanwhile
        }
        fax.forwarding[i] = status;
        let _ = inbox::save_fax(st, &fax).await;
        inbox::emit_fax(st, "fax_updated", &fax);
    }
    if mark_read && !fax.read {
        fax.read = true;
        let _ = inbox::save_fax(st, &fax).await;
        inbox::emit_fax(st, "fax_updated", &fax);
    }
    if delete && all_ok {
        tracing::info!(fax = fax.id, "deleting fax after successful forwarding");
        let _ = inbox::delete_fax(st, &fax.id).await;
        st.events.send("fax_deleted", json!({"id": fax.id}));
    }
    st.emit_counts().await;
}

async fn run_with_retries(
    st: &AppState,
    rule: &ForwardRule,
    fax: &Fax,
    pages: &[Bitmap],
) -> Result<String, String> {
    let mut attempt = 0;
    loop {
        match execute(st, &rule.action, fax, pages).await {
            Ok(m) => return Ok(m),
            Err(e) if e.transient && attempt < st.forward_backoff.len() => {
                tracing::info!(
                    rule = rule.name,
                    "forwarding attempt failed ({}); retrying",
                    e.message
                );
                tokio::time::sleep(st.forward_backoff[attempt]).await;
                attempt += 1;
            }
            Err(e) => return Err(e.message),
        }
    }
}

/// Run a rule once (manual forward / test).
pub async fn run_rule_once(
    st: &AppState,
    rule: &ForwardRule,
    fax: &Fax,
    pages: &[Bitmap],
) -> Result<String, String> {
    execute(st, &rule.action, fax, pages)
        .await
        .map_err(|e| e.message)
}

async fn render_doc(
    st: &AppState,
    fax: &Fax,
    pages: &[Bitmap],
    kind: &str,
) -> Result<Vec<u8>, FwdError> {
    if pages.is_empty() {
        return Err(perm("fax has no pages"));
    }
    let r = match kind {
        "tiff" => compose::to_tiff(st, pages.to_vec()).await,
        _ => {
            compose::to_pdf(
                st,
                pages.to_vec(),
                format!("Fax {} {}", fax.caller_number, fax.received_at),
            )
            .await
        }
    };
    r.map_err(|e| perm(e.message))
}

async fn execute(
    st: &AppState,
    action: &ForwardAction,
    fax: &Fax,
    pages: &[Bitmap],
) -> Result<String, FwdError> {
    let ctx = fax_ctx(st, fax).await;
    match action {
        ForwardAction::Folder {
            path,
            filename_template,
            format,
            create_subdirs,
        } => {
            let base = check_folder(&st.cfg.forward_roots, path).map_err(perm)?;
            let mut dir = base;
            for comp in ctx
                .render(create_subdirs)
                .split('/')
                .map(str::trim)
                .filter(|c| !c.is_empty())
            {
                dir.push(templates::sanitize_component(comp));
            }
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| io_err("create directory", e))?;
            let stem = templates::sanitize_component(&ctx.render(filename_template));
            let mut written = Vec::new();
            let formats: &[&str] = match format.as_str() {
                "tiff" => &["tiff"],
                "both" => &["pdf", "tiff"],
                _ => &["pdf"],
            };
            for ext in formats {
                let data = render_doc(st, fax, pages, ext).await?;
                let path = unique_path(&dir, &stem, ext);
                write_new(&path, &data)
                    .await
                    .map_err(|e| io_err("write file", e))?;
                written.push(path.display().to_string());
            }
            Ok(format!("saved {}", written.join(", ")))
        }
        ForwardAction::Email {
            to,
            subject_template,
            attach,
            include_preview,
        } => {
            let to: Vec<String> = to
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if to.is_empty() {
                return Err(perm("no recipients"));
            }
            let subject = ctx.render(subject_template);
            email_fax(st, &ctx, pages, to, subject, attach, *include_preview).await
        }
        ForwardAction::Webhook {
            url,
            method,
            include_document,
            headers,
        } => webhook(st, &ctx, pages, url, method, include_document, headers).await,
    }
}

fn io_err(what: &str, e: std::io::Error) -> FwdError {
    let transient = !matches!(
        e.kind(),
        std::io::ErrorKind::PermissionDenied
            | std::io::ErrorKind::NotFound
            | std::io::ErrorKind::InvalidInput
    );
    FwdError {
        message: format!("{what}: {e}"),
        transient,
    }
}

fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{stem}.{ext}"));
    let mut i = 1;
    while p.exists() {
        p = dir.join(format!("{stem}_{i}.{ext}"));
        i += 1;
    }
    p
}

async fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut f = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    f.write_all(data).await?;
    f.flush().await
}

/// Validate a target folder: must exist below one of the forward roots.
pub fn check_folder(roots: &[PathBuf], path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path.trim());
    if !p.is_absolute() {
        return Err("path must be absolute".into());
    }
    let canon = std::fs::canonicalize(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if !canon.is_dir() {
        return Err(format!("{} is not a directory", p.display()));
    }
    let allowed = roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .any(|r| canon.starts_with(&r));
    if !allowed {
        return Err(format!(
            "{} is outside the allowed roots ({})",
            p.display(),
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(canon)
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".mecofax-write-test-{}", util::new_id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Directories usable as folder targets: the roots and their direct subdirectories.
pub fn list_folders(roots: &[PathBuf]) -> Vec<Value> {
    let mut out = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut dirs = vec![root.clone()];
        if let Ok(rd) = std::fs::read_dir(root) {
            let mut subs: Vec<PathBuf> = rd
                .flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| e.path())
                .collect();
            subs.sort();
            dirs.extend(subs);
        }
        for d in dirs {
            out.push(json!({"path": d.display().to_string(), "writable": writable(&d), "free_bytes": util::disk_free(&d)}));
        }
    }
    out
}

// ------------------------------------------------------------------ email

pub async fn email_fax(
    st: &AppState,
    ctx: &FaxCtx<'_>,
    pages: &[Bitmap],
    to: Vec<String>,
    subject: String,
    attach: &str,
    include_preview: bool,
) -> Result<String, FwdError> {
    let s = st.settings();
    if s.smtp.host.trim().is_empty() {
        return Err(perm("SMTP is not configured"));
    }
    let fax = ctx.fax;
    let de = s.general.language != "en";
    let caller = ctx.value("caller_display", None).unwrap_or_default();
    let date = templates::format_date(
        util::parse_ts(&fax.received_at).unwrap_or_else(util::now),
        &s.general.time_zone,
        &s.general.date_format,
    );
    let status_line = match (fax.status.as_str(), de) {
        ("ok", _) => String::new(),
        ("partial", true) => "Achtung: Der Empfang war unvollständig.\n".into(),
        ("partial", false) => "Note: the reception was incomplete.\n".into(),
        (_, true) => "Achtung: Der Empfang ist fehlgeschlagen.\n".into(),
        (_, false) => "Note: the reception failed.\n".into(),
    };
    let rows: Vec<(&str, String)> = if de {
        vec![
            ("Von", caller.clone()),
            ("Nummer", ctx.value("caller", None).unwrap_or_default()),
            ("An", fax.called_number.clone()),
            ("Empfangen", date.clone()),
            ("Seiten", fax.pages.to_string()),
            ("Kennung", fax.remote_id.clone().unwrap_or_default()),
        ]
    } else {
        vec![
            ("From", caller.clone()),
            ("Number", ctx.value("caller", None).unwrap_or_default()),
            ("To", fax.called_number.clone()),
            ("Received", date.clone()),
            ("Pages", fax.pages.to_string()),
            ("Station ID", fax.remote_id.clone().unwrap_or_default()),
        ]
    };
    let intro = if de {
        format!("Neues Fax von {caller}.")
    } else {
        format!("New fax from {caller}.")
    };
    let mut text = format!("{intro}\n{status_line}\n");
    for (k, v) in &rows {
        text.push_str(&format!("{k}: {v}\n"));
    }
    text.push_str("\n-- \nMecoFax\n");
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut html = format!(
        "<!doctype html><html><body style=\"font-family:sans-serif\"><p>{}</p>{}<table cellpadding=\"4\">",
        esc(&intro),
        if status_line.is_empty() {
            String::new()
        } else {
            format!("<p style=\"color:#b00\">{}</p>", esc(status_line.trim()))
        }
    );
    for (k, v) in &rows {
        html.push_str(&format!(
            "<tr><td><b>{}</b></td><td>{}</td></tr>",
            esc(k),
            esc(v)
        ));
    }
    html.push_str("</table>");
    let mut inline = None;
    if include_preview && let Some(first) = pages.first() {
        let png = compose::preview(st, &format!("fax:{}:0", fax.id), first.clone(), 300)
            .await
            .map_err(|e| perm(e.message))?;
        inline = Some(("preview@mecofax".to_string(), png));
        html.push_str("<p><img src=\"cid:preview@mecofax\" alt=\"preview\" width=\"300\" style=\"border:1px solid #ccc\"></p>");
    }
    html.push_str("<p style=\"color:#888\">MecoFax</p></body></html>");
    let stem = templates::sanitize_component(&ctx.render("Fax_{date:yyyy-MM-dd_HH-mm}_{caller}"));
    let mut attachments = Vec::new();
    for kind in match attach {
        "tiff" => vec!["tiff"],
        "none" => vec![],
        "both" => vec!["pdf", "tiff"],
        _ => vec!["pdf"],
    } {
        let data = render_doc(st, fax, pages, kind).await?;
        attachments.push(mail::Attachment {
            filename: format!("{stem}.{kind}"),
            content_type: if kind == "pdf" {
                "application/pdf".into()
            } else {
                "image/tiff".into()
            },
            data,
        });
    }
    let n = to.len();
    let m = mail::OutgoingMail {
        to,
        subject,
        text,
        html: Some(html),
        inline_png: inline,
        attachments,
    };
    mail::send_mail(&inbox::smtp_config(&s), m)
        .await
        .map_err(trans)?;
    Ok(format!("sent to {n} recipient(s)"))
}

// ------------------------------------------------------------------ webhook

async fn webhook(
    st: &AppState,
    ctx: &FaxCtx<'_>,
    pages: &[Bitmap],
    url: &str,
    method: &str,
    include_document: &str,
    headers: &std::collections::BTreeMap<String, String>,
) -> Result<String, FwdError> {
    let parsed = reqwest::Url::parse(url).map_err(|e| perm(format!("invalid URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(perm("URL must be http or https"));
    }
    let fax = ctx.fax;
    let mut payload = json!({
        "event": "fax_received",
        "fax": fax,
        "caller_display": ctx.value("caller_display", None),
        "number_label": ctx.number_label,
    });
    let method = reqwest::Method::from_bytes(method.to_uppercase().as_bytes())
        .unwrap_or(reqwest::Method::POST);
    let client = mail::http_client();
    let mut req = client.request(method, parsed);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let stem = templates::sanitize_component(&ctx.render("Fax_{date:yyyy-MM-dd_HH-mm}_{caller}"));
    req = match include_document {
        "base64" => {
            let pdf = render_doc(st, fax, pages, "pdf").await?;
            payload["document"] = json!({"filename": format!("{stem}.pdf"), "content_type": "application/pdf", "content_base64": util::b64(&pdf)});
            req.json(&payload)
        }
        "multipart" => {
            let pdf = render_doc(st, fax, pages, "pdf").await?;
            let form = reqwest::multipart::Form::new()
                .part(
                    "payload",
                    reqwest::multipart::Part::text(payload.to_string())
                        .mime_str("application/json")
                        .map_err(|e| perm(e.to_string()))?,
                )
                .part(
                    "file",
                    reqwest::multipart::Part::bytes(pdf)
                        .file_name(format!("{stem}.pdf"))
                        .mime_str("application/pdf")
                        .map_err(|e| perm(e.to_string()))?,
                );
            req.multipart(form)
        }
        _ => req.json(&payload),
    };
    let resp = req
        .send()
        .await
        .map_err(|e| trans(format!("request failed: {e}")))?;
    let status = resp.status();
    if status.is_success() {
        Ok(format!("HTTP {}", status.as_u16()))
    } else if status.is_server_error() || status.as_u16() == 429 || status.as_u16() == 408 {
        Err(trans(format!("HTTP {}", status.as_u16())))
    } else {
        Err(perm(format!("HTTP {}", status.as_u16())))
    }
}

// ------------------------------------------------------------------ samples

/// A generated sample fax for `/forwarding/{id}/test`.
pub fn sample_fax() -> Fax {
    Fax {
        id: "00000000-0000-4000-8000-000000000000".into(),
        received_at: util::now_str(),
        account_id: "sample".into(),
        number_id: None,
        called_number: "4930123456".into(),
        caller_number: "+49301234567".into(),
        caller_name: Some("MecoFax Test".into()),
        contact: None,
        remote_id: Some("+49 30 1234567".into()),
        pages: 1,
        status: "ok".into(),
        failure: None,
        info: Default::default(),
        duration_secs: 42,
        read: false,
        archived: false,
        starred: false,
        label: None,
        note: String::new(),
        forwarding: vec![],
    }
}

pub fn sample_pages(st: &AppState) -> Vec<Bitmap> {
    let s = st.settings();
    let cover = crate::render::CoverPage {
        language: s.general.language.clone(),
        to_name: s.general.station_name.clone(),
        from_name: "MecoFax Test".into(),
        from_number: "+49 30 1234567".into(),
        subject: if s.general.language == "en" {
            "Test fax".into()
        } else {
            "Testfax".into()
        },
        message: "MecoFax forwarding test".into(),
        date: templates::format_date(util::now(), &s.general.time_zone, &s.general.date_format),
        total_pages: 1,
        ..Default::default()
    };
    vec![
        st.renderer
            .cover_page(&cover, crate::render::Resolution::Fine),
    ]
}

/// Persist status of a manual rule run (used by `/faxes/{id}/forward`).
pub async fn record_manual(
    st: &AppState,
    fax_id: &str,
    rule: &ForwardRule,
    res: &Result<String, String>,
) {
    if let Ok(Some(mut f)) = inbox::load_fax(st, fax_id).await {
        let status = ForwardStatus {
            rule_id: rule.id.clone(),
            rule_name: rule.name.clone(),
            status: if res.is_ok() {
                "ok".into()
            } else {
                "failed".into()
            },
            message: Some(match res {
                Ok(m) | Err(m) => m.clone(),
            }),
            at: util::now_str(),
        };
        f.forwarding.retain(|s| s.rule_id != rule.id);
        f.forwarding.push(status);
        let _ = inbox::save_fax(st, &f).await;
        inbox::emit_fax(st, "fax_updated", &f);
    }
}
