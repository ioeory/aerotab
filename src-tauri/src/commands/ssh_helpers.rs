use super::*;

pub(super) async fn load_ssh_transport_settings(st: &AppState) -> ssh::SshTransportSettings {
    let Ok(store) = require_settings(st).await else {
        return ssh::SshTransportSettings::default();
    };
    let Ok(entry) = store.get("ssh") else {
        return ssh::SshTransportSettings::default();
    };
    let Some(value) = entry else {
        return ssh::SshTransportSettings::default();
    };
    let Ok(v) = serde_json::from_value::<serde_json::Value>(value) else {
        return ssh::SshTransportSettings::default();
    };
    let mut out = ssh::SshTransportSettings {
        // Missing legacy settings retain auto; malformed values fail closed.
        agent: v
            .get("agent")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .unwrap_or(Some(ssh::AgentPreference::None))
            .unwrap_or_default(),
        ..Default::default()
    };
    let interval_secs = v
        .get("keepaliveInterval")
        .and_then(|x| x.as_u64())
        .unwrap_or(45)
        .clamp(15, 600);
    let keepalive_max = v
        .get("keepaliveCountMax")
        .and_then(|x| x.as_u64())
        .unwrap_or(10)
        .clamp(3, 30) as usize;
    let server_alive = v
        .get("serverAliveInterval")
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let interval_secs = if server_alive > 0 {
        interval_secs.min(server_alive).max(15)
    } else {
        interval_secs
    };
    out.keepalive_interval = std::time::Duration::from_secs(interval_secs);
    out.keepalive_max = keepalive_max;
    // Allow long idle SFTP browsing sessions on high-latency links.
    out.inactivity_timeout = std::time::Duration::from_secs(60 * 60 * 6);
    out
}

#[cfg(test)]
mod ssh_agent_settings_tests {
    use super::*;

    #[tokio::test]
    async fn saved_agent_preference_reaches_transport() {
        let dir = std::env::temp_dir().join(format!("aerotab-agent-settings-{}", Uuid::new_v4()));
        let state = AppState::new();
        let store = SettingsStore::open(&dir).unwrap();
        *state.settings.lock().await = Some(store.clone());
        for preference in ["auto", "system", "pageant", "none"] {
            store.set("ssh", &json!({"agent":preference})).unwrap();
            let transport = load_ssh_transport_settings(&state).await;
            assert_eq!(serde_json::to_value(transport.agent).unwrap(), preference);
        }
        drop(state);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

pub(super) async fn load_ssh_x11_options(st: &AppState) -> X11ForwardOptions {
    let Ok(store) = require_settings(st).await else {
        return X11ForwardOptions::default();
    };
    let Ok(entry) = store.get("ssh") else {
        return X11ForwardOptions::default();
    };
    let Some(value) = entry else {
        return X11ForwardOptions::default();
    };
    let Ok(v) = serde_json::from_value::<serde_json::Value>(value) else {
        return X11ForwardOptions::default();
    };
    X11ForwardOptions {
        enabled: v
            .get("x11Forwarding")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        display: v
            .get("x11Display")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()),
    }
}

pub(super) async fn load_terminal_prompt_config(
    st: &AppState,
) -> (
    ssh::prompt::TerminalPromptConfig,
    Option<std::path::PathBuf>,
) {
    let cache_dir = st.data_dir.lock().await.clone();
    let Ok(store) = require_settings(st).await else {
        return (ssh::prompt::TerminalPromptConfig::default(), cache_dir);
    };
    let Ok(Some(value)) = store.get("terminal") else {
        return (ssh::prompt::TerminalPromptConfig::default(), cache_dir);
    };
    let cfg = value
        .get("prompt")
        .cloned()
        .and_then(|p| serde_json::from_value(p).ok())
        .unwrap_or_default();
    (cfg, cache_dir)
}

pub(super) fn parse_oauth_provider(raw: &str) -> Result<OAuthProvider, RpcError> {
    match raw.to_ascii_lowercase().as_str() {
        "github" => Ok(OAuthProvider::Github),
        "gitlab" => Ok(OAuthProvider::Gitlab),
        other => Err(invalid_params(format!("unknown oauth provider: {other}"))),
    }
}

pub(super) fn oauth_https_credentials(provider: OAuthProvider, token: String) -> (String, String) {
    match provider {
        OAuthProvider::Github => ("x-access-token".into(), token),
        OAuthProvider::Gitlab => ("oauth2".into(), token),
    }
}

pub(super) async fn load_group_defaults(
    st: &AppState,
) -> Result<crate::profile_inheritance::GroupDefaults, RpcError> {
    let Some(store) = st.settings.lock().await.clone() else {
        return Ok(Default::default());
    };
    let Some(value) = store
        .get(crate::profile_inheritance::SETTINGS_KEY)
        .map_err(|e| internal(e.to_string()))?
    else {
        return Ok(Default::default());
    };
    crate::profile_inheritance::parse_defaults(&value).map_err(invalid_params)
}

pub(super) async fn load_proxies(
    st: &AppState,
) -> Result<Vec<crate::network_resources::ProxyResource>, RpcError> {
    match st.get_or_open_network_resources().await.map_err(internal)? {
        Some(store) => store.list_proxies().map_err(|e| internal(e.to_string())),
        None => Ok(vec![]),
    }
}

pub(super) async fn validate_affected_profiles(
    st: &AppState,
    catalog: &[Profile],
    affected: std::collections::HashSet<Uuid>,
) -> Result<(), RpcError> {
    crate::profile_inheritance::validate_affected(catalog, &load_proxies(st).await?, affected)
        .map_err(invalid_params)
}

pub(super) async fn load_effective_catalog(st: &AppState) -> Result<Vec<Profile>, RpcError> {
    let profiles = match st.profiles.lock().await.clone() {
        Some(store) => store.list().await.map_err(|e| internal(e.to_string()))?,
        None => vec![],
    };
    crate::profile_inheritance::merge_catalog(&profiles, &load_group_defaults(st).await?)
        .map_err(invalid_params)
}

pub(super) async fn materialize_ssh_profile(
    st: &AppState,
    mut ssh: SshProfile,
) -> Result<SshProfile, RpcError> {
    let profiles = load_effective_catalog(st).await?;
    crate::profile_inheritance::validate_ssh_graph(&ssh, &profiles, &load_proxies(st).await?, None)
        .map_err(invalid_params)?;
    let network = st.get_or_open_network_resources().await.map_err(internal)?;
    let vault = st.vault.lock().await.clone();
    fn attach(
        ssh: &mut SshProfile,
        profiles: &[Profile],
        network: Option<&crate::network_resources::NetworkResourceStore>,
        vault: &Option<crate::vault::VaultStore>,
        path: &mut Vec<Uuid>,
    ) -> Result<(), RpcError> {
        if path.len() > 32 {
            return Err(invalid_params("proxy chain exceeds 32 levels"));
        }
        if let Some(id) = ssh.proxy_id {
            if path.contains(&id) {
                return Err(invalid_params("proxy cycle"));
            }
            let proxy = network
                .ok_or_else(|| internal("proxy store not configured"))?
                .get_proxy(id)
                .map_err(|e| internal(e.to_string()))?
                .ok_or_else(|| invalid_params("proxy resource not found"))?;
            path.push(id);
            match proxy.config {
                crate::network_resources::ProxyConfig::SshJump { profile_id } => {
                    let p = profiles
                        .iter()
                        .find(|p| p.id == profile_id)
                        .ok_or_else(|| invalid_params("proxy SSH profile not found"))?;
                    let ProfileKind::Ssh { ssh: hop } = &p.spec else {
                        return Err(invalid_params("proxy target is not SSH"));
                    };
                    let hop = crate::profile::resolve_jump_references(hop, profiles, &mut vec![])
                        .map_err(|e| invalid_params(e.to_string()))?;
                    if !ssh.jump_profile_ids.is_empty() || !ssh.jump_via.is_empty() {
                        return Err(invalid_params(
                            "SSH proxy and jump chain cannot be combined",
                        ));
                    }
                    ssh.jump_via.push(hop);
                }
                _ => {
                    ssh.resolved_proxy = Some(Arc::new(crate::proxy_transport::ResolvedProxy {
                        resource: proxy,
                        vault: vault
                            .clone()
                            .map(|v| Arc::new(v) as Arc<dyn crate::vault::VaultLookup>),
                    }))
                }
            }
            path.pop();
            ssh.proxy_id = None;
        }
        let mut flat = Vec::new();
        for mut hop in std::mem::take(&mut ssh.jump_via) {
            attach(&mut hop, profiles, network, vault, path)?;
            flat.append(&mut hop.jump_via);
            flat.push(hop);
        }
        ssh.jump_via = flat;
        Ok(())
    }
    ssh = crate::profile::resolve_jump_references(&ssh, &profiles, &mut vec![])
        .map_err(|e| invalid_params(e.to_string()))?;
    attach(&mut ssh, &profiles, network.as_ref(), &vault, &mut vec![])?;
    ssh::vault_resolve::resolve_profile_vault_auth(vault.as_ref(), &mut ssh)
        .await
        .map_err(|e| internal(e.to_string()))?;
    Ok(ssh)
}

pub(super) async fn resolve_ssh_profile(
    st: &AppState,
    profile_id: Uuid,
) -> Result<SshProfile, RpcError> {
    let profile = load_effective_catalog(st)
        .await?
        .into_iter()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| invalid_params(format!("profile not found: {profile_id}")))?;
    match profile.spec {
        ProfileKind::Ssh { ssh } => materialize_ssh_profile(st, ssh).await,
        _ => Err(invalid_params("profile is not SSH")),
    }
}

pub(super) async fn open_remote_desktop(
    st: &AppState,
    kind: &str,
    spec: RemoteDesktopSpec,
) -> Result<Value, RpcError> {
    let kind_lc = kind.to_ascii_lowercase();
    let mut local_port = if spec.local_bind_port > 0 {
        spec.local_bind_port
    } else {
        0
    };
    let mut tunnel_id = None;
    if let Some(pid) = spec.ssh_profile_id {
        let ssh = resolve_ssh_profile(st, pid).await?;
        let kh = st.known_hosts.lock().await.clone();
        let bind_port = if local_port > 0 { local_port } else { 0 };
        let meta = st
            .tunnels
            .open(
                TunnelOpenRequest {
                    profile: ssh,
                    kind: TunnelKind::Local,
                    bind_host: "127.0.0.1".into(),
                    bind_port,
                    target_host: spec.host.clone(),
                    target_port: spec.port,
                },
                kh,
            )
            .await
            .map_err(|e| internal(e.to_string()))?;
        local_port = meta.bind_port;
        tunnel_id = Some(meta.id);
    } else if local_port == 0 {
        local_port = spec.port;
    }
    let address = if tunnel_id.is_some() {
        format!("127.0.0.1:{local_port}")
    } else {
        format!("{}:{}", spec.host, spec.port)
    };
    remote::launch_viewer(&kind_lc, &address).map_err(|e| internal(e.to_string()))?;
    Ok(json!({
        "local_address": address,
        "tunnel_id": tunnel_id,
    }))
}

// --- tunnel.* ------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct TunnelOpenParams {
    #[serde(default)]
    profile_id: Option<Uuid>,
    #[serde(default)]
    profile: Option<SshProfile>,
    kind: TunnelKind,
    bind_host: String,
    bind_port: u16,
    target_host: String,
    target_port: u16,
}

#[derive(Debug, Deserialize)]
struct TunnelIdParams {
    id: Uuid,
}

pub(super) fn register_tunnel(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        let st = state.clone();
        dispatcher.register("tunnel.open", move |params| {
            let st = st.clone();
            async move {
                let p: TunnelOpenParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let kh = st.known_hosts.lock().await.clone();
                let profile = match (p.profile_id, p.profile) {
                    (Some(id), _) => resolve_ssh_profile(&st, id).await?,
                    (None, Some(profile)) => materialize_ssh_profile(&st, profile).await?,
                    _ => return Err(invalid_params("profile_id or profile required")),
                };
                let req = TunnelOpenRequest {
                    profile,
                    kind: p.kind,
                    bind_host: p.bind_host,
                    bind_port: p.bind_port,
                    target_host: p.target_host,
                    target_port: p.target_port,
                };
                let meta = st
                    .tunnels
                    .open(req, kh)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(meta).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("tunnel.close", move |params| {
            let st = st.clone();
            async move {
                let p: TunnelIdParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let removed = st.tunnels.close(p.id).await;
                Ok(json!({ "closed": removed }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("tunnel.list", move |_params| {
            let st = st.clone();
            async move {
                let list = st.tunnels.list().await;
                serde_json::to_value(list).map_err(|e| internal(e.to_string()))
            }
        });
    }
}

// --- sync.oauth.* --------------------------------------------------------

#[derive(Debug, Deserialize)]
struct OAuthDeviceStartParams {
    provider: String,
    client_id: String,
    #[serde(default)]
    gitlab_base_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthDevicePollParams {
    provider: String,
    client_id: String,
    device_code: String,
    #[serde(default)]
    gitlab_base_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthProviderParams {
    provider: String,
}

pub(super) fn register_oauth(dispatcher: &Dispatcher, _state: Arc<AppState>) {
    dispatcher.register("sync.oauthDeviceStart", move |params| async move {
        let p: OAuthDeviceStartParams =
            serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        let prov = parse_oauth_provider(&p.provider)?;
        let start = oauth::device_start(prov, &p.client_id, p.gitlab_base_url.as_deref())
            .await
            .map_err(|e| internal(e.to_string()))?;
        serde_json::to_value(start).map_err(|e| internal(e.to_string()))
    });
    dispatcher.register("sync.oauthDevicePoll", move |params| async move {
        let p: OAuthDevicePollParams =
            serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        let prov = parse_oauth_provider(&p.provider)?;
        match oauth::device_poll(
            prov,
            &p.client_id,
            &p.device_code,
            p.gitlab_base_url.as_deref(),
        )
        .await
        {
            Ok(token) => Ok(json!({ "status": "ok", "token_len": token.len() })),
            Err(oauth::OAuthError::Pending) => Ok(json!({ "status": "pending" })),
            Err(oauth::OAuthError::SlowDown) => Ok(json!({ "status": "slow_down" })),
            Err(e) => Err(internal(e.to_string())),
        }
    });
    dispatcher.register("sync.oauthStatus", move |params| async move {
        let p: OAuthProviderParams =
            serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        let prov = parse_oauth_provider(&p.provider)?;
        let connected = oauth::load_token(prov)
            .map_err(|e| internal(e.to_string()))?
            .is_some();
        serde_json::to_value(oauth::OAuthStatus {
            provider: prov,
            connected,
        })
        .map_err(|e| internal(e.to_string()))
    });
    dispatcher.register("sync.oauthClear", move |params| async move {
        let p: OAuthProviderParams =
            serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        let prov = parse_oauth_provider(&p.provider)?;
        oauth::clear_token(prov).map_err(|e| internal(e.to_string()))?;
        Ok(json!({ "cleared": true }))
    });
}

// --- remote.* ------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RemoteOpenParams {
    kind: String,
    host: String,
    port: u16,
    #[serde(default)]
    ssh_profile_id: Option<Uuid>,
    #[serde(default)]
    local_bind_port: u16,
}

#[derive(Debug, Deserialize)]
struct RemoteOpenProfileParams {
    profile_id: Uuid,
}

pub(super) fn register_remote(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        let st = state.clone();
        dispatcher.register("remote.open", move |params| {
            let st = st.clone();
            async move {
                let p: RemoteOpenParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                open_remote_desktop(
                    &st,
                    &p.kind,
                    RemoteDesktopSpec {
                        host: p.host,
                        port: p.port,
                        ssh_profile_id: p.ssh_profile_id,
                        local_bind_port: p.local_bind_port,
                        ..Default::default()
                    },
                )
                .await
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("remote.openProfile", move |params| {
            let st = st.clone();
            async move {
                let p: RemoteOpenProfileParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let profile = load_effective_catalog(&st)
                    .await?
                    .into_iter()
                    .find(|profile| profile.id == p.profile_id)
                    .ok_or_else(|| {
                        invalid_params(format!("profile not found: {}", p.profile_id))
                    })?;
                match profile.spec {
                    ProfileKind::Rdp { rdp } => open_remote_desktop(&st, "rdp", rdp).await,
                    ProfileKind::Vnc { spec } => open_remote_desktop(&st, "vnc", spec).await,
                    ProfileKind::Ssh { .. } => {
                        Err(invalid_params("profile is SSH; use session.openSshProfile"))
                    }
                }
            }
        });
    }
}

/// MCP uses a separate authenticated SSH exec connection; it never writes into
/// a shell or consumes session output. Dropping the channel cancels collection.
pub async fn mcp_run_command(
    state: &AppState,
    profile_id: Uuid,
    command: &str,
    timeout_ms: u64,
    max_bytes: usize,
) -> Result<Value, String> {
    if command.is_empty()
        || command.len() > 16384
        || command.contains('\0')
        || !(1..=120000).contains(&timeout_ms)
        || !(1..=1048576).contains(&max_bytes)
    {
        return Err("invalid command, timeout or output limit".into());
    }
    let profile = resolve_ssh_profile(state, profile_id)
        .await
        .map_err(|_| "unable to resolve SSH profile".to_string())?;
    let known_hosts = state.known_hosts.lock().await.clone();
    if known_hosts.is_none() {
        return Err("known-hosts store must be configured before MCP exec".into());
    }
    let transport = load_ssh_transport_settings(state).await;
    let operation = async {
        let handle = ssh::connect_authenticated(&profile, known_hosts, transport)
            .await
            .map_err(|_| "SSH connection or authentication failed".to_string())?;
        let mut channel = handle
            .channel_open_session()
            .await
            .map_err(|_| "unable to open SSH exec channel".to_string())?;
        channel
            .exec(true, command)
            .await
            .map_err(|_| "SSH exec request failed".to_string())?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut status = None;
        let mut truncated = false;
        while let Some(message) = channel.wait().await {
            match message {
                russh::ChannelMsg::Data { ref data }
                | russh::ChannelMsg::ExtendedData { ref data, .. } => {
                    let available = max_bytes.saturating_sub(stdout.len() + stderr.len());
                    let take = available.min(data.len());
                    if matches!(message, russh::ChannelMsg::Data { .. }) {
                        stdout.extend_from_slice(&data[..take]);
                    } else {
                        stderr.extend_from_slice(&data[..take]);
                    }
                    if take < data.len() {
                        truncated = true;
                        break;
                    }
                }
                russh::ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                russh::ChannelMsg::Close => break,
                _ => {}
            }
        }
        let _ = channel.close().await;
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "MCP exec complete", "en")
            .await;
        Ok(
            json!({"stdout": String::from_utf8_lossy(&stdout), "stderr": String::from_utf8_lossy(&stderr), "exit_status":status,"truncated":truncated}),
        )
    };
    tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), operation)
        .await
        .map_err(|_| "SSH exec timed out; remote command may still be running".to_string())?
}
