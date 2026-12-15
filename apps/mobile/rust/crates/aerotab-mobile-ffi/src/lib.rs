//! UniFFI FFI entrypoint for AeroTab Android.

#![allow(clippy::too_many_arguments)]

uniffi::setup_scaffolding!();

pub mod diagnostics;
pub mod forward;
pub mod profiles;
pub mod remote_desktop;
pub mod sftp;
pub mod snippets;
pub mod ssh;
pub mod storage;
pub mod sync;
pub mod vault;

use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;

use aerotab_shared::ssh::tunnel::TunnelManager;
use aerotab_shared::sync::crypto::KdfParams;
use aerotab_shared::sync::LocalRecord;
use aerotab_shared::vault::{EntryKind, VaultEntry, VaultLookup};

use diagnostics::DiagnosticEntry;
use forward::{ActiveTunnelInfo, ForwardingRuleRecord};
use profiles::{HostGroupNode, ProfileSummary, RemoteDesktopProfileDraft, SshProfileDraft};
use remote_desktop::{MobileRemoteSession, RemoteDesktopCallback};
use sftp::MobileSftpSession;
use snippets::SnippetRecord;
use ssh::{
    AuthPromptCallback, HostKeyCallback, KnownHostEntry, MobileSshSession, TerminalOutputCallback,
};
use storage::{MobileDb, StorageError};
use sync::{
    DriveTokenCallback, MobileConflictResolution, MobileSyncManager, SyncConflictInfo,
    SyncCycleReport, SyncPeerInfo, SyncPreviewStats,
};
use vault::MobileVault;

// `LocalRecord` used inside `sync` module cleanly; keep import check quiet if unused at root.
const _: Option<LocalRecord> = None;

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum FfiError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("vault error: {0}")]
    Vault(String),
    #[error("sync error: {0}")]
    Sync(String),
    #[error("ssh error: {0}")]
    Ssh(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("session is closed")]
    SessionClosed,
}

impl From<StorageError> for FfiError {
    fn from(e: StorageError) -> Self {
        FfiError::Storage(e.to_string())
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct VaultEntryMetaRecord {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub username: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct VaultEntryDetail {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub username: Option<String>,
    pub secret: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct VaultEntryDraft {
    pub id: Option<String>,
    pub label: String,
    /// One of `"password"`, `"note"`, `"token"`, `"key"`.
    pub kind: String,
    pub username: Option<String>,
    pub secret: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncTargetSummary {
    pub backend_kind: String,
    pub protocol: u32,
    pub endpoint: String,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub prefix: Option<String>,
    pub username: Option<String>,
}

#[derive(uniffi::Object)]
pub struct MobileCore {
    runtime: tokio::runtime::Runtime,
    db: Arc<MobileDb>,
    vault: Arc<MobileVault>,
    sync: Arc<MobileSyncManager>,
    tunnels: Arc<TunnelManager>,
}

impl MobileCore {
    /// Internal test constructor allowing fast Argon2 parameters.
    pub fn open_with_kdf(data_dir: &str, kdf: KdfParams) -> Result<Arc<Self>, FfiError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| FfiError::Storage(format!("tokio runtime: {e}")))?;
        let db = Arc::new(MobileDb::open(Path::new(data_dir)).map_err(FfiError::Storage)?);
        let vault = Arc::new(MobileVault::with_kdf(db.clone(), kdf));
        let sync = Arc::new(MobileSyncManager::with_kdf(db.clone(), vault.clone(), kdf));
        let tunnels = Arc::new(TunnelManager::default());
        Ok(Arc::new(Self {
            runtime,
            db,
            vault,
            sync,
            tunnels,
        }))
    }

    pub fn sync_manager(&self) -> &Arc<MobileSyncManager> {
        &self.sync
    }

    pub fn vault_handle(&self) -> &Arc<MobileVault> {
        &self.vault
    }

    pub fn runtime_handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }
}

#[uniffi::export]
impl MobileCore {
    #[uniffi::constructor]
    pub fn open(data_dir: String) -> Result<Arc<Self>, FfiError> {
        Self::open_with_kdf(&data_dir, KdfParams::default())
    }

    // ---- Vault ----

    pub fn is_vault_initialized(&self) -> Result<bool, FfiError> {
        self.vault
            .is_initialized()
            .map_err(|e| FfiError::Vault(e.to_string()))
    }

    pub fn is_vault_unlocked(&self) -> bool {
        self.runtime.block_on(self.vault.is_unlocked())
    }

    pub fn init_vault(&self, master_password: String) -> Result<(), FfiError> {
        self.runtime
            .block_on(self.vault.init(&master_password))
            .map_err(|e| FfiError::Vault(e.to_string()))
    }

    pub fn unlock_vault(&self, master_password: String) -> Result<(), FfiError> {
        self.runtime
            .block_on(self.vault.unlock(&master_password))
            .map_err(|e| FfiError::Vault(e.to_string()))
    }

    pub fn unlock_vault_with_dek(&self, dek: Vec<u8>) -> Result<(), FfiError> {
        self.runtime
            .block_on(self.vault.unlock_with_dek(&dek))
            .map_err(|e| FfiError::Vault(e.to_string()))
    }

    pub fn export_vault_dek(&self) -> Result<Vec<u8>, FfiError> {
        self.runtime
            .block_on(self.vault.export_dek_if_unlocked())
            .map_err(|e| FfiError::Vault(e.to_string()))
    }

    pub fn rekey_vault(&self, old_password: String, new_password: String) -> Result<(), FfiError> {
        self.runtime
            .block_on(self.vault.rekey(&old_password, &new_password))
            .map_err(|e| FfiError::Vault(e.to_string()))
    }

    pub fn lock_vault(&self) {
        self.runtime.block_on(self.vault.lock());
    }

    pub fn list_vault_entries(&self) -> Result<Vec<VaultEntryMetaRecord>, FfiError> {
        let metas = self
            .runtime
            .block_on(self.vault.list_metas())
            .map_err(|e| FfiError::Vault(e.to_string()))?;
        Ok(metas
            .into_iter()
            .map(|m| VaultEntryMetaRecord {
                id: m.id,
                label: m.label,
                kind: entry_kind_to_str(&m.kind),
                username: m.username,
            })
            .collect())
    }

    pub fn get_vault_entry_secret(&self, id: String) -> Result<VaultEntryDetail, FfiError> {
        let entry = self
            .runtime
            .block_on(self.vault.get_entry(&id))
            .map_err(|e| FfiError::Vault(e.to_string()))?;
        Ok(VaultEntryDetail {
            id: entry.id,
            label: entry.label,
            kind: entry_kind_to_str(&entry.kind),
            username: entry.username,
            secret: entry.secret,
        })
    }

    pub fn upsert_vault_entry(
        &self,
        draft: VaultEntryDraft,
    ) -> Result<VaultEntryMetaRecord, FfiError> {
        let id = draft
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let kind = parse_entry_kind(&draft.kind)?;
        let entry = VaultEntry {
            id: id.clone(),
            label: draft.label,
            kind: kind.clone(),
            username: draft.username,
            secret: draft.secret,
        };
        self.runtime
            .block_on(self.vault.upsert(&entry))
            .map_err(|e| FfiError::Vault(e.to_string()))?;
        Ok(VaultEntryMetaRecord {
            id,
            label: entry.label,
            kind: entry_kind_to_str(&kind),
            username: entry.username,
        })
    }

    pub fn import_pem_key(
        &self,
        label: String,
        pem_text: String,
        passphrase: Option<String>,
    ) -> Result<VaultEntryMetaRecord, FfiError> {
        let meta = self
            .runtime
            .block_on(
                self.vault
                    .import_pem_key(label, pem_text, passphrase.as_deref()),
            )
            .map_err(|e| FfiError::Vault(e.to_string()))?;
        Ok(VaultEntryMetaRecord {
            id: meta.id,
            label: meta.label,
            kind: entry_kind_to_str(&meta.kind),
            username: meta.username,
        })
    }

    pub fn delete_vault_entry(&self, id: String) -> Result<(), FfiError> {
        self.runtime
            .block_on(self.vault.delete(&id, Utc::now().timestamp_millis()))
            .map_err(|e| FfiError::Vault(e.to_string()))
    }

    // ---- Profiles ----

    pub fn list_profiles(&self) -> Result<Vec<ProfileSummary>, FfiError> {
        Ok(profiles::list_profile_summaries(&self.db)?)
    }

    pub fn list_host_groups(&self) -> Result<Vec<HostGroupNode>, FfiError> {
        let list = profiles::list_profile_summaries(&self.db)?;
        Ok(profiles::group_profile_summaries(&list))
    }

    pub fn upsert_ssh_profile(&self, draft: SshProfileDraft) -> Result<ProfileSummary, FfiError> {
        Ok(profiles::upsert_ssh_profile_lossless(&self.db, draft)?)
    }

    pub fn upsert_remote_profile(
        &self,
        draft: RemoteDesktopProfileDraft,
    ) -> Result<ProfileSummary, FfiError> {
        Ok(profiles::upsert_remote_profile_lossless(&self.db, draft)?)
    }

    pub fn open_remote_desktop(
        &self,
        profile_id: String,
        password_override: Option<String>,
        override_ignore_cert: Option<bool>,
        width: u16,
        height: u16,
        callback: Box<dyn RemoteDesktopCallback>,
        host_key_cb: Option<Box<dyn HostKeyCallback>>,
    ) -> Result<Arc<MobileRemoteSession>, FfiError> {
        let verifier: Option<Arc<dyn aerotab_shared::ssh::HostKeyVerifier>> = Some(Arc::new(
            ssh::DbHostKeyVerifier::new(self.db.clone(), host_key_cb.map(Arc::from)),
        ));
        self.runtime.block_on(remote_desktop::open_remote_desktop(
            self.db.clone(),
            self.vault.clone(),
            self.tunnels.clone(),
            self.runtime.handle().clone(),
            profile_id,
            password_override,
            override_ignore_cert,
            width,
            height,
            Arc::from(callback),
            verifier,
        ))
    }

    pub fn delete_profile(&self, id: String) -> Result<(), FfiError> {
        Ok(profiles::delete_profile(
            &self.db,
            &id,
            Utc::now().timestamp_millis(),
        )?)
    }

    pub fn bind_local_key_override(
        &self,
        profile_id: String,
        key_path_hash: String,
        vault_entry_id: String,
        passphrase_entry_id: Option<String>,
    ) -> Result<(), FfiError> {
        let pid = Uuid::parse_str(&profile_id)
            .map_err(|e| FfiError::InvalidInput(format!("invalid profile id: {e}")))?;
        self.db
            .set_key_override(
                pid,
                &key_path_hash,
                &vault_entry_id,
                passphrase_entry_id.as_deref(),
            )
            .map_err(FfiError::Storage)
    }

    pub fn clear_local_key_overrides(&self, profile_id: String) -> Result<(), FfiError> {
        let pid = Uuid::parse_str(&profile_id)
            .map_err(|e| FfiError::InvalidInput(format!("invalid profile id: {e}")))?;
        self.db
            .clear_key_overrides_for_profile(pid)
            .map_err(FfiError::Storage)
    }

    // ---- SSH & SFTP & KnownHosts ----

    pub fn connect_ssh(
        &self,
        profile_id: String,
        cols: u32,
        rows: u32,
        host_key_cb: Option<Box<dyn HostKeyCallback>>,
        auth_prompt_cb: Option<Box<dyn AuthPromptCallback>>,
        output_cb: Box<dyn TerminalOutputCallback>,
    ) -> Result<Arc<MobileSshSession>, FfiError> {
        let handle = self.runtime.handle().clone();
        self.runtime.block_on(ssh::connect_ssh_session(
            handle,
            &self.db,
            &self.vault,
            &profile_id,
            cols,
            rows,
            host_key_cb.map(Arc::from),
            auth_prompt_cb.map(Arc::from),
            Arc::from(output_cb),
        ))
    }

    pub fn open_sftp(
        &self,
        profile_id: String,
        host_key_cb: Option<Box<dyn HostKeyCallback>>,
    ) -> Result<Arc<MobileSftpSession>, FfiError> {
        let handle = self.runtime.handle().clone();
        self.runtime.block_on(sftp::open_sftp_session(
            handle,
            &self.db,
            &self.vault,
            &profile_id,
            host_key_cb.map(Arc::from),
        ))
    }

    pub fn list_known_hosts(&self) -> Result<Vec<KnownHostEntry>, FfiError> {
        ssh::list_known_hosts(&self.db)
    }

    pub fn delete_known_host(&self, host_port: String) -> Result<(), FfiError> {
        ssh::delete_known_host(&self.db, &host_port)
    }

    // ---- Sync ----

    pub fn configure_webdav_sync(
        &self,
        url: String,
        username: String,
        password: String,
        sync_password: String,
        protocol: u32,
    ) -> Result<(), FfiError> {
        self.runtime.block_on(self.sync.configure_webdav(
            &url,
            &username,
            &password,
            &sync_password,
            protocol,
        ))
    }

    pub fn configure_s3_sync(
        &self,
        endpoint: String,
        region: String,
        bucket: String,
        prefix: String,
        access_key_id: String,
        secret_access_key: String,
        session_token: Option<String>,
        path_style: bool,
        sync_password: String,
        protocol: u32,
    ) -> Result<(), FfiError> {
        self.runtime.block_on(self.sync.configure_s3(
            &endpoint,
            &region,
            &bucket,
            &prefix,
            &access_key_id,
            &secret_access_key,
            session_token,
            path_style,
            &sync_password,
            protocol,
        ))
    }

    pub fn configure_drive_sync(
        &self,
        prefix: String,
        token_cb: Box<dyn DriveTokenCallback>,
        sync_password: String,
        protocol: u32,
    ) -> Result<(), FfiError> {
        self.runtime.block_on(self.sync.configure_drive(
            &prefix,
            Arc::from(token_cb),
            &sync_password,
            protocol,
        ))
    }

    pub fn is_sync_configured(&self) -> bool {
        self.runtime.block_on(self.sync.is_configured())
    }

    pub fn get_sync_descriptor(&self) -> Result<Option<SyncTargetSummary>, FfiError> {
        Ok(self.sync.load_descriptor()?.map(|d| SyncTargetSummary {
            backend_kind: d.backend_kind,
            protocol: d.protocol,
            endpoint: d.endpoint,
            bucket: d.bucket,
            region: d.region,
            prefix: d.prefix,
            username: d.username,
        }))
    }

    pub fn get_device_id(&self) -> Result<String, FfiError> {
        self.db
            .get_or_create_device_id()
            .map(|u| u.to_string())
            .map_err(FfiError::Storage)
    }

    pub fn sync_preview(&self) -> Result<SyncPreviewStats, FfiError> {
        self.runtime.block_on(self.sync.preview())
    }

    pub fn sync_now(&self) -> Result<SyncCycleReport, FfiError> {
        self.runtime.block_on(self.sync.sync_now())
    }

    pub fn list_conflicts(&self) -> Result<Vec<SyncConflictInfo>, FfiError> {
        self.runtime.block_on(self.sync.list_conflicts())
    }

    pub fn resolve_conflict(
        &self,
        conflict_id: String,
        resolution: MobileConflictResolution,
    ) -> Result<(), FfiError> {
        self.runtime
            .block_on(self.sync.resolve_conflict(&conflict_id, resolution))
    }

    pub fn list_sync_peers(&self) -> Result<Vec<SyncPeerInfo>, FfiError> {
        self.runtime.block_on(self.sync.list_peers())
    }

    pub fn retire_sync_device(&self, device_id: String) -> Result<(), FfiError> {
        self.runtime.block_on(self.sync.retire_device(&device_id))
    }

    pub fn rejoin_sync_device(&self) -> Result<String, FfiError> {
        self.runtime.block_on(self.sync.rejoin_device())
    }

    // ---- Port Forwarding ----

    pub fn list_forwarding_rules(&self) -> Result<Vec<ForwardingRuleRecord>, FfiError> {
        Ok(forward::list_forwarding_rules(&self.db)?)
    }

    pub fn upsert_forwarding_rule(
        &self,
        rule: ForwardingRuleRecord,
    ) -> Result<ForwardingRuleRecord, FfiError> {
        Ok(forward::upsert_forwarding_rule(&self.db, rule)?)
    }

    pub fn delete_forwarding_rule(&self, id: String) -> Result<(), FfiError> {
        Ok(forward::delete_forwarding_rule(&self.db, &id)?)
    }

    pub fn start_forward(
        &self,
        rule_id: String,
        host_key_cb: Option<Box<dyn HostKeyCallback>>,
    ) -> Result<ActiveTunnelInfo, FfiError> {
        let rules = forward::list_forwarding_rules(&self.db)?;
        let rule = rules
            .into_iter()
            .find(|r| r.id == rule_id)
            .ok_or_else(|| FfiError::InvalidInput("forwarding rule not found".into()))?;
        let verifier: Arc<dyn aerotab_shared::ssh::HostKeyVerifier> = Arc::new(
            ssh::DbHostKeyVerifier::new(self.db.clone(), host_key_cb.map(Arc::from)),
        );
        self.runtime
            .block_on(forward::start_forward_rule(
                &self.db,
                &self.vault,
                &self.tunnels,
                &rule,
                Some(verifier),
            ))
            .map_err(FfiError::Ssh)
    }

    pub fn stop_forward(&self, tunnel_id: String) -> Result<bool, FfiError> {
        self.runtime
            .block_on(forward::stop_forward(&self.tunnels, &tunnel_id))
            .map_err(FfiError::Ssh)
    }

    pub fn list_active_forwards(&self) -> Vec<ActiveTunnelInfo> {
        self.runtime
            .block_on(forward::list_active_forwards(&self.tunnels))
    }

    // ---- Snippets ----

    pub fn list_snippets(&self) -> Result<Vec<SnippetRecord>, FfiError> {
        Ok(snippets::list_snippets(&self.db)?)
    }

    pub fn upsert_snippet(&self, rec: SnippetRecord) -> Result<SnippetRecord, FfiError> {
        Ok(snippets::upsert_snippet(&self.db, rec)?)
    }

    pub fn delete_snippet(&self, id: String) -> Result<(), FfiError> {
        Ok(snippets::delete_snippet(&self.db, &id)?)
    }

    // ---- Diagnostics & Preferences ----

    pub fn list_diagnostics(&self) -> Result<Vec<DiagnosticEntry>, FfiError> {
        diagnostics::list_rows(&self.db.conn).map_err(FfiError::Storage)
    }

    pub fn clear_diagnostics(&self) -> Result<(), FfiError> {
        diagnostics::clear_rows(&self.db.conn).map_err(FfiError::Storage)
    }

    pub fn record_diagnostic(
        &self,
        source: String,
        code: String,
        message: String,
    ) -> Result<(), FfiError> {
        diagnostics::record_row(&self.db.conn, &source, &code, &message).map_err(FfiError::Storage)
    }

    pub fn set_pref(&self, key: String, value: String) -> Result<(), FfiError> {
        self.db
            .set_meta(&format!("pref.{key}"), &value)
            .map_err(FfiError::Storage)
    }

    pub fn get_pref(&self, key: String) -> Result<Option<String>, FfiError> {
        self.db
            .get_meta(&format!("pref.{key}"))
            .map_err(FfiError::Storage)
    }
}

fn entry_kind_to_str(kind: &EntryKind) -> String {
    match kind {
        EntryKind::Password => "password",
        EntryKind::Note => "note",
        EntryKind::Token => "token",
        EntryKind::Key => "key",
    }
    .to_string()
}

fn parse_entry_kind(raw: &str) -> Result<EntryKind, FfiError> {
    match raw {
        "password" => Ok(EntryKind::Password),
        "note" => Ok(EntryKind::Note),
        "token" => Ok(EntryKind::Token),
        "key" => Ok(EntryKind::Key),
        other => Err(FfiError::InvalidInput(format!(
            "invalid vault kind: {other}"
        ))),
    }
}
