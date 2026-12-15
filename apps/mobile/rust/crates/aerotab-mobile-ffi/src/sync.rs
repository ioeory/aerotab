//! Bidirectional Connections + Credentials encrypted sync (v2 & v3, WebDAV / S3 / Google Drive)
//! with concurrent conflict staging (`KeepLocal`, `UseRemote`, `KeepCopy`).

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

use aerotab_shared::sync::backends::cloud::CloudRecords;
use aerotab_shared::sync::backends::drive::{DriveBackend, DriveTokenProvider};
use aerotab_shared::sync::backends::s3::{S3Backend, S3Config, S3Credentials};
use aerotab_shared::sync::backends::webdav::WebDavBackend;
use aerotab_shared::sync::blob::BlobStore;
use aerotab_shared::sync::crypto::KdfParams;
use aerotab_shared::sync::engine::{
    ConflictResolution, ConflictStore, PendingConflict, SyncEngine,
};
use aerotab_shared::sync::oplog::OplogDriver;
use aerotab_shared::sync::{Group, LocalRecord, RecordId};
use aerotab_shared::vault::{VaultEntry, VaultLookup};

use crate::diagnostics;
use crate::profiles::{
    ack_profile_deletion, delete_synced_profile, list_profile_deletions, list_raw_profiles,
    upsert_raw_profile,
};
use crate::storage::MobileDb;
use crate::vault::MobileVault;

pub const SUBSCRIBED_GROUPS: &[Group] = &[Group::Connections, Group::Credentials];
const META_SYNC_TARGET_DESC: &str = "sync.target_desc";

#[uniffi::export(callback_interface)]
pub trait DriveTokenCallback: Send + Sync + 'static {
    /// Returns the current OAuth access token, or `None` if unavailable/unauthenticated.
    /// Avoids returning a `#[uniffi(flat_error)]` Result across foreign callbacks, which
    /// causes UniFFI to panic with `"Can't lift flat errors"`.
    fn get_access_token(&self) -> Option<String>;
}

struct BridgeDriveTokenProvider(Arc<dyn DriveTokenCallback>);

#[async_trait]
impl DriveTokenProvider for BridgeDriveTokenProvider {
    async fn access_token(&self) -> Result<String, aerotab_shared::sync::SyncError> {
        let cb = self.0.clone();
        let token = tokio::task::spawn_blocking(move || cb.get_access_token())
            .await
            .map_err(|e| aerotab_shared::sync::SyncError::Transport(e.to_string()))?;
        token
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                aerotab_shared::sync::SyncError::Transport(
                    "Google Drive access token unavailable; authorize Google Drive or enter an OAuth access token first".into(),
                )
            })
    }
}

#[derive(Clone)]
struct ConfiguredSync {
    blobs: Arc<dyn BlobStore>,
    target_fingerprint: String,
    sync_password: Vec<u8>,
    protocol: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredSyncDescriptor {
    pub backend_kind: String,
    pub protocol: u32,
    pub endpoint: String,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub prefix: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncPreviewStats {
    pub added: u32,
    pub changed: u32,
    pub deleted: u32,
    pub publish: u32,
    pub conflicts: u32,
    pub staged_conflicts: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncCycleReport {
    pub bytes_downloaded: u64,
    pub bytes_uploaded: u64,
    pub ops_applied: u64,
    pub conflicts_staged: u32,
    pub snapshot_used: bool,
    pub compacted: bool,
    pub profiles_total: u32,
    pub vault_entries_synced: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncConflictInfo {
    pub id: String,
    pub group: String,
    pub record_id: String,
    pub title: String,
    pub local_summary: String,
    pub remote_summary: String,
    pub detected_at_ms: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncPeerInfo {
    pub device_id: String,
    pub last_seen_ms: i64,
    pub state: String,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum MobileConflictResolution {
    KeepLocal,
    UseRemote,
    KeepCopy,
}

pub struct MobileSyncManager {
    db: Arc<MobileDb>,
    vault: Arc<MobileVault>,
    kdf: KdfParams,
    configured: Mutex<Option<ConfiguredSync>>,
}

impl MobileSyncManager {
    pub fn new(db: Arc<MobileDb>, vault: Arc<MobileVault>) -> Self {
        Self::with_kdf(db, vault, KdfParams::default())
    }

    pub fn with_kdf(db: Arc<MobileDb>, vault: Arc<MobileVault>, kdf: KdfParams) -> Self {
        Self {
            db,
            vault,
            kdf,
            configured: Mutex::new(None),
        }
    }

    pub async fn configure_webdav(
        &self,
        url: &str,
        username: &str,
        password: &str,
        sync_password: &str,
        protocol: u32,
    ) -> Result<(), crate::FfiError> {
        let backend = WebDavBackend::with_auth(
            url,
            if username.is_empty() {
                None
            } else {
                Some(username.to_string())
            },
            if password.is_empty() {
                None
            } else {
                Some(password.to_string())
            },
        );
        let desc = StoredSyncDescriptor {
            backend_kind: "webdav".into(),
            protocol,
            endpoint: url.to_string(),
            bucket: None,
            region: None,
            prefix: None,
            username: Some(username.to_string()),
        };
        let fp = fingerprint(&format!("webdav:{url}:{username}"));
        self.save_configured(Arc::new(backend), desc, fp, sync_password, protocol)
            .await
    }

    pub async fn configure_s3(
        &self,
        endpoint: &str,
        region: &str,
        bucket: &str,
        prefix: &str,
        access_key_id: &str,
        secret_access_key: &str,
        session_token: Option<String>,
        path_style: bool,
        sync_password: &str,
        protocol: u32,
    ) -> Result<(), crate::FfiError> {
        let backend = S3Backend::new(
            S3Config {
                endpoint: endpoint.to_string(),
                region: region.to_string(),
                bucket: bucket.to_string(),
                prefix: prefix.to_string(),
                path_style,
            },
            S3Credentials {
                access_key_id: access_key_id.to_string(),
                secret_access_key: secret_access_key.to_string(),
                session_token,
            },
        )
        .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        let desc = StoredSyncDescriptor {
            backend_kind: "s3".into(),
            protocol,
            endpoint: endpoint.to_string(),
            bucket: Some(bucket.to_string()),
            region: Some(region.to_string()),
            prefix: Some(prefix.to_string()),
            username: None,
        };
        let fp = fingerprint(&format!("s3:{endpoint}:{bucket}:{prefix}"));
        self.save_configured(Arc::new(backend), desc, fp, sync_password, protocol)
            .await
    }

    pub async fn configure_drive(
        &self,
        prefix: &str,
        token_cb: Arc<dyn DriveTokenCallback>,
        sync_password: &str,
        protocol: u32,
    ) -> Result<(), crate::FfiError> {
        let provider: Arc<dyn DriveTokenProvider> = Arc::new(BridgeDriveTokenProvider(token_cb));
        let backend = DriveBackend::with_token_provider(prefix.to_string(), provider, None, None)
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        let desc = StoredSyncDescriptor {
            backend_kind: "drive".into(),
            protocol,
            endpoint: "google-drive-appdata".into(),
            bucket: None,
            region: None,
            prefix: Some(prefix.to_string()),
            username: None,
        };
        let fp = fingerprint(&format!("drive:appdata:{prefix}"));
        self.save_configured(Arc::new(backend), desc, fp, sync_password, protocol)
            .await
    }

    /// Directly attach an in-process BlobStore (used by Rust integration tests).
    pub async fn configure_custom_blobs(
        &self,
        blobs: Arc<dyn BlobStore>,
        target_fingerprint: &str,
        sync_password: &str,
        protocol: u32,
    ) -> Result<(), crate::FfiError> {
        self.validate_protocol(protocol)?;
        *self.configured.lock().await = Some(ConfiguredSync {
            blobs,
            target_fingerprint: target_fingerprint.to_string(),
            sync_password: sync_password.as_bytes().to_vec(),
            protocol,
        });
        Ok(())
    }

    pub async fn is_configured(&self) -> bool {
        self.configured.lock().await.is_some()
    }

    pub fn load_descriptor(&self) -> Result<Option<StoredSyncDescriptor>, crate::FfiError> {
        let raw = self
            .db
            .get_meta(META_SYNC_TARGET_DESC)
            .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub async fn preview(&self) -> Result<SyncPreviewStats, crate::FfiError> {
        let cfg = self.require_configured().await?;
        let (engine, driver, groups) = self.build_engine_and_driver(&cfg).await?;
        self.export_locals(&engine, &groups).await?;
        let preview = driver
            .preview(&engine, &groups)
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        let staged = self
            .db
            .list()
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        Ok(SyncPreviewStats {
            added: preview["added"].as_u64().unwrap_or(0) as u32,
            changed: preview["changed"].as_u64().unwrap_or(0) as u32,
            deleted: preview["deleted"].as_u64().unwrap_or(0) as u32,
            publish: preview["publish"].as_u64().unwrap_or(0) as u32,
            conflicts: preview["conflicts"].as_u64().unwrap_or(0) as u32,
            staged_conflicts: staged.len() as u32,
        })
    }

    pub async fn sync_now(&self) -> Result<SyncCycleReport, crate::FfiError> {
        let cfg = self.require_configured().await?;
        let (engine, driver, groups) = self.build_engine_and_driver(&cfg).await?;
        self.export_locals(&engine, &groups).await?;
        let vault_unlocked = self.vault.is_unlocked().await;

        let (_stats, meta) = driver.cycle(&engine, &groups).await.map_err(|e| {
            let _ = diagnostics::record_row(&self.db.conn, "sync", "cycle", &e.to_string());
            crate::FfiError::Sync(e.to_string())
        })?;

        self.import_locals(&engine, &groups).await?;

        let conflicts = self
            .db
            .list()
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        let profiles_total = list_raw_profiles(&self.db)
            .map_err(|e| crate::FfiError::Storage(e.to_string()))?
            .len() as u32;

        Ok(SyncCycleReport {
            bytes_downloaded: meta.bytes_downloaded,
            bytes_uploaded: meta.bytes_uploaded,
            ops_applied: meta.ops_applied as u64,
            conflicts_staged: conflicts.len() as u32,
            snapshot_used: meta.snapshot_used,
            compacted: meta.compacted,
            profiles_total,
            vault_entries_synced: vault_unlocked,
        })
    }

    pub async fn list_conflicts(&self) -> Result<Vec<SyncConflictInfo>, crate::FfiError> {
        let conflicts = self
            .db
            .list()
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        Ok(conflicts.into_iter().map(conflict_to_info).collect())
    }

    pub async fn resolve_conflict(
        &self,
        conflict_id: &str,
        resolution: MobileConflictResolution,
    ) -> Result<(), crate::FfiError> {
        let cfg = self.require_configured().await?;
        let conflict = self
            .db
            .get(conflict_id)
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?
            .ok_or_else(|| crate::FfiError::InvalidInput("conflict not found".into()))?;
        let (engine, _driver, _groups) = self.build_engine_and_driver(&cfg).await?;
        let res = match resolution {
            MobileConflictResolution::KeepLocal => ConflictResolution::KeepLocal,
            MobileConflictResolution::UseRemote => ConflictResolution::UseRemote,
            MobileConflictResolution::KeepCopy => ConflictResolution::KeepCopy,
        };
        let copy_id = engine
            .resolve_staged_conflict(&conflict, res)
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;

        // Apply resolved record (and optional KeepCopy duplicate) back into local SQLite stores.
        self.apply_record_to_local_store(
            conflict.group,
            conflict.record_id,
            engine.get_local(conflict.group, conflict.record_id).await,
        )
        .await?;
        if let Some(new_rid) = copy_id {
            self.apply_record_to_local_store(
                conflict.group,
                new_rid,
                engine.get_local(conflict.group, new_rid).await,
            )
            .await?;
        }
        Ok(())
    }

    pub async fn list_peers(&self) -> Result<Vec<SyncPeerInfo>, crate::FfiError> {
        let cfg = self.require_configured().await?;
        let (_engine, driver, _groups) = self.build_engine_and_driver(&cfg).await?;
        let status = driver
            .peer_status()
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        let devices = status["devices"].as_array().cloned().unwrap_or_default();
        Ok(devices
            .into_iter()
            .filter_map(|v| {
                let device_id = v["id"].as_str()?.to_string();
                let retired = v["retired"].as_bool().unwrap_or(false);
                let is_self = v["self"].as_bool().unwrap_or(false);
                let state = if retired {
                    "retired"
                } else if is_self {
                    "self"
                } else {
                    "active"
                }
                .to_string();
                Some(SyncPeerInfo {
                    device_id,
                    last_seen_ms: 0,
                    state,
                })
            })
            .collect())
    }

    pub async fn retire_device(&self, device_id: &str) -> Result<(), crate::FfiError> {
        let target = Uuid::parse_str(device_id)
            .map_err(|e| crate::FfiError::InvalidInput(format!("invalid device id: {e}")))?;
        let cfg = self.require_configured().await?;
        let (_engine, driver, _groups) = self.build_engine_and_driver(&cfg).await?;
        driver
            .retire_device(target)
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))
    }

    pub async fn rejoin_device(&self) -> Result<String, crate::FfiError> {
        let cfg = self.require_configured().await?;
        let (_engine, driver, _groups) = self.build_engine_and_driver(&cfg).await?;
        let new_id = Uuid::new_v4();
        let _next = driver
            .rejoin_successor(new_id)
            .await
            .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
        self.db
            .set_device_id(new_id)
            .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
        Ok(new_id.to_string())
    }

    async fn save_configured(
        &self,
        blobs: Arc<dyn BlobStore>,
        desc: StoredSyncDescriptor,
        target_fingerprint: String,
        sync_password: &str,
        protocol: u32,
    ) -> Result<(), crate::FfiError> {
        self.validate_protocol(protocol)?;
        let json =
            serde_json::to_string(&desc).map_err(|e| crate::FfiError::Storage(e.to_string()))?;
        self.db
            .set_meta(META_SYNC_TARGET_DESC, &json)
            .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
        *self.configured.lock().await = Some(ConfiguredSync {
            blobs,
            target_fingerprint,
            sync_password: sync_password.as_bytes().to_vec(),
            protocol,
        });
        Ok(())
    }

    fn validate_protocol(&self, protocol: u32) -> Result<(), crate::FfiError> {
        if protocol != 2 && protocol != 3 {
            return Err(crate::FfiError::InvalidInput(format!(
                "unsupported sync protocol {protocol}; expected 2 or 3"
            )));
        }
        Ok(())
    }

    async fn require_configured(&self) -> Result<ConfiguredSync, crate::FfiError> {
        self.configured
            .lock()
            .await
            .clone()
            .ok_or_else(|| crate::FfiError::Sync("sync backend is not configured".into()))
    }

    async fn build_engine_and_driver(
        &self,
        cfg: &ConfiguredSync,
    ) -> Result<(SyncEngine, OplogDriver, Vec<Group>), crate::FfiError> {
        let device_id = self
            .db
            .get_or_create_device_id()
            .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
        let groups = if self.vault.is_unlocked().await {
            vec![Group::Connections, Group::Credentials]
        } else {
            vec![Group::Connections]
        };

        let engine = SyncEngine::new(
            device_id,
            cfg.sync_password.clone(),
            self.kdf,
            Arc::new(CloudRecords(cfg.blobs.clone())),
        )
        .with_conflict_staging(self.db.clone())
        .with_store(self.db.clone())
        .await
        .map_err(|e| crate::FfiError::Sync(e.to_string()))?;

        let driver = OplogDriver::new(
            cfg.blobs.clone(),
            device_id,
            cfg.sync_password.clone(),
            self.kdf,
        )
        .with_protocol(cfg.protocol)
        .map_err(|e| crate::FfiError::Sync(e.to_string()))?
        .with_target(&cfg.target_fingerprint)
        .with_state_store(self.db.clone())
        .map_err(|e| crate::FfiError::Sync(e.to_string()))?
        .with_conflict_store(self.db.clone())
        .with_subscribed_groups(groups.clone());

        Ok((engine, driver, groups))
    }

    async fn export_locals(
        &self,
        engine: &SyncEngine,
        groups: &[Group],
    ) -> Result<(), crate::FfiError> {
        if groups.contains(&Group::Connections) {
            let raws =
                list_raw_profiles(&self.db).map_err(|e| crate::FfiError::Storage(e.to_string()))?;
            for (id_str, raw_json, _updated) in raws {
                if let Ok(uuid) = Uuid::parse_str(&id_str) {
                    engine
                        .put_local_if_changed(
                            Group::Connections,
                            RecordId(uuid),
                            raw_json.into_bytes(),
                        )
                        .await
                        .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
                }
            }
            for (id_str, _ts) in list_profile_deletions(&self.db)
                .map_err(|e| crate::FfiError::Storage(e.to_string()))?
            {
                if let Ok(uuid) = Uuid::parse_str(&id_str) {
                    engine
                        .delete_local(Group::Connections, RecordId(uuid))
                        .await
                        .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
                }
                let _ = ack_profile_deletion(&self.db, &id_str);
            }
        }

        if groups.contains(&Group::Credentials) && self.vault.is_unlocked().await {
            let entries = self
                .vault
                .list_entries()
                .await
                .map_err(|e| crate::FfiError::Vault(e.to_string()))?;
            for entry in entries {
                let rid = vault_record_id(&entry.id);
                let payload =
                    serde_json::to_vec(&entry).map_err(|e| crate::FfiError::Sync(e.to_string()))?;
                engine
                    .put_local_if_changed(Group::Credentials, rid, payload)
                    .await
                    .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
            }
            for (id, _ts) in self
                .vault
                .list_deletions()
                .map_err(|e| crate::FfiError::Vault(e.to_string()))?
            {
                engine
                    .delete_local(Group::Credentials, vault_record_id(&id))
                    .await
                    .map_err(|e| crate::FfiError::Sync(e.to_string()))?;
                let _ = self.vault.ack_deletion(&id);
            }
        }
        Ok(())
    }

    async fn import_locals(
        &self,
        engine: &SyncEngine,
        groups: &[Group],
    ) -> Result<(), crate::FfiError> {
        if groups.contains(&Group::Connections) {
            let snap = engine.snapshot_group(Group::Connections).await;
            let now = Utc::now().timestamp_millis();
            for (rid, rec) in snap {
                if rec.tombstone {
                    delete_synced_profile(&self.db, &rid.0.to_string())
                        .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
                } else if let Ok(raw_json) = String::from_utf8(rec.payload) {
                    upsert_raw_profile(&self.db, &rid.0.to_string(), &raw_json, now, false)
                        .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
                }
            }
        }

        if groups.contains(&Group::Credentials) && self.vault.is_unlocked().await {
            let snap = engine.snapshot_group(Group::Credentials).await;
            for (rid, rec) in snap {
                if rec.tombstone {
                    if let Ok(existing) = self.vault.list_entries().await {
                        for entry in existing {
                            if vault_record_id(&entry.id) == rid {
                                self.vault
                                    .delete_synced(&entry.id)
                                    .await
                                    .map_err(|e| crate::FfiError::Vault(e.to_string()))?;
                            }
                        }
                    }
                } else if let Ok(entry) = serde_json::from_slice::<VaultEntry>(&rec.payload) {
                    self.vault
                        .upsert(&entry)
                        .await
                        .map_err(|e| crate::FfiError::Vault(e.to_string()))?;
                }
            }
        }
        Ok(())
    }

    async fn apply_record_to_local_store(
        &self,
        group: Group,
        rid: RecordId,
        payload: Option<Vec<u8>>,
    ) -> Result<(), crate::FfiError> {
        match (group, payload) {
            (Group::Connections, None) => {
                delete_synced_profile(&self.db, &rid.0.to_string())
                    .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
            }
            (Group::Connections, Some(bytes)) => {
                if let Ok(raw_json) = String::from_utf8(bytes) {
                    upsert_raw_profile(
                        &self.db,
                        &rid.0.to_string(),
                        &raw_json,
                        Utc::now().timestamp_millis(),
                        true,
                    )
                    .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
                }
            }
            (Group::Credentials, None) if self.vault.is_unlocked().await => {
                if let Ok(existing) = self.vault.list_entries().await {
                    for entry in existing {
                        if vault_record_id(&entry.id) == rid {
                            self.vault
                                .delete_synced(&entry.id)
                                .await
                                .map_err(|e| crate::FfiError::Vault(e.to_string()))?;
                        }
                    }
                }
            }
            (Group::Credentials, Some(bytes)) if self.vault.is_unlocked().await => {
                if let Ok(entry) = serde_json::from_slice::<VaultEntry>(&bytes) {
                    self.vault
                        .upsert(&entry)
                        .await
                        .map_err(|e| crate::FfiError::Vault(e.to_string()))?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn vault_record_id(entry_id: &str) -> RecordId {
    RecordId(Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        format!("vault:{entry_id}").as_bytes(),
    ))
}

fn fingerprint(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn conflict_to_info(c: PendingConflict) -> SyncConflictInfo {
    let title = extract_record_label(c.group, &c.local, &c.remote);
    SyncConflictInfo {
        id: c.id,
        group: c.group.as_str().to_string(),
        record_id: c.record_id.0.to_string(),
        title,
        local_summary: summarize_record(c.group, &c.local),
        remote_summary: summarize_record(c.group, &c.remote),
        detected_at_ms: c.detected_at_ms,
    }
}

fn extract_record_label(group: Group, local: &LocalRecord, remote: &LocalRecord) -> String {
    for rec in [local, remote] {
        if rec.tombstone {
            continue;
        }
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&rec.payload) {
            let key = match group {
                Group::Connections => "name",
                Group::Credentials => "label",
                _ => "name",
            };
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                return s.to_string();
            }
        }
    }
    "Conflicted Item".into()
}

fn summarize_record(group: Group, rec: &LocalRecord) -> String {
    if rec.tombstone {
        return format!("Deleted (updated {})", rec.updated_at_ms);
    }
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&rec.payload) {
        match group {
            Group::Connections => {
                let name = val["name"].as_str().unwrap_or("?");
                let host = val["ssh"]["host"]
                    .as_str()
                    .or(val["rdp"]["host"].as_str())
                    .unwrap_or("?");
                let user = val["ssh"]["user"].as_str().unwrap_or("");
                if user.is_empty() {
                    format!("{name} ({host})")
                } else {
                    format!("{name} ({user}@{host})")
                }
            }
            Group::Credentials => {
                let label = val["label"].as_str().unwrap_or("?");
                let kind = val["kind"].as_str().unwrap_or("secret");
                format!("{label} [{kind}]")
            }
            _ => format!("Record ({} bytes)", rec.payload.len()),
        }
    } else {
        format!("Record ({} bytes)", rec.payload.len())
    }
}
