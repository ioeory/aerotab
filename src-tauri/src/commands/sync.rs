use super::*;
use crate::sync::OplogDriverSettingsExt;

#[derive(Debug, Deserialize)]
struct ConfigureWebDavParams {
    #[serde(default = "default_sync_protocol")]
    protocol: u32,
    base_url: String,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    password: Option<String>,
    /// Master password for E2E encryption.
    master_password: String,
    /// Optional device id override (for tests). Random UUID otherwise.
    #[serde(default)]
    device_id: Option<Uuid>,
    /// If true, use cheap Argon2id params (tests / smoke).
    #[serde(default)]
    test_cheap_kdf: bool,
    /// Optional sled state directory. If provided, local state survives
    /// process restart.
    #[serde(default)]
    state_dir: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ConfigureGitParams {
    #[serde(default = "default_sync_protocol")]
    protocol: u32,
    #[serde(default)]
    repo_path: Option<String>,
    master_password: String,
    #[serde(default)]
    device_id: Option<Uuid>,
    #[serde(default)]
    test_cheap_kdf: bool,
    #[serde(default)]
    state_dir: Option<String>,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    author_email: Option<String>,
    /// Optional remote URL. If supplied, sync.now will fetch+push.
    #[serde(default)]
    remote_url: Option<String>,
    #[serde(default = "default_remote_name")]
    remote_name: String,
    #[serde(default = "default_remote_branch")]
    remote_branch: String,
    #[serde(default)]
    remote_user: Option<String>,
    #[serde(default)]
    remote_password: Option<String>,
    #[serde(default)]
    remote_ssh_key: Option<String>,
    #[serde(default)]
    remote_ssh_passphrase: Option<String>,
    /// SSH port when remote uses SSH (default 22). Embedded in `ssh://` remote URL.
    #[serde(default)]
    remote_ssh_port: Option<u16>,
    /// `ssh` | `https` — explicit transport from UI (avoids mis-detecting SSH as HTTPS).
    #[serde(default)]
    remote_auth: Option<String>,
    /// `github` or `gitlab` — load access token from OS keyring.
    #[serde(default)]
    oauth_provider: Option<String>,
}

pub(super) struct GitBackendSpec<'a> {
    pub repo_path: Option<&'a str>,
    pub author_name: Option<&'a str>,
    pub author_email: Option<&'a str>,
    pub remote_url: Option<&'a str>,
    pub remote_name: &'a str,
    pub remote_branch: &'a str,
    pub remote_user: Option<&'a str>,
    pub remote_password: Option<&'a str>,
    pub remote_ssh_key: Option<&'a str>,
    pub remote_ssh_passphrase: Option<&'a str>,
    pub remote_ssh_port: Option<u16>,
    pub remote_auth: Option<&'a str>,
    pub oauth_provider: Option<&'a str>,
}

pub(super) fn build_git_backend(spec: GitBackendSpec<'_>) -> Result<GitBackend, RpcError> {
    use crate::sync::backends::git::{
        align_git_remote_url, default_git_repo_path, GitRemoteTransport,
    };
    let transport = match spec.remote_auth {
        Some("ssh") => GitRemoteTransport::Ssh,
        Some("https") => GitRemoteTransport::Https,
        _ if spec.oauth_provider.is_some()
            || spec.remote_password.is_some_and(|s| !s.is_empty()) =>
        {
            GitRemoteTransport::Https
        }
        _ if spec.remote_ssh_key.is_some_and(|s| !s.is_empty()) => GitRemoteTransport::Ssh,
        _ => GitRemoteTransport::Unspecified,
    };
    let aligned_url = spec
        .remote_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|u| align_git_remote_url(u, transport, spec.remote_ssh_port));
    let resolved_path = match spec.repo_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => std::path::PathBuf::from(custom),
        None => default_git_repo_path(aligned_url.as_deref(), spec.remote_branch),
    };
    let mut backend =
        GitBackend::open_or_init(resolved_path).map_err(|e| internal(e.to_string()))?;
    if let (Some(name), Some(email)) = (
        spec.author_name.filter(|s| !s.trim().is_empty()),
        spec.author_email.filter(|s| !s.trim().is_empty()),
    ) {
        backend = backend.with_author(name, email);
    }
    if let Some(url) = aligned_url.as_deref() {
        backend = backend
            .with_remote(spec.remote_name, url, spec.remote_branch)
            .map_err(|e| internal(e.to_string()))?;
        if let Some(provider) = spec.oauth_provider.filter(|s| !s.is_empty()) {
            let prov = parse_oauth_provider(provider)?;
            if let Some(token) = oauth::load_token(prov).map_err(|e| internal(e.to_string()))? {
                let (user, pass) = oauth_https_credentials(prov, token);
                backend = backend.with_https_auth(user, pass);
            } else {
                return Err(invalid_params(
                    "OAuth token missing; complete device sign-in first",
                ));
            }
        } else if let Some(pw) = spec.remote_password.filter(|s| !s.is_empty()) {
            // Empty username delegates to git.rs host-based default (`x-access-token` / `oauth2` / `git`).
            let user = spec
                .remote_user
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("");
            backend = backend.with_https_auth(user, pw);
        }
        if transport == GitRemoteTransport::Ssh {
            if let Some(key) = spec.remote_ssh_key.map(str::trim).filter(|s| !s.is_empty()) {
                backend = backend.with_ssh_key(
                    key,
                    spec.remote_ssh_passphrase
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                );
            }
        }
    }
    Ok(backend)
}

pub(super) fn default_sync_protocol() -> u32 {
    3
}

fn default_remote_name() -> String {
    "origin".into()
}
fn default_remote_branch() -> String {
    "aerotab-sync".into()
}

#[derive(Debug, Deserialize)]
struct StartAutoSyncParams {
    /// Tick interval in milliseconds. Must be > 0.
    interval_ms: u64,
    /// Optional selected sync groups. Empty means all groups.
    #[serde(default)]
    groups: Vec<Group>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct SyncNowParams {
    #[serde(default)]
    pub(super) preview_token: Option<Uuid>,
    /// Optional selected sync groups. Empty means all groups.
    #[serde(default)]
    pub(super) groups: Vec<Group>,
}

pub(super) fn selected_sync_groups(groups: Vec<Group>) -> Vec<Group> {
    let mut out = Vec::new();
    for group in groups {
        if !out.contains(&group) {
            out.push(group);
        }
    }
    if out.is_empty() {
        Group::ALL
            .into_iter()
            .filter(|g| *g != Group::Notes)
            .collect()
    } else {
        out
    }
}

#[derive(Debug, Deserialize)]
struct SyncRecordParams {
    group: Group,
    id: Uuid,
}

#[derive(Debug, Deserialize)]
struct SyncPutParams {
    group: Group,
    id: Uuid,
    /// Base64-encoded payload bytes.
    data: String,
}

#[derive(Debug, Deserialize)]
struct SyncListParams {
    group: Group,
}

pub(super) async fn require_engine(st: &AppState) -> Result<Arc<SyncEngine>, RpcError> {
    st.sync
        .lock()
        .await
        .clone()
        .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "sync not configured"))
}

pub(super) fn resolve_sync_kdf_params(test_cheap_kdf: bool) -> KdfParams {
    #[cfg(test)]
    if test_cheap_kdf {
        return KdfParams::test_cheap();
    }
    let _ = test_cheap_kdf;
    KdfParams::DEFAULT
}

pub(super) fn register_sync(dispatcher: &Dispatcher, state: Arc<AppState>) {
    cloud_commands::register(dispatcher, state.clone());
    maintenance_commands::register(dispatcher, state.clone());
    {
        let st = state.clone();
        dispatcher.register("sync.configureWebdav", move |params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                let p: ConfigureWebDavParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let target = format!(
                    "webdav:{:?}:{:?}:{:?}",
                    p.base_url,
                    p.user,
                    p.password
                        .as_ref()
                        .map(|s| Uuid::new_v5(&Uuid::NAMESPACE_OID, s.as_bytes()))
                );
                let backend = Arc::new(WebDavBackend::with_auth(p.base_url, p.user, p.password));
                let blobs: Arc<dyn BlobStore> = backend.clone();
                let params_kdf = resolve_sync_kdf_params(p.test_cheap_kdf);
                let device_id = if let Some(dir) = p.state_dir.as_ref() {
                    crate::sync::persistence::device_identity(
                        std::path::Path::new(dir),
                        p.device_id,
                    )
                    .map_err(|e| internal(e.to_string()))?
                } else if let Some(settings) = st.settings.lock().await.as_ref() {
                    let existing = settings
                        .local_get("sync.deviceId")
                        .map_err(|e| internal(e.to_string()))?;
                    if let Some(value) = existing {
                        serde_json::from_value(value)
                            .map_err(|e| internal(format!("invalid device identity: {e}")))?
                    } else {
                        let id = p.device_id.unwrap_or_else(Uuid::new_v4);
                        settings
                            .local_set("sync.deviceId", &json!(id))
                            .map_err(|e| internal(e.to_string()))?;
                        id
                    }
                } else {
                    p.device_id.unwrap_or_else(Uuid::new_v4)
                };
                let password = p.master_password.into_bytes();
                let mut engine = SyncEngine::new(device_id, password.clone(), params_kdf, backend);
                if let Some(dir) = p.state_dir.as_ref() {
                    let store =
                        Arc::new(SledStore::open(dir).map_err(|e| internal(e.to_string()))?);
                    engine = engine
                        .with_store(store)
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                }
                if p.state_dir.is_none() {
                    if let Some(settings) = st.settings.lock().await.clone() {
                        engine = engine
                            .with_store(Arc::new(crate::sync::persistence::SettingsSyncStore(
                                settings,
                            )))
                            .await
                            .map_err(|e| internal(e.to_string()))?;
                    }
                }
                let mut driver = OplogDriver::new(blobs, device_id, password.clone(), params_kdf)
                    .with_protocol(p.protocol)
                    .map_err(|e| invalid_params(e.to_string()))?
                    .with_target(&target);
                if let Some(dir) = p.state_dir.as_ref() {
                    driver = driver
                        .with_state_file(std::path::Path::new(dir).join("oplog.json"))
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                }
                if p.state_dir.is_none() {
                    if let Some(settings) = st.settings.lock().await.clone() {
                        driver = driver
                            .with_settings(settings)
                            .map_err(|e| internal(e.to_string()))?;
                    }
                }
                let oplog = Arc::new(driver);
                // Configuration is local only; never publish a snapshot before
                // fetching and reconciling the remote.
                stop_auto(&st).await;
                configure_sync_approval(&st, &target, p.state_dir.as_deref(), &oplog).await?;
                *st.sync.lock().await = Some(Arc::new(engine));
                *st.sync_kind.lock().await = Some("webdav");
                *st.git_backend.lock().await = None;
                *st.oplog.lock().await = Some(oplog);
                *st.oplog_last.lock().await = None;
                Ok(json!({ "device_id": device_id, "protocol": p.protocol }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.configureGit", move |params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                let p: ConfigureGitParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let backend = build_git_backend(GitBackendSpec {
                    repo_path: p.repo_path.as_deref(),
                    author_name: p.author_name.as_deref(),
                    author_email: p.author_email.as_deref(),
                    remote_url: p.remote_url.as_deref(),
                    remote_name: &p.remote_name,
                    remote_branch: &p.remote_branch,
                    remote_user: p.remote_user.as_deref(),
                    remote_password: p.remote_password.as_deref(),
                    remote_ssh_key: p.remote_ssh_key.as_deref(),
                    remote_ssh_passphrase: p.remote_ssh_passphrase.as_deref(),
                    remote_ssh_port: p.remote_ssh_port,
                    remote_auth: p.remote_auth.as_deref(),
                    oauth_provider: p.oauth_provider.as_deref(),
                })?;
                let configured_backend = backend.clone();
                let target = backend.target_identity();
                let blobs: Arc<dyn BlobStore> = Arc::new(backend.clone());
                let backend_dyn: Arc<dyn crate::sync::SyncBackend> = Arc::new(backend);
                let params_kdf = resolve_sync_kdf_params(p.test_cheap_kdf);
                let device_id = if let Some(dir) = p.state_dir.as_ref() {
                    crate::sync::persistence::device_identity(
                        std::path::Path::new(dir),
                        p.device_id,
                    )
                    .map_err(|e| internal(e.to_string()))?
                } else if let Some(settings) = st.settings.lock().await.as_ref() {
                    let existing = settings
                        .local_get("sync.deviceId")
                        .map_err(|e| internal(e.to_string()))?;
                    if let Some(value) = existing {
                        serde_json::from_value(value)
                            .map_err(|e| internal(format!("invalid device identity: {e}")))?
                    } else {
                        let id = p.device_id.unwrap_or_else(Uuid::new_v4);
                        settings
                            .local_set("sync.deviceId", &json!(id))
                            .map_err(|e| internal(e.to_string()))?;
                        id
                    }
                } else {
                    p.device_id.unwrap_or_else(Uuid::new_v4)
                };
                let password = p.master_password.into_bytes();
                let mut engine =
                    SyncEngine::new(device_id, password.clone(), params_kdf, backend_dyn);
                if let Some(dir) = p.state_dir.as_ref() {
                    let store =
                        Arc::new(SledStore::open(dir).map_err(|e| internal(e.to_string()))?);
                    engine = engine
                        .with_store(store)
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                }
                if p.state_dir.is_none() {
                    if let Some(settings) = st.settings.lock().await.clone() {
                        engine = engine
                            .with_store(Arc::new(crate::sync::persistence::SettingsSyncStore(
                                settings,
                            )))
                            .await
                            .map_err(|e| internal(e.to_string()))?;
                    }
                }
                let mut driver = OplogDriver::new(blobs, device_id, password.clone(), params_kdf)
                    .with_protocol(p.protocol)
                    .map_err(|e| invalid_params(e.to_string()))?
                    .with_target(&target);
                if let Some(dir) = p.state_dir.as_ref() {
                    driver = driver
                        .with_state_file(std::path::Path::new(dir).join("oplog.json"))
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                }
                if p.state_dir.is_none() {
                    if let Some(settings) = st.settings.lock().await.clone() {
                        driver = driver
                            .with_settings(settings)
                            .map_err(|e| internal(e.to_string()))?;
                    }
                }
                let oplog = Arc::new(driver);
                // Git acknowledgement happens only after commit + remote push.
                let oplog = Arc::new(
                    Arc::try_unwrap(oplog)
                        .map_err(|_| internal("oplog shared during configure"))?
                        .defer_upload_confirmation(),
                );
                // Snapshot publication belongs to an explicit reconciled cycle.
                stop_auto(&st).await;
                configure_sync_approval(&st, &target, p.state_dir.as_deref(), &oplog).await?;
                *st.sync.lock().await = Some(Arc::new(engine));
                *st.sync_kind.lock().await = Some("git");
                *st.git_backend.lock().await = Some(configured_backend);
                *st.oplog.lock().await = Some(oplog);
                *st.oplog_last.lock().await = None;
                Ok(json!({ "device_id": device_id, "protocol": p.protocol }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.put", move |params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                st.sync_approval.lock().await.pending = None;
                let p: SyncPutParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let bytes = BASE64
                    .decode(p.data.as_bytes())
                    .map_err(|e| invalid_params(format!("bad base64: {e}")))?;
                let eng = require_engine(&st).await?;
                eng.put_local(p.group, RecordId(p.id), bytes)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.delete", move |params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                st.sync_approval.lock().await.pending = None;
                let p: SyncRecordParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let eng = require_engine(&st).await?;
                eng.delete_local(p.group, RecordId(p.id))
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.get", move |params| {
            let st = st.clone();
            async move {
                let p: SyncRecordParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let eng = require_engine(&st).await?;
                match eng.get_local(p.group, RecordId(p.id)).await {
                    Some(bytes) => Ok(json!({ "data": BASE64.encode(&bytes) })),
                    None => Ok(Value::Null),
                }
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.list", move |params| {
            let st = st.clone();
            async move {
                let p: SyncListParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let eng = require_engine(&st).await?;
                let ids = eng.list_local(p.group).await;
                Ok(Value::Array(ids.into_iter().map(|r| json!(r.0)).collect()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.ensureVaultUnlock", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct EnsureVaultUnlockParams {
                    password: Option<String>,
                    account: Option<String>,
                }
                let p: EnsureVaultUnlockParams = if params.is_null() {
                    EnsureVaultUnlockParams {
                        password: None,
                        account: None,
                    }
                } else {
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?
                };
                let vault = match st.vault.lock().await.clone() {
                    Some(v) => v,
                    None => {
                        return Ok(json!({
                            "configured": false,
                            "initialized": false,
                            "unlocked": false,
                        }));
                    }
                };
                let settings = require_settings(&st).await.ok();
                let initialized = vault
                    .is_initialized()
                    .map_err(|e| internal(e.to_string()))?;
                if !initialized {
                    return Ok(json!({
                        "configured": true,
                        "initialized": false,
                        "unlocked": false,
                    }));
                }
                let unlocked = if vault.is_unlocked().await {
                    true
                } else {
                    crate::sync::bridge::try_unlock_vault_for_sync(
                        &vault,
                        settings.as_ref(),
                        p.password.as_deref(),
                        p.account.as_deref(),
                    )
                    .await
                    .map_err(|e| internal(e.to_string()))?
                };
                Ok(json!({
                    "configured": true,
                    "initialized": true,
                    "unlocked": unlocked,
                }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.now", move |params| {
            let st = st.clone();
            async move {
                let p: SyncNowParams = if params.is_null() {
                    SyncNowParams::default()
                } else {
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?
                };
                let groups = selected_sync_groups(p.groups);
                let (results, bridge_notes) =
                    match run_sync_now_cycle(&st, &groups, p.preview_token).await {
                        Ok(v) => {
                            let at_ms = now_ms();
                            *st.sync_last_ms.lock().await = Some(at_ms);
                            record_sync_history_ok(&st, "manual", &groups, &v.0, at_ms).await;
                            v
                        }
                        Err(e) => {
                            record_sync_history_err(&st, "manual", &groups, &e).await;
                            return Err(e);
                        }
                    };
                let mut obj: serde_json::Map<String, Value> = results
                    .into_iter()
                    .map(|(g, s)| {
                        let key = format!("{g:?}");
                        let v = serde_json::to_value(s).unwrap_or(Value::Null);
                        (key, v)
                    })
                    .collect();
                obj.insert(
                    "_bridge".into(),
                    serde_json::to_value(bridge_notes).unwrap_or(Value::Null),
                );
                if let Some(meta) = *st.oplog_last.lock().await {
                    obj.insert(
                        "_oplog".into(),
                        serde_json::to_value(meta).unwrap_or(Value::Null),
                    );
                }
                Ok(Value::Object(obj))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.startAutoSync", move |params| {
            let st = st.clone();
            async move {
                let p: StartAutoSyncParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.interval_ms == 0 {
                    return Err(invalid_params("interval_ms must be > 0"));
                }
                require_engine(&st).await?;
                require_completed_sync_setup(&st, &selected_sync_groups(p.groups.clone()), None)
                    .await?;
                stop_auto(&st).await;
                let interval = std::time::Duration::from_millis(p.interval_ms);
                let groups = selected_sync_groups(p.groups);
                let st_immediate = st.clone();
                let groups_now = groups.clone();
                // Run one cycle immediately so users see activity without waiting a full interval.
                match run_sync_now_cycle(&st_immediate, &groups_now, None).await {
                    Ok((results, _)) => {
                        let at_ms = now_ms();
                        *st_immediate.sync_last_ms.lock().await = Some(at_ms);
                        record_sync_history_ok(&st_immediate, "auto", &groups_now, &results, at_ms)
                            .await;
                    }
                    Err(e) => {
                        tracing::warn!(error = ?e, "auto-sync initial cycle failed");
                        record_sync_history_err(&st_immediate, "auto", &groups_now, &e).await;
                    }
                }
                let st_tick = st.clone();
                let handle = tokio::spawn(async move {
                    let mut ticker = tokio::time::interval(interval);
                    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    // `interval.tick()` is ready immediately; skip it because we already
                    // ran one cycle synchronously above.
                    ticker.tick().await;
                    loop {
                        ticker.tick().await;
                        match run_sync_now_cycle(&st_tick, &groups, None).await {
                            Ok((results, _)) => {
                                let at_ms = now_ms();
                                *st_tick.sync_last_ms.lock().await = Some(at_ms);
                                record_sync_history_ok(&st_tick, "auto", &groups, &results, at_ms)
                                    .await;
                            }
                            Err(e) => {
                                tracing::warn!(error = ?e, "auto-sync tick failed");
                                record_sync_history_err(&st_tick, "auto", &groups, &e).await;
                            }
                        }
                    }
                });
                *st.sync_auto.lock().await = Some(handle);
                *st.sync_auto_interval_ms.lock().await = Some(p.interval_ms);
                Ok(json!({ "interval_ms": p.interval_ms }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.stopAutoSync", move |_params| {
            let st = st.clone();
            async move {
                let was_running = stop_auto(&st).await;
                Ok(json!({ "stopped": was_running }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.status", move |_params| {
            let st = st.clone();
            async move {
                let kind = *st.sync_kind.lock().await;
                let configured = st.sync.lock().await.is_some();
                let device_id = st
                    .sync
                    .lock()
                    .await
                    .as_ref()
                    .map(|e| e.device_id().to_string());
                let last_sync_ms = latest_successful_sync_ms(&st).await;
                let auto_interval_ms = *st.sync_auto_interval_ms.lock().await;
                let auto_running = st.sync_auto.lock().await.is_some();
                let protocol = st.oplog.lock().await.as_ref().map(|d|d.protocol()).unwrap_or(1);
                let cursors = if let Some(oplog) = st.oplog.lock().await.as_ref() {
                    Some(
                        oplog
                            .cursors_snapshot()
                            .await
                            .into_iter()
                            .map(|(k, v)| (k.to_string(), v))
                            .collect::<std::collections::BTreeMap<_, _>>(),
                    )
                } else {
                    None
                };
                let own_seq = st.oplog.lock().await.as_ref().map(|o| o.own_seq());
                let last_oplog = *st.oplog_last.lock().await;
                Ok(json!({
                    "configured": configured,
                    "kind": kind,
                    "deviceId": device_id,
                    "lastSyncMs": last_sync_ms,
                    "autoIntervalMs": auto_interval_ms,
                    "autoRunning": auto_running,
                    "notesPausedDirty": st.notes.lock().await.as_ref().is_some_and(|s|s.sync_paused()),
                    "protocol": protocol,
                    "cursors": cursors,
                    "ownSeq": own_seq,
                    "lastOplog": last_oplog,
                }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.capacity", move |_params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                if let Some(git) = st.git_backend.lock().await.clone() {
                    return serde_json::to_value(git.capacity().await.map_err(|e| internal(e.to_string()))?).map_err(|e| internal(e.to_string()));
                }
                let driver = st.oplog.lock().await.clone().ok_or_else(|| invalid_params("sync not configured"))?;
                let files = driver.blobs().list_blobs("").await.map_err(|e| internal(e.to_string()))?;
                let total: u64 = files.iter().map(|f| f.size).sum();
                let ops: Vec<_> = files.iter().filter(|f| f.path.contains("/ops/")).collect();
                let snaps: Vec<_> = files.iter().filter(|f| f.path.contains("/snapshots/")).collect();
                Ok(json!({"worktreeBytes": total, "gitBytes": null, "totalBytes": total,
                    "opBytes": ops.iter().map(|f| f.size).sum::<u64>(), "opFiles": ops.len(),
                    "snapshotBytes": snaps.iter().map(|f| f.size).sum::<u64>(), "snapshotFiles": snaps.len(),
                    "commits": null, "autoSquashThreshold": null, "historyRewriteAllowed": false, "scope": "remote listed payload bytes"}))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.rewriteHistory", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P { confirmation: String, expected_oid: String }
                let p: P = serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.confirmation != "REWRITE SYNC HISTORY" { return Err(invalid_params("explicit history rewrite confirmation required")); }
                let _operation = st.sync_operation.lock().await;
                let git = st.git_backend.lock().await.clone().ok_or_else(|| invalid_params("Git backend required"))?;
                let before = git.capacity().await.map_err(|e| internal(e.to_string()))?;
                if !before.history_rewrite_allowed || before.head_oid.as_deref() != Some(p.expected_oid.as_str()) {
                    return Err(invalid_params("branch or expected OID changed; refresh capacity and reconcile first"));
                }
                // No implicit fetch: the confirmed local tip must be the fetched,
                // reconciled remote tip, and push checks its live advertised OID.
                git.squash_orphan("sync: explicit history maintenance").await.map_err(|e| internal(e.to_string()))?;
                Ok(json!({"rewritten": true, "capacity": git.capacity().await.map_err(|e| internal(e.to_string()))?}))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.compact", move |params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                #[derive(Deserialize, Default)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    #[serde(default)]
                    groups: Option<Vec<String>>,
                }
                let p: P = if params.is_null() {
                    P::default()
                } else {
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?
                };
                projection::recover_projection(&st).await?;
                let eng = require_engine(&st).await?;
                let staged = eng.preview_copy().await;
                let oplog = st
                    .oplog
                    .lock()
                    .await
                    .clone()
                    .ok_or_else(|| invalid_params("oplog not configured"))?;
                let groups = match p.groups {
                    Some(names) => names
                        .into_iter()
                        .filter_map(|n| {
                            Group::from_slug(&n.to_ascii_lowercase()).or(match n.as_str() {
                                "Connections" => Some(Group::Connections),
                                "Appearance" => Some(Group::Appearance),
                                "Shortcuts" => Some(Group::Shortcuts),
                                "PluginCfg" => Some(Group::PluginCfg),
                                "Credentials" => Some(Group::Credentials),
                                "Notes" => Some(Group::Notes),
                                _ => None,
                            })
                        })
                        .collect::<Vec<_>>(),
                    None => Group::ALL.to_vec(),
                };
                if groups.is_empty() {
                    return Err(invalid_params("no valid groups"));
                }
                if oplog.protocol() != 3 {
                    return Err(invalid_params(
                        "explicit migration to v3 required for compaction",
                    ));
                }
                require_completed_sync_setup(&st, &groups, None).await?;
                if groups.contains(&Group::Notes)
                    && st
                        .notes
                        .lock()
                        .await
                        .as_ref()
                        .is_some_and(|n| n.sync_paused())
                {
                    return Err(invalid_params("save Notes drafts before compaction"));
                }
                if let Some(git) = st.git_backend.lock().await.clone() {
                    if git
                        .fetch_outcome()
                        .await
                        .map_err(|e| internal(e.to_string()))?
                        .discarded_local_batches
                    {
                        oplog
                            .reconcile_transport_change()
                            .await
                            .map_err(|e| internal(e.to_string()))?;
                    }
                }
                if let (Ok(profiles), Ok(settings)) =
                    (require_profiles(&st).await, require_settings(&st).await)
                {
                    crate::sync::bridge::export_locals(
                        &profiles,
                        &settings,
                        st.vault.lock().await.as_ref(),
                        &st.wasm_host.list().await,
                        &staged,
                        &groups,
                    )
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                }
                if groups.contains(&Group::Notes) {
                    if let Some(notes) = st.get_or_open_notes().await.map_err(internal)? {
                        crate::sync::bridge::preview_notes(&notes, &staged)
                            .await
                            .map_err(|e| internal(e.to_string()))?;
                    }
                }
                let (candidate, cursors) = oplog
                    .maintenance_candidate(&staged, &groups)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                projection::commit_projection(&st, &eng, &candidate, &groups, false).await?;
                oplog
                    .accept_maintenance_coverage(cursors)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                let eng = require_engine(&st).await?;
                let ok = oplog
                    .compact_now(&eng, &groups)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                if let Some(git) = st.git_backend.lock().await.clone() {
                    git.commit_cycle("sync: v3 compaction")
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                    git.push_remote()
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                    oplog
                        .confirm_uploaded()
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                }
                Ok(json!({"compacted":ok}))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.purgeV1", move |_params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                let engine=require_engine(&st).await?;
                let driver=st.oplog.lock().await.clone().ok_or_else(||invalid_params("sync not configured"))?;
                if driver.protocol()!=3 {return Err(invalid_params("verified v3 migration required"));}
                let blobs=driver.blobs();
                // Compare each legacy payload/tombstone with a fresh engine
                // reconstructed from durable v3 snapshots and operation logs.
                let durable=driver.empty_engine();
                let recovered=driver.readonly_v3_engine(&durable).await.map_err(|e|internal(e.to_string()))?;
                let mut verified=Vec::new();
                for group in Group::ALL {
                    let records:std::collections::HashMap<_,_>=recovered.snapshot_group(group).await.into_iter().collect();
                    for blob in blobs.list_blobs(&format!("{}/",group.as_str())).await.map_err(|e|internal(e.to_string()))? {
                        let Some(id)=blob.path.strip_prefix(&format!("{}/",group.as_str())).and_then(|s|s.strip_suffix(".bin")).and_then(|s|Uuid::parse_str(s).ok()).map(crate::sync::RecordId) else {continue;};
                        let bytes=blobs.get_blob(&blob.path).await.map_err(|e|internal(e.to_string()))?;
                        let old=engine.decode_legacy(&bytes).map_err(|e|internal(e.to_string()))?;
                        let new=records.get(&id).ok_or_else(||invalid_params("legacy record absent from durable v3 recovery"))?;
                        if old.payload!=new.payload || old.tombstone!=new.tombstone {return Err(invalid_params("legacy payload/tombstone differs from durable v3; no files deleted"));}
                        verified.push((blob.path,bytes));
                    }
                }
                for (path,bytes) in &verified {if blobs.get_blob(path).await.map_err(|e|internal(e.to_string()))?!=*bytes {return Err(invalid_params("legacy changed during verification; retry"));}}
                for (path,_) in &verified {blobs.delete_blob(path).await.map_err(|e|internal(e.to_string()))?;}
                if let Some(git)=st.git_backend.lock().await.clone() {git.commit_cycle("sync: verified legacy purge (history retained)").await.map_err(|e|internal(e.to_string()))?;git.push_remote().await.map_err(|e|internal(e.to_string()))?;}
                Ok(json!({"deleted":verified.len(),"gitHistoryUnchanged":true}))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.history", move |_params| {
            let st = st.clone();
            async move {
                let store = require_settings(&st).await?;
                let list =
                    crate::sync::history::load(&store).map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(list).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sync.historyClear", move |_params| {
            let st = st.clone();
            async move {
                let store = require_settings(&st).await?;
                crate::sync::history::clear(&store).map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
}

async fn record_sync_history_ok(
    st: &AppState,
    trigger: &str,
    groups: &[Group],
    results: &[(Group, SyncStats)],
    at_ms: i64,
) {
    if let Ok(store) = require_settings(st).await {
        if let Err(e) =
            crate::sync::history::append_success_at(&store, trigger, groups, results, at_ms)
        {
            tracing::warn!(error = %e, "sync history append failed");
        }
    }
}

async fn latest_successful_sync_ms(st: &AppState) -> Option<i64> {
    if let Some(ms) = *st.sync_last_ms.lock().await {
        return Some(ms);
    }
    let store = require_settings(st).await.ok()?;
    crate::sync::history::latest_success_ms(&store)
        .ok()
        .flatten()
}

async fn record_sync_history_err(st: &AppState, trigger: &str, groups: &[Group], err: &RpcError) {
    if let Ok(store) = require_settings(st).await {
        if let Err(e) =
            crate::sync::history::append_failure(&store, trigger, groups, err.message.clone())
        {
            tracing::warn!(error = %e, "sync history append failed");
        }
    }
}

/// Export locals → fetch → reconcile → import → push (Git).
pub(super) async fn invalidate_sync_approval(st: &AppState) {
    if let Some(store) = st.sync_approval_store.lock().await.as_ref() {
        let _ = store.local_set("sync.approval", &Value::Null);
    }
    *st.sync_approval.lock().await = SyncApproval {
        generation: Uuid::new_v4(),
        ..Default::default()
    };
}
pub(super) async fn configure_sync_approval(
    st: &AppState,
    target: &str,
    state_dir: Option<&str>,
    driver: &OplogDriver,
) -> Result<(), RpcError> {
    let target = Uuid::new_v5(&Uuid::NAMESPACE_URL, target.as_bytes()).to_string();
    let target = target.as_str();
    let store = if let Some(settings) = st.settings.lock().await.clone() {
        Some(settings)
    } else if let Some(dir) = state_dir {
        Some(
            SettingsStore::open(std::path::Path::new(dir).join("approval-local"))
                .map_err(|e| internal(e.to_string()))?,
        )
    } else {
        None
    };
    let saved = store
        .as_ref()
        .map(|s| {
            s.local_get("sync.approval")
                .map_err(|e| internal(e.to_string()))
        })
        .transpose()?
        .flatten();
    let binding = Some(driver.approval_binding());
    let blocked = driver
        .maintenance_journal()
        .map_err(|e| internal(e.to_string()))?
        .is_some_and(|v| !v.is_null());
    let approved = saved
        .as_ref()
        .filter(|v| {
            !blocked && v["schema"] == 2 && v["target"] == target && v["binding"] == json!(binding)
        })
        .and_then(|v| serde_json::from_value::<Vec<Group>>(v["groups"].clone()).ok());
    // A successful switch destroys old consent; returning to an old target must
    // not resurrect it. Caller cannot provide an approval in settings.sync.
    if approved.is_none() {
        if let Some(s) = &store {
            s.local_set("sync.approval", &Value::Null)
                .map_err(|e| internal(e.to_string()))?;
        }
    }
    *st.sync_approval_store.lock().await = store;
    *st.sync_approval.lock().await = SyncApproval {
        generation: Uuid::new_v4(),
        target: Some(target.to_string()),
        binding,
        approved,
        pending: None,
    };
    Ok(())
}
pub(super) async fn require_completed_sync_setup(
    st: &AppState,
    groups: &[Group],
    token: Option<Uuid>,
) -> Result<(), RpcError> {
    let binding = st.oplog.lock().await.as_ref().map(|d| d.approval_binding());
    let mut approval = st.sync_approval.lock().await;
    if approval.binding != binding {
        approval.approved = None;
        approval.pending = None;
        approval.binding = binding.clone();
        approval.generation = Uuid::new_v4();
    }
    if let Some(token) = token {
        if let Some((expected, selected, result)) = &approval.pending {
            if let Some(digest) = result["engineDigest"].as_str() {
                if require_engine(st)
                    .await?
                    .preview_digest()
                    .await
                    .map_err(|e| internal(e.to_string()))?
                    != digest
                {
                    return Err(invalid_params(
                        "engine changed since preview; preview again",
                    ));
                }
            }
            if groups.contains(&Group::Notes) {
                let store = st
                    .get_or_open_notes()
                    .await
                    .map_err(internal)?
                    .ok_or_else(|| internal("notes store unavailable"))?;
                if store.sync_paused()
                    || result["notesRevision"].as_u64()
                        != Some(
                            store
                                .sync_snapshot()
                                .map_err(|e| internal(e.to_string()))?
                                .2,
                        )
                {
                    return Err(invalid_params(
                        "Notes changed since preview; save drafts and preview again",
                    ));
                }
            }
            if *expected == token && selected == groups {
                if let (Some(store), Some(target)) = (
                    st.sync_approval_store.lock().await.as_ref(),
                    approval.target.as_ref(),
                ) {
                    store
                        .local_set(
                            "sync.approval",
                            &json!({"schema":2,"target":target,"binding":binding,"groups":groups}),
                        )
                        .map_err(|e| internal(e.to_string()))?;
                }
                approval.approved = Some(groups.to_vec());
                approval.pending = None;
                return Ok(());
            }
        }
        return Err(invalid_params("invalid or stale merge preview token"));
    }
    if approval.approved.as_deref() == Some(groups) {
        return Ok(());
    }
    Err(invalid_params(
        "complete setup and confirm the merge preview for this configuration and groups",
    ))
}

pub(super) async fn run_sync_now_cycle(
    st: &AppState,
    groups: &[crate::sync::Group],
    preview_token: Option<Uuid>,
) -> Result<
    (
        Vec<(crate::sync::Group, crate::sync::SyncStats)>,
        crate::sync::bridge::BridgeNotes,
    ),
    RpcError,
> {
    let _operation = st.sync_operation.lock().await;
    projection::recover_projection(st).await?;
    if st
        .oplog
        .lock()
        .await
        .as_ref()
        .is_some_and(|d| d.protocol() == 2)
    {
        return Err(invalid_params(
            "v2 is import-only; preview and confirm v3 migration",
        ));
    }
    require_completed_sync_setup(st, groups, preview_token).await?;
    let notes_paused = st
        .notes
        .lock()
        .await
        .as_ref()
        .is_some_and(|store| store.sync_paused());
    // Preserve the configured/approved group set; only defer Notes this tick.
    // Saving the draft clears ownership and Notes rejoins the next tick.
    let effective: Vec<_> = groups
        .iter()
        .copied()
        .filter(|g| *g != Group::Notes || !notes_paused)
        .collect();
    let groups = effective.as_slice();
    let current_engine = require_engine(st).await?;
    let eng = current_engine.as_ref();
    let profiles = require_profiles(st).await.ok();
    let settings = require_settings(st).await.ok();
    let vault = st.vault.lock().await.clone();
    let plugins = st.wasm_host.list().await;
    let notes_store = if groups.contains(&Group::Notes) {
        st.get_or_open_notes().await.map_err(internal)?
    } else {
        st.notes.lock().await.clone()
    };
    let notes_revision = if groups.contains(&Group::Notes) {
        let store = notes_store
            .as_ref()
            .ok_or_else(|| internal("notes store unavailable"))?;
        Some(
            crate::sync::bridge::export_notes(store, eng)
                .await
                .map_err(|e| internal(e.to_string()))?,
        )
    } else {
        None
    };
    // Locked credentials must not enter reconciliation (including previously cached
    // plaintext records). Other approved groups can continue syncing normally.
    let credentials_requested = groups.contains(&Group::Credentials);
    let credentials_initialized = match vault.as_ref() {
        Some(vault) => vault
            .is_initialized()
            .map_err(|e| internal(e.to_string()))?,
        None => false,
    };
    let credentials_unlocked = match vault.as_ref() {
        Some(vault) => vault.is_unlocked().await,
        None => false,
    };
    let effective: Vec<_> = groups
        .iter()
        .copied()
        .filter(|g| *g != Group::Credentials || (credentials_initialized && credentials_unlocked))
        .collect();
    let groups = effective.as_slice();
    let mut bridge_notes = crate::sync::bridge::BridgeNotes::default();
    if let (Some(profiles), Some(settings)) = (&profiles, &settings) {
        bridge_notes = crate::sync::bridge::export_locals(
            profiles,
            settings,
            vault.as_ref(),
            &plugins,
            eng,
            groups,
        )
        .await
        .map_err(|e| internal(e.to_string()))?;
    }
    bridge_notes.credentials_skipped_locked |=
        credentials_requested && credentials_initialized && !credentials_unlocked;
    bridge_notes.credentials_skipped_uninitialized |=
        credentials_requested && !credentials_initialized;
    let git = st.git_backend.lock().await.clone();
    if let Some(g) = &git {
        let changed = g
            .fetch_outcome()
            .await
            .map_err(|e| internal(e.to_string()))?;
        if changed.discarded_local_batches {
            if let Some(oplog) = st.oplog.lock().await.clone() {
                oplog
                    .reconcile_transport_change()
                    .await
                    .map_err(|e| internal(e.to_string()))?;
            }
        }
    }
    let results = if let Some(oplog) = st.oplog.lock().await.clone() {
        let (results, meta) = oplog
            .cycle(eng, groups)
            .await
            .map_err(|e| internal(e.to_string()))?;
        *st.oplog_last.lock().await = Some(meta);
        results
    } else {
        *st.oplog_last.lock().await = None;
        eng.sync_groups(groups.to_vec())
            .await
            .map_err(|e| internal(e.to_string()))?
    };
    if let (Some(profiles), Some(settings)) = (&profiles, &settings) {
        crate::sync::bridge::import_locals(profiles, settings, vault.as_ref(), eng, groups)
            .await
            .map_err(|e| internal(e.to_string()))?;
    }
    if let (Some(store), Some(revision)) = (notes_store.as_ref(), notes_revision) {
        crate::sync::bridge::import_notes(store, eng, revision)
            .await
            .map_err(|e| internal(e.to_string()))?;
    }
    bridge_notes.notes_paused_dirty = notes_paused;
    if let Some(g) = &git {
        // One commit per cycle covering every record put/delete in this tick.
        let device = eng.device_id();
        let msg = format!("sync({device}): cycle");
        g.commit_cycle(&msg)
            .await
            .map_err(|e| internal(e.to_string()))?;
        g.push_remote().await.map_err(|e| internal(e.to_string()))?;
        if let Some(oplog) = st.oplog.lock().await.clone() {
            oplog
                .confirm_uploaded()
                .await
                .map_err(|e| internal(e.to_string()))?;
        }
        match g.maybe_auto_squash().await {
            Ok(true) => tracing::info!("git sync: auto-squashed history to 1 commit"),
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(error = %e, "git sync: auto-squash skipped; will retry next cycle");
            }
        }
    }
    Ok((results, bridge_notes))
}

/// Cancels any running auto-sync task. Returns true if one was active.
pub(super) async fn stop_auto(st: &AppState) -> bool {
    let was_running = if let Some(h) = st.sync_auto.lock().await.take() {
        h.abort();
        true
    } else {
        false
    };
    *st.sync_auto_interval_ms.lock().await = None;
    was_running
}
