use super::*;

// --- ssh.hostStats -------------------------------------------------------

#[derive(Debug, Deserialize)]
struct HostStatsParams {
    #[serde(default)]
    profile: Option<SshProfile>,
    #[serde(default)]
    profile_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostInspectionParams {
    profile_id: Option<Uuid>,
    session_id: Option<Uuid>,
    checks: Vec<ssh::stats::InspectionCheck>,
}

pub(super) fn register_ssh_stats(dispatcher: &Dispatcher, state: Arc<AppState>) {
    let st = state.clone();
    let slots = Arc::new(tokio::sync::Semaphore::new(4));
    dispatcher.register("ssh.inspectHost", move |params| {
        let st = st.clone();
        let slots = slots.clone();
        async move {
            let p: HostInspectionParams = serde_json::from_value(params)
                .map_err(|_| invalid_params("invalid host inspection request"))?;
            let command = ssh::stats::inspection_command(&p.checks).map_err(invalid_params)?;
            let _permit = slots
                .try_acquire()
                .map_err(|_| internal("inspection busy"))?;
            let probe = match (p.profile_id, p.session_id) {
                (Some(id), None) => {
                    let profile = resolve_ssh_profile(&st, id)
                        .await
                        .map_err(|_| internal("profile-unavailable"))?;
                    let kh = st.known_hosts.lock().await.clone();
                    ssh::stats::probe_inspection(&profile, kh, &p.checks, &command).await
                }
                (None, Some(id)) => {
                    let shell = {
                        let channels = st.channels.lock().await;
                        match channels.get(&SessionId(id)) {
                            Some(SessionChannel::Ssh(entry)) => entry.shell.clone(),
                            _ => return Err(internal("session-unavailable")),
                        }
                    };
                    shell.inspect(&p.checks, &command).await
                }
                _ => return Err(invalid_params("select exactly one profile or session")),
            };
            let results = probe.map_err(|error| {
                internal(match error {
                    ssh::SshError::HostKeyMismatch(_) => "host-key",
                    ssh::SshError::Auth | ssh::SshError::Agent(_) => "auth",
                    _ => "ssh-or-probe",
                })
            })?;
            serde_json::to_value(results).map_err(|e| internal(e.to_string()))
        }
    });
    let st = state.clone();
    dispatcher.register("ssh.hostStats", move |params| {
        let st = st.clone();
        async move {
            let p: HostStatsParams =
                serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
            let profile = match (p.profile_id, p.profile) {
                (Some(id), _) => resolve_ssh_profile(&st, id).await?,
                (None, Some(profile)) => materialize_ssh_profile(&st, profile).await?,
                _ => return Err(invalid_params("profile_id or profile required")),
            };
            let kh = st.known_hosts.lock().await.clone();
            let stats = ssh::stats::probe_host_stats(&profile, kh)
                .await
                .map_err(|e| internal(e.to_string()))?;
            serde_json::to_value(stats).map_err(|e| internal(e.to_string()))
        }
    });
}

// --- sftp.* ---------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct SftpOpenParams {
    #[serde(default)]
    profile: Option<SshProfile>,
    #[serde(default)]
    profile_id: Option<Uuid>,
    #[serde(default)]
    sudo: bool,
}

#[derive(Debug, Deserialize)]
struct SftpOpenForSessionParams {
    session_id: String,
    #[serde(default)]
    sudo: bool,
}

#[derive(Debug, Deserialize)]
struct SftpIdParams {
    id: Uuid,
}

#[derive(Debug, Deserialize)]
struct SftpListParams {
    id: Uuid,
    path: String,
}

#[derive(Debug, Deserialize)]
struct SftpReadParams {
    id: Uuid,
    path: String,
}

#[derive(Debug, Deserialize)]
struct SftpWriteParams {
    id: Uuid,
    path: String,
    /// Base64-encoded bytes.
    data: String,
}

#[derive(Debug, Deserialize)]
struct SftpReadChunkParams {
    id: Uuid,
    path: String,
    offset: u64,
    len: u32,
}

#[derive(Debug, Deserialize)]
struct SftpWriteChunkParams {
    id: Uuid,
    path: String,
    offset: u64,
    /// Base64-encoded bytes.
    data: String,
    #[serde(default)]
    create: bool,
}

#[derive(Debug, Deserialize)]
struct SftpPathParams {
    id: Uuid,
    path: String,
}

#[derive(Debug, Deserialize)]
struct SftpRenameParams {
    id: Uuid,
    from: String,
    to: String,
}

#[derive(Debug, Deserialize)]
struct SftpDirectTransferParams {
    transfer_id: String,
    source_session_id: Uuid,
    dest_session_id: Uuid,
    source_path: String,
    kind: crate::remote_transfer::DirectTransferKind,
    dest_path: String,
    /// When true, caller already obtained (or remembered) agent-forward consent.
    #[serde(default)]
    consent_granted: bool,
}

#[derive(Debug, Deserialize)]
struct SftpDirectPreflightParams {
    source_session_id: Uuid,
    dest_session_id: Uuid,
    /// When true, run a short source-side tool probe (`rsync`/`scp`).
    #[serde(default = "default_true")]
    probe_tools: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct SftpRememberDirectConsentParams {
    source_host_key: String,
}

#[derive(Debug, Deserialize)]
struct SftpRelayTransferParams {
    transfer_id: String,
    source_session_id: Uuid,
    dest_session_id: Uuid,
    source_path: String,
    source_kind: SftpKind,
    dest_path: String,
}

#[derive(Debug, Deserialize)]
struct SftpCancelRelayParams {
    transfer_id: String,
}

async fn require_sftp(state: &AppState, id: Uuid) -> Result<Arc<Sftp>, RpcError> {
    state
        .sftp_sessions
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(|| RpcError::new(ErrorCode::SessionNotFound, format!("sftp session {id}")))
}

async fn require_sftp_profile(state: &AppState, id: Uuid) -> Result<SshProfile, RpcError> {
    state
        .sftp_profiles
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::SessionNotFound,
                format!("sftp session profile {id}"),
            )
        })
}

const RELAY_TRANSFER_CHUNK_SIZE: u32 = 1024 * 1024;
const SFTP_CHUNK_IO_TIMEOUT: Duration = Duration::from_secs(120);

fn relay_transfer_canceled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

async fn sftp_read_chunk_timed(
    sftp: &Sftp,
    path: &str,
    offset: u64,
    len: u32,
) -> Result<Vec<u8>, RpcError> {
    timeout(
        SFTP_CHUNK_IO_TIMEOUT,
        sftp.read_file_chunk(path, offset, len),
    )
    .await
    .map_err(|_| {
        internal(format!(
            "SFTP read timed out after {}s at offset {offset}",
            SFTP_CHUNK_IO_TIMEOUT.as_secs()
        ))
    })?
    .map_err(|e| internal(e.to_string()))
}

async fn sftp_write_chunk_timed(
    sftp: &Sftp,
    path: &str,
    offset: u64,
    data: &[u8],
    create: bool,
) -> Result<(), RpcError> {
    timeout(
        SFTP_CHUNK_IO_TIMEOUT,
        sftp.write_file_chunk(path, offset, data, create),
    )
    .await
    .map_err(|_| {
        internal(format!(
            "SFTP write timed out after {}s at offset {offset}",
            SFTP_CHUNK_IO_TIMEOUT.as_secs()
        ))
    })?
    .map_err(|e| internal(e.to_string()))
}

pub(super) fn normalize_remote_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "." {
        return ".".into();
    }
    let absolute = trimmed.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    let joined = parts.join("/");
    if absolute {
        if joined.is_empty() {
            "/".into()
        } else {
            format!("/{joined}")
        }
    } else if joined.is_empty() {
        ".".into()
    } else {
        joined
    }
}

pub(super) fn join_remote_path(base: &str, name: &str) -> String {
    let b = if base.is_empty() { "." } else { base };
    if b == "/" {
        format!("/{name}")
    } else if b.ends_with('/') {
        format!("{b}{name}")
    } else {
        format!("{b}/{name}")
    }
}

pub(super) fn parent_remote_path(path: &str) -> String {
    let normalized = normalize_remote_path(path);
    if normalized == "/" || normalized == "." {
        return normalized;
    }
    let Some(idx) = normalized.rfind('/') else {
        return ".".into();
    };
    if idx == 0 {
        "/".into()
    } else {
        normalized[..idx].into()
    }
}

#[derive(Clone, Serialize)]
struct RelayTransferProgressEvent {
    transfer_id: String,
    path: String,
    offset: u64,
    total: u64,
}

#[derive(Clone, Serialize)]
struct RelayTransferFileEvent {
    transfer_id: String,
    path: String,
    total: u64,
}

fn emit_relay_progress(transfer_id: &str, path: &str, offset: u64, total: u64) {
    let payload = serde_json::to_value(RelayTransferProgressEvent {
        transfer_id: transfer_id.to_string(),
        path: path.to_string(),
        offset,
        total,
    });
    if let Ok(payload) = payload {
        if !emit_app_event("transfer:relay-progress", payload) {
            tracing::warn!("relay progress event dropped: event sink not set");
        }
    }
}

fn emit_relay_file(transfer_id: &str, path: &str, total: u64) {
    let payload = serde_json::to_value(RelayTransferFileEvent {
        transfer_id: transfer_id.to_string(),
        path: path.to_string(),
        total,
    });
    if let Ok(payload) = payload {
        if !emit_app_event("transfer:relay-file", payload) {
            tracing::warn!("relay file event dropped: event sink not set");
        }
    }
}

#[derive(Clone, Serialize)]
struct DirectTransferHeartbeatEvent {
    transfer_id: String,
}

#[derive(Clone, Serialize)]
struct DirectTransferProgressEvent {
    transfer_id: String,
    percent: Option<u8>,
    transferred_hint: Option<u64>,
}

fn emit_direct_heartbeat(transfer_id: &str) {
    if let Ok(payload) = serde_json::to_value(DirectTransferHeartbeatEvent {
        transfer_id: transfer_id.to_string(),
    }) {
        let _ = emit_app_event("transfer:direct-heartbeat", payload);
    }
}

fn emit_direct_progress(transfer_id: &str, percent: Option<u8>, transferred_hint: Option<u64>) {
    if let Ok(payload) = serde_json::to_value(DirectTransferProgressEvent {
        transfer_id: transfer_id.to_string(),
        percent,
        transferred_hint,
    }) {
        let _ = emit_app_event("transfer:direct-progress", payload);
    }
}

const DIRECT_CONSENT_SETTINGS_KEY: &str = "sftp.directAgentConsent";

pub(super) fn load_direct_consent_hosts(store: &crate::settings::SettingsStore) -> Vec<String> {
    match store.get(DIRECT_CONSENT_SETTINGS_KEY) {
        Ok(Some(value)) => value
            .get("hosts")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub(super) fn remember_direct_consent_host(
    store: &crate::settings::SettingsStore,
    host_key: &str,
) -> Result<(), RpcError> {
    let mut hosts = load_direct_consent_hosts(store);
    if !hosts.iter().any(|h| h == host_key) {
        hosts.push(host_key.to_string());
    }
    let value = json!({ "hosts": hosts });
    store
        .set(DIRECT_CONSENT_SETTINGS_KEY, &value)
        .map_err(|e| internal(e.to_string()))
}

async fn prepare_direct_agent_source(
    dest_profile: &SshProfile,
) -> Result<crate::ssh::AgentSource, RpcError> {
    use crate::ssh::ephemeral_agent::{
        dest_auth_supports_direct, dest_key_for_direct, InMemoryAgent,
    };
    use crate::ssh::AgentSource;

    if !dest_auth_supports_direct(&dest_profile.auth) {
        return Err(invalid_params(
            "destination auth does not support Direct (agent-forward); use Relay",
        ));
    }
    match dest_key_for_direct(&dest_profile.auth).map_err(|e| internal(e.to_string()))? {
        None => Ok(AgentSource::System),
        Some(key) => {
            let agent = InMemoryAgent::with_key(&key)
                .await
                .map_err(|e| internal(e.to_string()))?;
            Ok(AgentSource::InMemory(agent))
        }
    }
}

async fn ensure_remote_dir(sftp: &Sftp, path: &str) -> Result<(), RpcError> {
    let normalized = normalize_remote_path(path);
    if normalized == "/" || normalized == "." {
        return Ok(());
    }
    let absolute = normalized.starts_with('/');
    let segments: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    let mut cursor = if absolute {
        "/".to_string()
    } else {
        ".".to_string()
    };
    for segment in segments {
        cursor = join_remote_path(&cursor, segment);
        match sftp.stat(&cursor).await {
            Ok(entry) if entry.kind == SftpKind::Dir => {}
            Ok(_) => return Err(internal(format!("{cursor} exists and is not a directory"))),
            Err(_) => {
                if let Err(e) = sftp.mkdir(&cursor).await {
                    match sftp.stat(&cursor).await {
                        Ok(entry) if entry.kind == SftpKind::Dir => {}
                        _ => return Err(internal(e.to_string())),
                    }
                }
            }
        }
    }
    Ok(())
}

async fn relay_copy_file(
    transfer_id: &str,
    src: &Sftp,
    src_path: &str,
    dest: &Sftp,
    dest_path: &str,
    size: u64,
    cancel: Option<&AtomicBool>,
) -> Result<u64, RpcError> {
    ensure_remote_dir(dest, &parent_remote_path(dest_path)).await?;
    if relay_transfer_canceled(cancel) {
        return Err(internal("transfer canceled"));
    }
    if size == 0 {
        sftp_write_chunk_timed(dest, dest_path, 0, &[], true).await?;
        emit_relay_progress(transfer_id, dest_path, 0, 0);
        return Ok(0);
    }
    let mut offset = 0_u64;
    while offset < size {
        if relay_transfer_canceled(cancel) {
            return Err(internal("transfer canceled"));
        }
        let len = RELAY_TRANSFER_CHUNK_SIZE.min((size - offset) as u32);
        let bytes = sftp_read_chunk_timed(src, src_path, offset, len).await?;
        if bytes.is_empty() {
            break;
        }
        sftp_write_chunk_timed(dest, dest_path, offset, &bytes, offset == 0).await?;
        offset += bytes.len() as u64;
        emit_relay_progress(transfer_id, dest_path, offset, size);
    }
    Ok(offset)
}

async fn relay_copy_dir(
    transfer_id: &str,
    src: &Sftp,
    src_path: &str,
    dest: &Sftp,
    dest_path: &str,
    cancel: Option<&AtomicBool>,
) -> Result<u64, RpcError> {
    if relay_transfer_canceled(cancel) {
        return Err(internal("transfer canceled"));
    }
    ensure_remote_dir(dest, dest_path).await?;
    let entries = src
        .read_dir(src_path)
        .await
        .map_err(|e| internal(e.to_string()))?;
    let mut copied = 0_u64;
    for entry in entries {
        if relay_transfer_canceled(cancel) {
            return Err(internal("transfer canceled"));
        }
        let child_src = join_remote_path(src_path, &entry.name);
        let child_dest = join_remote_path(dest_path, &entry.name);
        match entry.kind {
            SftpKind::Dir => {
                copied += Box::pin(relay_copy_dir(
                    transfer_id,
                    src,
                    &child_src,
                    dest,
                    &child_dest,
                    cancel,
                ))
                .await?
            }
            SftpKind::File => {
                emit_relay_file(transfer_id, &child_dest, entry.size);
                copied += relay_copy_file(
                    transfer_id,
                    src,
                    &child_src,
                    dest,
                    &child_dest,
                    entry.size,
                    cancel,
                )
                .await?
            }
            _ => {}
        }
    }
    Ok(copied)
}

pub(super) fn register_sftp(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        let st = state.clone();
        dispatcher.register("sftp.open", move |params| {
            let st = st.clone();
            async move {
                let p: SftpOpenParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let profile = match (p.profile_id, p.profile) {
                    (Some(id), _) => resolve_ssh_profile(&st, id).await?,
                    (None, Some(profile)) => materialize_ssh_profile(&st, profile).await?,
                    _ => return Err(invalid_params("profile_id or profile required")),
                };
                let kh = st.known_hosts.lock().await.clone();
                let transport = load_ssh_transport_settings(&st).await;
                let sftp = Sftp::open_with_options(
                    &profile,
                    kh,
                    SftpOpenOptions { sudo: p.sudo },
                    transport,
                )
                .await
                .map_err(|e| internal(e.to_string()))?;
                let id = Uuid::new_v4();
                st.sftp_sessions.lock().await.insert(id, Arc::new(sftp));
                st.sftp_profiles.lock().await.insert(id, profile);
                Ok(json!({ "id": id }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.openForSession", move |params| {
            let st = st.clone();
            async move {
                let p: SftpOpenForSessionParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sid = Uuid::parse_str(&p.session_id)
                    .map_err(|e| invalid_params(format!("invalid session_id: {e}")))?;
                let session_id = SessionId(sid);
                let shell = {
                    let chans = st.channels.lock().await;
                    let Some(SessionChannel::Ssh(entry)) = chans.get(&session_id) else {
                        return Err(invalid_params(
                            "session is not an open SSH terminal; use sftp.open instead",
                        ));
                    };
                    entry.shell.clone()
                };
                let sftp = shell
                    .open_sftp(SftpOpenOptions { sudo: p.sudo })
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                let id = Uuid::new_v4();
                st.sftp_sessions.lock().await.insert(id, Arc::new(sftp));
                Ok(json!({ "id": id }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.close", move |params| {
            let st = st.clone();
            async move {
                let p: SftpIdParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                st.sftp_sessions.lock().await.remove(&p.id);
                st.sftp_profiles.lock().await.remove(&p.id);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.list", move |params| {
            let st = st.clone();
            async move {
                let p: SftpListParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                let entries = match sftp.read_dir(&p.path).await {
                    Ok(entries) => entries,
                    Err(e) => {
                        let msg = e.to_string();
                        if is_dead_sftp_channel(&msg) {
                            st.sftp_sessions.lock().await.remove(&p.id);
                        }
                        return Err(internal(msg));
                    }
                };
                serde_json::to_value(entries).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.read", move |params| {
            let st = st.clone();
            async move {
                let p: SftpReadParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                let bytes = sftp
                    .read_file(&p.path)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "data": BASE64.encode(&bytes) }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.write", move |params| {
            let st = st.clone();
            async move {
                let p: SftpWriteParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                let bytes = BASE64
                    .decode(p.data.as_bytes())
                    .map_err(|e| invalid_params(format!("bad base64: {e}")))?;
                sftp.write_file(&p.path, &bytes)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.stat", move |params| {
            let st = st.clone();
            async move {
                let p: SftpPathParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                let entry = sftp
                    .stat(&p.path)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(entry).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.readChunk", move |params| {
            let st = st.clone();
            async move {
                let p: SftpReadChunkParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                let bytes = sftp_read_chunk_timed(&sftp, &p.path, p.offset, p.len).await?;
                Ok(json!({ "data": BASE64.encode(&bytes) }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.writeChunk", move |params| {
            let st = st.clone();
            async move {
                let p: SftpWriteChunkParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                let bytes = BASE64
                    .decode(p.data.as_bytes())
                    .map_err(|e| invalid_params(format!("bad base64: {e}")))?;
                sftp_write_chunk_timed(&sftp, &p.path, p.offset, &bytes, p.create).await?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.mkdir", move |params| {
            let st = st.clone();
            async move {
                let p: SftpPathParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                sftp.mkdir(&p.path)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.removeFile", move |params| {
            let st = st.clone();
            async move {
                let p: SftpPathParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                sftp.remove_file(&p.path)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.removeDir", move |params| {
            let st = st.clone();
            async move {
                let p: SftpPathParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                sftp.remove_dir(&p.path)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.rename", move |params| {
            let st = st.clone();
            async move {
                let p: SftpRenameParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                sftp.rename(&p.from, &p.to)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.realpath", move |params| {
            let st = st.clone();
            async move {
                let p: SftpPathParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sftp = require_sftp(&st, p.id).await?;
                let real = sftp
                    .canonicalize(&p.path)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "path": real }))
            }
        });
    }

    {
        let st = state.clone();
        dispatcher.register("sftp.directPreflight", move |params| {
            let st = st.clone();
            async move {
                let p: SftpDirectPreflightParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let source_profile = require_sftp_profile(&st, p.source_session_id).await?;
                let dest_profile = require_sftp_profile(&st, p.dest_session_id).await?;
                let source_host_key =
                    crate::remote_transfer::source_host_consent_key(&source_profile);
                let mut reasons = Vec::new();
                let dest_auth_ok =
                    crate::ssh::ephemeral_agent::dest_auth_supports_direct(&dest_profile.auth);
                if !dest_auth_ok {
                    reasons.push("dest_auth_unsupported".into());
                }
                let consented = if let Ok(store) = require_settings(&st).await {
                    load_direct_consent_hosts(&store)
                        .iter()
                        .any(|h| h == &source_host_key)
                } else {
                    false
                };
                let needs_consent = !consented;
                let mut has_rsync = false;
                let mut has_scp = false;
                if p.probe_tools && dest_auth_ok {
                    let kh = st.known_hosts.lock().await.clone();
                    let transport = load_ssh_transport_settings(&st).await;
                    match crate::remote_transfer::probe_source_transfer_tools(
                        &source_profile,
                        kh,
                        transport,
                    )
                    .await
                    {
                        Ok((r, s)) => {
                            has_rsync = r;
                            has_scp = s;
                            if !has_rsync && !has_scp {
                                reasons.push("missing_rsync_or_scp".into());
                            }
                        }
                        Err(e) => {
                            reasons.push(format!("source_probe_failed:{e}"));
                        }
                    }
                }
                let can_direct = dest_auth_ok && (has_rsync || has_scp || !p.probe_tools);
                Ok(json!({
                    "ok": can_direct && reasons.is_empty(),
                    "can_direct": can_direct,
                    "needs_consent": needs_consent,
                    "source_host_key": source_host_key,
                    "has_rsync": has_rsync,
                    "has_scp": has_scp,
                    "dest_auth_ok": dest_auth_ok,
                    "reasons": reasons,
                }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.rememberDirectConsent", move |params| {
            let st = st.clone();
            async move {
                let p: SftpRememberDirectConsentParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.source_host_key.trim().is_empty() {
                    return Err(invalid_params("source_host_key is required"));
                }
                let store = require_settings(&st).await?;
                remember_direct_consent_host(&store, p.source_host_key.trim())?;
                Ok(json!({ "remembered": true }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.directTransfer", move |params| {
            let st = st.clone();
            async move {
                let p: SftpDirectTransferParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.transfer_id.trim().is_empty() {
                    return Err(invalid_params("transfer_id is required"));
                }
                let source_profile = require_sftp_profile(&st, p.source_session_id).await?;
                let dest_profile = require_sftp_profile(&st, p.dest_session_id).await?;
                let source_host_key =
                    crate::remote_transfer::source_host_consent_key(&source_profile);
                let consented = if let Ok(store) = require_settings(&st).await {
                    load_direct_consent_hosts(&store)
                        .iter()
                        .any(|h| h == &source_host_key)
                } else {
                    false
                };
                if !consented && !p.consent_granted {
                    return Err(invalid_params(
                        "agent-forward consent required for Direct transfer on this source host",
                    ));
                }
                let target = crate::remote_transfer::DirectTransferTarget {
                    user: dest_profile.user.clone(),
                    host: dest_profile.host.clone(),
                    port: dest_profile.port,
                    path: p.dest_path,
                };
                let kh = st.known_hosts.lock().await.clone();
                let transport = load_ssh_transport_settings(&st).await;
                let agent_source = prepare_direct_agent_source(&dest_profile).await?;
                let cancel = Arc::new(AtomicBool::new(false));
                st.relay_cancel
                    .lock()
                    .await
                    .insert(p.transfer_id.clone(), cancel.clone());
                let transfer_id = p.transfer_id.clone();
                let on_heartbeat: crate::remote_transfer::DirectHeartbeatFn =
                    Arc::new(move || emit_direct_heartbeat(&transfer_id));
                let transfer_id_progress = p.transfer_id.clone();
                let on_progress: crate::remote_transfer::DirectProgressFn = Arc::new(move |hint| {
                    emit_direct_progress(
                        &transfer_id_progress,
                        hint.percent,
                        hint.transferred_hint,
                    );
                });
                let result = crate::remote_transfer::run_direct_transfer(
                    &source_profile,
                    &p.source_path,
                    p.kind,
                    &target,
                    kh,
                    transport,
                    agent_source,
                    Some(cancel),
                    Some(on_heartbeat),
                    Some(on_progress),
                )
                .await;
                st.relay_cancel.lock().await.remove(&p.transfer_id);
                let output = result.map_err(|e| {
                    if e.to_string().contains("canceled") {
                        RpcError::new(ErrorCode::InternalError, "direct transfer canceled")
                    } else {
                        internal(e.to_string())
                    }
                })?;
                serde_json::to_value(output).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.relayTransfer", move |params| {
            let st = st.clone();
            async move {
                let p: SftpRelayTransferParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let cancel = Arc::new(AtomicBool::new(false));
                st.relay_cancel
                    .lock()
                    .await
                    .insert(p.transfer_id.clone(), cancel.clone());
                let result: Result<Value, RpcError> = async {
                    let src = require_sftp(&st, p.source_session_id).await?;
                    let dest = require_sftp(&st, p.dest_session_id).await?;
                    let cancel_ref = cancel.as_ref();
                    let copied = match p.source_kind {
                        SftpKind::Dir => {
                            relay_copy_dir(
                                &p.transfer_id,
                                &src,
                                &p.source_path,
                                &dest,
                                &p.dest_path,
                                Some(cancel_ref),
                            )
                            .await?
                        }
                        SftpKind::File => {
                            let stat = src
                                .stat(&p.source_path)
                                .await
                                .map_err(|e| internal(e.to_string()))?;
                            emit_relay_file(&p.transfer_id, &p.dest_path, stat.size);
                            relay_copy_file(
                                &p.transfer_id,
                                &src,
                                &p.source_path,
                                &dest,
                                &p.dest_path,
                                stat.size,
                                Some(cancel_ref),
                            )
                            .await?
                        }
                        _ => {
                            return Err(invalid_params(
                                "relay transfer only supports files and directories",
                            ))
                        }
                    };
                    Ok(json!({ "method": "relay", "bytes": copied }))
                }
                .await;
                st.relay_cancel.lock().await.remove(&p.transfer_id);
                result
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.cancelRelayTransfer", move |params| {
            let st = st.clone();
            async move {
                let p: SftpCancelRelayParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let canceled = st
                    .relay_cancel
                    .lock()
                    .await
                    .get(&p.transfer_id)
                    .is_some_and(|flag| {
                        flag.store(true, Ordering::Relaxed);
                        true
                    });
                Ok(json!({ "canceled": canceled }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.cancelDirectTransfer", move |params| {
            let st = st.clone();
            async move {
                let p: SftpCancelRelayParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let canceled = st
                    .relay_cancel
                    .lock()
                    .await
                    .get(&p.transfer_id)
                    .is_some_and(|flag| {
                        flag.store(true, Ordering::Relaxed);
                        true
                    });
                Ok(json!({ "canceled": canceled }))
            }
        });
    }
}

pub(super) fn is_dead_sftp_channel(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("session closed")
        || m.contains("channel closed")
        || m.contains("connection reset")
        || m.contains("broken pipe")
        || m.contains("not connected")
}
