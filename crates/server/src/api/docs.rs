//! Uploads, drafts, simple send.

use axum::Json;
use axum::extract::{FromRequest, Multipart, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Q, file_response, list, no_content, png_response, q_str, read_form};
use crate::auth::Auth;
use crate::compose::{self, ComposeInput};
use crate::error::{ApiError, ApiResult};
use crate::models::{CoverOptions, Draft, DraftItem, DraftOptions, Recipient, Upload};
use crate::state::AppState;
use crate::{jobs, params, render, util};

// ------------------------------------------------------------------ uploads

pub async fn upload(
    State(st): State<AppState>,
    a: Auth,
    mp: Multipart,
) -> ApiResult<Json<Vec<Upload>>> {
    let form = read_form(&st, mp, "file").await?;
    if form.files.is_empty() {
        return Err(ApiError::validation(&[("file", "required")]));
    }
    let mut out = Vec::new();
    for (name, data) in form.files {
        out.push(compose::store_upload(&st, &name, data, Some(&a.user.id)).await?);
    }
    Ok(Json(out))
}

pub async fn get_upload(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Upload>> {
    Ok(Json(
        compose::get_upload(&st, &id)
            .await?
            .ok_or_else(|| ApiError::not_found("upload"))?,
    ))
}

pub async fn upload_original(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let u = compose::get_upload(&st, &id)
        .await?
        .ok_or_else(|| ApiError::not_found("upload"))?;
    let data = tokio::fs::read(st.upload_path(&id))
        .await
        .map_err(|_| ApiError::not_found("upload file"))?;
    let ct = mime_guess::from_path(&u.filename)
        .first_or_octet_stream()
        .to_string();
    let ct = match u.kind.as_str() {
        "pdf" => "application/pdf".to_string(),
        "text" => "text/plain; charset=utf-8".to_string(),
        _ => ct,
    };
    Ok(file_response(&ct, data, Some(&u.filename), false))
}

pub async fn upload_preview(
    State(st): State<AppState>,
    _a: Auth,
    Path((id, n)): Path<(String, u32)>,
    q: Q,
) -> ApiResult<Response> {
    let s = st.settings();
    let mut o = compose::default_options(&s);
    if let Some(r) = q_str(&q, "resolution") {
        o.resolution = r.into();
    }
    if let Some(d) = q_str(&q, "dither") {
        o.dither = d.into();
    }
    if let Some(t) = q_str(&q, "threshold").and_then(|t| t.parse().ok()) {
        o.threshold = t;
    }
    if let Some(b) = q_str(&q, "brightness").and_then(|t| t.parse().ok()) {
        o.brightness = b;
    }
    if let Some(c) = q_str(&q, "contrast").and_then(|t| t.parse().ok()) {
        o.contrast = c;
    }
    if let Some(f) = q_str(&q, "fit") {
        o.fit = f.into();
    }
    if let Some(a) = super::q_bool(&q, "auto_rotate") {
        o.auto_rotate = a;
    }
    let errs = compose::validate_options(&o);
    if !errs.is_empty() {
        return Err(ApiError::validation(&errs));
    }
    let rotation = q_str(&q, "rotation").unwrap_or("0").to_string();
    if render::parse_rotation(&rotation).is_none() {
        return Err(ApiError::validation(&[("rotation", "invalid")]));
    }
    let w = q_str(&q, "w").and_then(|w| w.parse().ok()).unwrap_or(300);
    let ro = compose::raster_options(&o, &rotation);
    let pages = compose::rasterize(&st, &id, n, ro).await?;
    let page = pages
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::not_found("page"))?;
    let key = format!(
        "upload:{id}:{n}:{}",
        serde_json::to_string(&ro).unwrap_or_default()
    );
    Ok(png_response(compose::preview(&st, &key, page, w).await?))
}

// ------------------------------------------------------------------ drafts

/// Partial draft as sent by clients.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DraftInput {
    recipients: Option<Vec<Recipient>>,
    from_number_id: Option<String>,
    subject: Option<String>,
    cover: Option<CoverOptions>,
    items: Option<Vec<DraftItem>>,
    options: Option<Value>,
    schedule_at: Option<String>,
}

fn build_draft(st: &AppState, base: Option<&Draft>, input: DraftInput) -> ApiResult<Draft> {
    let s = st.settings();
    let now = util::now_str();
    let defaults = compose::default_options(&s);
    let mut opts_v = serde_json::to_value(base.map(|b| b.options.clone()).unwrap_or(defaults))?;
    if let Some(o) = &input.options {
        crate::settings::deep_merge(&mut opts_v, o);
    }
    let options: DraftOptions = serde_json::from_value(opts_v)
        .map_err(|e| ApiError::unprocessable("validation", format!("options: {e}")))?;
    let errs = compose::validate_options(&options);
    if !errs.is_empty() {
        return Err(ApiError::validation(&errs));
    }
    let items = input.items.unwrap_or_default();
    for (i, it) in items.iter().enumerate() {
        if render::parse_rotation(&it.rotation).is_none() {
            return Err(ApiError::validation(&[(
                format!("items.{i}.rotation").as_str(),
                "invalid",
            )]));
        }
    }
    let schedule_at = match input.schedule_at.filter(|s| !s.is_empty()) {
        Some(s) => Some(
            util::parse_ts(&s)
                .map(util::fmt_ts)
                .ok_or_else(|| ApiError::validation(&[("schedule_at", "invalid")]))?,
        ),
        None => None,
    };
    Ok(Draft {
        id: base.map(|b| b.id.clone()).unwrap_or_else(util::new_id),
        created_at: base
            .map(|b| b.created_at.clone())
            .unwrap_or_else(|| now.clone()),
        updated_at: now,
        recipients: input.recipients.unwrap_or_default(),
        from_number_id: input.from_number_id.filter(|s| !s.is_empty()),
        subject: input.subject.unwrap_or_default(),
        cover: input.cover.unwrap_or(CoverOptions {
            enabled: s.fax.cover_page_default,
            message: String::new(),
        }),
        items,
        options,
        schedule_at,
    })
}

async fn check_items(st: &AppState, d: &Draft) -> ApiResult<()> {
    for (i, it) in d.items.iter().enumerate() {
        match compose::get_upload(st, &it.upload_id).await? {
            Some(u) if it.source_page < u.source_pages => {}
            Some(_) => {
                return Err(ApiError::validation(&[(
                    format!("items.{i}.source_page").as_str(),
                    "out_of_range",
                )]));
            }
            None => {
                return Err(ApiError::validation(&[(
                    format!("items.{i}.upload_id").as_str(),
                    "not_found",
                )]));
            }
        }
    }
    Ok(())
}

pub async fn save_draft(st: &AppState, d: &Draft, user: Option<&str>) -> anyhow::Result<()> {
    let d = d.clone();
    let user = user.map(str::to_string);
    let data = serde_json::to_string(&d)?;
    st.db
        .call(move |c| {
            c.transaction(|c| {
                let created_by = c.query_one("SELECT created_by FROM drafts WHERE id = ?", params![d.id.clone()])?.and_then(|r| r.opt_text(0)).or(user);
                c.execute("DELETE FROM drafts WHERE id = ?", params![d.id.clone()])?;
                c.execute(
                    "INSERT INTO drafts (id, created_by, created_at, updated_at, data) VALUES (?,?,?,?,?)",
                    params![d.id.clone(), created_by, d.created_at.clone(), d.updated_at.clone(), data],
                )?;
                Ok(())
            })
        })
        .await
}

pub async fn load_draft(st: &AppState, id: &str) -> ApiResult<Draft> {
    let r = st
        .db
        .query_one("SELECT data FROM drafts WHERE id = ?", params![id])
        .await?
        .ok_or_else(|| ApiError::not_found("draft"))?;
    Ok(r.json(0)?)
}

pub async fn create_draft(
    State(st): State<AppState>,
    a: Auth,
    body: Option<Json<DraftInput>>,
) -> ApiResult<(StatusCode, Json<Draft>)> {
    let input = body.map(|b| b.0).unwrap_or_default();
    let d = build_draft(&st, None, input)?;
    check_items(&st, &d).await?;
    save_draft(&st, &d, Some(&a.user.id)).await?;
    Ok((StatusCode::CREATED, Json(d)))
}

pub async fn list_drafts(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Json<Value>> {
    let (limit, offset) = super::paging(&q);
    let total = st
        .db
        .query_int_dyn("SELECT COUNT(*) FROM drafts".into(), vec![])
        .await?;
    let rows = st
        .db
        .query(
            "SELECT data FROM drafts ORDER BY updated_at DESC LIMIT ? OFFSET ?",
            params![limit, offset],
        )
        .await?;
    let items: Vec<Value> = rows.iter().filter_map(|r| r.json(0).ok()).collect();
    Ok(list(items, total))
}

pub async fn get_draft(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Draft>> {
    Ok(Json(load_draft(&st, &id).await?))
}

pub async fn put_draft(
    State(st): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
    Json(input): Json<DraftInput>,
) -> ApiResult<Json<Draft>> {
    let base = load_draft(&st, &id).await?;
    let d = build_draft(&st, Some(&base), input)?;
    check_items(&st, &d).await?;
    save_draft(&st, &d, Some(&a.user.id)).await?;
    Ok(Json(d))
}

pub async fn delete_draft(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let n = st
        .db
        .execute("DELETE FROM drafts WHERE id = ?", params![id])
        .await?;
    if n == 0 {
        return Err(ApiError::not_found("draft"));
    }
    Ok(no_content())
}

pub async fn draft_upload(
    State(st): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Json<Draft>> {
    let mut d = load_draft(&st, &id).await?;
    let form = read_form(&st, mp, "file").await?;
    if form.files.is_empty() {
        return Err(ApiError::validation(&[("file", "required")]));
    }
    for (name, data) in form.files {
        let u = compose::store_upload(&st, &name, data, Some(&a.user.id)).await?;
        for p in 0..u.source_pages {
            d.items.push(DraftItem {
                upload_id: u.id.clone(),
                source_page: p,
                rotation: "0".into(),
            });
        }
    }
    d.updated_at = util::now_str();
    save_draft(&st, &d, Some(&a.user.id)).await?;
    Ok(Json(d))
}

async fn compose_draft(
    st: &AppState,
    d: &Draft,
) -> ApiResult<(
    compose::Composed,
    Recipient,
    Option<(crate::models::SipAccount, Option<crate::models::Number>)>,
)> {
    let recipient = d.recipients.first().cloned().unwrap_or_default();
    let sender = st.resolve_sender(d.from_number_id.as_deref()).await?;
    let input = ComposeInput {
        recipient: &recipient,
        subject: &d.subject,
        cover: &d.cover,
        items: &d.items,
        options: &d.options,
        sender: sender.as_ref(),
    };
    let c = compose::compose(st, &input).await?;
    Ok((c, recipient, sender))
}

pub async fn draft_render(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let d = load_draft(&st, &id).await?;
    let (c, _, _) = compose_draft(&st, &d).await?;
    let pages: Vec<Value> = c
        .info
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut v = json!({"index": i, "kind": p.kind, "preview_url": format!("/api/v1/drafts/{id}/pages/{i}/preview.png")});
            if let Some(ii) = p.item_index {
                v["item_index"] = json!(ii);
            }
            v
        })
        .collect();
    Ok(Json(json!({"pages": pages, "page_count": c.pages.len()})))
}

/// Identifies a draft's final pages: its content, the settings and the minute (the header
/// line shows the time).
fn final_key(st: &AppState, d: &Draft) -> ApiResult<String> {
    Ok(format!(
        "draft:{}:{}:{}",
        serde_json::to_string(d)?,
        serde_json::to_string(&st.settings())?,
        util::now().as_second() / 60
    ))
}

/// The pages exactly as faxed. Composed once per `key` even when many previews of the
/// same draft are requested at the same time.
async fn final_pages(
    st: &AppState,
    d: &Draft,
    key: &str,
) -> ApiResult<std::sync::Arc<Vec<render::Bitmap>>> {
    st.render_cache
        .final_pages(key, || async {
            let (c, recipient, sender) = compose_draft(st, d).await?;
            let s = st.settings();
            let ctx =
                compose::header_ctx(&s, &recipient, &d.subject, sender.as_ref(), util::now());
            compose::apply_headers(&st.renderer, &s, d.options.header, ctx, c.pages).await
        })
        .await
}

pub async fn draft_preview(
    State(st): State<AppState>,
    _a: Auth,
    Path((id, i)): Path<(String, usize)>,
    q: Q,
) -> ApiResult<Response> {
    let d = load_draft(&st, &id).await?;
    let w = q_str(&q, "w").and_then(|w| w.parse().ok()).unwrap_or(300);
    let final_key = final_key(&st, &d)?;
    let key = format!("{final_key}:{i}");
    if let Some(png) = compose::cached_preview(&st, &key, w).await {
        return Ok(png_response(png));
    }
    let pages = final_pages(&st, &d, &final_key).await?;
    let page = pages.get(i).cloned().ok_or_else(|| ApiError::not_found("page"))?;
    Ok(png_response(compose::preview(&st, &key, page, w).await?))
}

pub async fn draft_pdf(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    q: Q,
) -> ApiResult<Response> {
    let d = load_draft(&st, &id).await?;
    let pages = final_pages(&st, &d, &final_key(&st, &d)?).await?;
    if pages.is_empty() {
        return Err(ApiError::validation(&[("items", "required")]));
    }
    let pages = pages.as_ref().clone();
    let title = if d.subject.is_empty() {
        "Fax".to_string()
    } else {
        d.subject.clone()
    };
    let pdf = compose::to_pdf(&st, pages, title).await?;
    Ok(file_response(
        "application/pdf",
        pdf,
        Some("fax.pdf"),
        super::q_bool(&q, "download").unwrap_or(false),
    ))
}

pub async fn draft_send(
    State(st): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let d = load_draft(&st, &id).await?;
    let jobs = jobs::create_jobs_from_draft(&st, &d, Some(a.user.id.clone())).await?;
    st.db
        .execute("DELETE FROM drafts WHERE id = ?", params![id])
        .await?;
    Ok(Json(
        json!({"jobs": jobs.iter().map(|j| jobs::job_api(&st, j)).collect::<Vec<_>>()}),
    ))
}

// ------------------------------------------------------------------ simple send

#[derive(Deserialize)]
struct JsonFile {
    filename: String,
    content_base64: String,
}

#[derive(Deserialize)]
struct JsonSend {
    to: ToField,
    #[serde(default)]
    files: Vec<JsonFile>,
    /// Plain text typeset as pages ahead of the files.
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    cover: Option<Value>,
    #[serde(default)]
    cover_message: Option<String>,
    #[serde(default)]
    from_number_id: Option<String>,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(default)]
    schedule_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ToField {
    One(String),
    Many(Vec<String>),
}

fn truthy(v: &str) -> bool {
    matches!(
        v.trim().to_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Puts a non-blank `text` field in front of the files as a plain text document.
fn push_text(files: &mut Vec<(String, Vec<u8>)>, text: Option<&str>) {
    if let Some(t) = text.filter(|t| !t.trim().is_empty()) {
        files.insert(0, ("text.txt".into(), t.as_bytes().to_vec()));
    }
}

#[allow(clippy::type_complexity)]
pub async fn simple_send(
    State(st): State<AppState>,
    a: Auth,
    req: Request,
) -> ApiResult<Json<Value>> {
    let is_multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("multipart/"));
    let (to, files, subject, cover, cover_message, from, resolution, schedule): (
        Vec<String>,
        Vec<(String, Vec<u8>)>,
        _,
        bool,
        _,
        _,
        _,
        _,
    ) = if is_multipart {
        let mp = Multipart::from_request(req, &st)
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let f = read_form(&st, mp, "file").await?;
        let to = f
            .fields
            .get("to")
            .cloned()
            .unwrap_or_default()
            .iter()
            .flat_map(|s| s.split(',').map(|x| x.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
        let mut files = f.files.clone();
        push_text(&mut files, f.field("text"));
        (
            to,
            files,
            f.field("subject").map(str::to_string),
            f.field("cover").is_some_and(truthy),
            f.field("cover_message").map(str::to_string),
            f.field("from_number_id").map(str::to_string),
            f.field("resolution").map(str::to_string),
            f.field("schedule_at").map(str::to_string),
        )
    } else {
        let Json(b): Json<JsonSend> = Json::from_request(req, &st)
            .await
            .map_err(|e| ApiError::unprocessable("validation", e.body_text()))?;
        let mut files = Vec::new();
        push_text(&mut files, b.text.as_deref());
        for (i, f) in b.files.iter().enumerate() {
            let data = util::b64_decode(&f.content_base64).ok_or_else(|| {
                ApiError::validation(&[(format!("files.{i}.content_base64").as_str(), "invalid")])
            })?;
            files.push((f.filename.clone(), data));
        }
        let to = match b.to {
            ToField::One(s) => vec![s],
            ToField::Many(v) => v,
        };
        let cover = match &b.cover {
            Some(Value::Bool(x)) => *x,
            Some(Value::String(s)) => truthy(s),
            _ => false,
        };
        (
            to,
            files,
            b.subject,
            cover,
            b.cover_message,
            b.from_number_id,
            b.resolution,
            b.schedule_at,
        )
    };
    if to.is_empty() {
        return Err(ApiError::validation(&[("to", "required")]));
    }
    if files.is_empty() && !cover {
        return Err(ApiError::validation(&[("file", "required")]));
    }
    let mut items = Vec::new();
    for (name, data) in files {
        let u = compose::store_upload(&st, &name, data, Some(&a.user.id)).await?;
        for p in 0..u.source_pages {
            items.push(DraftItem {
                upload_id: u.id.clone(),
                source_page: p,
                rotation: "0".into(),
            });
        }
    }
    let input = DraftInput {
        recipients: Some(
            to.into_iter()
                .map(|n| Recipient {
                    number: n,
                    ..Default::default()
                })
                .collect(),
        ),
        from_number_id: from,
        subject: subject.clone(),
        cover: Some(CoverOptions {
            enabled: cover,
            message: cover_message.unwrap_or_default(),
        }),
        items: Some(items),
        options: resolution.map(|r| json!({"resolution": r})),
        schedule_at: schedule,
    };
    let mut d = build_draft(&st, None, input)?;
    // Fill recipient names from the phonebook.
    for r in &mut d.recipients {
        if let Ok(Some(c)) = crate::inbox::lookup_contact(&st, &r.number).await {
            r.name = c.name;
            r.company = c.company;
            r.contact_id = Some(c.id);
        }
    }
    let jobs = jobs::create_jobs_from_draft(&st, &d, Some(a.user.id.clone())).await?;
    Ok(Json(
        json!({"jobs": jobs.iter().map(|j| jobs::job_api(&st, j)).collect::<Vec<_>>()}),
    ))
}
