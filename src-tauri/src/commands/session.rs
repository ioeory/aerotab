use super::*;

#[derive(Debug, Deserialize)]
struct OpenLocalParams {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    rows: Option<u16>,
    #[serde(default)]
    cols: Option<u16>,
    /// Optional absolute path to a shell executable. When None, the host
    /// default shell is used.
    #[serde(default)]
    shell: Option<String>,
    /// Optional arguments to pass to the shell (e.g. WSL `-d <distro>`).
    #[serde(default)]
    shell_args: Vec<String>,
    /// Optional working directory for the local shell process.
    #[serde(default)]
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenSshParams {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    rows: Option<u16>,
    #[serde(default)]
    cols: Option<u16>,
    profile: SshProfile,
}

#[derive(Debug, Deserialize)]
struct OpenSshProfileParams {
    profile_id: Uuid,
    #[serde(default)]
    rows: Option<u16>,
    #[serde(default)]
    cols: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct IdParam {
    id: Uuid,
}

#[derive(Debug, Deserialize)]
struct WriteParams {
    id: Uuid,
    /// Base64-encoded bytes (so binary data survives the JSON pipe).
    data: String,
}

#[derive(Debug, Deserialize)]
struct WriteManyParams {
    ids: Vec<Uuid>,
    data: String,
}

#[derive(Debug, Deserialize)]
struct ResizeParams {
    id: Uuid,
    rows: u16,
    cols: u16,
}

#[derive(Debug, Deserialize)]
struct PollOutputParams {
    id: Uuid,
    #[serde(default)]
    max_chunks: Option<usize>,
}

#[derive(Debug, Serialize)]
struct OpenLocalResult {
    #[serde(flatten)]
    meta: SessionMeta,
}

/// Merge PTY/SSH packets from one poll burst so binary protocols (e.g. trzsz) are
/// less likely to be split across frontend processing calls.
pub(super) fn coalesce_poll_output_chunks(raw_chunks: Vec<Vec<u8>>) -> Vec<String> {
    if raw_chunks.is_empty() {
        return Vec::new();
    }
    if raw_chunks.len() == 1 {
        return vec![BASE64.encode(&raw_chunks[0])];
    }
    let total: usize = raw_chunks.iter().map(|c| c.len()).sum();
    let mut merged = Vec::with_capacity(total);
    for chunk in raw_chunks {
        merged.extend_from_slice(&chunk);
    }
    vec![BASE64.encode(&merged)]
}

pub(super) fn register_sessions(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        dispatcher.register("core.version", |_p| async move {
            Ok(json!({ "version": crate::CORE_VERSION }))
        });
    }
    {
        dispatcher.register("core.protocolVersion", |_p| async move {
            Ok(json!(crate::ipc::PROTOCOL_VERSION))
        });
    }
    {
        dispatcher.register("desktop.sessionInfo", move |params| async move {
            #[derive(Deserialize, Default)]
            struct P {
                #[serde(default)]
                display: Option<String>,
            }
            let p: P = if params.is_null() {
                P::default()
            } else {
                serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?
            };
            let info = crate::desktop_session::desktop_session_info(p.display.as_deref());
            serde_json::to_value(info).map_err(|e| internal(e.to_string()))
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.list", move |_p| {
            let st = st.clone();
            async move {
                let sm = st.session_manager.lock().await;
                serde_json::to_value(sm.list()).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.openLocal", move |params| {
            let st = st.clone();
            async move {
                let p: OpenLocalParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let size = PtySize {
                    rows: p.rows.unwrap_or(24),
                    cols: p.cols.unwrap_or(80),
                };
                let mut cmd = if let Some(shell) = p.shell.as_deref() {
                    crate::terminal::build_shell_command(shell, &p.shell_args)
                } else {
                    PtyChannel::build_default_shell_command()
                };
                if let Some(cwd) = p.cwd.as_deref().filter(|s| !s.trim().is_empty()) {
                    cmd.cwd(validate_local_cwd(cwd)?);
                }
                let mut channel =
                    PtyChannel::spawn(cmd, size).map_err(|e| internal(e.to_string()))?;
                let rx = channel
                    .take_output()
                    .ok_or_else(|| internal("no output rx"))?;
                let meta = {
                    let mut sm = st.session_manager.lock().await;
                    sm.open(
                        SessionKind::LocalShell,
                        p.title.unwrap_or_else(|| "shell".into()),
                    )
                };
                st.channels.lock().await.insert(
                    meta.id,
                    SessionChannel::Local(LocalPty {
                        channel,
                        rx: SessionOutput::new(rx),
                    }),
                );
                serde_json::to_value(OpenLocalResult { meta }).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.openSsh", move |params| {
            let st = st.clone();
            async move {
                let p: OpenSshParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let rows = p.rows.unwrap_or(24);
                let cols = p.cols.unwrap_or(80);
                let kh = st.known_hosts.lock().await.clone();
                let x11 = load_ssh_x11_options(&st).await;
                ssh::validate_x11_forward(&x11).map_err(invalid_params)?;
                let transport = load_ssh_transport_settings(&st).await;
                let (prompt_cfg, prompt_cache_dir) = load_terminal_prompt_config(&st).await;
                let profile = materialize_ssh_profile(&st, p.profile).await?;
                let mut shell = ssh::connect_shell_with_prompt(
                    &profile,
                    cols as u32,
                    rows as u32,
                    kh,
                    None,
                    Some(x11),
                    transport,
                    Some(&prompt_cfg),
                    prompt_cache_dir.as_deref(),
                )
                .await
                .map_err(|e| internal(e.to_string()))?;
                let rx = shell
                    .take_output()
                    .ok_or_else(|| internal("no output rx"))?;
                let host = profile.host.clone();
                let meta = {
                    let mut sm = st.session_manager.lock().await;
                    sm.open(
                        SessionKind::Ssh,
                        p.title
                            .unwrap_or_else(|| format!("{}@{}", profile.user, profile.host)),
                    )
                };
                st.channels.lock().await.insert(
                    meta.id,
                    SessionChannel::Ssh(SshSessionEntry {
                        shell: Arc::new(shell),
                        rx: SessionOutput::new(rx),
                        profile_id: None,
                        host: Some(host),
                    }),
                );
                serde_json::to_value(OpenLocalResult { meta }).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.openSshProfile", move |params| {
            let st = st.clone();
            async move {
                let p: OpenSshProfileParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let profile = load_effective_catalog(&st)
                    .await?
                    .into_iter()
                    .find(|profile| profile.id == p.profile_id)
                    .ok_or_else(|| {
                        invalid_params(format!("profile not found: {}", p.profile_id))
                    })?;
                let rows = p.rows.unwrap_or(24);
                let cols = p.cols.unwrap_or(80);
                let kh = st.known_hosts.lock().await.clone();
                let x11 = load_ssh_x11_options(&st).await;
                ssh::validate_x11_forward(&x11).map_err(invalid_params)?;
                let transport = load_ssh_transport_settings(&st).await;
                let (prompt_cfg, prompt_cache_dir) = load_terminal_prompt_config(&st).await;
                let (mut shell, ssh_host) = match profile.spec {
                    ProfileKind::Ssh { ssh } => {
                        let ssh_host = ssh.host.clone();
                        let ssh = materialize_ssh_profile(&st, ssh).await?;
                        let shell = ssh::connect_shell_with_prompt(
                            &ssh,
                            cols as u32,
                            rows as u32,
                            kh,
                            None,
                            Some(x11),
                            transport,
                            Some(&prompt_cfg),
                            prompt_cache_dir.as_deref(),
                        )
                        .await
                        .map_err(|e| internal(e.to_string()))?;
                        (shell, Some(ssh_host))
                    }
                    ProfileKind::Rdp { .. } | ProfileKind::Vnc { .. } => {
                        return Err(invalid_params(
                            "profile is remote desktop; use remote.openProfile",
                        ));
                    }
                };
                let rx = shell
                    .take_output()
                    .ok_or_else(|| internal("no output rx"))?;
                let meta = {
                    let mut sm = st.session_manager.lock().await;
                    sm.open(SessionKind::Ssh, profile.name)
                };
                st.channels.lock().await.insert(
                    meta.id,
                    SessionChannel::Ssh(SshSessionEntry {
                        shell: Arc::new(shell),
                        rx: SessionOutput::new(rx),
                        profile_id: Some(p.profile_id),
                        host: ssh_host,
                    }),
                );
                serde_json::to_value(OpenLocalResult { meta }).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.write", move |params| {
            let st = st.clone();
            async move {
                let p: WriteParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let bytes = BASE64
                    .decode(p.data.as_bytes())
                    .map_err(|e| invalid_params(format!("bad base64: {e}")))?;
                write_session_bytes(&st, p.id, &bytes).await?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.writeMany", move |params| {
            let st = st.clone();
            async move {
                let p: WriteManyParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                if p.ids.is_empty() {
                    return Ok(json!({ "written": 0 }));
                }
                let bytes = BASE64
                    .decode(p.data.as_bytes())
                    .map_err(|e| invalid_params(format!("bad base64: {e}")))?;
                let mut joins = Vec::new();
                for raw_id in p.ids {
                    let stc = st.clone();
                    let data = bytes.clone();
                    joins.push(tokio::spawn(async move {
                        let id = SessionId(raw_id);
                        let chans = stc.channels.lock().await;
                        let Some(chan) = chans.get(&id) else {
                            return false;
                        };
                        chan.note_terminal_write(&data);
                        match chan {
                            SessionChannel::Local(pty) => pty.channel.write(&data).is_ok(),
                            SessionChannel::Ssh(s) => s.shell.write(&data).await.is_ok(),
                            SessionChannel::Serial(s) => s.channel.write(&data).is_ok(),
                        }
                    }));
                }
                let mut written = 0usize;
                for join in joins {
                    if join.await.ok() == Some(true) {
                        written += 1;
                    }
                }
                Ok(json!({ "written": written }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.resize", move |params| {
            let st = st.clone();
            async move {
                let p: ResizeParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let id = SessionId(p.id);
                let chans = st.channels.lock().await;
                let chan = chans.get(&id).ok_or_else(|| session_not_found(id))?;
                match chan {
                    SessionChannel::Local(pty) => pty
                        .channel
                        .resize(PtySize {
                            rows: p.rows,
                            cols: p.cols,
                        })
                        .map_err(|e| internal(e.to_string()))?,
                    SessionChannel::Ssh(s) => s
                        .shell
                        .resize(p.cols as u32, p.rows as u32)
                        .await
                        .map_err(|e| internal(e.to_string()))?,
                    SessionChannel::Serial(_) => {
                        // Serial has no concept of terminal geometry; ignore.
                    }
                }
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.close", move |params| {
            let st = st.clone();
            async move {
                let p: IdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let id = SessionId(p.id);
                st.terminal_engines.remove(p.id);
                let removed = st.channels.lock().await.remove(&id);
                if let Some(chan) = removed {
                    chan.output().close_capture();
                    match chan {
                        SessionChannel::Local(mut pty) => {
                            let _ = pty.channel.kill();
                        }
                        SessionChannel::Ssh(s) => {
                            if let Ok(shell) = Arc::try_unwrap(s.shell) {
                                let _ = shell.close().await;
                            }
                        }
                        SessionChannel::Serial(_) => {
                            // Dropping the channel closes the underlying port and ends the reader thread.
                        }
                    }
                }
                st.session_manager.lock().await.close(id);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.pollOutput", move |params| {
            let st = st.clone();
            async move {
                let p: PollOutputParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let id = SessionId(p.id);
                let max = p.max_chunks.unwrap_or(16);
                let rx = {
                    let chans = st.channels.lock().await;
                    let chan = chans.get(&id).ok_or_else(|| session_not_found(id))?;
                    chan.output().clone()
                };
                let mut rx = rx.lock().await;
                let mut raw_chunks: Vec<Vec<u8>> = Vec::new();
                for _ in 0..max {
                    match rx.try_recv() {
                        Ok(c) => raw_chunks.push(c),
                        Err(_) => break,
                    }
                }
                let chunks: Vec<String> = coalesce_poll_output_chunks(raw_chunks);
                Ok(Value::Array(
                    chunks.into_iter().map(Value::String).collect(),
                ))
            }
        });
    }
    {
        // Newer poll variant that also reports liveness so the UI can show
        // "process exited" instead of silently sitting on a dead session.
        let st = state.clone();
        dispatcher.register("session.poll", move |params| {
            let st = st.clone();
            async move {
                let p: PollOutputParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let id = SessionId(p.id);
                let max = p.max_chunks.unwrap_or(16);
                // Output owned by a native engine: frames go through the
                // terminal channel instead; never block on the shared receiver.
                if let Some(engine) = st.terminal_engines.get(p.id) {
                    return Ok(json!({
                        "chunks": Value::Array(vec![]),
                        "alive": engine.is_alive(),
                        "native": true,
                    }));
                }
                let (output, mut alive) = {
                    let mut chans = st.channels.lock().await;
                    let Some(chan) = chans.get_mut(&id) else {
                        return Ok(json!({ "chunks": Value::Array(vec![]), "alive": false }));
                    };
                    match chan {
                        SessionChannel::Local(pty) => {
                            let alive = matches!(pty.channel.try_wait(), Ok(None));
                            (pty.rx.clone(), alive)
                        }
                        SessionChannel::Ssh(s) => (s.rx.clone(), true),
                        SessionChannel::Serial(s) => (s.rx.clone(), true),
                    }
                };
                let mut rx = output.lock().await;
                let mut raw_chunks: Vec<Vec<u8>> = Vec::new();
                use tokio::sync::mpsc::error::TryRecvError;
                for _ in 0..max {
                    match rx.try_recv() {
                        Ok(c) => raw_chunks.push(c),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            alive = false;
                            break;
                        }
                    }
                }
                if !alive {
                    output.close_capture();
                }
                let chunks = coalesce_poll_output_chunks(raw_chunks);
                Ok(json!({
                    "chunks": chunks,
                    "alive": alive,
                }))
            }
        });
    }
    {
        dispatcher.register("serial.listPorts", |_p| async move {
            serde_json::to_value(crate::serial::list_ports()).map_err(|e| internal(e.to_string()))
        });
    }
    {
        let st = state.clone();
        dispatcher.register("session.openSerial", move |params| {
            let st = st.clone();
            async move {
                #[derive(Debug, Deserialize)]
                struct OpenSerialParams {
                    #[serde(default)]
                    title: Option<String>,
                    profile: SerialProfile,
                }
                let p: OpenSerialParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let mut channel =
                    SerialChannel::open(&p.profile).map_err(|e| internal(e.to_string()))?;
                let rx = channel
                    .take_output()
                    .ok_or_else(|| internal("no output rx"))?;
                let meta = {
                    let mut sm = st.session_manager.lock().await;
                    sm.open(
                        SessionKind::Serial,
                        p.title.unwrap_or_else(|| p.profile.port.clone()),
                    )
                };
                st.channels.lock().await.insert(
                    meta.id,
                    SessionChannel::Serial(SerialSessionEntry {
                        channel,
                        rx: SessionOutput::new(rx),
                    }),
                );
                serde_json::to_value(OpenLocalResult { meta }).map_err(|e| internal(e.to_string()))
            }
        });
    }
}

fn validate_local_cwd(cwd: &str) -> Result<&str, RpcError> {
    if !std::path::Path::new(cwd).is_dir() {
        return Err(invalid_params("cwd is not an existing directory"));
    }
    Ok(cwd)
}

#[cfg(test)]
mod session_cwd_tests {
    use super::*;

    #[test]
    fn validate_local_cwd_accepts_existing_dir_and_rejects_missing_or_file_path() {
        let dir = std::env::temp_dir();
        let dir_str = dir.to_string_lossy().into_owned();
        assert_eq!(validate_local_cwd(&dir_str).unwrap(), dir_str);
        assert!(validate_local_cwd("/definitely/nonexistent/aerotab/dir_12345").is_err());

        let file_path = dir.join(format!("aerotab-cwd-file-test-{}", std::process::id()));
        std::fs::write(&file_path, b"not a dir").expect("write temp test file");
        let file_str = file_path.to_string_lossy().into_owned();
        let res = validate_local_cwd(&file_str);
        let _ = std::fs::remove_file(&file_path);
        assert!(res.is_err());
    }
}
