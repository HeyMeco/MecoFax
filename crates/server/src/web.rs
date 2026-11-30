//! The embedded web UI (`web/dist`, served from disk in debug builds) with SPA fallback.

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;

#[derive(rust_embed::Embed)]
#[folder = "../../web/dist"]
struct Assets;

fn serve(path: &str) -> Option<Response> {
    let file = Assets::get(path)?;
    let mime = file.metadata.mimetype().to_string();
    let mut r = Response::new(Body::from(file.data.into_owned()));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    let immutable = path.starts_with("assets/") || path.starts_with("_app/immutable/");
    let cache = if path == "index.html" || path.ends_with(".html") {
        "no-cache"
    } else if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    Some(r)
}

pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path == "api" || path.starts_with("api/") {
        return ApiError::not_found("endpoint").into_response();
    }
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(r) = serve(path) {
        return r;
    }
    // Unknown files with an extension (except .html) are real 404s; routes go to the SPA.
    let last = path.rsplit('/').next().unwrap_or("");
    if last.contains('.') && !last.ends_with(".html") {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    serve("index.html")
        .unwrap_or_else(|| (StatusCode::NOT_FOUND, "web UI not built").into_response())
}
