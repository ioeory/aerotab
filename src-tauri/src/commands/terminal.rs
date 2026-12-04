use super::*;

pub(super) fn register_terminal(dispatcher: &Dispatcher, state: Arc<AppState>) {
    // -----------------------------------------------------------
    // nativeTerminal.*
    // -----------------------------------------------------------
    {
        let st = state.clone();
        dispatcher.register("nativeTerminal.embedCapabilities", move |_p| {
            let st = st.clone();
            async move {
                let caps = st.embedded_terminals.embed_capabilities();
                serde_json::to_value(caps).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("nativeTerminal.spawn", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    #[serde(default)]
                    program: Option<String>,
                    #[serde(default)]
                    title: String,
                    #[serde(default)]
                    argv: Vec<String>,
                    #[serde(default)]
                    mode: Option<String>,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                use crate::native_terminal::NativeSpawnMode;
                let mode = match p.mode.as_deref() {
                    Some("embed") => NativeSpawnMode::Embed,
                    _ => NativeSpawnMode::Detached,
                };
                let result = st
                    .native_terminals
                    .spawn(p.program.as_deref(), &p.title, &p.argv, mode)
                    .map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(result).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("nativeTerminal.embedStart", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    #[serde(default)]
                    program: Option<String>,
                    #[serde(default)]
                    title: String,
                    #[serde(default)]
                    argv: Vec<String>,
                    rect: EmbedRectDip,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let result = st
                    .embedded_terminals
                    .embed_start(p.program.as_deref(), &p.title, &p.argv, &p.rect)
                    .map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(result).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("nativeTerminal.embedSyncGeometry", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    instance_id: String,
                    rect: EmbedRectDip,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                st.embedded_terminals
                    .embed_sync_geometry(&p.instance_id, &p.rect)
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("nativeTerminal.embedEnd", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    instance_id: String,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let removed = st
                    .embedded_terminals
                    .embed_end(&p.instance_id)
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "removed": removed }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("nativeTerminal.embedCleanup", move |_p| {
            let st = st.clone();
            async move {
                st.embedded_terminals.embed_cleanup();
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("nativeTerminal.embedList", move |_p| {
            let st = st.clone();
            async move {
                let list = st.embedded_terminals.embed_list();
                serde_json::to_value(list).map_err(|e| internal(e.to_string()))
            }
        });
    }
    // -----------------------------------------------------------
    // terminal.* — native terminal engine (alacritty_terminal in Rust)
    // -----------------------------------------------------------
    register_terminal_engine(dispatcher, state.clone());
}

/// Session output receiver + a writer for engine replies (DA / CPR …).
async fn session_output_and_writer(
    st: &Arc<AppState>,
    id: SessionId,
) -> Result<(SharedOutput, mpsc::UnboundedSender<Vec<u8>>), RpcError> {
    let rx = {
        let chans = st.channels.lock().await;
        let chan = chans.get(&id).ok_or_else(|| session_not_found(id))?;
        chan.output().clone()
    };
    let (tx, mut reply_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let st2 = st.clone();
    tokio::spawn(async move {
        while let Some(bytes) = reply_rx.recv().await {
            let chans = st2.channels.lock().await;
            let Some(chan) = chans.get(&id) else { break };
            let ok = match chan {
                SessionChannel::Local(pty) => pty.channel.write(&bytes).is_ok(),
                SessionChannel::Ssh(s) => s.shell.write(&bytes).await.is_ok(),
                SessionChannel::Serial(s) => s.channel.write(&bytes).is_ok(),
            };
            if !ok {
                break;
            }
        }
    });
    Ok((rx, tx))
}

pub(super) fn require_term_engine(
    st: &AppState,
    id: Uuid,
) -> Result<Arc<crate::terminal::engine::TerminalEngine>, RpcError> {
    st.terminal_engines
        .get(id)
        .ok_or_else(|| RpcError::new(ErrorCode::SessionNotFound, format!("no engine for {id}")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineIdParam {
    id: Uuid,
}

fn register_terminal_engine(dispatcher: &Dispatcher, state: Arc<AppState>) {
    use crate::terminal::engine::{
        CellSide, EngineConfig, ScrollCmd, SearchDirection, SelectionKind, TerminalEngine,
    };
    {
        let st = state.clone();
        dispatcher.register("terminal.lastCommand.configure", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    id: Uuid,
                    enabled: bool,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let id = SessionId(p.id);
                let channels = st.channels.lock().await;
                let channel = channels.get(&id).ok_or_else(|| session_not_found(id))?;
                if p.enabled && matches!(channel, SessionChannel::Serial(_)) {
                    return Err(invalid_params(
                        "last command capture requires a shell session",
                    ));
                }
                channel.output().configure_capture(p.enabled);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.lastCommand.get", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    #[serde(default)]
                    availability_only: bool,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let channels = st.channels.lock().await;
                let channel = channels.get(&SessionId(p.id));
                if p.availability_only {
                    return Ok(json!(channel.is_some_and(|channel| channel
                        .output()
                        .last_command(|result| result.is_some()))));
                }
                Ok(channel.map_or(Value::Null, |channel| {
                    channel.output().last_command(|result| match result {
                        Some(result) => {
                            let mut value = json!({
                                "command": result.command,
                                "output": String::from_utf8_lossy(&result.output),
                                "truncated": result.truncated,
                            });
                            if let Some(exit_code) = result.exit_code {
                                value["exitCode"] = json!(exit_code);
                            }
                            value
                        }
                        None => Value::Null,
                    })
                }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.attach", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    #[serde(default)]
                    cols: Option<u16>,
                    #[serde(default)]
                    rows: Option<u16>,
                    #[serde(default)]
                    scrollback: Option<usize>,
                    #[serde(default)]
                    transfer_detect: bool,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let sid = SessionId(p.id);
                if let Some(existing) = st.terminal_engines.get(p.id) {
                    if let (Some(c), Some(r)) = (p.cols, p.rows) {
                        existing.resize(c, r, 0, 0);
                    }
                    existing.set_transfer_detect(p.transfer_detect);
                    return Ok(
                        json!({ "attached": true, "alive": existing.is_alive(), "reused": true }),
                    );
                }
                let (rx, tx) = session_output_and_writer(&st, sid).await?;
                let engine = TerminalEngine::new(
                    EngineConfig {
                        cols: p.cols.unwrap_or(80),
                        rows: p.rows.unwrap_or(24),
                        scrollback: p.scrollback.unwrap_or(10_000).clamp(0, 200_000),
                    },
                    tx,
                );
                engine.set_transfer_detect(p.transfer_detect);
                engine.start(rx);
                st.terminal_engines.insert(p.id, engine.clone());
                Ok(json!({ "attached": true, "alive": engine.is_alive(), "reused": false }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.detach", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let removed = st.terminal_engines.remove(p.id).is_some();
                Ok(json!({ "removed": removed }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.resize", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    cols: u16,
                    rows: u16,
                    #[serde(default)]
                    cell_width: u16,
                    #[serde(default)]
                    cell_height: u16,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                resize_session(&st, p.id, p.cols, p.rows, p.cell_width, p.cell_height).await?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.scroll", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    cmd: ScrollCmd,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.scroll(p.cmd);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.snapshot", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let engine = require_term_engine(&st, p.id)?;
                engine.request_full();
                Ok(json!({ "alive": engine.is_alive() }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.snapshotEnvelope", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let snapshot = require_term_engine(&st, p.id)?.native_snapshot_envelope();
                // Out-of-band envelope v1; embedded binary frame remains v1.
                Ok(json!({ "version": 1, "frameVersion": 1, "outputSeq": snapshot.output_seq.to_string(), "bytes": snapshot.bytes }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.exportText", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let engine = require_term_engine(&st, p.id)?;
                Ok(json!({ "text": engine.buffer_text(), "alive": engine.is_alive() }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.setVisible", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    visible: bool,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.set_visible(p.visible);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.selectionStart", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    col: usize,
                    line: i32,
                    #[serde(default = "default_sel_kind")]
                    kind: SelectionKind,
                    #[serde(default = "default_side")]
                    side: CellSide,
                }
                fn default_sel_kind() -> SelectionKind {
                    SelectionKind::Simple
                }
                fn default_side() -> CellSide {
                    CellSide::Left
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.selection_start(p.col, p.line, p.kind, p.side);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.selectionUpdate", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    col: usize,
                    line: i32,
                    #[serde(default = "default_side")]
                    side: CellSide,
                }
                fn default_side() -> CellSide {
                    CellSide::Right
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.selection_update(p.col, p.line, p.side);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.selectionClear", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.selection_clear();
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.selectAll", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.select_all();
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.selectionText", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let text = require_term_engine(&st, p.id)?.selection_text();
                Ok(json!({ "text": text }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.search", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    query: String,
                    #[serde(default)]
                    regex: bool,
                    #[serde(default)]
                    case_sensitive: bool,
                    #[serde(default = "default_dir")]
                    direction: SearchDirection,
                }
                fn default_dir() -> SearchDirection {
                    SearchDirection::Next
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let hit = require_term_engine(&st, p.id)?
                    .search(&p.query, p.regex, p.case_sensitive, p.direction)
                    .map_err(invalid_params)?;
                Ok(json!({ "hit": hit }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.hyperlinkAt", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    col: usize,
                    line: i32,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let url = require_term_engine(&st, p.id)?.hyperlink_at(p.col, p.line);
                Ok(json!({ "url": url }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.setRawBypass", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    on: bool,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.set_raw_bypass(p.on);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.setTransferDetect", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    on: bool,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                require_term_engine(&st, p.id)?.set_transfer_detect(p.on);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.feed", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: Uuid,
                    data: String, // base64
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let bytes = BASE64
                    .decode(p.data.as_bytes())
                    .map_err(|e| invalid_params(format!("bad base64: {e}")))?;
                require_term_engine(&st, p.id)?.feed(&bytes);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("terminal.text", move |params| {
            let st = st.clone();
            async move {
                let p: EngineIdParam =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let engine = require_term_engine(&st, p.id)?;
                let (cols, rows) = engine.dims();
                Ok(json!({
                    "text": engine.viewport_text(),
                    "cols": cols,
                    "rows": rows,
                    "alive": engine.is_alive(),
                    "mode": engine.mode_bits(),
                    "title": engine.title(),
                }))
            }
        });
    }
}
