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
struct SftpChmodParams {
    id: Uuid,
    path: String,
    mode: u32,
}

#[derive(Debug, Deserialize)]
struct SftpSymlinkParams {
    id: Uuid,
    target: String,
    link_path: String,
}

fn validate_sftp_path<'a>(path: &'a str, label: &str) -> Result<&'a str, RpcError> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err(invalid_params(format!("invalid {label}")));
    }
    Ok(path)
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

#[derive(Debug, Deserialize)]
struct SftpDownloadFileParams {
    transfer_id: String,
    id: Uuid,
    remote_path: String,
    local_path: String,
    #[serde(default)]
    start_offset: u64,
    #[serde(default = "default_true")]
    create: bool,
}

#[derive(Debug, Deserialize)]
struct SftpUploadFileParams {
    transfer_id: String,
    id: Uuid,
    local_path: String,
    remote_path: String,
    #[serde(default)]
    start_offset: u64,
    #[serde(default = "default_true")]
    create: bool,
}

#[derive(Debug, Deserialize)]
struct SftpRelayFileParams {
    transfer_id: String,
    source_session_id: Uuid,
    dest_session_id: Uuid,
    source_path: String,
    dest_path: String,
    #[serde(default)]
    start_offset: u64,
    #[serde(default = "default_true")]
    create: bool,
}

#[derive(Debug, Deserialize)]
struct SftpChmodBatchParams {
    id: Uuid,
    paths: Vec<String>,
    mode: u32,
}

#[derive(Debug, Deserialize)]
struct SftpChownParams {
    id: Uuid,
    paths: Vec<String>,
    owner: String,
}

#[derive(Debug, Deserialize)]
struct SftpChgrpParams {
    id: Uuid,
    paths: Vec<String>,
    group: String,
}

#[derive(Debug, Deserialize)]
struct SftpCompressParams {
    id: Uuid,
    base_dir: String,
    names: Vec<String>,
    archive_name: String,
    format: String,
}

#[derive(Debug, Deserialize)]
struct SftpExtractParams {
    id: Uuid,
    archive_path: String,
    dest_dir: String,
}

#[derive(Debug, Deserialize)]
struct SftpCopyPathsParams {
    id: Uuid,
    sources: Vec<String>,
    dest_dir: String,
}

#[derive(Debug, Deserialize)]
struct SftpOpenRemoteEditParams {
    id: Uuid,
    remote_path: String,
    /// 'default' | 'open_with' | 'editor'
    #[serde(default = "default_open_mode")]
    open_mode: String,
    #[serde(default)]
    editor_command: Option<String>,
    #[serde(default = "default_true")]
    auto_sync: bool,
}

fn default_open_mode() -> String {
    "default".into()
}

fn validate_local_transfer_path<'a>(path: &'a str, label: &str) -> Result<&'a str, RpcError> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err(invalid_params(format!("invalid {label}")));
    }
    Ok(path)
}

async fn exec_for_sftp_session(
    state: &AppState,
    session_id: Uuid,
    sftp: &Sftp,
    command: &str,
) -> Result<(), RpcError> {
    if sftp.has_exec_handle() {
        return sftp
            .exec_command(command)
            .await
            .map_err(|e| internal(e.to_string()));
    }
    let shell_id = state
        .sftp_shell_sessions
        .lock()
        .await
        .get(&session_id)
        .copied();
    if let Some(sid) = shell_id {
        let shell = {
            let chans = state.channels.lock().await;
            match chans.get(&sid) {
                Some(SessionChannel::Ssh(entry)) => Some(entry.shell.clone()),
                _ => None,
            }
        };
        if let Some(shell) = shell {
            return shell
                .exec_sftp_command(command)
                .await
                .map_err(|e| internal(e.to_string()));
        }
    }
    Err(internal(
        "SSH exec channel unavailable for this SFTP session",
    ))
}

fn validate_sftp_paths<'a>(paths: &'a [String], label: &str) -> Result<Vec<&'a str>, RpcError> {
    if paths.is_empty() {
        return Err(invalid_params(format!("{label} must not be empty")));
    }
    paths.iter().map(|p| validate_sftp_path(p, label)).collect()
}

fn emit_sftp_edit_synced(
    session_id: Uuid,
    remote_path: &str,
    file_name: &str,
    ok: bool,
    message: Option<String>,
) {
    let payload = json!({
        "session_id": session_id,
        "remote_path": remote_path,
        "file_name": file_name,
        "ok": ok,
        "message": message,
    });
    let _ = emit_app_event("transfer:sftp-edit-synced", payload);
}

fn sanitize_temp_filename(remote_path: &str) -> String {
    let raw = remote_path.rsplit('/').next().unwrap_or("remote-file");
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "remote-file".into()
    } else {
        trimmed.to_string()
    }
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
struct SftpTransferProgressEvent {
    transfer_id: String,
    transferred: u64,
    total: u64,
}

fn emit_sftp_transfer_progress(transfer_id: &str, transferred: u64, total: u64) {
    if let Ok(payload) = serde_json::to_value(SftpTransferProgressEvent {
        transfer_id: transfer_id.to_string(),
        transferred,
        total,
    }) {
        let _ = emit_app_event("transfer:sftp-progress", payload);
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
    let cancel_token = tokio_util::sync::CancellationToken::new();
    let transfer_id_owned = transfer_id.to_string();
    let dest_path_owned = dest_path.to_string();
    let token_for_copy = cancel_token.clone();
    let copy_fut = src.stream_copy_to(
        src_path,
        dest,
        dest_path,
        0,
        true,
        Some(&token_for_copy),
        move |offset, total| {
            emit_relay_progress(
                &transfer_id_owned,
                &dest_path_owned,
                offset,
                total.max(size),
            );
        },
    );
    let copied = if let Some(flag) = cancel {
        tokio::pin!(copy_fut);
        let mut interval = tokio::time::interval(Duration::from_millis(50));
        loop {
            tokio::select! {
                res = &mut copy_fut => break res,
                _ = interval.tick() => {
                    if flag.load(Ordering::Relaxed) {
                        cancel_token.cancel();
                    }
                }
            }
        }
    } else {
        copy_fut.await
    };
    copied
        .map(|(written, _)| written)
        .map_err(|e| internal(e.to_string()))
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
                st.sftp_shell_sessions.lock().await.insert(id, session_id);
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
                st.sftp_shell_sessions.lock().await.remove(&p.id);
                if let Some(tokens) = st.sftp_edit_watchers.lock().await.remove(&p.id) {
                    for token in tokens {
                        token.cancel();
                    }
                }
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
        dispatcher.register("sftp.chmod", move |params| {
            let st = st.clone();
            async move {
                let p: SftpChmodParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let path = validate_sftp_path(&p.path, "path")?;
                let mode = validate_chmod_mode(p.mode)?;
                let sftp = require_sftp(&st, p.id).await?;
                sftp.chmod(path, mode)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.symlink", move |params| {
            let st = st.clone();
            async move {
                let p: SftpSymlinkParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let target = validate_sftp_path(&p.target, "target")?;
                let link_path = validate_sftp_path(&p.link_path, "link_path")?;
                let sftp = require_sftp(&st, p.id).await?;
                sftp.symlink(target, link_path)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.chmodBatch", move |params| {
            let st = st.clone();
            async move {
                let p: SftpChmodBatchParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let paths = validate_sftp_paths(&p.paths, "paths")?;
                let mode = validate_chmod_mode(p.mode)?;
                let sftp = require_sftp(&st, p.id).await?;
                for path in paths {
                    sftp.chmod(path, mode)
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                }
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.chown", move |params| {
            let st = st.clone();
            async move {
                let p: SftpChownParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let _ = validate_sftp_paths(&p.paths, "paths")?;
                let sftp = require_sftp(&st, p.id).await?;
                let cmd = crate::ssh::sftp::build_chown_command(&p.paths, &p.owner, sftp.is_sudo())
                    .map_err(|e| invalid_params(e.to_string()))?;
                match exec_for_sftp_session(&st, p.id, &sftp, &cmd).await {
                    Ok(()) => Ok(Value::Null),
                    Err(exec_err) => {
                        if let Some((uid, gid)) = parse_numeric_owner(&p.owner) {
                            for path in &p.paths {
                                sftp.set_uid_gid(path, uid, gid)
                                    .await
                                    .map_err(|e| internal(e.to_string()))?;
                            }
                            Ok(Value::Null)
                        } else {
                            Err(exec_err)
                        }
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.chgrp", move |params| {
            let st = st.clone();
            async move {
                let p: SftpChgrpParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let _ = validate_sftp_paths(&p.paths, "paths")?;
                let sftp = require_sftp(&st, p.id).await?;
                let cmd = crate::ssh::sftp::build_chgrp_command(&p.paths, &p.group, sftp.is_sudo())
                    .map_err(|e| invalid_params(e.to_string()))?;
                match exec_for_sftp_session(&st, p.id, &sftp, &cmd).await {
                    Ok(()) => Ok(Value::Null),
                    Err(exec_err) => {
                        if let Ok(gid) = p.group.trim().parse::<u32>() {
                            for path in &p.paths {
                                sftp.set_uid_gid(path, None, Some(gid))
                                    .await
                                    .map_err(|e| internal(e.to_string()))?;
                            }
                            Ok(Value::Null)
                        } else {
                            Err(exec_err)
                        }
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.compress", move |params| {
            let st = st.clone();
            async move {
                let p: SftpCompressParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let base_dir = validate_sftp_path(&p.base_dir, "base_dir")?.to_string();
                let sftp = require_sftp(&st, p.id).await?;
                let cmd = crate::ssh::sftp::build_compress_command(
                    &base_dir,
                    &p.names,
                    &p.archive_name,
                    &p.format,
                    sftp.is_sudo(),
                )
                .map_err(|e| invalid_params(e.to_string()))?;
                exec_for_sftp_session(&st, p.id, &sftp, &cmd).await?;
                Ok(json!({ "archive_path": join_remote_path(&base_dir, &p.archive_name) }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.extract", move |params| {
            let st = st.clone();
            async move {
                let p: SftpExtractParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let archive_path = validate_sftp_path(&p.archive_path, "archive_path")?;
                let dest_dir = validate_sftp_path(&p.dest_dir, "dest_dir")?;
                let sftp = require_sftp(&st, p.id).await?;
                let cmd =
                    crate::ssh::sftp::build_extract_command(archive_path, dest_dir, sftp.is_sudo())
                        .map_err(|e| invalid_params(e.to_string()))?;
                exec_for_sftp_session(&st, p.id, &sftp, &cmd).await?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.copyPaths", move |params| {
            let st = st.clone();
            async move {
                let p: SftpCopyPathsParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let _ = validate_sftp_paths(&p.sources, "sources")?;
                let dest_dir = validate_sftp_path(&p.dest_dir, "dest_dir")?;
                let sftp = require_sftp(&st, p.id).await?;
                let cmd =
                    crate::ssh::sftp::build_copy_command(&p.sources, dest_dir, sftp.is_sudo())
                        .map_err(|e| invalid_params(e.to_string()))?;
                exec_for_sftp_session(&st, p.id, &sftp, &cmd).await?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.openRemoteEdit", move |params| {
            let st = st.clone();
            async move {
                let p: SftpOpenRemoteEditParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let remote_path = validate_sftp_path(&p.remote_path, "remote_path")?.to_string();
                let sftp = require_sftp(&st, p.id).await?;
                let file_name = sanitize_temp_filename(&remote_path);
                let token_id = Uuid::new_v4().simple().to_string();
                let local_dir = std::env::temp_dir()
                    .join("aerotab-sftp-edit")
                    .join(&token_id[..12]);
                let local_path = local_dir.join(&file_name);
                sftp.download_to_local(&remote_path, &local_path, 0, true, None, |_, _| {})
                    .await
                    .map_err(|e| internal(e.to_string()))?;

                let local_path_str = local_path.to_string_lossy().into_owned();
                match p.open_mode.as_str() {
                    "open_with" => {
                        crate::local_fs_ops::open_with_dialog(&local_path_str)
                            .await
                            .map_err(internal)?;
                    }
                    "editor" => {
                        let cmd = p
                            .editor_command
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| invalid_params("editor_command is required"))?;
                        crate::local_fs_ops::launch_editor(cmd, &local_path_str)
                            .await
                            .map_err(internal)?;
                    }
                    _ => {
                        crate::local_fs_ops::open_with_default_app(&local_path_str)
                            .await
                            .map_err(internal)?;
                    }
                }

                if p.auto_sync {
                    let cancel = tokio_util::sync::CancellationToken::new();
                    {
                        let mut guard = st.sftp_edit_watchers.lock().await;
                        let list = guard.entry(p.id).or_default();
                        if list.len() >= 16 {
                            if let Some(old) = list.first() {
                                old.cancel();
                            }
                            list.remove(0);
                        }
                        list.push(cancel.clone());
                    }
                    let watch_sftp = sftp.clone();
                    let watch_path = local_path.clone();
                    let watch_remote = remote_path.clone();
                    let watch_name = file_name.clone();
                    let session_id = p.id;
                    tokio::spawn(async move {
                        let mut last_sig = file_mtime_len(&watch_path).await;
                        let started = tokio::time::Instant::now();
                        let max_watch = Duration::from_secs(60 * 60 * 6);
                        loop {
                            tokio::select! {
                                _ = cancel.cancelled() => break,
                                _ = tokio::time::sleep(Duration::from_millis(600)) => {}
                            }
                            if started.elapsed() > max_watch || !watch_path.exists() {
                                break;
                            }
                            let next_sig = file_mtime_len(&watch_path).await;
                            if next_sig.is_some() && next_sig != last_sig {
                                // Short debounce in case editor truncates then writes in two steps.
                                tokio::time::sleep(Duration::from_millis(350)).await;
                                let settled_sig = file_mtime_len(&watch_path).await;
                                if let Some((_, len)) = settled_sig {
                                    last_sig = settled_sig;
                                    // Avoid uploading transient 0-byte writes if editor replaces file in steps
                                    // unless file genuinely remained 0 bytes.
                                    let _ = len;
                                    match watch_sftp
                                        .upload_from_local(
                                            &watch_path,
                                            &watch_remote,
                                            0,
                                            true,
                                            Some(&cancel),
                                            |_, _| {},
                                        )
                                        .await
                                    {
                                        Ok(_) => emit_sftp_edit_synced(
                                            session_id,
                                            &watch_remote,
                                            &watch_name,
                                            true,
                                            None,
                                        ),
                                        Err(e) => emit_sftp_edit_synced(
                                            session_id,
                                            &watch_remote,
                                            &watch_name,
                                            false,
                                            Some(e.to_string()),
                                        ),
                                    }
                                }
                            }
                        }
                    });
                }

                Ok(json!({ "local_path": local_path_str, "watching": p.auto_sync }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.createFile", move |params| {
            let st = st.clone();
            async move {
                let p: SftpPathParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let path = validate_sftp_path(&p.path, "path")?;
                let sftp = require_sftp(&st, p.id).await?;
                sftp.create_file_exclusive(path, &[])
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.downloadFile", move |params| {
            let st = st.clone();
            async move {
                let p: SftpDownloadFileParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.transfer_id.trim().is_empty() {
                    return Err(invalid_params("transfer_id is required"));
                }
                let remote_path = validate_sftp_path(&p.remote_path, "remote_path")?.to_string();
                let local_path =
                    validate_local_transfer_path(&p.local_path, "local_path")?.to_string();
                let sftp = require_sftp(&st, p.id).await?;
                let token = tokio_util::sync::CancellationToken::new();
                st.sftp_transfer_cancel
                    .lock()
                    .await
                    .insert(p.transfer_id.clone(), token.clone());
                let tid = p.transfer_id.clone();
                let res = sftp
                    .download_to_local(
                        &remote_path,
                        std::path::Path::new(&local_path),
                        p.start_offset,
                        p.create,
                        Some(&token),
                        move |transferred, total| {
                            emit_sftp_transfer_progress(&tid, transferred, total)
                        },
                    )
                    .await;
                st.sftp_transfer_cancel.lock().await.remove(&p.transfer_id);
                let (bytes, total) = res.map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "bytes": bytes, "total": total }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.uploadFile", move |params| {
            let st = st.clone();
            async move {
                let p: SftpUploadFileParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.transfer_id.trim().is_empty() {
                    return Err(invalid_params("transfer_id is required"));
                }
                let local_path =
                    validate_local_transfer_path(&p.local_path, "local_path")?.to_string();
                let remote_path = validate_sftp_path(&p.remote_path, "remote_path")?.to_string();
                let sftp = require_sftp(&st, p.id).await?;
                let token = tokio_util::sync::CancellationToken::new();
                st.sftp_transfer_cancel
                    .lock()
                    .await
                    .insert(p.transfer_id.clone(), token.clone());
                let tid = p.transfer_id.clone();
                let res = sftp
                    .upload_from_local(
                        std::path::Path::new(&local_path),
                        &remote_path,
                        p.start_offset,
                        p.create,
                        Some(&token),
                        move |transferred, total| {
                            emit_sftp_transfer_progress(&tid, transferred, total)
                        },
                    )
                    .await;
                st.sftp_transfer_cancel.lock().await.remove(&p.transfer_id);
                let (bytes, total) = res.map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "bytes": bytes, "total": total }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.relayFile", move |params| {
            let st = st.clone();
            async move {
                let p: SftpRelayFileParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.transfer_id.trim().is_empty() {
                    return Err(invalid_params("transfer_id is required"));
                }
                let source_path = validate_sftp_path(&p.source_path, "source_path")?.to_string();
                let dest_path = validate_sftp_path(&p.dest_path, "dest_path")?.to_string();
                let src = require_sftp(&st, p.source_session_id).await?;
                let dest = require_sftp(&st, p.dest_session_id).await?;
                let token = tokio_util::sync::CancellationToken::new();
                st.sftp_transfer_cancel
                    .lock()
                    .await
                    .insert(p.transfer_id.clone(), token.clone());
                let tid = p.transfer_id.clone();
                let res = async {
                    ensure_remote_dir(&dest, &parent_remote_path(&dest_path)).await?;
                    src.stream_copy_to(
                        &source_path,
                        &dest,
                        &dest_path,
                        p.start_offset,
                        p.create,
                        Some(&token),
                        move |transferred, total| {
                            emit_sftp_transfer_progress(&tid, transferred, total)
                        },
                    )
                    .await
                    .map_err(|e| internal(e.to_string()))
                }
                .await;
                st.sftp_transfer_cancel.lock().await.remove(&p.transfer_id);
                let (bytes, total) = res?;
                Ok(json!({ "bytes": bytes, "total": total }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("sftp.cancelTransfer", move |params| {
            let st = st.clone();
            async move {
                let p: SftpCancelRelayParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let token_canceled = if let Some(token) = st
                    .sftp_transfer_cancel
                    .lock()
                    .await
                    .get(&p.transfer_id)
                    .cloned()
                {
                    token.cancel();
                    true
                } else {
                    false
                };
                let relay_canceled = st
                    .relay_cancel
                    .lock()
                    .await
                    .get(&p.transfer_id)
                    .is_some_and(|flag| {
                        flag.store(true, Ordering::Relaxed);
                        true
                    });
                Ok(json!({ "canceled": token_canceled || relay_canceled }))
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

fn validate_chmod_mode(mode: u32) -> Result<u32, RpcError> {
    if mode > 0o7777 {
        return Err(invalid_params("mode must be <= 0o7777"));
    }
    Ok(mode)
}

fn parse_numeric_owner(spec: &str) -> Option<(Option<u32>, Option<u32>)> {
    let trimmed = spec.trim();
    if let Some((u, g)) = trimmed.split_once(':') {
        let uid = if u.trim().is_empty() {
            None
        } else {
            Some(u.trim().parse::<u32>().ok()?)
        };
        let gid = if g.trim().is_empty() {
            None
        } else {
            Some(g.trim().parse::<u32>().ok()?)
        };
        if uid.is_none() && gid.is_none() {
            None
        } else {
            Some((uid, gid))
        }
    } else {
        trimmed.parse::<u32>().ok().map(|uid| (Some(uid), None))
    }
}

async fn file_mtime_len(path: &std::path::Path) -> Option<(u128, u64)> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((modified, meta.len()))
}

#[cfg(test)]
mod sftp_validation_tests {
    use super::*;

    #[test]
    fn validate_sftp_path_preserves_spaces_and_rejects_empty_or_nul() {
        assert_eq!(
            validate_sftp_path(" file.txt ", "path").unwrap(),
            " file.txt "
        );
        assert!(validate_sftp_path("", "path").is_err());
        assert!(validate_sftp_path("   ", "path").is_err());
        assert!(validate_sftp_path("/tmp/a\0b", "path").is_err());
    }

    #[test]
    fn validate_chmod_mode_checks_upper_bound() {
        assert_eq!(validate_chmod_mode(0o755).unwrap(), 0o755);
        assert_eq!(validate_chmod_mode(0o7777).unwrap(), 0o7777);
        assert!(validate_chmod_mode(0o10000).is_err());
    }
}
