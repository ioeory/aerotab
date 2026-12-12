//! Interactive SSH shell sessions, SQLite known_hosts verification, and prompt callbacks.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use async_trait::async_trait;
use tokio::sync::Mutex;
use uuid::Uuid;

use aerotab_shared::ssh::known_hosts::PinnedKey;
use aerotab_shared::ssh::{
    connect_shell_with_verifier, AuthMethod, HostKeyVerifier, SshError, SshShell,
    SshTransportSettings,
};

use crate::diagnostics;
use crate::profiles::resolve_connectable_ssh_profile;
use crate::storage::MobileDb;
use crate::vault::MobileVault;

#[uniffi::export(callback_interface)]
pub trait HostKeyCallback: Send + Sync + 'static {
    fn verify_host_key(
        &self,
        host_port: String,
        key_type: String,
        fingerprint_sha256: String,
        existing_key_b64: Option<String>,
        offered_key_b64: String,
    ) -> bool;
}

#[uniffi::export(callback_interface)]
pub trait AuthPromptCallback: Send + Sync + 'static {
    fn prompt_secret(&self, prompt: String, is_passphrase: bool) -> Option<String>;
}

#[uniffi::export(callback_interface)]
pub trait TerminalOutputCallback: Send + Sync + 'static {
    fn on_output(&self, data: Vec<u8>);
    fn on_closed(&self, reason: String);
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct KnownHostEntry {
    pub host_port: String,
    pub key_type: String,
    pub key_b64: String,
}

/// HostKeyVerifier backed by SQLite `known_hosts` with interactive fallback via `HostKeyCallback`.
pub struct DbHostKeyVerifier {
    db: Arc<MobileDb>,
    callback: Option<Arc<dyn HostKeyCallback>>,
}

impl DbHostKeyVerifier {
    pub fn new(db: Arc<MobileDb>, callback: Option<Arc<dyn HostKeyCallback>>) -> Self {
        Self { db, callback }
    }
}

#[async_trait]
impl HostKeyVerifier for DbHostKeyVerifier {
    async fn verify_host_key(
        &self,
        host_port: &str,
        offered_key_b64: &str,
        offered_key_type: &str,
        fingerprint_sha256: &str,
    ) -> Result<bool, SshError> {
        let existing = self
            .db
            .get_known_host(host_port)
            .map_err(|e| SshError::Io(e.to_string()))?;

        if let Some(ref pinned) = existing {
            if pinned.key_type == offered_key_type && pinned.key_b64 == offered_key_b64 {
                return Ok(true);
            }
        }

        let Some(cb) = self.callback.clone() else {
            return Ok(false);
        };
        let hp = host_port.to_string();
        let kt = offered_key_type.to_string();
        let fp = fingerprint_sha256.to_string();
        let existing_b64 = existing.map(|p| p.key_b64);
        let offered_b64 = offered_key_b64.to_string();

        let accepted = tokio::task::spawn_blocking(move || {
            cb.verify_host_key(hp, kt, fp, existing_b64, offered_b64)
        })
        .await
        .map_err(|e| SshError::Io(format!("host key prompt failed: {e}")))?;

        if accepted {
            self.db
                .put_known_host(
                    host_port,
                    &PinnedKey {
                        key_type: offered_key_type.to_string(),
                        key_b64: offered_key_b64.to_string(),
                    },
                )
                .map_err(|e| SshError::Io(e.to_string()))?;
        }
        Ok(accepted)
    }
}

#[derive(uniffi::Object)]
pub struct MobileSshSession {
    runtime: tokio::runtime::Handle,
    shell: Arc<Mutex<Option<SshShell>>>,
    alive: Arc<AtomicBool>,
    profile_id: String,
    host_display: String,
}

#[uniffi::export]
impl MobileSshSession {
    pub fn write(&self, data: Vec<u8>) -> Result<(), crate::FfiError> {
        let shell = self.shell.clone();
        self.runtime.block_on(async move {
            let guard = shell.lock().await;
            let Some(ref sh) = *guard else {
                return Err(crate::FfiError::SessionClosed);
            };
            sh.write(&data)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))
        })
    }

    pub fn resize(&self, cols: u32, rows: u32) -> Result<(), crate::FfiError> {
        let shell = self.shell.clone();
        self.runtime.block_on(async move {
            let guard = shell.lock().await;
            let Some(ref sh) = *guard else {
                return Err(crate::FfiError::SessionClosed);
            };
            sh.resize(cols, rows)
                .await
                .map_err(|e| crate::FfiError::Ssh(e.to_string()))
        })
    }

    pub fn disconnect(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let shell = self.shell.clone();
        self.runtime.block_on(async move {
            if let Some(sh) = shell.lock().await.take() {
                let _ = sh.close().await;
            }
        });
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn profile_id(&self) -> String {
        self.profile_id.clone()
    }

    pub fn host_display(&self) -> String {
        self.host_display.clone()
    }
}

pub async fn connect_ssh_session(
    runtime: tokio::runtime::Handle,
    db: &Arc<MobileDb>,
    vault: &Arc<MobileVault>,
    profile_id: &str,
    cols: u32,
    rows: u32,
    host_key_cb: Option<Arc<dyn HostKeyCallback>>,
    auth_prompt_cb: Option<Arc<dyn AuthPromptCallback>>,
    output_cb: Arc<dyn TerminalOutputCallback>,
) -> Result<Arc<MobileSshSession>, crate::FfiError> {
    let pid = Uuid::parse_str(profile_id)
        .map_err(|e| crate::FfiError::InvalidInput(format!("invalid profile id: {e}")))?;
    let (profile, mut ssh) = resolve_connectable_ssh_profile(db, Some(vault.as_ref()), pid)
        .await
        .map_err(crate::FfiError::Ssh)?;

    // If password auth is configured with an empty inline password, prompt interactively.
    if let AuthMethod::Password { ref mut secret } = ssh.auth {
        if secret.is_empty() {
            if let Some(cb) = auth_prompt_cb.clone() {
                let prompt = format!("Password for {}@{}:{}", ssh.user, ssh.host, ssh.port);
                let entered = tokio::task::spawn_blocking(move || cb.prompt_secret(prompt, false))
                    .await
                    .map_err(|e| crate::FfiError::Ssh(e.to_string()))?;
                if let Some(pw) = entered {
                    *secret = pw;
                }
            }
        }
    }

    let verifier: Arc<dyn HostKeyVerifier> =
        Arc::new(DbHostKeyVerifier::new(db.clone(), host_key_cb));
    let connect_res = connect_shell_with_verifier(
        &ssh,
        cols.max(20),
        rows.max(5),
        None,
        Some(verifier.clone()),
        None,
        SshTransportSettings::default(),
    )
    .await;

    let mut shell = match connect_res {
        Ok(s) => s,
        Err(SshError::Auth) => {
            if let (AuthMethod::Password { ref mut secret }, Some(cb)) =
                (&mut ssh.auth, auth_prompt_cb.clone())
            {
                let prompt = format!(
                    "Authentication failed — retry password for {}@{}:{}",
                    ssh.user, ssh.host, ssh.port
                );
                let entered = tokio::task::spawn_blocking(move || cb.prompt_secret(prompt, false))
                    .await
                    .map_err(|e| crate::FfiError::Ssh(e.to_string()))?;
                if let Some(pw) = entered {
                    *secret = pw;
                    connect_shell_with_verifier(
                        &ssh,
                        cols.max(20),
                        rows.max(5),
                        None,
                        Some(verifier),
                        None,
                        SshTransportSettings::default(),
                    )
                    .await
                    .map_err(|e| {
                        let _ = diagnostics::record_row(&db.conn, "ssh", "auth", &e.to_string());
                        crate::FfiError::Ssh(e.to_string())
                    })?
                } else {
                    return Err(crate::FfiError::Ssh("authentication canceled".into()));
                }
            } else {
                let _ = diagnostics::record_row(&db.conn, "ssh", "auth", "authentication failed");
                return Err(crate::FfiError::Ssh("authentication failed".into()));
            }
        }
        Err(e) => {
            let _ = diagnostics::record_row(&db.conn, "ssh", "connect", &e.to_string());
            return Err(crate::FfiError::Ssh(e.to_string()));
        }
    };

    let alive = Arc::new(AtomicBool::new(true));
    let out_rx = shell.take_output();
    if let Some(mut rx) = out_rx {
        let alive_pump = alive.clone();
        let cb_pump = output_cb.clone();
        runtime.spawn(async move {
            while let Some(chunk) = rx.recv().await {
                let cb = cb_pump.clone();
                let _ = tokio::task::spawn_blocking(move || cb.on_output(chunk)).await;
            }
            alive_pump.store(false, Ordering::SeqCst);
            let cb = cb_pump.clone();
            let _ = tokio::task::spawn_blocking(move || cb.on_closed("eof".into())).await;
        });
    }

    Ok(Arc::new(MobileSshSession {
        runtime,
        shell: Arc::new(Mutex::new(Some(shell))),
        alive,
        profile_id: profile.id.to_string(),
        host_display: format!("{}@{}:{}", ssh.user, ssh.host, ssh.port),
    }))
}

pub fn list_known_hosts(db: &Arc<MobileDb>) -> Result<Vec<KnownHostEntry>, crate::FfiError> {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT host_port, key_type, key_b64 FROM known_hosts ORDER BY host_port ASC")
        .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(KnownHostEntry {
                host_port: row.get(0)?,
                key_type: row.get(1)?,
                key_b64: row.get(2)?,
            })
        })
        .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| crate::FfiError::Storage(e.to_string()))?);
    }
    Ok(out)
}

pub fn delete_known_host(db: &Arc<MobileDb>, host_port: &str) -> Result<(), crate::FfiError> {
    let conn = db.conn.lock().unwrap();
    conn.execute("DELETE FROM known_hosts WHERE host_port = ?1", [host_port])
        .map_err(|e| crate::FfiError::Storage(e.to_string()))?;
    Ok(())
}
