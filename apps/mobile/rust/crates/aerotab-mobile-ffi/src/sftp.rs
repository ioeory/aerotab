//! SFTP browser session and streaming upload/download with progress & cancellation.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use aerotab_shared::ssh::sftp::{Sftp, SftpEntry, SftpKind, SftpOpenOptions};
use aerotab_shared::ssh::{HostKeyVerifier, SshTransportSettings};

use crate::diagnostics;
use crate::profiles::resolve_connectable_ssh_profile;
use crate::ssh::{DbHostKeyVerifier, HostKeyCallback};
use crate::storage::MobileDb;
use crate::vault::MobileVault;

const MAX_EDITABLE_TEXT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteFileEntry {
    pub name: String,
    /// One of `"file"`, `"dir"`, `"symlink"`, `"other"`.
    pub kind: String,
    pub size: u64,
    pub mode: u32,
    pub mtime: Option<i64>,
    pub owner: Option<String>,
}

impl From<SftpEntry> for RemoteFileEntry {
    fn from(e: SftpEntry) -> Self {
        let kind = match e.kind {
            SftpKind::File => "file",
            SftpKind::Dir => "dir",
            SftpKind::Symlink => "symlink",
            SftpKind::Other => "other",
        }
        .to_string();
        Self {
            name: e.name,
            kind,
            size: e.size,
            mode: e.mode,
            mtime: e.mtime,
            owner: e.owner,
        }
    }
}

#[uniffi::export(callback_interface)]
pub trait TransferProgressCallback: Send + Sync + 'static {
    fn on_progress(&self, transfer_id: String, transferred: u64, total: u64);
}

#[derive(uniffi::Object)]
pub struct MobileSftpSession {
    runtime: tokio::runtime::Handle,
    db: Arc<MobileDb>,
    sftp: Arc<Mutex<Option<Sftp>>>,
    transfers: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

#[uniffi::export]
impl MobileSftpSession {
    pub fn canonicalize(&self, path: String) -> Result<String, crate::FfiError> {
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            client
                .canonicalize(&path)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))
        })
    }

    pub fn list_dir(&self, path: String) -> Result<Vec<RemoteFileEntry>, crate::FfiError> {
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            let mut entries = client
                .read_dir(&path)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))?;
            entries.sort_by(|a, b| {
                let a_dir = matches!(a.kind, SftpKind::Dir);
                let b_dir = matches!(b.kind, SftpKind::Dir);
                b_dir
                    .cmp(&a_dir)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            Ok(entries.into_iter().map(RemoteFileEntry::from).collect())
        })
    }

    pub fn stat(&self, path: String) -> Result<RemoteFileEntry, crate::FfiError> {
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            let entry = client
                .stat(&path)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))?;
            Ok(RemoteFileEntry::from(entry))
        })
    }

    pub fn mkdir(&self, path: String) -> Result<(), crate::FfiError> {
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            client
                .mkdir(&path)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))
        })
    }

    pub fn rename(&self, from: String, to: String) -> Result<(), crate::FfiError> {
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            client
                .rename(&from, &to)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))
        })
    }

    pub fn remove(&self, path: String, is_dir: bool) -> Result<(), crate::FfiError> {
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            if is_dir {
                client.remove_dir(&path).await
            } else {
                client.remove_file(&path).await
            }
            .map_err(|e| crate::FfiError::Ssh(e.to_string()))
        })
    }

    pub fn read_text_small(&self, path: String) -> Result<String, crate::FfiError> {
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            let meta = client
                .stat(&path)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))?;
            if meta.size as usize > MAX_EDITABLE_TEXT_BYTES {
                return Err(crate::FfiError::InvalidInput(format!(
                    "file exceeds 512 KiB text edit limit ({} bytes)",
                    meta.size
                )));
            }
            let bytes = client
                .read_file(&path)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))?;
            if bytes.len() > MAX_EDITABLE_TEXT_BYTES {
                return Err(crate::FfiError::InvalidInput(
                    "file exceeds 512 KiB text edit limit".into(),
                ));
            }
            String::from_utf8(bytes)
                .map_err(|_| crate::FfiError::InvalidInput("file is not valid UTF-8".into()))
        })
    }

    pub fn write_text_small(&self, path: String, content: String) -> Result<(), crate::FfiError> {
        if content.len() > MAX_EDITABLE_TEXT_BYTES {
            return Err(crate::FfiError::InvalidInput(
                "content exceeds 512 KiB text edit limit".into(),
            ));
        }
        let sftp = self.require_sftp()?;
        self.runtime.block_on(async move {
            let guard = sftp.lock().await;
            let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
            client
                .write_file(&path, content.as_bytes())
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))
        })
    }

    pub fn download_file(
        &self,
        transfer_id: String,
        remote_path: String,
        local_path: String,
        progress_cb: Option<Box<dyn TransferProgressCallback>>,
    ) -> Result<u64, crate::FfiError> {
        let sftp = self.require_sftp()?;
        let transfers = self.transfers.clone();
        let db = self.db.clone();
        let cb: Option<Arc<dyn TransferProgressCallback>> = progress_cb.map(Arc::from);
        self.runtime.block_on(async move {
            let token = CancellationToken::new();
            transfers
                .lock()
                .await
                .insert(transfer_id.clone(), token.clone());
            let res = {
                let guard = sftp.lock().await;
                let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
                client
                    .download_to_local(
                        &remote_path,
                        Path::new(&local_path),
                        0,
                        true,
                        Some(&token),
                        |done, total| {
                            if let Some(ref c) = cb {
                                c.on_progress(transfer_id.clone(), done, total);
                            }
                        },
                    )
                    .await
            };
            transfers.lock().await.remove(&transfer_id);
            match res {
                Ok((bytes, _)) => Ok(bytes),
                Err(e) => {
                    let _ = diagnostics::record_row(&db.conn, "sftp", "download", &e.to_string());
                    Err(crate::FfiError::Ssh(e.to_string()))
                }
            }
        })
    }

    pub fn upload_file(
        &self,
        transfer_id: String,
        local_path: String,
        remote_path: String,
        progress_cb: Option<Box<dyn TransferProgressCallback>>,
    ) -> Result<u64, crate::FfiError> {
        let sftp = self.require_sftp()?;
        let transfers = self.transfers.clone();
        let db = self.db.clone();
        let cb: Option<Arc<dyn TransferProgressCallback>> = progress_cb.map(Arc::from);
        self.runtime.block_on(async move {
            let token = CancellationToken::new();
            transfers
                .lock()
                .await
                .insert(transfer_id.clone(), token.clone());
            let res = {
                let guard = sftp.lock().await;
                let client = guard.as_ref().ok_or(crate::FfiError::SessionClosed)?;
                client
                    .upload_from_local(
                        Path::new(&local_path),
                        &remote_path,
                        0,
                        true,
                        Some(&token),
                        |done, total| {
                            if let Some(ref c) = cb {
                                c.on_progress(transfer_id.clone(), done, total);
                            }
                        },
                    )
                    .await
            };
            transfers.lock().await.remove(&transfer_id);
            match res {
                Ok((bytes, _)) => Ok(bytes),
                Err(e) => {
                    let _ = diagnostics::record_row(&db.conn, "sftp", "upload", &e.to_string());
                    Err(crate::FfiError::Ssh(e.to_string()))
                }
            }
        })
    }

    pub fn cancel_transfer(&self, transfer_id: String) -> bool {
        let transfers = self.transfers.clone();
        self.runtime.block_on(async move {
            if let Some(tok) = transfers.lock().await.get(&transfer_id) {
                tok.cancel();
                true
            } else {
                false
            }
        })
    }

    pub fn disconnect(&self) {
        let sftp = self.sftp.clone();
        let transfers = self.transfers.clone();
        self.runtime.block_on(async move {
            for (_id, tok) in transfers.lock().await.drain() {
                tok.cancel();
            }
            *sftp.lock().await = None;
        });
    }
}

impl MobileSftpSession {
    fn require_sftp(&self) -> Result<Arc<Mutex<Option<Sftp>>>, crate::FfiError> {
        Ok(self.sftp.clone())
    }
}

pub async fn open_sftp_session(
    runtime: tokio::runtime::Handle,
    db: &Arc<MobileDb>,
    vault: &Arc<MobileVault>,
    profile_id: &str,
    host_key_cb: Option<Arc<dyn HostKeyCallback>>,
) -> Result<Arc<MobileSftpSession>, crate::FfiError> {
    let pid = Uuid::parse_str(profile_id)
        .map_err(|e| crate::FfiError::InvalidInput(format!("invalid profile id: {e}")))?;
    let (_profile, ssh) = resolve_connectable_ssh_profile(db, Some(vault.as_ref()), pid)
        .await
        .map_err(crate::FfiError::Ssh)?;
    let verifier: Arc<dyn HostKeyVerifier> =
        Arc::new(DbHostKeyVerifier::new(db.clone(), host_key_cb));
    let client = Sftp::open_with_verifier(
        &ssh,
        None,
        Some(verifier),
        SftpOpenOptions::default(),
        SshTransportSettings::default(),
    )
    .await
    .map_err(|e| {
        let _ = diagnostics::record_row(&db.conn, "sftp", "open", &e.to_string());
        crate::FfiError::Ssh(e.to_string())
    })?;

    Ok(Arc::new(MobileSftpSession {
        runtime,
        db: db.clone(),
        sftp: Arc::new(Mutex::new(Some(client))),
        transfers: Arc::new(Mutex::new(HashMap::new())),
    }))
}
