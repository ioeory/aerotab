//! Desktop persistence adapters (`sled` + `SettingsStore`) for the sync engine.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

pub use aerotab_shared::sync::persistence::{
    atomic_local_write, device_identity, recover_rejoin, OplogStateStore, SyncStore,
};

use super::engine::LocalRecord;
use super::{Group, OplogDriver, RecordId, SyncError};

/// Adapter wrapping `SettingsStore` as an [`OplogStateStore`].
pub struct SettingsOplogStateStore(pub crate::settings::SettingsStore);

impl OplogStateStore for SettingsOplogStateStore {
    fn get_state(&self, key: &str) -> Result<Option<serde_json::Value>, SyncError> {
        self.0
            .local_get(key)
            .map_err(|e| SyncError::Transport(e.to_string()))
    }

    fn set_state(&self, key: &str, value: &serde_json::Value) -> Result<(), SyncError> {
        self.0
            .local_set(key, value)
            .map_err(|e| SyncError::Transport(e.to_string()))
    }

    fn set_state_batch(&self, items: &[(&str, serde_json::Value)]) -> Result<(), SyncError> {
        self.0
            .local_set_batch(items)
            .map_err(|e| SyncError::Transport(e.to_string()))
    }
}

pub trait OplogDriverSettingsExt: Sized {
    fn with_settings(self, settings: crate::settings::SettingsStore) -> Result<Self, SyncError>;
}

impl OplogDriverSettingsExt for OplogDriver {
    fn with_settings(self, settings: crate::settings::SettingsStore) -> Result<Self, SyncError> {
        self.with_state_store(Arc::new(SettingsOplogStateStore(settings)))
    }
}

/// Local-only settings tree adapter, used when no explicit state directory exists.
pub struct SettingsSyncStore(pub crate::settings::SettingsStore);

#[async_trait]
impl SyncStore for SettingsSyncStore {
    async fn replace_all(
        &self,
        records: Vec<((Group, RecordId), LocalRecord)>,
    ) -> Result<(), SyncError> {
        self.0
            .local_set(
                "sync.records",
                &serde_json::to_value(records).map_err(json_err)?,
            )
            .map_err(|e| SyncError::Transport(e.to_string()))
    }
    async fn load_all(&self) -> Result<Vec<((Group, RecordId), LocalRecord)>, SyncError> {
        let value = self
            .0
            .local_get("sync.records")
            .map_err(|e| SyncError::Transport(e.to_string()))?;
        value
            .map(|v| serde_json::from_value(v).map_err(json_err))
            .unwrap_or_else(|| Ok(Vec::new()))
    }
    async fn upsert(
        &self,
        group: Group,
        id: RecordId,
        record: &LocalRecord,
    ) -> Result<(), SyncError> {
        let mut records = self.load_all().await?;
        records.retain(|(key, _)| *key != (group, id));
        records.push(((group, id), record.clone()));
        self.0
            .local_set(
                "sync.records",
                &serde_json::to_value(records).map_err(json_err)?,
            )
            .map_err(|e| SyncError::Transport(e.to_string()))
    }
}

fn key_for(group: Group, id: RecordId) -> String {
    format!("{}/{}", group.as_str(), id.0)
}

fn parse_key(key: &str) -> Option<(Group, RecordId)> {
    let (g, r) = key.split_once('/')?;
    let group = Group::from_slug(g)?;
    let uuid = Uuid::parse_str(r).ok()?;
    Some((group, RecordId(uuid)))
}

fn io_err(e: std::io::Error) -> SyncError {
    SyncError::Transport(format!("io: {e}"))
}

fn sled_err(e: sled::Error) -> SyncError {
    SyncError::Transport(format!("sled: {e}"))
}

fn json_err(e: serde_json::Error) -> SyncError {
    SyncError::Crypto(format!("json: {e}"))
}

/// `sled`-backed implementation.
#[derive(Clone)]
pub struct SledStore {
    inner: Arc<SledInner>,
}

struct SledInner {
    db: sled::Db,
    #[allow(dead_code)]
    path: PathBuf,
}

impl SledStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SyncError> {
        let path = path.as_ref().to_path_buf();
        std::fs::create_dir_all(&path).map_err(io_err)?;
        let db = crate::sled_snapshot::open_lean(&path).map_err(sled_err)?;
        Ok(Self {
            inner: Arc::new(SledInner { db, path }),
        })
    }
}

#[async_trait]
impl SyncStore for SledStore {
    async fn replace_all(
        &self,
        records: Vec<((Group, RecordId), LocalRecord)>,
    ) -> Result<(), SyncError> {
        let mut batch = sled::Batch::default();
        for kv in self.inner.db.iter() {
            let (key, _) = kv.map_err(sled_err)?;
            if std::str::from_utf8(&key).ok().and_then(parse_key).is_some() {
                batch.remove(key);
            }
        }
        for ((g, id), r) in records {
            batch.insert(
                key_for(g, id).as_bytes(),
                serde_json::to_vec(&r).map_err(json_err)?,
            );
        }
        self.inner.db.apply_batch(batch).map_err(sled_err)?;
        self.inner.db.flush().map_err(sled_err)?;
        Ok(())
    }
    async fn load_all(&self) -> Result<Vec<((Group, RecordId), LocalRecord)>, SyncError> {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || -> Result<_, SyncError> {
            let mut out = Vec::new();
            for kv in inner.db.iter() {
                let (k, v) = kv.map_err(sled_err)?;
                let key = std::str::from_utf8(&k)
                    .map_err(|e| SyncError::Crypto(format!("key utf8: {e}")))?;
                let Some((group, id)) = parse_key(key) else {
                    continue;
                };
                let record: LocalRecord = serde_json::from_slice(&v).map_err(json_err)?;
                out.push(((group, id), record));
            }
            Ok(out)
        })
        .await
        .map_err(|e| SyncError::Transport(format!("join: {e}")))?
    }

    async fn upsert(
        &self,
        group: Group,
        id: RecordId,
        record: &LocalRecord,
    ) -> Result<(), SyncError> {
        let key = key_for(group, id);
        let value = serde_json::to_vec(record).map_err(json_err)?;
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || -> Result<(), SyncError> {
            inner
                .db
                .insert(key.as_bytes(), value.as_slice())
                .map_err(sled_err)?;
            inner.db.flush().map_err(sled_err)?;
            Ok(())
        })
        .await
        .map_err(|e| SyncError::Transport(format!("join: {e}")))?
    }
}
