//! WebSocket handlers for binary `TerminalEngine` damage frames and app events.

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::commands::{resize_session, write_session_bytes};
use crate::terminal::engine::TerminalEngine;

use super::WebState;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum WsControlMsg {
    Input {
        data: String,
    },
    InputB64 {
        data: String,
    },
    Resize {
        cols: u16,
        rows: u16,
        #[serde(default)]
        cell_width: u16,
        #[serde(default)]
        cell_height: u16,
    },
    RequestFull,
}

struct SinkGuard {
    engine: Arc<TerminalEngine>,
    sink_id: u64,
}

impl Drop for SinkGuard {
    fn drop(&mut self) {
        self.engine.remove_sink(self.sink_id);
    }
}

pub async fn terminal_ws(
    State(state): State<WebState>,
    Path(session_id): Path<Uuid>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(engine) = state.core.terminal_engines.get(session_id) else {
        return (StatusCode::NOT_FOUND, "terminal engine not attached").into_response();
    };
    ws.on_upgrade(move |socket| handle_terminal_socket(socket, state, session_id, engine))
}

async fn handle_terminal_socket(
    socket: WebSocket,
    state: WebState,
    session_id: Uuid,
    engine: Arc<TerminalEngine>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(128);
    let sink_id = engine.add_sink(Arc::new(move |bytes| {
        let _ = frame_tx.try_send(bytes);
    }));
    let _guard = SinkGuard {
        engine: engine.clone(),
        sink_id,
    };

    loop {
        tokio::select! {
            frame = frame_rx.recv() => match frame {
                Some(bytes) => {
                    if ws_tx.send(Message::Binary(bytes.into())).await.is_err() {
                        break;
                    }
                }
                None => break,
            },
            incoming = ws_rx.next() => match incoming {
                Some(Ok(Message::Binary(bytes))) => {
                    if let Err(err) = write_session_bytes(&state.core, session_id, &bytes).await {
                        tracing::debug!(%session_id, error = %err.message, "ws binary input failed");
                    }
                }
                Some(Ok(Message::Text(txt))) => {
                    if let Err(err) = handle_control_text(&state, &engine, session_id, &txt).await {
                        tracing::debug!(%session_id, error = %err, "ws control message rejected");
                    }
                }
                Some(Ok(Message::Ping(p))) => {
                    if ws_tx.send(Message::Pong(p)).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
            }
        }
    }
}

async fn handle_control_text(
    state: &WebState,
    engine: &TerminalEngine,
    session_id: Uuid,
    text: &str,
) -> Result<(), String> {
    let msg: WsControlMsg = serde_json::from_str(text).map_err(|e| e.to_string())?;
    match msg {
        WsControlMsg::Input { data } => {
            write_session_bytes(&state.core, session_id, data.as_bytes())
                .await
                .map_err(|e| e.message)
        }
        WsControlMsg::InputB64 { data } => {
            let bytes = BASE64
                .decode(data.as_bytes())
                .map_err(|e| format!("bad base64: {e}"))?;
            write_session_bytes(&state.core, session_id, &bytes)
                .await
                .map_err(|e| e.message)
        }
        WsControlMsg::Resize {
            cols,
            rows,
            cell_width,
            cell_height,
        } => resize_session(&state.core, session_id, cols, rows, cell_width, cell_height)
            .await
            .map_err(|e| e.message),
        WsControlMsg::RequestFull => {
            engine.request_full();
            Ok(())
        }
    }
}

pub async fn events_ws(State(state): State<WebState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| handle_events_socket(socket, state))
}

async fn handle_events_socket(socket: WebSocket, state: WebState) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut rx = state.events_tx.subscribe();
    let ping_msg = json!({ "event": "aerotab:web-connected", "payload": Value::Null }).to_string();
    if ws_tx.send(Message::Text(ping_msg.into())).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(val) => {
                    let payload = val.to_string();
                    if ws_tx.send(Message::Text(payload.into())).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
            incoming = ws_rx.next() => match incoming {
                Some(Ok(Message::Ping(p))) => {
                    if ws_tx.send(Message::Pong(p)).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Text(_) | Message::Binary(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
            }
        }
    }
}

pub async fn remote_ws(
    State(state): State<WebState>,
    Path(session_id): Path<Uuid>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(endpoint) = state.core.remote_desktop.ws_endpoint(session_id).await else {
        return (StatusCode::NOT_FOUND, "remote desktop session not found").into_response();
    };
    ws.on_upgrade(move |socket| {
        handle_remote_socket(socket, session_id, endpoint.ws_port, endpoint.ws_token)
    })
}

async fn handle_remote_socket(
    client_ws: WebSocket,
    session_id: Uuid,
    ws_port: u16,
    ws_token: String,
) {
    let url = format!("ws://127.0.0.1:{ws_port}/ws?token={ws_token}");
    let upstream = match tokio_tungstenite::connect_async(&url).await {
        Ok((stream, _)) => stream,
        Err(err) => {
            tracing::warn!(%session_id, %err, "failed connecting to local remote-helper websocket");
            return;
        }
    };

    let (mut client_tx, mut client_rx) = client_ws.split();
    let (mut helper_tx, mut helper_rx) = upstream.split();

    loop {
        tokio::select! {
            from_client = client_rx.next() => match from_client {
                Some(Ok(Message::Binary(b))) => {
                    if helper_tx.send(tokio_tungstenite::tungstenite::Message::Binary(b.to_vec().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Text(t))) => {
                    if helper_tx.send(tokio_tungstenite::tungstenite::Message::Text(t.to_string().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Ping(p))) => {
                    if helper_tx.send(tokio_tungstenite::tungstenite::Message::Ping(p.to_vec().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Pong(p))) => {
                    if helper_tx.send(tokio_tungstenite::tungstenite::Message::Pong(p.to_vec().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                    let _ = helper_tx.send(tokio_tungstenite::tungstenite::Message::Close(None)).await;
                    break;
                }
            },
            from_helper = helper_rx.next() => match from_helper {
                Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(b))) => {
                    if client_tx.send(Message::Binary(b.to_vec().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t))) => {
                    if client_tx.send(Message::Text(t.to_string().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(tokio_tungstenite::tungstenite::Message::Ping(p))) => {
                    if client_tx.send(Message::Ping(p.to_vec().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(tokio_tungstenite::tungstenite::Message::Pong(p))) => {
                    if client_tx.send(Message::Pong(p.to_vec().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))) | Some(Err(_)) | None => {
                    let _ = client_tx.send(Message::Close(None)).await;
                    break;
                }
                Some(Ok(tokio_tungstenite::tungstenite::Message::Frame(_))) => {}
            }
        }
    }
}
