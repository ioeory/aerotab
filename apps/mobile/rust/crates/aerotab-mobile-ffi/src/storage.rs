//! Single-file SQLite persistence for AeroTab Android.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use aerotab_shared::ssh::known_hosts::PinnedKey;
use aerotab_shared::ssh::vault_resolve::LocalKeyOverride;
use aerotab_shared::sync::{
    ConflictStore, Group, LocalRecord, OplogStateStore, PendingConflict, RecordId, SyncError,
    SyncStore,
};
use async_trait::async_trait;
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("corrupt: {0}")]
    Corrupt(String),
}

impl From<String> for StorageError {
    fn from(s: String) -> Self {
        StorageError::Corrupt(s)
    }
}

#[derive(Clone)]
pub struct MobileDb {
    pub(crate) conn: Arc<Mutex<Connection>>,
}

impl MobileDb {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir).map_err(|e| format!("mkdir data_dir: {e}"))?;
        let db_path = data_dir.join("aerotab_mobile.db");
        let conn = Connection::open(&db_path).map_err(|e| format!("sqlite open: {e}"))?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS kv_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS profiles (
                id TEXT PRIMARY KEY,
                raw_json TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS profile_deletions (
                id TEXT PRIMARY KEY,
                deleted_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS vault_entries (
                id TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                kind TEXT NOT NULL,
                username TEXT,
                ciphertext BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS vault_deletions (
                id TEXT PRIMARY KEY,
                deleted_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_records (
                grp TEXT NOT NULL,
                id TEXT NOT NULL,
                record_json TEXT NOT NULL,
                PRIMARY KEY (grp, id)
            );
            CREATE TABLE IF NOT EXISTS sync_conflicts (
                id TEXT PRIMARY KEY,
                grp TEXT NOT NULL,
                record_id TEXT NOT NULL,
                conflict_json TEXT NOT NULL,
                detected_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS known_hosts (
                host_port TEXT PRIMARY KEY,
                key_type TEXT NOT NULL,
                key_b64 TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS local_key_overrides (
                profile_id TEXT NOT NULL,
                key_path_hash TEXT NOT NULL,
                vault_entry_id TEXT NOT NULL,
                passphrase_entry_id TEXT,
                PRIMARY KEY (profile_id, key_path_hash)
            );
            CREATE TABLE IF NOT EXISTS snippets (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                group_name TEXT NOT NULL,
                command TEXT NOT NULL,
                append_newline INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS forwarding_rules (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                profile_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                bind_host TEXT NOT NULL,
                bind_port INTEGER NOT NULL,
                target_host TEXT NOT NULL,
                target_port INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS diagnostics (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp_ms INTEGER NOT NULL,
                source TEXT NOT NULL,
                code TEXT NOT NULL,
                message TEXT NOT NULL
            );
            ",
        )
        .map_err(|e| format!("sqlite schema: {e}"))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>, String> {
        let db = self
            .conn
            .lock()
            .map_err(|_| "db lock poisoned".to_string())?;
        db.query_row(
            "SELECT value FROM kv_meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        let db = self
            .conn
            .lock()
            .map_err(|_| "db lock poisoned".to_string())?;
        db.execute(
            "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_or_create_device_id(&self) -> Result<Uuid, String> {
        if let Some(raw) = self.get_meta("sync.deviceId")? {
            return Uuid::parse_str(raw.trim()).map_err(|e| format!("invalid deviceId: {e}"));
        }
        let id = Uuid::new_v4();
        self.set_meta("sync.deviceId", &id.to_string())?;
        Ok(id)
    }

    pub fn set_device_id(&self, id: Uuid) -> Result<(), String> {
        self.set_meta("sync.deviceId", &id.to_string())
    }

    pub fn get_known_host(&self, host_port: &str) -> Result<Option<PinnedKey>, String> {
        let db = self
            .conn
            .lock()
            .map_err(|_| "db lock poisoned".to_string())?;
        db.query_row(
            "SELECT key_type, key_b64 FROM known_hosts WHERE host_port = ?1",
            params![host_port],
            |row| {
                Ok(PinnedKey {
                    key_type: row.get(0)?,
                    key_b64: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn put_known_host(&self, host_port: &str, key: &PinnedKey) -> Result<(), String> {
        let db = self
            .conn
            .lock()
            .map_err(|_| "db lock poisoned".to_string())?;
        db.execute(
            "INSERT INTO known_hosts (host_port, key_type, key_b64) VALUES (?1, ?2, ?3)
             ON CONFLICT(host_port) DO UPDATE SET key_type = excluded.key_type, key_b64 = excluded.key_b64",
            params![host_port, key.key_type, key.key_b64],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn load_key_overrides(&self) -> Result<HashMap<(Uuid, String), LocalKeyOverride>, String> {
        let db = self
            .conn
            .lock()
            .map_err(|_| "db lock poisoned".to_string())?;
        let mut stmt = db
            .prepare(
                "SELECT profile_id, key_path_hash, vault_entry_id, passphrase_entry_id FROM local_key_overrides",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let pid: String = row.get(0)?;
                let hash: String = row.get(1)?;
                let entry_id: String = row.get(2)?;
                let pass_id: Option<String> = row.get(3)?;
                Ok((pid, hash, entry_id, pass_id))
            })
            .map_err(|e| e.to_string())?;
        let mut map = HashMap::new();
        for r in rows {
            let (pid, hash, entry_id, passphrase_entry_id) = r.map_err(|e| e.to_string())?;
            if let Ok(uuid) = Uuid::parse_str(&pid) {
                map.insert(
                    (uuid, hash),
                    LocalKeyOverride {
                        entry_id,
                        passphrase_entry_id,
                    },
                );
            }
        }
        Ok(map)
    }

    pub fn set_key_override(
        &self,
        profile_id: Uuid,
        key_path_hash: &str,
        vault_entry_id: &str,
        passphrase_entry_id: Option<&str>,
    ) -> Result<(), String> {
        let db = self
            .conn
            .lock()
            .map_err(|_| "db lock poisoned".to_string())?;
        db.execute(
            "INSERT INTO local_key_overrides (profile_id, key_path_hash, vault_entry_id, passphrase_entry_id)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(profile_id, key_path_hash) DO UPDATE SET
               vault_entry_id = excluded.vault_entry_id,
               passphrase_entry_id = excluded.passphrase_entry_id",
            params![
                profile_id.to_string(),
                key_path_hash,
                vault_entry_id,
                passphrase_entry_id
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn clear_key_overrides_for_profile(&self, profile_id: Uuid) -> Result<(), String> {
        let db = self
            .conn
            .lock()
            .map_err(|_| "db lock poisoned".to_string())?;
        db.execute(
            "DELETE FROM local_key_overrides WHERE profile_id = ?1",
            params![profile_id.to_string()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

impl OplogStateStore for MobileDb {
    fn get_state(&self, key: &str) -> Result<Option<serde_json::Value>, SyncError> {
        let raw = self
            .get_meta(&format!("oplog.{key}"))
            .map_err(SyncError::Transport)?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| SyncError::Crypto(e.to_string())))
            .transpose()
    }

    fn set_state(&self, key: &str, value: &serde_json::Value) -> Result<(), SyncError> {
        let raw = serde_json::to_string(value).map_err(|e| SyncError::Crypto(e.to_string()))?;
        self.set_meta(&format!("oplog.{key}"), &raw)
            .map_err(SyncError::Transport)
    }

    fn set_state_batch(&self, items: &[(&str, serde_json::Value)]) -> Result<(), SyncError> {
        let mut db = self
            .conn
            .lock()
            .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
        let tx = db
            .transaction()
            .map_err(|e| SyncError::Transport(e.to_string()))?;
        for (k, v) in items {
            let raw = serde_json::to_string(v).map_err(|e| SyncError::Crypto(e.to_string()))?;
            tx.execute(
                "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![format!("oplog.{k}"), raw],
            )
            .map_err(|e| SyncError::Transport(e.to_string()))?;
        }
        tx.commit().map_err(|e| SyncError::Transport(e.to_string()))
    }
}

#[async_trait]
impl SyncStore for MobileDb {
    async fn replace_all(
        &self,
        records: Vec<((Group, RecordId), LocalRecord)>,
    ) -> Result<(), SyncError> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || -> Result<(), SyncError> {
            let mut db = conn
                .lock()
                .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
            let tx = db
                .transaction()
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            tx.execute("DELETE FROM sync_records", [])
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            for ((g, id), rec) in records {
                let json =
                    serde_json::to_string(&rec).map_err(|e| SyncError::Crypto(e.to_string()))?;
                tx.execute(
                    "INSERT INTO sync_records (grp, id, record_json) VALUES (?1, ?2, ?3)",
                    params![g.as_str(), id.0.to_string(), json],
                )
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            }
            tx.commit().map_err(|e| SyncError::Transport(e.to_string()))
        })
        .await
        .map_err(|e| SyncError::Transport(e.to_string()))?
    }

    async fn load_all(&self) -> Result<Vec<((Group, RecordId), LocalRecord)>, SyncError> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || -> Result<_, SyncError> {
            let db = conn
                .lock()
                .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
            let mut stmt = db
                .prepare("SELECT grp, id, record_json FROM sync_records")
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    let g: String = row.get(0)?;
                    let id: String = row.get(1)?;
                    let json: String = row.get(2)?;
                    Ok((g, id, json))
                })
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            let mut out = Vec::new();
            for row in rows {
                let (g, id, json) = row.map_err(|e| SyncError::Transport(e.to_string()))?;
                let Some(group) = Group::from_slug(&g) else {
                    continue;
                };
                let Ok(uuid) = Uuid::parse_str(&id) else {
                    continue;
                };
                let rec: LocalRecord =
                    serde_json::from_str(&json).map_err(|e| SyncError::Crypto(e.to_string()))?;
                out.push(((group, RecordId(uuid)), rec));
            }
            Ok(out)
        })
        .await
        .map_err(|e| SyncError::Transport(e.to_string()))?
    }

    async fn upsert(
        &self,
        group: Group,
        id: RecordId,
        record: &LocalRecord,
    ) -> Result<(), SyncError> {
        let conn = self.conn.clone();
        let json = serde_json::to_string(record).map_err(|e| SyncError::Crypto(e.to_string()))?;
        tokio::task::spawn_blocking(move || -> Result<(), SyncError> {
            let db = conn
                .lock()
                .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
            db.execute(
                "INSERT INTO sync_records (grp, id, record_json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(grp, id) DO UPDATE SET record_json = excluded.record_json",
                params![group.as_str(), id.0.to_string(), json],
            )
            .map_err(|e| SyncError::Transport(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| SyncError::Transport(e.to_string()))?
    }
}

#[async_trait]
impl ConflictStore for MobileDb {
    async fn stage(&self, conflict: &PendingConflict) -> Result<(), SyncError> {
        let conn = self.conn.clone();
        let id = conflict.id.clone();
        let grp = conflict.group.as_str().to_string();
        let rid = conflict.record_id.0.to_string();
        let json = serde_json::to_string(conflict).map_err(|e| SyncError::Crypto(e.to_string()))?;
        let ts = conflict.detected_at_ms;
        tokio::task::spawn_blocking(move || -> Result<(), SyncError> {
            let db = conn
                .lock()
                .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
            db.execute(
                "INSERT INTO sync_conflicts (id, grp, record_id, conflict_json, detected_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET conflict_json = excluded.conflict_json, detected_at_ms = excluded.detected_at_ms",
                params![id, grp, rid, json, ts],
            )
            .map_err(|e| SyncError::Transport(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| SyncError::Transport(e.to_string()))?
    }

    async fn list(&self) -> Result<Vec<PendingConflict>, SyncError> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || -> Result<_, SyncError> {
            let db = conn
                .lock()
                .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
            let mut stmt = db
                .prepare("SELECT conflict_json FROM sync_conflicts ORDER BY detected_at_ms DESC")
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            let mut out = Vec::new();
            for r in rows {
                let raw = r.map_err(|e| SyncError::Transport(e.to_string()))?;
                let parsed: PendingConflict =
                    serde_json::from_str(&raw).map_err(|e| SyncError::Crypto(e.to_string()))?;
                out.push(parsed);
            }
            Ok(out)
        })
        .await
        .map_err(|e| SyncError::Transport(e.to_string()))?
    }

    async fn get(&self, id: &str) -> Result<Option<PendingConflict>, SyncError> {
        let conn = self.conn.clone();
        let id = id.to_string();
        tokio::task::spawn_blocking(move || -> Result<_, SyncError> {
            let db = conn
                .lock()
                .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
            let raw: Option<String> = db
                .query_row(
                    "SELECT conflict_json FROM sync_conflicts WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            raw.map(|s| serde_json::from_str(&s).map_err(|e| SyncError::Crypto(e.to_string())))
                .transpose()
        })
        .await
        .map_err(|e| SyncError::Transport(e.to_string()))?
    }

    async fn remove(&self, id: &str) -> Result<(), SyncError> {
        let conn = self.conn.clone();
        let id = id.to_string();
        tokio::task::spawn_blocking(move || -> Result<(), SyncError> {
            let db = conn
                .lock()
                .map_err(|_| SyncError::Transport("db lock poisoned".into()))?;
            db.execute("DELETE FROM sync_conflicts WHERE id = ?1", params![id])
                .map_err(|e| SyncError::Transport(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| SyncError::Transport(e.to_string()))?
    }
}
