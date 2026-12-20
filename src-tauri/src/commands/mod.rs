//! Wiring layer: registers IPC methods on a [`Dispatcher`] and binds them to
//! the in-process [`SessionManager`].
//!
//! Method surface (v1):
//!
//! | method                  | params                              | result            |
//! |-------------------------|-------------------------------------|-------------------|
//! | `core.version`          | none                                | `{ version }`     |
//! | `core.protocolVersion`  | none                                | `u32`             |
//! | `session.list`          | none                                | `[SessionMeta]`   |
//! | `session.openLocal`     | `{ title?, rows?, cols? }`          | `SessionMeta`     |
//! | `session.write`         | `{ id, data }` (data = base64)      | `null`            |
//! | `session.resize`        | `{ id, rows, cols }`                | `null`            |
//! | `session.close`         | `{ id }`                            | `null`            |
//! | `session.pollOutput`    | `{ id, max_chunks? }`               | `[base64 chunk]`  |
//! | `session.openSerial`    | `{ title?, profile }`               | `SessionMeta`     |
//! | `serial.listPorts`      | none                                | `[string]`        |
//! | `ssh.hostStats`         | `{ profile }`                       | `HostStats`       |
//! | `sftp.open`             | `{ profile, sudo? }`                | `{ id }`          |
//! | `sftp.openForSession`   | `{ session_id, sudo? }`             | `{ id }`          |
//! | `sftp.close`            | `{ id }`                            | `null`            |
//! | `sftp.list`             | `{ id, path }`                      | `[SftpEntry]`     |
//! | `sftp.read`             | `{ id, path }`                      | `{ data: b64 }`   |
//! | `sftp.write`            | `{ id, path, data: b64 }`           | `null`            |
//! | `sftp.stat`             | `{ id, path }`                      | `SftpEntry`       |
//! | `sftp.readChunk`        | `{ id, path, offset, len }`         | `{ data: b64 }`   |
//! | `sftp.writeChunk`       | `{ id, path, offset, data, create }`| `null`            |
//! | `sftp.mkdir`            | `{ id, path }`                      | `null`            |
//! | `sftp.removeFile`       | `{ id, path }`                      | `null`            |
//! | `sftp.removeDir`        | `{ id, path }`                      | `null`            |
//! | `sftp.rename`           | `{ id, from, to }`                  | `null`            |
//! | `sftp.realpath`         | `{ id, path }`                      | `{ path }`        |
//! | `sftp.directTransfer`  | `{ transfer_id, source_session_id, dest_session_id, … }` | transfer output |
//! | `sftp.directPreflight` | `{ source_session_id, dest_session_id }` | capability + consent |
//! | `sftp.cancelDirectTransfer` | `{ transfer_id }` | `{ canceled }` |
//! | `settings.configure`    | `{ path }`                          | `null`            |
//! | `settings.get`          | `{ key }`                           | `{ value }`       |
//! | `settings.set`          | `{ key, value }`                    | `null`            |
//! | `settings.all`          | none                                | `[SettingEntry]`  |
//! | `settings.remove`       | `{ key }`                           | `{ removed }`     |
//! | `settings.reset`        | none                                | `null`            |
//! | `profile.healthCheck`   | `{ ids?, connect? }`                | `[ProfileHealth]` |
//! | `tunnel.open`           | `{ profile, kind, bind_*, target_* }`| `TunnelMeta`      |
//! | `tunnel.close`          | `{ id }`                            | `{ closed }`      |
//! | `tunnel.list`           | none                                | `[TunnelMeta]`    |
//!
//! `session.pollOutput` is a stop-gap poll API for testing without a true
//! event stream; the production transport (Tauri or websocket) will replace
//! it with a server-pushed `session.output` notification.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(feature = "desktop")]
use tauri::Emitter;
use tokio::sync::{mpsc, Mutex};
use tokio::time::timeout;
use uuid::Uuid;

use crate::core::session_manager::{SessionId, SessionKind, SessionManager, SessionMeta};
use crate::ipc::{Dispatcher, ErrorCode, RpcError};
use crate::native_terminal::{EmbedRectDip, EmbeddedTerminalRegistry};
use crate::plugins::wasm_host::WasmHost;
use crate::profile::{Profile, ProfileKind, ProfileStore, RemoteDesktopSpec};
use crate::remote;
use crate::secret;
use crate::serial::{SerialChannel, SerialProfile};
use crate::settings::SettingsStore;
use crate::ssh::known_hosts::KnownHosts;
use crate::ssh::sftp::{Sftp, SftpKind, SftpOpenOptions};
use crate::ssh::tunnel::{TunnelKind, TunnelManager, TunnelOpenRequest};
use crate::ssh::{self, SshProfile, SshShell, X11ForwardOptions};
use crate::sync::backends::git::GitBackend;
use crate::sync::backends::webdav::WebDavBackend;
use crate::sync::crypto::KdfParams;
use crate::sync::oauth::{self, OAuthProvider};
use crate::sync::persistence::SledStore;
use crate::sync::{BlobStore, Group, OplogDriver, OplogStats, RecordId, SyncEngine, SyncStats};
use crate::terminal::engine::{SessionOutput, SharedOutput};
use crate::terminal::{PtyChannel, PtySize};

pub type AppEventSink = Arc<dyn Fn(&str, Value) + Send + Sync>;

static EVENT_SINK: OnceLock<AppEventSink> = OnceLock::new();

pub fn set_event_sink(sink: AppEventSink) {
    let _ = EVENT_SINK.set(sink);
}

pub(crate) fn emit_app_event(event: &str, payload: Value) -> bool {
    if let Some(sink) = EVENT_SINK.get() {
        sink(event, payload);
        true
    } else {
        false
    }
}

#[path = "../sync/cloud_commands.rs"]
mod cloud_commands;
#[path = "../sync/maintenance_commands.rs"]
mod maintenance_commands;
#[path = "../sync/projection.rs"]
mod projection;

mod backup;
mod profiles;
mod remote_desktop;
mod session;
mod settings;
mod sftp;
mod ssh_helpers;
mod sync;
mod terminal;
#[cfg(test)]
mod tests;
mod vault;

pub use ssh_helpers::mcp_run_command;

use backup::register_backup;
use profiles::{
    register_known_hosts, register_profiles, register_resources, register_secret, require_profiles,
};
use remote_desktop::register_remote_desktop;
use session::register_sessions;
use settings::{register_plugins, register_settings, require_settings};
use sftp::{register_sftp, register_ssh_stats};
use ssh_helpers::{
    load_effective_catalog, load_group_defaults, load_proxies, load_ssh_transport_settings,
    load_ssh_x11_options, load_terminal_prompt_config, materialize_ssh_profile,
    oauth_https_credentials, parse_oauth_provider, register_oauth, register_remote,
    register_tunnel, resolve_ssh_profile, validate_affected_profiles,
};
use sync::{
    configure_sync_approval, default_sync_protocol, invalidate_sync_approval, register_sync,
    require_engine, selected_sync_groups, stop_auto, SyncNowParams,
};
#[cfg(test)]
use sync::{require_completed_sync_setup, run_sync_now_cycle};
use terminal::{register_terminal, require_term_engine};
use vault::register_vault;

#[derive(Default)]
pub struct SyncApproval {
    generation: Uuid,
    target: Option<String>,
    binding: Option<String>,
    pending: Option<(Uuid, Vec<Group>, Value)>,
    approved: Option<Vec<Group>>,
}

/// Process-wide session state.
#[derive(Default)]
pub struct AppState {
    pub session_manager: Mutex<SessionManager>,
    /// All open interactive sessions (local PTYs and SSH shells).
    pub channels: Mutex<HashMap<SessionId, SessionChannel>>,
    /// Configured sync engine, if any. Set via `sync.configureWebdav` /
    /// `sync.configureGit`.
    pub sync: Mutex<Option<Arc<SyncEngine>>>,
    /// Serialize configuration, reconciliation and destructive maintenance.
    pub sync_operation: Mutex<()>,
    pub sync_migration: Mutex<Option<(Uuid, String)>>,
    pub sync_approval: Mutex<SyncApproval>,
    pub sync_approval_store: Mutex<Option<SettingsStore>>,
    /// Handle for the auto-sync background task, if running.
    pub sync_auto: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Auto-sync interval (ms) recorded by `sync.startAutoSync`.
    pub sync_auto_interval_ms: Mutex<Option<u64>>,
    /// Discriminator of the configured backend: "webdav" or "git". None
    /// when no engine is configured.
    pub sync_kind: Mutex<Option<&'static str>>,
    /// Wall-clock time (unix ms) of the most recent successful `sync.now`
    /// or auto-sync tick. None if no sync has completed yet.
    pub sync_last_ms: Mutex<Option<i64>>,
    /// Persistent host-key store. Configured via `ssh.configure`.
    pub known_hosts: Mutex<Option<KnownHosts>>,
    /// Persistent connection-profile store. Configured via `profile.configure`.
    pub profiles: Mutex<Option<ProfileStore>>,
    /// Base data directory for lazily opened optional stores (`notes`, `scripts`, `network_resources`).
    pub data_dir: Mutex<Option<std::path::PathBuf>>,
    pub notes: Mutex<Option<crate::notes::NotesStore>>,
    pub scripts: Mutex<Option<Arc<crate::scripts::ScriptsService>>>,
    pub mcp_batches: crate::mcp::batch::BatchRuntime,
    pub ai: crate::ai::AiRuntime,
    pub network_resources: Mutex<Option<crate::network_resources::NetworkResourceStore>>,
    pub forwarding: crate::network_resources::ForwardingRuntime,
    /// Most recently configured Git sync backend; retained so the engine
    /// can call `fetch_remote` / `push_remote` outside the abstract
    /// SyncBackend trait.
    pub git_backend: Mutex<Option<GitBackend>>,
    /// Protocol-2 oplog driver (incremental BlobStore sync). When set,
    /// `sync.now` uses append-only ops instead of per-record GET.
    pub oplog: Mutex<Option<Arc<OplogDriver>>>,
    /// Stats from the most recent oplog cycle (bytes / ops / snapshot).
    pub oplog_last: Mutex<Option<OplogStats>>,
    /// Open SFTP sessions, keyed by an opaque per-session id.
    pub sftp_sessions: Mutex<HashMap<Uuid, Arc<Sftp>>>,
    /// Resolved SSH profile for each SFTP session, stored so transfer RPCs
    /// can look up auth info from just the session id.
    pub sftp_profiles: Mutex<HashMap<Uuid, SshProfile>>,
    /// Cancel flags for in-flight backend relay transfers (`transfer_id` → flag).
    pub relay_cancel: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Cancel tokens for in-flight streaming SFTP transfers (`transfer_id` → token).
    pub sftp_transfer_cancel: Mutex<HashMap<String, tokio_util::sync::CancellationToken>>,
    /// Cancel tokens for active external-edit file watchers keyed by `session_id:edit_id`.
    pub sftp_edit_watchers: Mutex<HashMap<Uuid, Vec<tokio_util::sync::CancellationToken>>>,
    /// Optional SSH terminal session owning an SFTP connection opened via `sftp.openForSession`.
    pub sftp_shell_sessions: Mutex<HashMap<Uuid, SessionId>>,
    /// SSH port-forwarding tunnels (`-L` / `-R` / `-D`).
    pub tunnels: TunnelManager,
    /// Persistent settings store. Configured via `settings.configure`.
    pub settings: Mutex<Option<SettingsStore>>,
    /// Master-password vault (M10). Configured via `vault.configure`.
    pub vault: Mutex<Option<crate::vault::VaultStore>>,
    /// WASM plugin host. Configured via `plugin.configure`.
    pub wasm_host: Arc<WasmHost>,
    /// Native terminal embed registry (in-pane child windows on supported platforms).
    pub embedded_terminals: EmbeddedTerminalRegistry,
    /// Detached native terminal windows (Alacritty / Kitty / Ghostty).
    pub native_terminals: crate::native_terminal::NativeTerminalRegistry,
    /// Native terminal engines (VT state in Rust, binary frames to the webview).
    pub terminal_engines: crate::terminal::engine::TerminalEngineRegistry,
    /// Managed built-in RDP/VNC sidecar sessions.
    pub remote_desktop: crate::remote_session::RemoteDesktopManager,
    /// True when hosted by `aerotab-web` (disables local drive sharing, host audio, external viewer).
    pub web_mode: AtomicBool,
}

/// Set the parent window HWND. Called once from the Tauri desktop shell after
/// the main window is created.
pub fn set_parent_hwnd(hwnd: usize) {
    crate::native_terminal::embed::set_parent_hwnd(hwnd);
}

/// Store the Tauri AppHandle so native-terminal RPCs and event emitters can access the window.
#[cfg(feature = "desktop")]
pub fn set_app_handle(app: tauri::AppHandle) {
    crate::native_terminal::embed::set_app_handle(app.clone());
    set_event_sink(Arc::new(move |event, payload| {
        let _ = app.emit(event, payload);
    }));
}

/// Request the desktop to open one visible SSH tab using its normal connection flow.
/// No backend session is created here, preventing orphan/duplicate sessions.
pub fn mcp_open_terminal(profile_id: &str) -> Result<(), String> {
    if emit_app_event(
        "aerotab:mcp-open-terminal",
        serde_json::json!({ "profileId": profile_id }),
    ) {
        Ok(())
    } else {
        Err("Visible terminals require the AeroTab desktop application".to_string())
    }
}

/// Discriminated union over the channel kinds we know how to drive.
pub enum SessionChannel {
    Local(LocalPty),
    Ssh(SshSessionEntry),
    Serial(SerialSessionEntry),
}

pub struct LocalPty {
    pub channel: PtyChannel,
    /// `Arc` so `session.poll` can recv without holding the global `channels` lock (tab close stays fast).
    pub rx: SharedOutput,
}

pub struct SshSessionEntry {
    pub shell: Arc<SshShell>,
    pub rx: SharedOutput,
    pub profile_id: Option<Uuid>,
    pub host: Option<String>,
}

pub struct SerialSessionEntry {
    pub channel: SerialChannel,
    pub rx: SharedOutput,
}

impl SessionChannel {
    fn output(&self) -> &SharedOutput {
        match self {
            Self::Local(p) => &p.rx,
            Self::Ssh(s) => &s.rx,
            Self::Serial(s) => &s.rx,
        }
    }

    pub(crate) fn note_terminal_input(&self, bytes: &[u8]) {
        self.output().note_input(bytes);
    }

    fn note_terminal_write(&self, bytes: &[u8]) {
        if !crate::terminal::last_command::is_status_reply(bytes) {
            self.note_terminal_input(bytes);
        }
    }
}

impl AppState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn get_or_open_notes(&self) -> Result<Option<crate::notes::NotesStore>, String> {
        if let Some(store) = self.notes.lock().await.clone() {
            return Ok(Some(store));
        }
        let Some(dir) = self.data_dir.lock().await.clone() else {
            return Ok(None);
        };
        let mut guard = self.notes.lock().await;
        if let Some(store) = guard.clone() {
            return Ok(Some(store));
        }
        let opened =
            crate::notes::NotesStore::open(dir.join("notes")).map_err(|e| e.to_string())?;
        *guard = Some(opened.clone());
        Ok(Some(opened))
    }

    pub async fn get_or_open_scripts(
        &self,
    ) -> Result<Option<Arc<crate::scripts::ScriptsService>>, String> {
        if let Some(service) = self.scripts.lock().await.clone() {
            return Ok(Some(service));
        }
        let Some(dir) = self.data_dir.lock().await.clone() else {
            return Ok(None);
        };
        let mut guard = self.scripts.lock().await;
        if let Some(service) = guard.clone() {
            return Ok(Some(service));
        }
        let store =
            crate::scripts::ScriptsStore::open(dir.join("scripts")).map_err(|e| e.to_string())?;
        let service = Arc::new(crate::scripts::ScriptsService::new(store));
        *guard = Some(service.clone());
        Ok(Some(service))
    }

    pub async fn get_or_open_network_resources(
        &self,
    ) -> Result<Option<crate::network_resources::NetworkResourceStore>, String> {
        if let Some(store) = self.network_resources.lock().await.clone() {
            return Ok(Some(store));
        }
        let Some(dir) = self.data_dir.lock().await.clone() else {
            return Ok(None);
        };
        let mut guard = self.network_resources.lock().await;
        if let Some(store) = guard.clone() {
            return Ok(Some(store));
        }
        let opened = crate::network_resources::NetworkResourceStore::open(&dir)
            .map_err(|e| e.to_string())?;
        *guard = Some(opened.clone());
        Ok(Some(opened))
    }
}

fn invalid_params(msg: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, msg)
}

fn internal(msg: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::InternalError, msg)
}

/// Write raw input bytes to an active session (`session.write` and `aerotab-web` WebSocket).
pub async fn write_session_bytes(
    state: &AppState,
    session_id: Uuid,
    bytes: &[u8],
) -> Result<(), RpcError> {
    let id = SessionId(session_id);
    let chans = state.channels.lock().await;
    let chan = chans.get(&id).ok_or_else(|| session_not_found(id))?;
    chan.note_terminal_write(bytes);
    match chan {
        SessionChannel::Local(pty) => pty
            .channel
            .write(bytes)
            .map_err(|e| internal(e.to_string())),
        SessionChannel::Ssh(s) => {
            let shell = s.shell.clone();
            drop(chans);
            shell
                .write(bytes)
                .await
                .map_err(|e| internal(e.to_string()))
        }
        SessionChannel::Serial(s) => s.channel.write(bytes).map_err(|e| internal(e.to_string())),
    }
}

/// Resize the terminal engine and its underlying PTY/SSH channel (`terminal.resize` and `aerotab-web` WebSocket).
pub async fn resize_session(
    state: &AppState,
    session_id: Uuid,
    cols: u16,
    rows: u16,
    cell_width: u16,
    cell_height: u16,
) -> Result<(), RpcError> {
    let engine = require_term_engine(state, session_id)?;
    engine.resize(cols, rows, cell_width, cell_height);
    let id = SessionId(session_id);
    let chans = state.channels.lock().await;
    if let Some(chan) = chans.get(&id) {
        match chan {
            SessionChannel::Local(pty) => {
                let _ = pty.channel.resize(PtySize { rows, cols });
            }
            SessionChannel::Ssh(s) => {
                let shell = s.shell.clone();
                drop(chans);
                let _ = shell.resize(cols as u32, rows as u32).await;
            }
            SessionChannel::Serial(_) => {}
        }
    }
    Ok(())
}

fn session_not_found(id: SessionId) -> RpcError {
    RpcError::new(
        ErrorCode::SessionNotFound,
        format!("session not found: {}", id.0),
    )
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Registers every method on `dispatcher`, capturing `state` by clone.
pub fn register_all(dispatcher: &Dispatcher, state: Arc<AppState>) {
    crate::ai::register(dispatcher, state.clone());
    register_sessions(dispatcher, state.clone());
    register_secret(dispatcher, state.clone());
    register_profiles(dispatcher, state.clone());
    register_resources(dispatcher, state.clone());
    register_known_hosts(dispatcher, state.clone());
    register_ssh_stats(dispatcher, state.clone());
    register_sftp(dispatcher, state.clone());
    register_tunnel(dispatcher, state.clone());
    register_oauth(dispatcher, state.clone());
    register_remote(dispatcher, state.clone());
    register_remote_desktop(dispatcher, state.clone());
    register_settings(dispatcher, state.clone());
    register_backup(dispatcher, state.clone());
    register_vault(dispatcher, state.clone());
    register_terminal(dispatcher, state.clone());
    register_plugins(dispatcher, state.clone());
    register_sync(dispatcher, state);
}
