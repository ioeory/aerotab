//! Safe static file handler for serving built `apps/ui/dist` bundles.

use std::path::{Component, Path, PathBuf};

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use super::WebState;

pub async fn serve(State(state): State<WebState>, uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    // Never fall back to index.html for API / RPC / WS prefixes.
    if raw_path.starts_with("api/") || raw_path.starts_with("ws/") || raw_path == "rpc" {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }

    let Ok(base) = std::fs::canonicalize(&state.ui_dir) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "UI dist directory not found; run `cd apps/ui && npm run build` or pass --ui-dir",
        )
            .into_response();
    };

    let rel = sanitize_relative_path(raw_path);
    let candidate = rel.as_ref().map(|r| base.join(r));

    if let Some(ref path) = candidate {
        if let Ok(resolved) = std::fs::canonicalize(path) {
            if resolved.starts_with(&base) && resolved.is_file() {
                return file_response(&resolved, raw_path.starts_with("assets/")).await;
            }
        }
    }

    // Extensionless routes fall back to SPA index.html; missing static assets stay 404.
    let looks_like_asset = raw_path.contains('.') && !raw_path.ends_with(".html");
    if looks_like_asset {
        return (StatusCode::NOT_FOUND, "asset not found").into_response();
    }

    let index = base.join("index.html");
    if let Ok(resolved) = std::fs::canonicalize(&index) {
        if resolved.starts_with(&base) && resolved.is_file() {
            return file_response(&resolved, false).await;
        }
    }
    (StatusCode::NOT_FOUND, "index.html not found").into_response()
}

fn sanitize_relative_path(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() {
        return Some(PathBuf::from("index.html"));
    }
    if raw.contains('\0') || raw.contains('\\') {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

async fn file_response(path: &Path, immutable_asset: bool) -> Response {
    match tokio::fs::read(path).await {
        Ok(bytes) => {
            let mut resp = Response::new(axum::body::Body::from(bytes));
            let headers = resp.headers_mut();
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(mime_for_path(path)));
            let cc = if immutable_asset {
                "public, max-age=31536000, immutable"
            } else {
                "no-store"
            };
            headers.insert(CACHE_CONTROL, HeaderValue::from_static(cc));
            resp
        }
        Err(_) => (StatusCode::NOT_FOUND, "read error").into_response(),
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
