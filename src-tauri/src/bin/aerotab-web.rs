//! AeroTab headless HTTP/WebSocket server (`aerotab-web`).
//!
//! Hosts the full JSON-RPC core dispatcher, multi-subscriber binary
//! `TerminalEngine` WebSocket streams, event notifications, streaming SFTP
//! HTTP transfers, and the built Svelte frontend over HTTP or HTTPS.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aerotab_core::commands::{register_all, set_event_sink, AppState};
use aerotab_core::ipc::Dispatcher;
use aerotab_core::network_resources::NetworkResourceStore;
use aerotab_core::notes::NotesStore;
use aerotab_core::profile::ProfileStore;
use aerotab_core::scripts::{ScriptsService, ScriptsStore};
use aerotab_core::settings::SettingsStore;
use aerotab_core::ssh::known_hosts::KnownHosts;
use aerotab_core::vault::VaultStore;
use aerotab_core::web::auth::AuthManager;
use aerotab_core::web::{build_router, ensure_secret_key, run_server, WebCapabilities, WebState};
use serde_json::json;
use tokio::sync::broadcast;
use tracing_subscriber::EnvFilter;

#[derive(Debug)]
struct CliArgs {
    bind: SocketAddr,
    allow_remote_bind: bool,
    data_dir: PathBuf,
    ui_dir: PathBuf,
    tls_cert: Option<PathBuf>,
    tls_key: Option<PathBuf>,
    password: Option<String>,
    capabilities: WebCapabilities,
}

fn default_data_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("com.aerotab");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/com.aerotab");
    }
    std::env::temp_dir().join("aerotab")
}

fn default_ui_dir() -> PathBuf {
    let candidates = [
        PathBuf::from("apps/ui/dist"),
        PathBuf::from("../apps/ui/dist"),
    ];
    for c in candidates {
        if c.join("index.html").is_file() {
            return c;
        }
    }
    PathBuf::from("apps/ui/dist")
}

fn print_usage() {
    eprintln!(
        "\
Usage: aerotab-web [OPTIONS]

Options:
  --bind <ADDR>              Listen address (default: 127.0.0.1:7443)
  --allow-remote-bind        Allow binding to non-loopback addresses (requires TLS unless --insecure-http is NOT used — TLS always required on non-loopback)
  --data-dir <PATH>          Persistent state directory (default: $XDG_DATA_HOME/com.aerotab)
  --ui-dir <PATH>            Built frontend dist directory (default: apps/ui/dist)
  --tls-cert <PATH>          PEM certificate path for HTTPS/WSS
  --tls-key <PATH>           PEM private key path for HTTPS/WSS
  --password <SECRET>        Initial/updated login password (also reads AEROTAB_WEB_PASSWORD)
  --allow-local-shell        Enable local host shell & host filesystem import RPCs
  --allow-serial             Enable local serial port RPCs
  --allow-tunnels            Enable SSH port forwarding / SOCKS tunnel RPCs
  --allow-mcp                Enable MCP server management & listener (default: enabled)
  --disable-mcp              Disable MCP server management & listener
  -h, --help                 Show this help message"
    );
}

fn env_flag(name: &str) -> Option<bool> {
    let raw = std::env::var(name).ok()?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_args() -> anyhow::Result<Option<CliArgs>> {
    let mut bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7443);
    let mut allow_remote_bind = false;
    let mut data_dir = std::env::var_os("AEROTAB_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(default_data_dir);
    let mut ui_dir = std::env::var_os("AEROTAB_WEB_UI_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(default_ui_dir);
    let mut tls_cert = std::env::var_os("AEROTAB_WEB_TLS_CERT").map(PathBuf::from);
    let mut tls_key = std::env::var_os("AEROTAB_WEB_TLS_KEY").map(PathBuf::from);
    let mut password = std::env::var("AEROTAB_WEB_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty());
    let mut capabilities = WebCapabilities {
        local_shell: env_flag("AEROTAB_WEB_ALLOW_LOCAL_SHELL").unwrap_or(false),
        serial: env_flag("AEROTAB_WEB_ALLOW_SERIAL").unwrap_or(false),
        tunnels: env_flag("AEROTAB_WEB_ALLOW_TUNNELS").unwrap_or(false),
        mcp: env_flag("AEROTAB_WEB_ALLOW_MCP").unwrap_or(true),
        desktop: false,
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--bind" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--bind requires an address"))?;
                bind = val.parse()?;
            }
            "--allow-remote-bind" => allow_remote_bind = true,
            "--data-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--data-dir requires a path"))?;
                data_dir = PathBuf::from(val);
            }
            "--ui-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--ui-dir requires a path"))?;
                ui_dir = PathBuf::from(val);
            }
            "--tls-cert" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--tls-cert requires a path"))?;
                tls_cert = Some(PathBuf::from(val));
            }
            "--tls-key" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--tls-key requires a path"))?;
                tls_key = Some(PathBuf::from(val));
            }
            "--password" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--password requires a value"))?;
                password = Some(val);
            }
            "--allow-local-shell" => capabilities.local_shell = true,
            "--allow-serial" => capabilities.serial = true,
            "--allow-tunnels" => capabilities.tunnels = true,
            "--allow-mcp" => capabilities.mcp = true,
            "--disable-mcp" => capabilities.mcp = false,
            other => anyhow::bail!("unknown option: {other}"),
        }
    }

    if !bind.ip().is_loopback() {
        if !allow_remote_bind {
            anyhow::bail!("refusing non-loopback bind {bind} without --allow-remote-bind");
        }
        if tls_cert.is_none() || tls_key.is_none() {
            anyhow::bail!("non-loopback bind {bind} requires --tls-cert and --tls-key");
        }
    }

    if tls_cert.is_some() != tls_key.is_some() {
        anyhow::bail!("--tls-cert and --tls-key must be provided together");
    }

    Ok(Some(CliArgs {
        bind,
        allow_remote_bind,
        data_dir,
        ui_dir,
        tls_cert,
        tls_key,
        password,
        capabilities,
    }))
}

async fn init_core_state(
    data_dir: &Path,
    capabilities: &WebCapabilities,
) -> anyhow::Result<(
    Arc<Dispatcher>,
    Arc<AppState>,
    Arc<aerotab_core::mcp::McpRuntime>,
)> {
    aerotab_core::core::init().await?;
    aerotab_core::ipc::init().await?;
    aerotab_core::ssh::init().await?;
    aerotab_core::terminal::init().await?;
    aerotab_core::serial::init().await?;
    aerotab_core::sync::init().await?;
    aerotab_core::plugins::init().await?;

    std::fs::create_dir_all(data_dir)?;
    aerotab_core::migrate::migrate_app_data_if_needed(data_dir);

    let key = ensure_secret_key(&data_dir.join("server.key"))?;
    aerotab_core::secret::configure_file_store(data_dir.join("secrets.enc"), key)?;

    let dispatcher = Arc::new(Dispatcher::new());
    let state = AppState::new();

    *state.notes.lock().await =
        Some(NotesStore::open(data_dir.join("notes")).map_err(anyhow::Error::msg)?);
    *state.scripts.lock().await = Some(Arc::new(ScriptsService::new(
        ScriptsStore::open(data_dir.join("scripts")).map_err(anyhow::Error::msg)?,
    )));
    *state.network_resources.lock().await = Some(NetworkResourceStore::open(data_dir)?);
    *state.profiles.lock().await = Some(ProfileStore::open(data_dir.join("profiles.sled"))?);
    let settings_store = SettingsStore::open(data_dir)?;
    *state.settings.lock().await = Some(settings_store.clone());
    *state.vault.lock().await = Some(VaultStore::open(data_dir)?);
    *state.known_hosts.lock().await = Some(KnownHosts::open(data_dir)?);

    let plugins_dir = data_dir.join("plugins");
    match state.wasm_host.load_dir(&plugins_dir).await {
        Ok(n) => tracing::info!(loaded = n, "wasm plugins"),
        Err(err) => tracing::warn!(%err, "wasm plugin load failed"),
    }

    register_all(&dispatcher, state.clone());

    let mcp = Arc::new(aerotab_core::mcp::McpRuntime::new());
    if capabilities.mcp {
        aerotab_core::mcp::register_rpc(&dispatcher, state.clone(), mcp.clone());
        match settings_store
            .get("mcp")
            .ok()
            .flatten()
            .map(serde_json::from_value::<aerotab_core::mcp::config::McpConfig>)
            .transpose()
        {
            Ok(Some(config)) => {
                if let Err(error) = mcp
                    .configure(config, state.clone(), dispatcher.clone())
                    .await
                {
                    tracing::warn!(%error, "MCP startup failed; listener remains disabled");
                }
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "Invalid saved MCP configuration"),
        }
    }

    Ok((dispatcher, state, mcp))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let Some(cfg) = parse_args()? else {
        return Ok(());
    };
    let _ = cfg.allow_remote_bind;

    let tls = cfg.tls_cert.zip(cfg.tls_key);
    let tls_enabled = tls.is_some();
    let (auth, generated_password) =
        AuthManager::init(&cfg.data_dir, cfg.password.as_deref(), tls_enabled)?;
    if let Some(pw) = generated_password {
        eprintln!(
            "[aerotab-web] Initial admin password generated for first run: {pw}\n\
             [aerotab-web] Store this safely or set --password / AEROTAB_WEB_PASSWORD to replace it."
        );
    }

    let (dispatcher, core, _mcp) = init_core_state(&cfg.data_dir, &cfg.capabilities).await?;
    core.web_mode
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (events_tx, _) = broadcast::channel(256);
    {
        let tx = events_tx.clone();
        set_event_sink(Arc::new(move |event, payload| {
            let _ = tx.send(json!({ "event": event, "payload": payload }));
        }));
    }

    let core_for_shutdown = core.clone();
    let web_state = WebState {
        core,
        dispatcher,
        auth: Arc::new(auth),
        capabilities: cfg.capabilities,
        events_tx,
        ui_dir: cfg.ui_dir,
    };

    // Smoke-construct router before binding so route/param errors surface immediately.
    let _ = build_router(web_state.clone());
    let server_res = tokio::select! {
        res = run_server(web_state, cfg.bind, tls) => res,
        _ = wait_shutdown_signal() => {
            tracing::info!("shutdown signal received; closing active remote desktop helpers");
            Ok(())
        }
    };
    core_for_shutdown
        .remote_desktop
        .close_all(&core_for_shutdown.tunnels)
        .await;
    server_res
}

async fn wait_shutdown_signal() {
    #[cfg(unix)]
    {
        let ctrl_c = tokio::signal::ctrl_c();
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = ctrl_c => {},
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
