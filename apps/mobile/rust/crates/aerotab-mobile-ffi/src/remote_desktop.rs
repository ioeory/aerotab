//! In-process pure-Rust RDP (`ironrdp`) and VNC (`vnc-rs`) sessions for Android mobile.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::{mpsc, Mutex};
use uuid::Uuid;

use aerotab_remote::protocol::{
    ClientMessage, HelperBootstrap, StatusPayload, ACTION_CTRL_ALT_DEL, ACTION_VISIBLE_OFF,
    ACTION_VISIBLE_ON, CODEC_LZ4_RGBA, KEY_FLAG_UNICODE, OP_CLIPBOARD_TEXT, OP_FRAME_RECT,
    OP_RESIZE, OP_STATUS_JSON,
};
use aerotab_shared::profile::{Profile, ProfileKind, RemoteDesktopSpec};
use aerotab_shared::ssh::tunnel::{TunnelKind, TunnelManager, TunnelOpenRequest};
use aerotab_shared::ssh::HostKeyVerifier;
use aerotab_shared::vault::VaultLookup;

use crate::profiles::{get_raw_profile, resolve_connectable_ssh_profile};
use crate::storage::MobileDb;
use crate::vault::MobileVault;
use crate::FfiError;

#[uniffi::export(callback_interface)]
pub trait RemoteDesktopCallback: Send + Sync + 'static {
    fn on_frame_rgba(&self, x: u32, y: u32, width: u32, height: u32, rgba: Vec<u8>);
    fn on_resize(&self, width: u32, height: u32);
    fn on_status(&self, stage: String, message: Option<String>, cert_sha256: Option<String>);
    fn on_clipboard(&self, text: String);
}

#[derive(uniffi::Object)]
pub struct MobileRemoteSession {
    protocol: String,
    in_tx: mpsc::Sender<ClientMessage>,
    closed: AtomicBool,
    session_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    bridge_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    tunnel_id: Option<Uuid>,
    tunnels: Arc<TunnelManager>,
    runtime: Handle,
}

#[uniffi::export]
impl MobileRemoteSession {
    pub fn protocol(&self) -> String {
        self.protocol.clone()
    }

    pub fn send_pointer(&self, x: u16, y: u16, buttons: u8, wheel_x: i16, wheel_y: i16) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let _ = self.in_tx.try_send(ClientMessage::PointerEvent {
            x,
            y,
            buttons,
            wheel_x,
            wheel_y,
        });
    }

    pub fn send_key(&self, down: bool, code: u32, unicode_cp: u32, flags: u8) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let _ = self.in_tx.try_send(ClientMessage::KeyEvent {
            down,
            code,
            unicode_cp,
            flags,
        });
    }

    pub fn send_unicode_text(&self, text: String) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        for ch in text.chars() {
            let cp = ch as u32;
            if cp == 0 {
                continue;
            }
            if self.protocol == "rdp" && cp > 0xffff {
                continue;
            }
            let _ = self.in_tx.try_send(ClientMessage::KeyEvent {
                down: true,
                code: 0,
                unicode_cp: cp,
                flags: KEY_FLAG_UNICODE,
            });
            let _ = self.in_tx.try_send(ClientMessage::KeyEvent {
                down: false,
                code: 0,
                unicode_cp: cp,
                flags: KEY_FLAG_UNICODE,
            });
        }
    }

    pub fn send_ctrl_alt_del(&self) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let _ = self
            .in_tx
            .try_send(ClientMessage::Action(ACTION_CTRL_ALT_DEL));
    }

    pub fn request_resize(&self, width: u16, height: u16) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let _ = self
            .in_tx
            .try_send(ClientMessage::RequestResize { width, height });
    }

    pub fn send_clipboard(&self, text: String) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let _ = self.in_tx.try_send(ClientMessage::ClipboardText(text));
    }

    pub fn set_visible(&self, visible: bool) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let action = if visible {
            ACTION_VISIBLE_ON
        } else {
            ACTION_VISIBLE_OFF
        };
        let _ = self.in_tx.try_send(ClientMessage::Action(action));
    }

    pub fn disconnect(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let runtime = self.runtime.clone();
        let tunnels = self.tunnels.clone();
        let tunnel_id = self.tunnel_id;
        if let Ok(mut guard) = self.session_task.try_lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
        if let Ok(mut guard) = self.bridge_task.try_lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
        if let Some(tid) = tunnel_id {
            runtime.spawn(async move {
                let _ = tunnels.close(tid).await;
            });
        }
    }
}

impl Drop for MobileRemoteSession {
    fn drop(&mut self) {
        self.disconnect();
    }
}

pub async fn open_remote_desktop(
    db: Arc<MobileDb>,
    vault: Arc<MobileVault>,
    tunnels: Arc<TunnelManager>,
    runtime: Handle,
    profile_id: String,
    password_override: Option<String>,
    override_ignore_cert: Option<bool>,
    width: u16,
    height: u16,
    callback: Arc<dyn RemoteDesktopCallback>,
    host_key_verifier: Option<Arc<dyn HostKeyVerifier>>,
) -> Result<Arc<MobileRemoteSession>, FfiError> {
    let raw = get_raw_profile(&db, &profile_id)?
        .ok_or_else(|| FfiError::InvalidInput("profile not found".into()))?;
    let profile: Profile = serde_json::from_str(&raw)
        .map_err(|e| FfiError::InvalidInput(format!("invalid profile json: {e}")))?;

    let (protocol, spec): (&str, &RemoteDesktopSpec) = match &profile.spec {
        ProfileKind::Rdp { rdp } => ("rdp", rdp),
        ProfileKind::Vnc { spec } => ("vnc", spec),
        ProfileKind::Ssh { .. } => {
            return Err(FfiError::InvalidInput("profile is SSH, not RDP/VNC".into()));
        }
    };

    let mut username = spec.username.clone();
    let mut password = password_override
        .filter(|p| !p.is_empty())
        .or_else(|| spec.password.clone().filter(|p| !p.is_empty()))
        .unwrap_or_default();

    if password.is_empty() {
        if let Some(entry_id) = spec.vault_entry_id.as_deref().filter(|s| !s.is_empty()) {
            if !vault.is_unlocked().await {
                return Err(FfiError::Vault(
                    "Vault is locked; unlock Keychain or enter a temporary password".into(),
                ));
            }
            let entry = vault
                .get_entry(entry_id)
                .await
                .map_err(|e| FfiError::Vault(e.to_string()))?;
            if username.is_empty() {
                if let Some(u) = entry.username.filter(|s| !s.is_empty()) {
                    username = u;
                }
            }
            if !entry.secret.is_empty() {
                password = entry.secret;
            }
        }
    }

    let mut connect_host = spec.host.clone();
    let mut connect_port = spec.port;
    let mut tunnel_id: Option<Uuid> = None;

    if let Some(ssh_id) = spec.ssh_profile_id {
        let (_ssh_prof, resolved_ssh) =
            resolve_connectable_ssh_profile(&db, Some(vault.as_ref()), ssh_id)
                .await
                .map_err(FfiError::Ssh)?;
        let info = tunnels
            .open_with_verifier(
                TunnelOpenRequest {
                    profile: resolved_ssh,
                    kind: TunnelKind::Local,
                    bind_host: "127.0.0.1".into(),
                    bind_port: spec.local_bind_port,
                    target_host: spec.host.clone(),
                    target_port: spec.port,
                },
                None,
                host_key_verifier,
            )
            .await
            .map_err(|e| FfiError::Ssh(format!("SSH tunnel failed: {e}")))?;
        connect_host = "127.0.0.1".into();
        connect_port = info.bind_port;
        tunnel_id = Some(info.id);
    }

    let bootstrap = HelperBootstrap {
        host: connect_host,
        port: connect_port,
        kind: protocol.to_string(),
        username,
        domain: String::new(),
        password,
        ignore_cert: override_ignore_cert.unwrap_or(spec.ignore_cert),
        rdp_audio: false,
        drives: Vec::new(),
        width: width.clamp(320, 3840),
        height: height.clamp(240, 2160),
        ws_token: String::new(),
        allow_h264: false,
        computer_name: "aerotab-android".into(),
    };

    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(32);
    let (in_tx, in_rx) = mpsc::channel::<ClientMessage>(128);

    let proto_owned = protocol.to_string();
    let out_tx_err = out_tx.clone();
    let session_task = runtime.spawn(async move {
        let res = if proto_owned == "rdp" {
            aerotab_remote::rdp::run(bootstrap, out_tx, in_rx).await
        } else {
            aerotab_remote::vnc::run(bootstrap, out_tx, in_rx).await
        };
        let msg = match res {
            Ok(()) => "session ended".to_string(),
            Err(err) => err.to_string(),
        };
        let _ = out_tx_err
            .send(aerotab_remote::protocol::encode_status_json(
                &StatusPayload {
                    stage: "disconnected".into(),
                    message: Some(msg),
                    cert_sha256: None,
                    tls_verify_skipped: None,
                    channels: None,
                    metrics: None,
                },
            ))
            .await;
    });

    let cb = callback.clone();
    let ack_tx = in_tx.clone();
    let bridge_task = runtime.spawn(async move {
        while let Some(pkt) = out_rx.recv().await {
            if pkt.is_empty() {
                continue;
            }
            match pkt[0] {
                OP_FRAME_RECT if pkt.len() >= 14 => {
                    let x = u16::from_be_bytes([pkt[1], pkt[2]]) as u32;
                    let y = u16::from_be_bytes([pkt[3], pkt[4]]) as u32;
                    let w = u16::from_be_bytes([pkt[5], pkt[6]]) as u32;
                    let h = u16::from_be_bytes([pkt[7], pkt[8]]) as u32;
                    let codec = pkt[9];
                    let frame_id = u32::from_be_bytes([pkt[10], pkt[11], pkt[12], pkt[13]]);
                    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
                    let payload = &pkt[14..];
                    let rgba = if codec == CODEC_LZ4_RGBA {
                        match lz4_flex::block::decompress(payload, expected) {
                            Ok(buf) => buf,
                            Err(_) => continue,
                        }
                    } else {
                        if payload.len() < expected {
                            continue;
                        }
                        payload[..expected].to_vec()
                    };
                    let cb_clone = cb.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        cb_clone.on_frame_rgba(x, y, w, h, rgba);
                    })
                    .await;
                    let _ = ack_tx.try_send(ClientMessage::FrameAck { frame_id });
                }
                OP_RESIZE if pkt.len() >= 5 => {
                    let w = u16::from_be_bytes([pkt[1], pkt[2]]) as u32;
                    let h = u16::from_be_bytes([pkt[3], pkt[4]]) as u32;
                    let cb_clone = cb.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        cb_clone.on_resize(w, h);
                    })
                    .await;
                }
                OP_CLIPBOARD_TEXT => {
                    if let Ok(text) = String::from_utf8(pkt[1..].to_vec()) {
                        let cb_clone = cb.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            cb_clone.on_clipboard(text);
                        })
                        .await;
                    }
                }
                OP_STATUS_JSON => {
                    if let Ok(status) = serde_json::from_slice::<StatusPayload>(&pkt[1..]) {
                        let cb_clone = cb.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            cb_clone.on_status(status.stage, status.message, status.cert_sha256);
                        })
                        .await;
                    }
                }
                _ => {}
            }
        }
    });

    Ok(Arc::new(MobileRemoteSession {
        protocol: protocol.to_string(),
        in_tx,
        closed: AtomicBool::new(false),
        session_task: Mutex::new(Some(session_task)),
        bridge_task: Mutex::new(Some(bridge_task)),
        tunnel_id,
        tunnels,
        runtime,
    }))
}
