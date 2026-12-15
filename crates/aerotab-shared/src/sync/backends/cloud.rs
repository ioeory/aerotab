//! Shared cloud transport: bounded retries, sanitized failures, and legacy record adapter.
use super::super::{blob::BlobStore, Group, RecordId, SyncBackend, SyncError};
use async_trait::async_trait;
use reqwest::{Client, ClientBuilder, Proxy, Request, Response, StatusCode};
use std::{
    sync::{Arc, OnceLock, RwLock},
    time::Duration,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppProxyConfig {
    /// `"system"` (default), `"direct"`, or `"custom"`.
    pub mode: String,
    /// Custom proxy URL when `mode == "custom"` (`http://`, `https://`, `socks5://`, `socks5h://`).
    pub url: String,
}

impl Default for AppProxyConfig {
    fn default() -> Self {
        Self {
            mode: "system".into(),
            url: String::new(),
        }
    }
}

static APP_PROXY: OnceLock<RwLock<AppProxyConfig>> = OnceLock::new();

fn app_proxy_lock() -> &'static RwLock<AppProxyConfig> {
    APP_PROXY.get_or_init(|| RwLock::new(AppProxyConfig::default()))
}

pub fn get_app_proxy() -> AppProxyConfig {
    app_proxy_lock()
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub fn set_app_proxy(config: AppProxyConfig) {
    if let Ok(mut guard) = app_proxy_lock().write() {
        *guard = config;
    }
}

pub fn parse_app_proxy_from_settings(value: &serde_json::Value) -> AppProxyConfig {
    let mode = value
        .get("proxyMode")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|m| matches!(*m, "system" | "direct" | "custom"))
        .unwrap_or("system")
        .to_owned();
    let url = value
        .get("proxyUrl")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    AppProxyConfig { mode, url }
}

pub fn validate_app_proxy(config: &AppProxyConfig) -> Result<(), String> {
    match config.mode.as_str() {
        "system" | "direct" => Ok(()),
        "custom" => {
            let trimmed = config.url.trim();
            if trimmed.is_empty() {
                return Err("Custom proxy URL is required".into());
            }
            let lower = trimmed.to_ascii_lowercase();
            if !(lower.starts_with("http://")
                || lower.starts_with("https://")
                || lower.starts_with("socks5://")
                || lower.starts_with("socks5h://"))
            {
                return Err(
                    "Proxy URL must start with http://, https://, socks5://, or socks5h://".into(),
                );
            }
            Proxy::all(trimmed)
                .map(|_| ())
                .map_err(|e| format!("Invalid proxy URL: {e}"))
        }
        other => Err(format!("Unsupported proxy mode: {other}")),
    }
}

pub fn apply_app_proxy(builder: ClientBuilder) -> Result<ClientBuilder, SyncError> {
    let cfg = get_app_proxy();
    match cfg.mode.as_str() {
        "direct" => Ok(builder.no_proxy()),
        "custom" if !cfg.url.trim().is_empty() => {
            let proxy = Proxy::all(cfg.url.trim())
                .map_err(|e| SyncError::Transport(format!("invalid app proxy: {e}")))?;
            Ok(builder.no_proxy().proxy(proxy))
        }
        _ => Ok(builder),
    }
}

pub fn client() -> Result<Client, SyncError> {
    apply_app_proxy(
        Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none()),
    )?
    .build()
    .map_err(|_| SyncError::Transport("cloud HTTP client unavailable".into()))
}

pub async fn send(client: &Client, request: Request) -> Result<Response, SyncError> {
    for attempt in 0..3 {
        let retry = request
            .try_clone()
            .ok_or_else(|| SyncError::Transport("non-repeatable cloud request".into()))?;
        match client.execute(retry).await {
            Ok(response) => {
                let status = response.status();
                if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                    return Err(SyncError::Auth);
                }
                if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
                    && attempt < 2
                {
                    let delay = response
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(1 << attempt)
                        .min(30);
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    continue;
                }
                if status.is_success()
                    || (status == StatusCode::NOT_FOUND
                        && matches!(
                            *request.method(),
                            reqwest::Method::GET | reqwest::Method::DELETE
                        ))
                {
                    return Ok(response);
                }
                let snippet = response
                    .text()
                    .await
                    .ok()
                    .and_then(|body| {
                        serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| {
                                v["error"]["message"]
                                    .as_str()
                                    .or_else(|| v["error_description"].as_str())
                                    .or_else(|| v["error"].as_str())
                                    .map(str::to_owned)
                            })
                    })
                    .map(|s| s.chars().take(160).collect::<String>());
                return Err(SyncError::Transport(match snippet {
                    Some(msg) if !msg.is_empty() => {
                        format!("cloud HTTP {}: {msg}", status.as_u16())
                    }
                    _ => format!("cloud HTTP {}", status.as_u16()),
                }));
            }
            Err(_) if attempt < 2 => {
                tokio::time::sleep(Duration::from_millis(200 << attempt)).await
            }
            Err(_) => {
                return Err(SyncError::Transport(
                    "cloud request failed (network/timeout)".into(),
                ))
            }
        }
    }
    unreachable!()
}

pub fn transport(_: impl std::fmt::Display) -> SyncError {
    SyncError::Transport("invalid cloud response".into())
}

/// Adapts the same active object namespace to legacy record operations.
pub struct CloudRecords(pub Arc<dyn BlobStore>);

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
pub(crate) mod test_http {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    pub async fn server(
        responses: Vec<(u16, String)>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut buf = [0; 4096];
                    let n = socket.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]);
                        let size = headers
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|n| n.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if request.len() >= end + 4 + size {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8_lossy(&request).into_owned());
                let response = format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            requests
        });
        (address, task)
    }
}
#[async_trait]
impl SyncBackend for CloudRecords {
    async fn list(&self, group: Group) -> Result<Vec<RecordId>, SyncError> {
        let prefix = format!("{}/", group.as_str());
        Ok(self
            .0
            .list_blobs(&prefix)
            .await?
            .iter()
            .filter_map(|m| {
                m.path
                    .strip_prefix(&prefix)?
                    .strip_suffix(".bin")?
                    .parse()
                    .ok()
                    .map(RecordId)
            })
            .collect())
    }
    async fn get(&self, group: Group, id: RecordId) -> Result<Vec<u8>, SyncError> {
        self.0
            .get_blob(&format!("{}/{}.bin", group.as_str(), id.0))
            .await
    }
    async fn put(&self, group: Group, id: RecordId, bytes: &[u8]) -> Result<(), SyncError> {
        self.0
            .put_blob(&format!("{}/{}.bin", group.as_str(), id.0), bytes)
            .await
    }
    async fn delete(&self, group: Group, id: RecordId) -> Result<(), SyncError> {
        self.0
            .delete_blob(&format!("{}/{}.bin", group.as_str(), id.0))
            .await
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn app_proxy_validation_accepts_system_direct_and_http_or_socks5_custom() {
        assert!(validate_app_proxy(&AppProxyConfig::default()).is_ok());
        assert!(validate_app_proxy(&AppProxyConfig {
            mode: "direct".into(),
            url: String::new(),
        })
        .is_ok());
        assert!(validate_app_proxy(&AppProxyConfig {
            mode: "custom".into(),
            url: "http://127.0.0.1:7890".into(),
        })
        .is_ok());
        assert!(validate_app_proxy(&AppProxyConfig {
            mode: "custom".into(),
            url: "socks5h://127.0.0.1:7891".into(),
        })
        .is_ok());
        assert!(validate_app_proxy(&AppProxyConfig {
            mode: "custom".into(),
            url: String::new(),
        })
        .is_err());
        assert!(validate_app_proxy(&AppProxyConfig {
            mode: "custom".into(),
            url: "ftp://127.0.0.1:21".into(),
        })
        .is_err());
    }

    #[test]
    fn parse_app_proxy_defaults_unknown_mode_to_system() {
        let cfg = parse_app_proxy_from_settings(&json!({
            "proxyMode": "weird",
            "proxyUrl": "  socks5://127.0.0.1:1080  "
        }));
        assert_eq!(cfg.mode, "system");
        assert_eq!(cfg.url, "socks5://127.0.0.1:1080");
    }
}
