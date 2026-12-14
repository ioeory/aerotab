//! HTTP / WebSocket server runtime for `aerotab-web`.
//!
//! Exposes a cookie-authenticated JSON-RPC `/rpc` bridge gated by
//! [`WebCapabilities`], binary `TerminalEngine` damage streams at
//! `/ws/terminal/{id}`, event notifications at `/ws/events`, streaming
//! SFTP HTTP transfers at `/api/sftp/{id}/{download,upload}`, and static UI
//! assets from `apps/ui/dist`.

pub mod auth;
pub mod rpc_policy;
pub mod sftp_http;
pub mod static_files;
pub mod ws;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request as AxumRequest, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, SET_COOKIE, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_server::tls_rustls::RustlsConfig;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::commands::AppState;
use crate::ipc::{Dispatcher, ErrorCode, Request as RpcRequest, Response as RpcResponse, RpcError};

use self::auth::{check_same_origin, AuthManager, LoginOutcome};
pub use self::rpc_policy::{is_rpc_allowed, WebCapabilities};

#[derive(Clone)]
pub struct WebState {
    pub core: Arc<AppState>,
    pub dispatcher: Arc<Dispatcher>,
    pub auth: Arc<AuthManager>,
    pub capabilities: WebCapabilities,
    pub events_tx: broadcast::Sender<Value>,
    pub ui_dir: PathBuf,
}

#[derive(Debug, Deserialize)]
struct LoginBody {
    password: String,
}

/// Read or generate a 32-byte key stored with `0o600` permissions on Unix.
pub fn ensure_secret_key(path: &Path) -> anyhow::Result<[u8; 32]> {
    if path.exists() {
        let bytes = std::fs::read(path)?;
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
        anyhow::bail!(
            "secret key file {} has invalid length {} (expected 32)",
            path.display(),
            bytes.len()
        );
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("server.key");
    let tmp = path.with_file_name(format!(".{name}.tmp.{}", std::process::id()));
    #[cfg(unix)]
    let mut opts = {
        use std::os::unix::fs::OpenOptionsExt;
        let mut o = std::fs::OpenOptions::new();
        o.mode(0o600);
        o
    };
    #[cfg(not(unix))]
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);

    use std::io::Write;
    let mut f = opts.open(&tmp)?;
    f.write_all(&key)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(key)
}

pub fn build_router(state: WebState) -> Router {
    let protected = Router::new()
        .route("/rpc", post(handle_rpc))
        .route("/api/capabilities", get(handle_capabilities))
        .route("/ws/terminal/{id}", get(ws::terminal_ws))
        .route("/ws/remote/{id}", get(ws::remote_ws))
        .route("/ws/events", get(ws::events_ws))
        .route("/api/sftp/{id}/download", get(sftp_http::download_file))
        .route("/api/sftp/{id}/upload", post(sftp_http::upload_file))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_auth_middleware,
        ));

    Router::new()
        .route("/api/auth/login", post(handle_login))
        .route("/api/auth/logout", post(handle_logout))
        .route("/api/auth/status", get(handle_auth_status))
        .merge(protected)
        .fallback(static_files::serve)
        .layer(middleware::from_fn(security_headers_middleware))
        .with_state(state)
}

pub async fn run_server(
    state: WebState,
    bind: SocketAddr,
    tls: Option<(PathBuf, PathBuf)>,
) -> anyhow::Result<()> {
    let app = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    if let Some((cert, key)) = tls {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls_config = RustlsConfig::from_pem_file(&cert, &key).await?;
        tracing::info!(%bind, cert = %cert.display(), "aerotab-web listening with TLS");
        axum_server::bind_rustls(bind, tls_config)
            .serve(app)
            .await?;
    } else {
        tracing::info!(%bind, "aerotab-web listening on plaintext HTTP");
        axum_server::bind(bind).serve(app).await?;
    }
    Ok(())
}

async fn require_auth_middleware(
    State(state): State<WebState>,
    req: AxumRequest<Body>,
    next: Next,
) -> Response {
    if !check_same_origin(req.method(), req.headers()) {
        return (StatusCode::FORBIDDEN, "cross-origin request rejected").into_response();
    }
    if !state.auth.is_authenticated(req.headers()) {
        return (StatusCode::UNAUTHORIZED, "authentication required").into_response();
    }
    next.run(req).await
}

async fn security_headers_middleware(req: AxumRequest<Body>, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' ws: wss: https:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'",
        ),
    );
    resp
}

async fn handle_login(
    State(state): State<WebState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Response {
    if !check_same_origin(&axum::http::Method::POST, &headers) {
        return (StatusCode::FORBIDDEN, "cross-origin login rejected").into_response();
    }
    let ip = peer.ip();
    match state.auth.login(ip, &body.password) {
        Ok(token) => {
            let mut resp = Json(json!({
                "authenticated": true,
                "capabilities": state.capabilities,
            }))
            .into_response();
            if let Ok(cookie) = HeaderValue::from_str(&state.auth.set_cookie_header(&token)) {
                resp.headers_mut().insert(SET_COOKIE, cookie);
            }
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            resp
        }
        Err(LoginOutcome::RateLimited) => (
            StatusCode::TOO_MANY_REQUESTS,
            "too many login attempts; retry later",
        )
            .into_response(),
        Err(LoginOutcome::InvalidCredentials) => {
            (StatusCode::UNAUTHORIZED, "invalid credentials").into_response()
        }
    }
}

async fn handle_logout(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if !check_same_origin(&axum::http::Method::POST, &headers) {
        return (StatusCode::FORBIDDEN, "cross-origin logout rejected").into_response();
    }
    state.auth.logout(&headers);
    let mut resp = Json(json!({ "ok": true })).into_response();
    if let Ok(cookie) = HeaderValue::from_str(&state.auth.clear_cookie_header()) {
        resp.headers_mut().insert(SET_COOKIE, cookie);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn handle_auth_status(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let authed = state.auth.is_authenticated(&headers);
    let mut resp = if authed {
        Json(json!({
            "authenticated": true,
            "capabilities": state.capabilities,
        }))
        .into_response()
    } else {
        Json(json!({
            "authenticated": false,
        }))
        .into_response()
    };
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn handle_capabilities(State(state): State<WebState>) -> Response {
    let mut resp = Json(state.capabilities).into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn handle_rpc(State(state): State<WebState>, Json(req): Json<RpcRequest>) -> Response {
    if !is_rpc_allowed(&req.method, &state.capabilities) {
        let denied = RpcResponse {
            jsonrpc: "2.0".into(),
            id: req.id,
            result: None,
            error: Some(RpcError::new(
                ErrorCode::NotImplemented,
                format!("RPC method '{}' is disabled in Web mode", req.method),
            )),
        };
        let mut resp = (StatusCode::FORBIDDEN, Json(denied)).into_response();
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return resp;
    }

    let rpc_resp = state.dispatcher.dispatch(req).await;
    let mut resp = Json(rpc_resp).into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::register_all;

    async fn spawn_test_server(
        caps: WebCapabilities,
    ) -> (SocketAddr, PathBuf, tokio::task::JoinHandle<()>) {
        let dir = std::env::temp_dir().join(format!("aerotab-web-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<html>ok</html>").unwrap();

        let dispatcher = Arc::new(Dispatcher::new());
        let core = AppState::new();
        register_all(&dispatcher, core.clone());
        let (auth, _) = AuthManager::init(&dir, Some("test-pass-123"), false).unwrap();
        let (events_tx, _) = broadcast::channel(32);

        let state = WebState {
            core,
            dispatcher,
            auth: Arc::new(auth),
            capabilities: caps,
            events_tx,
            ui_dir: dir.clone(),
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (addr, dir, handle)
    }

    #[tokio::test]
    async fn web_auth_rpc_policy_and_csp_headers() {
        let (addr, dir, handle) = spawn_test_server(WebCapabilities::default()).await;
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        // 1. Static asset returns CSP + X-Frame-Options headers.
        let index = client.get(format!("{base}/")).send().await.unwrap();
        assert_eq!(index.status(), StatusCode::OK);
        assert!(index.headers().contains_key(CONTENT_SECURITY_POLICY));
        assert_eq!(index.headers().get(X_FRAME_OPTIONS).unwrap(), "DENY");

        // 2. Unauthenticated /rpc & /api/capabilities return 401.
        let unauth = client
            .post(format!("{base}/rpc"))
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"core.version","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let caps_unauth = client
            .get(format!("{base}/api/capabilities"))
            .send()
            .await
            .unwrap();
        assert_eq!(caps_unauth.status(), StatusCode::UNAUTHORIZED);

        // 3. Wrong password returns 401; valid login returns Set-Cookie.
        let bad = client
            .post(format!("{base}/api/auth/login"))
            .json(&json!({"password":"wrong"}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

        let login = client
            .post(format!("{base}/api/auth/login"))
            .json(&json!({"password":"test-pass-123"}))
            .send()
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::OK);
        let set_cookie = login
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(set_cookie.contains("HttpOnly"));
        let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

        // 4. Authenticated capabilities check.
        let caps_ok = client
            .get(format!("{base}/api/capabilities"))
            .header(axum::http::header::COOKIE, &cookie_pair)
            .send()
            .await
            .unwrap();
        assert_eq!(caps_ok.status(), StatusCode::OK);
        let caps_json: Value = caps_ok.json().await.unwrap();
        assert_eq!(caps_json["localShell"], Value::Bool(false));

        // 5. Allowed RPC succeeds.
        let ver = client
            .post(format!("{base}/rpc"))
            .header(axum::http::header::COOKIE, &cookie_pair)
            .json(&json!({"jsonrpc":"2.0","id":2,"method":"core.version","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(ver.status(), StatusCode::OK);
        let ver_json: Value = ver.json().await.unwrap();
        assert!(ver_json["result"]["version"].is_string());

        // 6. Denied RPCs return 403.
        for denied_method in [
            "secret.getMaster",
            "session.openLocal",
            "nativeTerminal.spawn",
        ] {
            let resp = client
                .post(format!("{base}/rpc"))
                .header(axum::http::header::COOKIE, &cookie_pair)
                .json(&json!({"jsonrpc":"2.0","id":3,"method":denied_method,"params":{}}))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{denied_method}");
        }

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
