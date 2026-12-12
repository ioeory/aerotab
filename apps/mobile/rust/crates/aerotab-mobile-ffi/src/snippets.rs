//! Local SQLite snippet CRUD (not synced to desktop).

use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;

use crate::storage::{MobileDb, StorageError};

#[derive(Debug, Clone, uniffi::Record)]
pub struct SnippetRecord {
    pub id: String,
    pub name: String,
    pub group_name: Option<String>,
    pub command: String,
    pub append_newline: bool,
    pub updated_at_ms: i64,
}

pub fn list_snippets(db: &Arc<MobileDb>) -> Result<Vec<SnippetRecord>, StorageError> {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn.prepare(
        "SELECT id, name, group_name, command, append_newline, updated_at_ms
         FROM snippets
         ORDER BY COALESCE(group_name, ''), name ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(SnippetRecord {
            id: row.get(0)?,
            name: row.get(1)?,
            group_name: row.get(2)?,
            command: row.get(3)?,
            append_newline: row.get::<_, i64>(4)? != 0,
            updated_at_ms: row.get(5)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn upsert_snippet(
    db: &Arc<MobileDb>,
    mut rec: SnippetRecord,
) -> Result<SnippetRecord, StorageError> {
    if rec.id.trim().is_empty() {
        rec.id = Uuid::new_v4().to_string();
    }
    if rec.updated_at_ms == 0 {
        rec.updated_at_ms = Utc::now().timestamp_millis();
    }
    let conn = db.conn.lock().unwrap();
    conn.execute(
        "INSERT INTO snippets (id, name, group_name, command, append_newline, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
           name=excluded.name,
           group_name=excluded.group_name,
           command=excluded.command,
           append_newline=excluded.append_newline,
           updated_at_ms=excluded.updated_at_ms",
        rusqlite::params![
            rec.id,
            rec.name,
            rec.group_name,
            rec.command,
            if rec.append_newline { 1i64 } else { 0i64 },
            rec.updated_at_ms
        ],
    )?;
    Ok(rec)
}

pub fn delete_snippet(db: &Arc<MobileDb>, id: &str) -> Result<(), StorageError> {
    let conn = db.conn.lock().unwrap();
    conn.execute("DELETE FROM snippets WHERE id = ?1", [id])?;
    Ok(())
}
