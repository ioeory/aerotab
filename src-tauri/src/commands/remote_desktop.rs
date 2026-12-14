use std::collections::HashSet;

use zeroize::Zeroizing;

use super::vault::require_vault;
use super::*;
use crate::remote_session::{RemoteBootstrapRequest, RemoteDriveShare};
use crate::vault::EntryKind;

const DRIVE_KEY_PREFIX: &str = "remoteDesktop.drives.";
const MAX_DRIVES_PER_PROFILE: usize = 16;

fn default_width() -> u16 {
    1280
}

fn default_height() -> u16 {
    800
}

#[derive(Debug, Deserialize)]
struct OpenProfileParams {
    profile_id: Uuid,
    #[serde(default = "default_width")]
    width: u16,
    #[serde(default = "default_height")]
    height: u16,
    #[serde(default)]
    override_ignore_cert: Option<bool>,
    #[serde(default)]
    password: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CloseParams {
    id: Uuid,
}

#[derive(Debug, Deserialize)]
struct DrivesGetParams {
    profile_id: Uuid,
}

#[derive(Debug, Deserialize)]
struct DrivesSetParams {
    profile_id: Uuid,
    drives: Vec<RemoteDriveShare>,
}

fn drive_settings_key(profile_id: Uuid) -> String {
    format!("{DRIVE_KEY_PREFIX}{profile_id}")
}

fn sanitize_drives(raw: Vec<RemoteDriveShare>) -> Result<Vec<RemoteDriveShare>, RpcError> {
    if raw.len() > MAX_DRIVES_PER_PROFILE {
        return Err(invalid_params(format!(
            "at most {MAX_DRIVES_PER_PROFILE} shared drives are allowed per profile"
        )));
    }
    let mut seen_names = HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for (idx, item) in raw.into_iter().enumerate() {
        let path = item.path.trim().to_string();
        if path.is_empty() || path.contains('\0') || path.len() > 4096 {
            return Err(invalid_params("invalid local drive path"));
        }
        let raw_name = item.name.trim();
        let mut clean_name: String = raw_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .take(32)
            .collect();
        if clean_name.is_empty() {
            clean_name = format!("Drive{}", idx + 1);
        }
        let mut candidate = clean_name.clone();
        let mut suffix = 2usize;
        while !seen_names.insert(candidate.to_ascii_lowercase()) {
            candidate = format!("{clean_name}_{suffix}");
            suffix += 1;
        }
        out.push(RemoteDriveShare {
            name: candidate,
            path,
            read_only: item.read_only,
        });
    }
    Ok(out)
}

async fn load_profile_drives(st: &AppState, profile_id: Uuid) -> Vec<RemoteDriveShare> {
    let Ok(store) = require_settings(st).await else {
        return Vec::new();
    };
    let Ok(Some(val)) = store.get(&drive_settings_key(profile_id)) else {
        return Vec::new();
    };
    serde_json::from_value::<Vec<RemoteDriveShare>>(val)
        .ok()
        .and_then(|d| sanitize_drives(d).ok())
        .unwrap_or_default()
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

async fn resolve_vault_credentials(
    st: &Arc<AppState>,
    vault_entry_id: &str,
) -> Result<(Option<String>, Zeroizing<String>), RpcError> {
    let vault = require_vault(st).await?;
    if !vault.is_unlocked().await {
        return Err(invalid_params(
            "VAULT_LOCKED: unlock Vault to retrieve credentials for this remote desktop profile",
        ));
    }
    let mut entry = vault
        .get(vault_entry_id)
        .await
        .map_err(|e| invalid_params(format!("vault entry `{vault_entry_id}` not found: {e}")))?;
    match entry.kind {
        EntryKind::Password | EntryKind::Token | EntryKind::Note => {
            let secret = Zeroizing::new(std::mem::take(&mut entry.secret));
            let user = entry.username.take().filter(|u| !u.trim().is_empty());
            Ok((user, secret))
        }
        EntryKind::Key => Err(invalid_params(
            "vault entry is an SSH key; RDP/VNC requires a Password entry",
        )),
    }
}

pub(super) fn register_remote_desktop(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        let st = state.clone();
        dispatcher.register("remoteDesktop.openProfile", move |params| {
            let st = st.clone();
            async move {
                let mut p: OpenProfileParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let ephemeral_pw = p.password.take().map(Zeroizing::new);

                let profile = load_effective_catalog(&st)
                    .await?
                    .into_iter()
                    .find(|prof| prof.id == p.profile_id)
                    .ok_or_else(|| {
                        invalid_params(format!("profile not found: {}", p.profile_id))
                    })?;

                let (kind, spec) = match profile.spec {
                    ProfileKind::Rdp { rdp } => ("rdp", rdp),
                    ProfileKind::Vnc { spec } => ("vnc", spec),
                    _ => {
                        return Err(invalid_params("profile is not RDP or VNC"));
                    }
                };

                let addr = format_host_port(&spec.host, spec.port);
                remote::validate_address(&addr).map_err(|e| invalid_params(e.to_string()))?;

                let web_mode = st.web_mode.load(Ordering::Relaxed);
                let mut username = spec.username.clone();
                let password = if let Some(pw) = ephemeral_pw.filter(|s| !s.is_empty()) {
                    pw
                } else if let Some(entry_id) = spec
                    .vault_entry_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let (vault_user, secret) = resolve_vault_credentials(&st, entry_id).await?;
                    if username.trim().is_empty() {
                        if let Some(u) = vault_user {
                            username = u;
                        }
                    }
                    secret
                } else if let Some(direct_pw) = spec.password.as_deref().filter(|s| !s.is_empty()) {
                    Zeroizing::new(direct_pw.to_string())
                } else {
                    Zeroizing::new(String::new())
                };

                let drives = if web_mode || kind != "rdp" {
                    Vec::new()
                } else {
                    load_profile_drives(&st, p.profile_id).await
                };

                let mut connect_host = spec.host.clone();
                let mut connect_port = spec.port;
                let mut tunnel_id = None;

                if let Some(ssh_pid) = spec.ssh_profile_id {
                    let ssh = resolve_ssh_profile(&st, ssh_pid).await?;
                    let kh = st.known_hosts.lock().await.clone();
                    let transport = load_ssh_transport_settings(&st).await;
                    let meta = st
                        .tunnels
                        .open_with_transport(
                            TunnelOpenRequest {
                                profile: ssh,
                                kind: TunnelKind::Local,
                                bind_host: "127.0.0.1".into(),
                                bind_port: spec.local_bind_port,
                                target_host: spec.host.clone(),
                                target_port: spec.port,
                            },
                            kh,
                            None,
                            transport,
                        )
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                    connect_host = "127.0.0.1".into();
                    connect_port = meta.bind_port;
                    tunnel_id = Some(meta.id);
                }

                let width = p.width.clamp(320, 4096) & !1;
                let height = p.height.clamp(240, 2160) & !1;
                let bootstrap = RemoteBootstrapRequest {
                    host: connect_host,
                    port: connect_port,
                    kind: kind.to_string(),
                    username,
                    domain: spec.domain.clone(),
                    password: password.as_str().to_string(),
                    ignore_cert: p.override_ignore_cert.unwrap_or(spec.ignore_cert),
                    rdp_audio: !web_mode && kind == "rdp" && spec.rdp_audio,
                    drives,
                    width,
                    height,
                    ws_token: String::new(),
                    allow_h264: false,
                    computer_name: "AeroTab".into(),
                };
                drop(password);

                match st
                    .remote_desktop
                    .open(
                        Some(p.profile_id.to_string()),
                        spec.host,
                        spec.port,
                        tunnel_id,
                        bootstrap,
                        !web_mode,
                    )
                    .await
                {
                    Ok(res) => serde_json::to_value(res).map_err(|e| internal(e.to_string())),
                    Err(err) => {
                        if let Some(tid) = tunnel_id {
                            st.tunnels.close(tid).await;
                        }
                        Err(internal(err))
                    }
                }
            }
        });
    }

    {
        let st = state.clone();
        dispatcher.register("remoteDesktop.close", move |params| {
            let st = st.clone();
            async move {
                let p: CloseParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let closed = st.remote_desktop.close(p.id, &st.tunnels).await;
                Ok(json!({ "closed": closed }))
            }
        });
    }

    {
        let st = state.clone();
        dispatcher.register("remoteDesktop.list", move |_params| {
            let st = st.clone();
            async move {
                let list = st.remote_desktop.list().await;
                serde_json::to_value(list).map_err(|e| internal(e.to_string()))
            }
        });
    }

    {
        let st = state.clone();
        dispatcher.register("remoteDesktop.getLocalDrives", move |params| {
            let st = st.clone();
            async move {
                if st.web_mode.load(Ordering::Relaxed) {
                    return Err(invalid_params(
                        "local drive sharing is unavailable in web mode",
                    ));
                }
                let p: DrivesGetParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let drives = load_profile_drives(&st, p.profile_id).await;
                serde_json::to_value(drives).map_err(|e| internal(e.to_string()))
            }
        });
    }

    {
        let st = state;
        dispatcher.register("remoteDesktop.setLocalDrives", move |params| {
            let st = st.clone();
            async move {
                if st.web_mode.load(Ordering::Relaxed) {
                    return Err(invalid_params(
                        "local drive sharing is unavailable in web mode",
                    ));
                }
                let p: DrivesSetParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sanitized = sanitize_drives(p.drives)?;
                let store = require_settings(&st).await?;
                let val = serde_json::to_value(&sanitized).map_err(|e| internal(e.to_string()))?;
                store
                    .set(&drive_settings_key(p.profile_id), &val)
                    .map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(&sanitized).map_err(|e| internal(e.to_string()))
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Profile, ProfileKind, ProfileStore, RemoteDesktopSpec};
    use crate::vault::VaultStore;

    #[test]
    fn sanitize_drives_deduplicates_and_rejects_bad_paths() {
        let res = sanitize_drives(vec![
            RemoteDriveShare {
                name: "Work / Share".into(),
                path: "/tmp/work".into(),
                read_only: true,
            },
            RemoteDriveShare {
                name: "Work / Share".into(),
                path: "/tmp/work2".into(),
                read_only: false,
            },
        ])
        .unwrap();
        assert_eq!(res[0].name, "WorkShare");
        assert_eq!(res[1].name, "WorkShare_2");

        assert!(sanitize_drives(vec![RemoteDriveShare {
            name: "bad".into(),
            path: "  ".into(),
            read_only: false,
        }])
        .is_err());
    }

    #[tokio::test]
    async fn web_mode_blocks_local_drives_rpcs() {
        let state = Arc::new(AppState::default());
        state.web_mode.store(true, Ordering::Relaxed);
        let disp = Dispatcher::new();
        register_remote_desktop(&disp, state);
        let id = Uuid::new_v4();
        let resp1 = disp
            .dispatch(crate::ipc::Request {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "remoteDesktop.getLocalDrives".into(),
                params: json!({ "profile_id": id }),
            })
            .await;
        assert!(resp1.error.is_some());
        let resp2 = disp
            .dispatch(crate::ipc::Request {
                jsonrpc: "2.0".into(),
                id: Some(json!(2)),
                method: "remoteDesktop.setLocalDrives".into(),
                params: json!({ "profile_id": id, "drives": [] }),
            })
            .await;
        assert!(resp2.error.is_some());
    }

    #[tokio::test]
    async fn open_profile_returns_vault_locked_when_locked() {
        let dir = std::env::temp_dir().join(format!("aerotab-rd-cmd-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::default());
        let profiles = ProfileStore::open(dir.join("profiles")).unwrap();
        let vault = VaultStore::open(dir.join("vault")).unwrap();
        let id = Uuid::new_v4();
        profiles
            .upsert(Profile {
                schema_version: 1,
                id,
                name: "WinSrv".into(),
                group: None,
                tags: vec![],
                note: None,
                icon: None,
                favorite: false,
                spec: ProfileKind::Rdp {
                    rdp: RemoteDesktopSpec {
                        host: "10.0.0.5".into(),
                        port: 3389,
                        vault_entry_id: Some("entry-1".into()),
                        ..Default::default()
                    },
                },
            })
            .await
            .unwrap();
        *state.profiles.lock().await = Some(profiles);
        *state.vault.lock().await = Some(vault);

        let disp = Dispatcher::new();
        register_remote_desktop(&disp, state);
        let resp = disp
            .dispatch(crate::ipc::Request {
                jsonrpc: "2.0".into(),
                id: Some(json!(3)),
                method: "remoteDesktop.openProfile".into(),
                params: json!({ "profile_id": id }),
            })
            .await;
        let err = resp.error.expect("expected VAULT_LOCKED error");
        assert!(
            err.message.starts_with("VAULT_LOCKED:"),
            "unexpected error: {}",
            err.message
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn direct_password_on_remote_spec_bypasses_locked_vault() {
        let dir = std::env::temp_dir().join(format!("aerotab-rd-pw-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = Arc::new(AppState::default());
        let profiles = ProfileStore::open(dir.join("profiles")).unwrap();
        let vault = VaultStore::open(dir.join("vault")).unwrap();
        let id = Uuid::new_v4();
        profiles
            .upsert(Profile {
                schema_version: 1,
                id,
                name: "VncDirect".into(),
                group: None,
                tags: vec![],
                note: None,
                icon: None,
                favorite: false,
                spec: ProfileKind::Vnc {
                    spec: RemoteDesktopSpec {
                        host: "192.168.1.65".into(),
                        port: 5901,
                        password: Some("direct-secret".into()),
                        ..Default::default()
                    },
                },
            })
            .await
            .unwrap();
        *state.profiles.lock().await = Some(profiles);
        *state.vault.lock().await = Some(vault);

        let disp = Dispatcher::new();
        register_remote_desktop(&disp, state);
        let resp = disp
            .dispatch(crate::ipc::Request {
                jsonrpc: "2.0".into(),
                id: Some(json!(4)),
                method: "remoteDesktop.openProfile".into(),
                params: json!({ "profile_id": id }),
            })
            .await;
        // Direct password resolves without consulting locked Vault (only helper launch is reached).
        if let Some(err) = resp.error {
            assert!(
                !err.message.starts_with("VAULT_LOCKED:"),
                "unexpected VAULT_LOCKED: {}",
                err.message
            );
        } else {
            let _ = disp
                .dispatch(crate::ipc::Request {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(5)),
                    method: "remoteDesktop.close".into(),
                    params: json!({ "id": resp.result.unwrap()["id"] }),
                })
                .await;
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
