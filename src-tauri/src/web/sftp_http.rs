//! Streaming HTTP upload/download endpoints for SFTP sessions in Web mode.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::{stream, StreamExt};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::ssh::sftp::{Sftp, SftpKind};

use super::WebState;

const CHUNK_SIZE: u32 = 1024 * 1024;
const MAX_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    pub path: String,
}

async fn get_sftp(state: &WebState, id: Uuid) -> Result<Arc<Sftp>, Box<Response>> {
    state
        .core
        .sftp_sessions
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(|| Box::new((StatusCode::NOT_FOUND, "sftp session not found").into_response()))
}

pub async fn download_file(
    State(state): State<WebState>,
    Path(id): Path<Uuid>,
    Query(q): Query<PathQuery>,
) -> Response {
    let sftp = match get_sftp(&state, id).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    let meta = match sftp.stat(&q.path).await {
        Ok(m) => m,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("stat failed: {err}")).into_response()
        }
    };
    if meta.kind == SftpKind::Dir {
        return (
            StatusCode::BAD_REQUEST,
            "cannot download a directory directly",
        )
            .into_response();
    }

    let filename = sanitize_download_filename(&meta.name);
    let path = q.path.clone();
    let total = meta.size;
    let stream = stream::try_unfold(
        (sftp, path, 0u64, total),
        |(sftp, path, offset, total)| async move {
            if offset >= total && !(total == 0 && offset == 0) {
                return Ok::<_, std::io::Error>(None);
            }
            if total == 0 {
                return Ok(None);
            }
            let chunk = sftp
                .read_file_chunk(&path, offset, CHUNK_SIZE)
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            if chunk.is_empty() {
                return Ok(None);
            }
            let next = offset + chunk.len() as u64;
            Ok(Some((
                axum::body::Bytes::from(chunk),
                (sftp, path, next, total),
            )))
        },
    );

    let mut resp = Response::new(Body::from_stream(stream));
    let headers = resp.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(len_val) = HeaderValue::from_str(&total.to_string()) {
        headers.insert(CONTENT_LENGTH, len_val);
    }
    let disp = format!("attachment; filename=\"{filename}\"");
    if let Ok(val) = HeaderValue::from_str(&disp) {
        headers.insert(CONTENT_DISPOSITION, val);
    }
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub async fn upload_file(
    State(state): State<WebState>,
    Path(id): Path<Uuid>,
    Query(q): Query<PathQuery>,
    body: Body,
) -> Response {
    let sftp = match get_sftp(&state, id).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    if q.path.is_empty() || q.path.contains('\0') {
        return (StatusCode::BAD_REQUEST, "invalid destination path").into_response();
    }

    let mut stream = body.into_data_stream();
    let mut offset = 0u64;
    let mut created = false;
    while let Some(part) = stream.next().await {
        let bytes = match part {
            Ok(b) => b,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("upload stream error: {err}"),
                )
                    .into_response()
            }
        };
        if bytes.is_empty() {
            continue;
        }
        if offset.saturating_add(bytes.len() as u64) > MAX_UPLOAD_BYTES {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                "upload exceeds 512 MiB limit",
            )
                .into_response();
        }
        if let Err(err) = sftp
            .write_file_chunk(&q.path, offset, &bytes, !created)
            .await
        {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("write failed: {err}"),
            )
                .into_response();
        }
        created = true;
        offset += bytes.len() as u64;
    }

    if !created {
        if let Err(err) = sftp.write_file_chunk(&q.path, 0, &[], true).await {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("create failed: {err}"),
            )
                .into_response();
        }
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "path": q.path,
            "bytes": offset,
        })),
    )
        .into_response()
}

fn sanitize_download_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\\' | '/' | '\r' | '\n'))
        .collect();
    if cleaned.is_empty() {
        "download.bin".to_string()
    } else {
        cleaned
    }
}
