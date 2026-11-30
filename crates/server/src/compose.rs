//! Rendering pipeline: uploads → rasterized pages (cached) → final fax pages with cover
//! page and header lines.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use jiff::Timestamp;
use serde::Serialize;

use crate::error::{ApiError, ApiResult};
use crate::models::{CoverOptions, DraftItem, DraftOptions, Number, Recipient, SipAccount, Upload};
use crate::render::{self, Bitmap, CoverPage, HeaderLine, RasterOptions, RenderError, Renderer};
use crate::settings::Settings;
use crate::state::AppState;
use crate::templates::{self, HeaderCtx};
use crate::{params, util};

pub fn render_error(e: RenderError) -> ApiError {
    match e {
        RenderError::Unsupported => ApiError::new(
            axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_file",
            "unsupported file type",
        ),
        RenderError::Encrypted => ApiError::unprocessable(
            "encrypted_document",
            "the document is encrypted or password protected",
        ),
        RenderError::Invalid(m) => ApiError::unprocessable(
            "invalid_document",
            format!("the document could not be read: {m}"),
        ),
        RenderError::Empty => {
            ApiError::unprocessable("invalid_document", "the document has no pages")
        }
    }
}

pub fn default_options(s: &Settings) -> DraftOptions {
    DraftOptions {
        resolution: s.fax.default_resolution.clone(),
        dither: s.fax.default_dither.clone(),
        threshold: s.fax.default_threshold,
        brightness: 0,
        contrast: 0,
        fit: s.fax.default_fit.clone(),
        auto_rotate: s.fax.default_auto_rotate,
        ecm: None,
        max_speed: None,
        header: None,
    }
}

/// Validate draft options; returns field errors.
pub fn validate_options(o: &DraftOptions) -> Vec<(&'static str, &'static str)> {
    let mut e = Vec::new();
    if render::parse_resolution(&o.resolution).is_none() {
        e.push(("options.resolution", "invalid"));
    }
    if render::parse_dither(&o.dither).is_none() {
        e.push(("options.dither", "invalid"));
    }
    if render::parse_fit(&o.fit).is_none() {
        e.push(("options.fit", "invalid"));
    }
    if !(-100..=100).contains(&o.brightness) {
        e.push(("options.brightness", "out_of_range"));
    }
    if !(-100..=100).contains(&o.contrast) {
        e.push(("options.contrast", "out_of_range"));
    }
    if let Some(s) = &o.max_speed
        && ![
            "v17_14400",
            "v17_12000",
            "v29_9600",
            "v29_7200",
            "v27ter4800",
            "v27ter2400",
        ]
        .contains(&s.as_str())
    {
        e.push(("options.max_speed", "invalid"));
    }
    e
}

pub fn raster_options(o: &DraftOptions, rotation: &str) -> RasterOptions {
    RasterOptions {
        resolution: render::parse_resolution(&o.resolution).unwrap_or_default(),
        dither: render::parse_dither(&o.dither).unwrap_or_default(),
        threshold: o.threshold,
        brightness: o.brightness,
        contrast: o.contrast,
        fit: render::parse_fit(&o.fit).unwrap_or_default(),
        rotation: render::parse_rotation(rotation).unwrap_or_default(),
        auto_rotate: o.auto_rotate,
        reserve_header_band: true,
    }
}

// ------------------------------------------------------------------ uploads

pub async fn get_upload(st: &AppState, id: &str) -> anyhow::Result<Option<Upload>> {
    let r = st
        .db
        .query_one(
            "SELECT id, filename, kind, size, source_pages, created_at FROM uploads WHERE id = ?",
            params![id],
        )
        .await?;
    Ok(r.map(|r| Upload {
        id: r.text(0),
        filename: r.text(1),
        kind: r.text(2),
        size: r.int(3) as u64,
        source_pages: r.int(4) as u32,
        created_at: r.text(5),
    }))
}

/// Store an uploaded file: detect type and count pages, keep the original.
pub async fn store_upload(
    st: &AppState,
    filename: &str,
    bytes: Vec<u8>,
    user: Option<&str>,
) -> ApiResult<Upload> {
    if bytes.is_empty() {
        return Err(ApiError::unprocessable(
            "invalid_document",
            "the file is empty",
        ));
    }
    if bytes.len() > st.cfg.max_upload_bytes {
        return Err(ApiError::new(
            axum::http::StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "file too large",
        ));
    }
    let renderer = st.renderer.clone();
    let fname = filename.to_string();
    let data = bytes.clone();
    let (kind, pages) = tokio::task::spawn_blocking(
        move || -> Result<(render::SourceKind, usize), RenderError> {
            let doc = renderer.load(data, Some(&fname))?;
            Ok((doc.kind(), doc.page_count()))
        },
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(render_error)?;
    if pages == 0 {
        return Err(render_error(RenderError::Empty));
    }
    let id = util::new_id();
    let path = st.upload_path(&id);
    tokio::fs::write(&path, &bytes).await?;
    let kind = match kind {
        render::SourceKind::Pdf => "pdf",
        render::SourceKind::Image => "image",
        render::SourceKind::Text => "text",
    };
    let u = Upload {
        id: id.clone(),
        filename: sanitize_filename(filename),
        kind: kind.into(),
        size: bytes.len() as u64,
        source_pages: pages as u32,
        created_at: util::now_str(),
    };
    st.db
        .execute(
            "INSERT INTO uploads (id, filename, kind, size, source_pages, created_at, created_by, sha256) VALUES (?,?,?,?,?,?,?,?)",
            params![u.id.clone(), u.filename.clone(), u.kind.clone(), u.size as i64, u.source_pages, u.created_at.clone(), user.map(str::to_string), util::sha256_hex(&bytes)],
        )
        .await?;
    Ok(u)
}

fn sanitize_filename(f: &str) -> String {
    let base = f.rsplit(['/', '\\']).next().unwrap_or(f);
    let s: String = base.chars().filter(|c| !c.is_control()).take(200).collect();
    if s.trim().is_empty() {
        "document".into()
    } else {
        s
    }
}

/// Rasterize one source page of an upload (cached on disk).
pub async fn rasterize(
    st: &AppState,
    upload_id: &str,
    page: u32,
    opts: RasterOptions,
) -> ApiResult<Vec<Bitmap>> {
    let key = util::sha256_hex(
        format!(
            "{upload_id}|{page}|{}",
            serde_json::to_string(&opts).unwrap_or_default()
        )
        .as_bytes(),
    );
    let cache = st.cache_dir().join("raster").join(format!("{key}.mfxb"));
    if let Ok(p) = render::read_pages(&cache) {
        return Ok(p);
    }
    let upload = get_upload(st, upload_id)
        .await?
        .ok_or_else(|| ApiError::not_found("upload"))?;
    if page >= upload.source_pages {
        return Err(ApiError::not_found("page"));
    }
    let bytes = tokio::fs::read(st.upload_path(upload_id))
        .await
        .map_err(|_| ApiError::not_found("upload file"))?;
    let renderer = st.renderer.clone();
    let fname = upload.filename.clone();
    let pages = tokio::task::spawn_blocking(move || -> Result<Vec<Bitmap>, RenderError> {
        let doc = renderer.load(bytes, Some(&fname))?;
        doc.rasterize(page as usize, &opts)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(render_error)?;
    if let Err(e) = render::write_pages(&cache, &pages) {
        tracing::warn!("raster cache write failed: {e:#}");
    }
    Ok(pages)
}

// ------------------------------------------------------------------ composition

/// What gets faxed.
pub struct ComposeInput<'a> {
    pub recipient: &'a Recipient,
    pub subject: &'a str,
    pub cover: &'a CoverOptions,
    pub items: &'a [DraftItem],
    pub options: &'a DraftOptions,
    pub sender: Option<&'a (SipAccount, Option<Number>)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PageInfo {
    pub kind: &'static str,
    pub item_index: Option<usize>,
}

pub struct Composed {
    pub pages: Vec<Bitmap>,
    pub info: Vec<PageInfo>,
}

fn sender_number(s: &Settings, sender: Option<&(SipAccount, Option<Number>)>) -> String {
    sender
        .and_then(|(_, n)| n.as_ref())
        .and_then(|n| n.station_id.clone().filter(|x| !x.is_empty()))
        .unwrap_or_else(|| s.general.station_id.clone())
}

/// Body pages + optional cover page (without header lines).
pub async fn compose(st: &AppState, input: &ComposeInput<'_>) -> ApiResult<Composed> {
    let s = st.settings();
    let mut pages = Vec::new();
    let mut info = Vec::new();
    for (i, item) in input.items.iter().enumerate() {
        let opts = raster_options(input.options, &item.rotation);
        for p in rasterize(st, &item.upload_id, item.source_page, opts).await? {
            pages.push(p);
            info.push(PageInfo {
                kind: "page",
                item_index: Some(i),
            });
        }
    }
    if input.cover.enabled {
        let res = render::parse_resolution(&input.options.resolution).unwrap_or_default();
        let logo = if s.fax.cover_logo {
            tokio::fs::read(st.logo_path()).await.ok()
        } else {
            None
        };
        let cover = CoverPage {
            language: s.general.language.clone(),
            to_name: input.recipient.name.clone(),
            to_company: input.recipient.company.clone(),
            to_number: input.recipient.number.clone(),
            from_name: s.general.station_name.clone(),
            from_company: s.general.company.clone(),
            from_number: sender_number(&s, input.sender),
            from_email: s.general.email.clone(),
            subject: input.subject.to_string(),
            message: input.cover.message.clone(),
            date: templates::format_date(util::now(), &s.general.time_zone, &s.general.date_format),
            total_pages: pages.len() as u32 + 1,
            logo,
        };
        let renderer = st.renderer.clone();
        let page = tokio::task::spawn_blocking(move || renderer.cover_page(&cover, res))
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        pages.insert(0, page);
        info.insert(
            0,
            PageInfo {
                kind: "cover",
                item_index: None,
            },
        );
    }
    Ok(Composed { pages, info })
}

/// Header context for a recipient.
pub fn header_ctx(
    s: &Settings,
    recipient: &Recipient,
    subject: &str,
    sender: Option<&(SipAccount, Option<Number>)>,
    at: Timestamp,
) -> HeaderCtx {
    HeaderCtx {
        date: templates::format_date(at, &s.general.time_zone, &s.general.date_format),
        station_name: s.general.station_name.clone(),
        station_id: sender_number(s, sender),
        recipient: if recipient.name.is_empty() {
            recipient.company.clone()
        } else {
            recipient.name.clone()
        },
        recipient_number: recipient.number.clone(),
        subject: subject.to_string(),
        language: s.general.language.clone(),
    }
}

/// Draw header lines on all pages (if enabled).
pub async fn apply_headers(
    renderer: &Arc<dyn Renderer>,
    s: &Settings,
    enabled: Option<bool>,
    ctx: HeaderCtx,
    mut pages: Vec<Bitmap>,
) -> ApiResult<Vec<Bitmap>> {
    if !enabled.unwrap_or(s.fax.header_enabled) || s.fax.header_template.trim().is_empty() {
        return Ok(pages);
    }
    let renderer = renderer.clone();
    let template = s.fax.header_template.clone();
    tokio::task::spawn_blocking(move || {
        let total = pages.len() as u32;
        for (i, p) in pages.iter_mut().enumerate() {
            let h: HeaderLine = templates::header_line(&template, &ctx, i as u32 + 1, total);
            renderer.draw_header(p, &h);
        }
        pages
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))
}

/// PNG preview of a page, cached by `key`.
pub async fn preview(st: &AppState, key: &str, page: Bitmap, width: u32) -> ApiResult<Vec<u8>> {
    let width = width.clamp(50, 1728);
    let path: PathBuf = st
        .cache_dir()
        .join("preview")
        .join(format!("{}-{width}.png", util::sha256_hex(key.as_bytes())));
    if let Ok(b) = tokio::fs::read(&path).await {
        return Ok(b);
    }
    let renderer = st.renderer.clone();
    let png = tokio::task::spawn_blocking(move || renderer.preview_png(&page, width))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    if let Some(d) = path.parent() {
        let _ = tokio::fs::create_dir_all(d).await;
    }
    let _ = tokio::fs::write(&path, &png).await;
    Ok(png)
}

pub async fn to_pdf(st: &AppState, pages: Vec<Bitmap>, title: String) -> ApiResult<Vec<u8>> {
    let renderer = st.renderer.clone();
    let station = st.settings().general.station_name;
    tokio::task::spawn_blocking(move || {
        renderer.pdf(
            &pages,
            &render::PdfMeta {
                title: title.clone(),
                author: station,
                subject: title,
            },
        )
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))
}

pub async fn to_tiff(st: &AppState, pages: Vec<Bitmap>) -> ApiResult<Vec<u8>> {
    let renderer = st.renderer.clone();
    tokio::task::spawn_blocking(move || renderer.tiff(&pages))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))
}

pub async fn read_pages(path: PathBuf) -> anyhow::Result<Vec<Bitmap>> {
    tokio::task::spawn_blocking(move || render::read_pages(&path))
        .await?
        .context("read pages")
}

pub async fn write_pages(path: PathBuf, pages: Vec<Bitmap>) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || render::write_pages(&path, &pages)).await?
}
