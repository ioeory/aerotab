//! Sanitized diagnostic ring buffer and redaction helpers.

use rusqlite::{params, Connection};
use serde::Serialize;
use std::sync::{Arc, Mutex};

const MAX_DIAGNOSTIC_ROWS: i64 = 500;

#[derive(Debug, Clone, Serialize, uniffi::Record)]
pub struct DiagnosticEntry {
    pub id: i64,
    pub timestamp_ms: i64,
    pub source: String,
    pub code: String,
    pub message: String,
}

pub fn redact_secrets(raw: &str) -> String {
    let mut out = raw.to_string();
    // Redact PEM private key blocks.
    while let Some(start) = out.find("-----BEGIN ") {
        if let Some(end_rel) = out[start..].find("-----END ") {
            let end_line_rel = out[start + end_rel..]
                .find("-----")
                .and_then(|_| {
                    let after_end = start + end_rel + 9;
                    out[after_end..].find("-----").map(|p| after_end + p + 5)
                })
                .unwrap_or(out.len());
            out.replace_range(start..end_line_rel, "[REDACTED_PRIVATE_KEY]");
        } else {
            out.replace_range(start.., "[REDACTED_PRIVATE_KEY]");
            break;
        }
    }
    // Redact common credential key=value or header patterns case-insensitively.
    for marker in [
        "authorization:",
        "bearer ",
        "basic ",
        "password=",
        "secret=",
        "token=",
        "access_token=",
        "refresh_token=",
        "secret_access_key=",
        "passphrase=",
    ] {
        let lower = out.to_ascii_lowercase();
        if let Some(idx) = lower.find(marker) {
            let val_start = idx + marker.len();
            let val_end = out[val_start..]
                .find(['\n', '\r', '&', '"', '\''])
                .map(|p| val_start + p)
                .unwrap_or(out.len());
            out.replace_range(val_start..val_end, "[REDACTED]");
        }
    }
    if out.len() > 2048 {
        out.truncate(2048);
        out.push_str("...[truncated]");
    }
    out
}

pub fn record_row(
    conn: &Arc<Mutex<Connection>>,
    source: &str,
    code: &str,
    message: &str,
) -> Result<(), String> {
    let clean_msg = redact_secrets(message);
    let now = chrono::Utc::now().timestamp_millis();
    let db = conn.lock().map_err(|_| "db lock poisoned".to_string())?;
    db.execute(
        "INSERT INTO diagnostics (timestamp_ms, source, code, message) VALUES (?1, ?2, ?3, ?4)",
        params![now, source, code, clean_msg],
    )
    .map_err(|e| e.to_string())?;
    db.execute(
        "DELETE FROM diagnostics WHERE id NOT IN (SELECT id FROM diagnostics ORDER BY id DESC LIMIT ?1)",
        params![MAX_DIAGNOSTIC_ROWS],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn list_rows(conn: &Arc<Mutex<Connection>>) -> Result<Vec<DiagnosticEntry>, String> {
    let db = conn.lock().map_err(|_| "db lock poisoned".to_string())?;
    let mut stmt = db
        .prepare("SELECT id, timestamp_ms, source, code, message FROM diagnostics ORDER BY id DESC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(DiagnosticEntry {
                id: row.get(0)?,
                timestamp_ms: row.get(1)?,
                source: row.get(2)?,
                code: row.get(3)?,
                message: row.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

pub fn clear_rows(conn: &Arc<Mutex<Connection>>) -> Result<(), String> {
    let db = conn.lock().map_err(|_| "db lock poisoned".to_string())?;
    db.execute("DELETE FROM diagnostics", [])
        .map_err(|e| e.to_string())?;
    Ok(())
}
