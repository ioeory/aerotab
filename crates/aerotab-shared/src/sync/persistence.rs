//! Pure persistence traits and atomic local state helpers for the sync engine.
//!
//! Desktop (`src-tauri`) provides `SledStore` and `SettingsSyncStore`; mobile
//! (`aerotab-mobile-ffi`) implements [`SyncStore`] and [`OplogStateStore`] on SQLite.

use std::path::Path;

use async_trait::async_trait;
use uuid::Uuid;

use super::engine::LocalRecord;
use super::{Group, RecordId, SyncError};

// `async_trait` adds a bare `#[must_use]` to required methods returning boxed futures.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait SyncStore: Send + Sync {
    async fn replace_all(
        &self,
        _records: Vec<((Group, RecordId), LocalRecord)>,
    ) -> Result<(), SyncError> {
        Err(SyncError::Transport("atomic replace unsupported".into()))
    }
    /// Loads every persisted record. Called once on engine startup.
    async fn load_all(&self) -> Result<Vec<((Group, RecordId), LocalRecord)>, SyncError>;

    /// Persists a single record (overwriting any previous version).
    async fn upsert(
        &self,
        group: Group,
        id: RecordId,
        record: &LocalRecord,
    ) -> Result<(), SyncError>;
}

/// Key-value local state store for `OplogDriver` metadata (cursors, ownSeq, journals).
pub trait OplogStateStore: Send + Sync {
    fn get_state(&self, key: &str) -> Result<Option<serde_json::Value>, SyncError>;
    fn set_state(&self, key: &str, value: &serde_json::Value) -> Result<(), SyncError>;
    fn set_state_batch(&self, items: &[(&str, serde_json::Value)]) -> Result<(), SyncError> {
        for (k, v) in items {
            self.set_state(k, v)?;
        }
        Ok(())
    }
}

/// Read or atomically create a device identity outside the remote working tree.
/// Caller serializes configuration; malformed metadata is never silently reset.
pub fn atomic_local_write(path: &Path, bytes: &[u8]) -> Result<(), SyncError> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io_err)?;
    }
    let tmp = path.with_extension("transaction.tmp");
    let mut file = std::fs::File::create(&tmp).map_err(io_err)?;
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    std::fs::rename(tmp, path).map_err(io_err)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)
            .and_then(|f| f.sync_all())
            .map_err(io_err)?;
    }
    Ok(())
}

pub fn recover_rejoin(path: &Path) -> Result<(), SyncError> {
    let marker = path.join("rejoin-pending.json");
    let bytes = match std::fs::read(&marker) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_err(e)),
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(json_err)?;
    let id: Uuid = serde_json::from_value(value["deviceId"].clone()).map_err(json_err)?;
    atomic_local_write(
        &path.join("oplog.json"),
        &serde_json::to_vec(&value["state"]).map_err(json_err)?,
    )?;
    atomic_local_write(&path.join("device-id"), id.to_string().as_bytes())?;
    std::fs::remove_file(marker).map_err(io_err)
}

pub fn device_identity(path: &Path, requested: Option<Uuid>) -> Result<Uuid, SyncError> {
    std::fs::create_dir_all(path).map_err(io_err)?;
    recover_rejoin(path)?;
    let file = path.join("device-id");
    match std::fs::read_to_string(&file) {
        Ok(value) => {
            let id = Uuid::parse_str(value.trim()).map_err(|e| SyncError::Crypto(e.to_string()))?;
            if requested.is_some_and(|r| r != id) {
                return Err(SyncError::Transport(
                    "device id override conflicts with persisted identity".into(),
                ));
            }
            Ok(id)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let id = requested.unwrap_or_else(Uuid::new_v4);
            std::fs::write(&file, id.to_string()).map_err(io_err)?;
            Ok(id)
        }
        Err(e) => Err(io_err(e)),
    }
}

fn io_err(e: std::io::Error) -> SyncError {
    SyncError::Transport(format!("io: {e}"))
}

fn json_err(e: serde_json::Error) -> SyncError {
    SyncError::Crypto(format!("json: {e}"))
}
