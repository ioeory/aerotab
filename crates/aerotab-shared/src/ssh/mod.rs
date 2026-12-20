//! SSH client built on `russh`.
//!
//! Password + public-key auth, single interactive shell channel, and
//! `ProxyJump`-style multi-hop tunneling via `direct-tcpip` channels.
//! Host-key trust is backed by a persistent
//! [`KnownHosts`](known_hosts::KnownHosts) store (TOFU on first contact,
//! strict match thereafter).

#[cfg(feature = "system-agent")]
pub mod agent;
#[cfg(not(feature = "system-agent"))]
pub mod agent {
    use serde::{Deserialize, Serialize};
    use std::io;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum AgentPreference {
        #[default]
        Auto,
        System,
        Pageant,
        None,
    }

    pub(super) async fn connect(
        _preference: AgentPreference,
    ) -> io::Result<Box<dyn super::LocalAgentStream>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "system ssh-agent is unavailable on this platform",
        ))
    }
}
pub mod ephemeral_agent;
pub mod keys;
pub mod known_hosts;
pub mod prompt;
pub mod sftp;
pub mod stats;
pub mod tunnel;
pub mod vault_resolve;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rand::Rng;
use russh::client;
use russh::keys::{key, load_secret_key, PublicKeyBase64};
use russh::{Channel, ChannelId, ChannelMsg, CryptoVec, Disconnect};
use russh_keys::agent::client::AgentClient;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

pub use agent::AgentPreference;
use known_hosts::{KnownHosts, KnownHostsError};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuthMethod {
    Password {
        secret: String,
    },
    PublicKey {
        key_path: PathBuf,
        passphrase: Option<String>,
    },
    Agent,
    /// Load credentials from the encrypted vault at connect time.
    VaultRef {
        entry_id: String,
        /// Optional second vault entry holding a key passphrase.
        #[serde(default)]
        passphrase_entry_id: Option<String>,
    },
    /// Private key material resolved from the vault; lives only in memory and
    /// must never be persisted or synced.
    #[serde(skip)]
    PrivateKeyMemory {
        pem: String,
        passphrase: Option<String>,
    },
}

/// Where forwarded agent channels are bridged to.
#[derive(Clone, Default)]
pub enum AgentSource {
    /// The user's system agent (`SSH_AUTH_SOCK` / OpenSSH named pipe).
    #[default]
    System,
    /// Follow the same saved agent preference used for SSH authentication.
    Configured(AgentPreference),
    /// A per-transfer in-process agent holding only the destination key.
    InMemory(ephemeral_agent::InMemoryAgent),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshProfile {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthMethod,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherit: Vec<String>,
    /// Multi-hop proxy chain. Each entry is a fully-formed SSH profile
    /// describing one bastion. The chain is dialed left-to-right and the
    /// final hop reaches the target described by the outer profile.
    /// Empty = direct dial.
    #[serde(default)]
    pub jump_via: Vec<SshProfile>,
    /// Stable bastion references, resolved from the profile store at connection time.
    /// Mutually exclusive with legacy embedded `jump_via` snapshots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jump_profile_ids: Vec<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_id: Option<uuid::Uuid>,
    #[serde(skip)]
    pub resolved_proxy: Option<std::sync::Arc<crate::proxy_transport::ResolvedProxy>>,
}

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("connect: {0}")]
    Connect(String),
    #[error("authentication failed")]
    Auth,
    #[error("host key mismatch: {0}")]
    HostKeyMismatch(String),
    #[error("io: {0}")]
    Io(String),
    #[error("channel: {0}")]
    Channel(String),
    #[error("agent auth: {0}")]
    Agent(String),
    #[error("not implemented: {0}")]
    NotImplemented(&'static str),
}

impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        SshError::Io(e.to_string())
    }
}

impl From<KnownHostsError> for SshError {
    fn from(e: KnownHostsError) -> Self {
        match e {
            KnownHostsError::Mismatch { host, .. } => SshError::HostKeyMismatch(host),
            other => SshError::Io(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct X11ForwardOptions {
    pub enabled: bool,
    pub display: Option<String>,
}

/// Optional interactive host-key verifier (used on mobile for TOFU / mismatch prompts).
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait HostKeyVerifier: Send + Sync {
    async fn verify_host_key(
        &self,
        host_port: &str,
        offered_key_b64: &str,
        offered_key_type: &str,
        fingerprint_sha256: &str,
    ) -> Result<bool, SshError>;
}

/// Persistent host-key handler.
pub struct TrustingClient {
    host_port: String,
    known_hosts: Option<KnownHosts>,
    host_key_verifier: Option<Arc<dyn HostKeyVerifier>>,
    /// Fallback pin for ephemeral connections (no known_hosts configured):
    /// behaves as the original strict-TOFU did.
    pinned_host_key_b64: Option<String>,
    /// When true, accept inbound X11 channels and bridge to the local display.
    x11_forward: bool,
    #[cfg_attr(not(unix), allow(dead_code))]
    x11_display: Option<String>,
    /// When true, accept OpenSSH agent forwarding channels and bridge them to the local agent.
    agent_forward: bool,
    agent_source: AgentSource,
    agent_channels: HashMap<ChannelId, AgentForwardChannel>,
}

pub(crate) trait LocalAgentStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}

impl<T> LocalAgentStream for T where T: AsyncRead + AsyncWrite + Unpin + Send + 'static {}

struct AgentForwardChannel {
    agent: Box<dyn LocalAgentStream>,
    pending: Vec<u8>,
}

impl TrustingClient {
    pub fn new(
        host_port: String,
        known_hosts: Option<KnownHosts>,
        x11_forward: bool,
        x11_display: Option<String>,
        agent_forward: bool,
        agent_source: AgentSource,
    ) -> Self {
        Self {
            host_port,
            known_hosts,
            host_key_verifier: None,
            pinned_host_key_b64: None,
            x11_forward,
            x11_display,
            agent_forward,
            agent_source,
            agent_channels: HashMap::new(),
        }
    }

    pub fn with_verifier(mut self, verifier: Option<Arc<dyn HostKeyVerifier>>) -> Self {
        self.host_key_verifier = verifier;
        self
    }
}

#[async_trait]
impl client::Handler for TrustingClient {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &key::PublicKey,
    ) -> Result<bool, Self::Error> {
        let b64 = server_public_key.public_key_base64();
        let key_type = server_public_key.name().to_string();
        if let Some(verifier) = &self.host_key_verifier {
            let fp = server_public_key.fingerprint();
            return verifier
                .verify_host_key(&self.host_port, &b64, &key_type, &fp)
                .await
                .map_err(|_| russh::Error::Disconnect);
        }
        if let Some(store) = &self.known_hosts {
            return match store.verify(&self.host_port, &b64, &key_type) {
                Ok(_) => Ok(true),
                Err(KnownHostsError::Mismatch { .. }) => Ok(false),
                Err(_) => Err(russh::Error::Disconnect),
            };
        }
        // Process-local TOFU fallback.
        match &self.pinned_host_key_b64 {
            Some(pinned) => Ok(pinned == &b64),
            None => {
                self.pinned_host_key_b64 = Some(b64);
                Ok(true)
            }
        }
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if !self.x11_forward {
            return Ok(());
        }
        #[cfg(unix)]
        {
            if let Some(path) = resolve_x11_socket_path(self.x11_display.as_deref()) {
                tokio::spawn(async move {
                    match tokio::net::UnixStream::connect(path).await {
                        Ok(mut unix) => {
                            let mut stream = channel.into_stream();
                            let _ = tokio::io::copy_bidirectional(&mut unix, &mut stream).await;
                        }
                        Err(e) => tracing::warn!("x11 local socket: {e}"),
                    }
                });
            }
        }
        #[cfg(not(unix))]
        {
            let _ = channel;
        }
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: ChannelId,
        session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if !self.agent_forward {
            session.close(channel);
            return Ok(());
        }
        match connect_local_agent_stream(&self.agent_source).await {
            Ok(agent) => {
                self.agent_channels.insert(
                    channel,
                    AgentForwardChannel {
                        agent,
                        pending: Vec::new(),
                    },
                );
            }
            Err(e) => {
                tracing::warn!("ssh agent forwarding local agent: {e}");
                session.close(channel);
            }
        }
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(forward) = self.agent_channels.get_mut(&channel) else {
            return Ok(());
        };
        forward.pending.extend_from_slice(data);
        while let Some(packet_len) = pending_agent_packet_len(&forward.pending) {
            if packet_len > MAX_AGENT_PACKET_SIZE {
                tracing::warn!("ssh agent forwarding packet too large: {packet_len}");
                self.agent_channels.remove(&channel);
                session.close(channel);
                return Ok(());
            }
            if forward.pending.len() < packet_len {
                break;
            }
            let packet = pop_agent_packet(&mut forward.pending).expect("length already checked");
            if let Err(e) = forward.agent.write_all(&packet).await {
                tracing::warn!("ssh agent forwarding write: {e}");
                self.agent_channels.remove(&channel);
                session.close(channel);
                return Ok(());
            }
            if let Err(e) = forward.agent.flush().await {
                tracing::warn!("ssh agent forwarding flush: {e}");
                self.agent_channels.remove(&channel);
                session.close(channel);
                return Ok(());
            }
            match read_agent_packet(forward.agent.as_mut()).await {
                Ok(response) => session.data(channel, CryptoVec::from_slice(&response)),
                Err(e) => {
                    tracing::warn!("ssh agent forwarding read: {e}");
                    self.agent_channels.remove(&channel);
                    session.close(channel);
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.agent_channels.remove(&channel);
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.agent_channels.remove(&channel);
        Ok(())
    }
}

#[cfg(unix)]
pub fn resolve_x11_socket_path(display_override: Option<&str>) -> Option<String> {
    let display = display_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| std::env::var("DISPLAY").ok().filter(|s| !s.is_empty()))?;
    let path = parse_x11_unix_socket(&display)?;
    if std::path::Path::new(&path).exists() {
        Some(path)
    } else {
        None
    }
}

#[cfg(not(unix))]
pub fn resolve_x11_socket_path(_display_override: Option<&str>) -> Option<String> {
    None
}

#[cfg(unix)]
fn parse_x11_unix_socket(display: &str) -> Option<String> {
    let trimmed = display.trim();
    let colon_idx = trimmed.find(':')?;
    let num_part = &trimmed[colon_idx + 1..];
    let num: u32 = num_part.split('.').next()?.parse().ok()?;
    Some(format!("/tmp/.X11-unix/X{num}"))
}

/// Returns an error when X11 forwarding is enabled but no local X socket is reachable.
pub fn validate_x11_forward(opts: &X11ForwardOptions) -> Result<(), String> {
    if !opts.enabled {
        return Ok(());
    }
    if resolve_x11_socket_path(opts.display.as_deref()).is_some() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        let wayland = std::env::var("WAYLAND_DISPLAY")
            .ok()
            .filter(|s| !s.is_empty())
            .is_some();
        if wayland {
            return Err(
            "X11 forwarding is enabled but no local X display is available. Install and run XWayland (e.g. xorg-xwayland on Arch) or set x11Display in Settings → SSH.".into(),
        );
        }
        Err(
        "X11 forwarding is enabled but DISPLAY is unset or the X socket is missing. Set x11Display in Settings → SSH or start your X server.".into(),
    )
    }
    #[cfg(not(unix))]
    {
        let _ = opts;
        Err("X11 forwarding is only supported on Unix.".into())
    }
}

#[cfg(unix)]
#[allow(dead_code)]
fn local_x11_socket_path() -> Option<String> {
    resolve_x11_socket_path(None)
}

const MAX_AGENT_PACKET_SIZE: usize = 256 * 1024;

fn pending_agent_packet_len(pending: &[u8]) -> Option<usize> {
    if pending.len() < 4 {
        return None;
    }
    let body_len = u32::from_be_bytes([pending[0], pending[1], pending[2], pending[3]]) as usize;
    body_len.checked_add(4)
}

fn pop_agent_packet(pending: &mut Vec<u8>) -> Option<Vec<u8>> {
    let packet_len = pending_agent_packet_len(pending)?;
    if pending.len() < packet_len {
        return None;
    }
    Some(pending.drain(..packet_len).collect())
}

async fn read_agent_packet(agent: &mut dyn LocalAgentStream) -> std::io::Result<Vec<u8>> {
    let mut header = [0_u8; 4];
    agent.read_exact(&mut header).await?;
    let body_len = u32::from_be_bytes(header) as usize;
    let packet_len = body_len.checked_add(4).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "agent packet overflow")
    })?;
    if packet_len > MAX_AGENT_PACKET_SIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "agent packet too large",
        ));
    }
    let mut packet = Vec::with_capacity(packet_len);
    packet.extend_from_slice(&header);
    packet.resize(packet_len, 0);
    agent.read_exact(&mut packet[4..]).await?;
    Ok(packet)
}

async fn connect_local_agent_stream(
    source: &AgentSource,
) -> std::io::Result<Box<dyn LocalAgentStream>> {
    if let AgentSource::InMemory(agent) = source {
        let stream = agent
            .connect()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::BrokenPipe, e.to_string()))?;
        return Ok(Box::new(stream));
    }

    let preference = match source {
        AgentSource::Configured(preference) => *preference,
        AgentSource::System => AgentPreference::System,
        AgentSource::InMemory(_) => unreachable!("handled above"),
    };
    agent::connect(preference).await
}

fn random_x11_cookie() -> String {
    let mut rng = rand::thread_rng();
    (0..16)
        .map(|_| format!("{:02x}", rng.gen::<u8>()))
        .collect()
}

/// Operations the writer side can send into the forwarder task.
enum ShellOp {
    Data(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
}

/// A live SSH shell. Mirrors the shape of [`crate::terminal::PtyChannel`].
#[allow(dead_code)]
pub struct SshShell {
    ops_tx: mpsc::Sender<ShellOp>,
    output_rx: Option<mpsc::Receiver<Vec<u8>>>,
    /// Held only so the connection isn't dropped while the shell lives.
    _handle: client::Handle<TrustingClient>,
}

impl SshShell {
    pub fn take_output(&mut self) -> Option<mpsc::Receiver<Vec<u8>>> {
        self.output_rx.take()
    }

    pub async fn write(&self, data: &[u8]) -> Result<(), SshError> {
        self.ops_tx
            .send(ShellOp::Data(data.to_vec()))
            .await
            .map_err(|_| SshError::Channel("forwarder closed".into()))
    }

    pub async fn resize(&self, cols: u32, rows: u32) -> Result<(), SshError> {
        self.ops_tx
            .send(ShellOp::Resize { cols, rows })
            .await
            .map_err(|_| SshError::Channel("forwarder closed".into()))
    }

    pub async fn close(self) -> Result<(), SshError> {
        let _ = self.ops_tx.send(ShellOp::Close).await;
        self._handle
            .disconnect(Disconnect::ByApplication, "bye", "en")
            .await
            .map_err(SshError::from)
    }

    /// Run inspection on an isolated exec channel without closing the live connection.
    pub async fn inspect(
        &self,
        checks: &[stats::InspectionCheck],
        command: &str,
    ) -> Result<Vec<stats::InspectionResult>, SshError> {
        stats::inspect_on_handle(&self._handle, checks, command).await
    }

    /// Opens SFTP on the same SSH connection as this shell (no second `connect_authenticated`).
    pub async fn open_sftp(
        &self,
        options: crate::ssh::sftp::SftpOpenOptions,
    ) -> Result<crate::ssh::sftp::Sftp, SshError> {
        crate::ssh::sftp::open_subsystem_on_handle(&self._handle, options).await
    }

    pub async fn exec_sftp_command(&self, command: &str) -> Result<(), SshError> {
        crate::ssh::sftp::exec_on_handle(&self._handle, command).await
    }
}

/// Connects to `profile.host:port`, authenticates, and opens an interactive
/// shell channel with the given PTY size.
pub async fn connect_shell(
    profile: &SshProfile,
    cols: u32,
    rows: u32,
) -> Result<SshShell, SshError> {
    connect_shell_with_known_hosts(
        profile,
        cols,
        rows,
        None,
        None,
        SshTransportSettings::default(),
    )
    .await
}

/// TCP/SSH timing applied to every new SSH dial (terminal, SFTP, tunnels).
#[derive(Debug, Clone)]
pub struct SshTransportSettings {
    /// Local agent used for authentication and external-agent forwarding.
    pub agent: AgentPreference,
    /// Client keepalive interval when no data is received from the server.
    pub keepalive_interval: Duration,
    /// Close after this many unanswered keepalives.
    pub keepalive_max: usize,
    /// Drop the connection after this long with no inbound traffic at all.
    pub inactivity_timeout: Duration,
}

impl Default for SshTransportSettings {
    fn default() -> Self {
        Self {
            agent: AgentPreference::default(),
            // Tolerant defaults for high-latency / NAT links.
            keepalive_interval: Duration::from_secs(45),
            keepalive_max: 10,
            inactivity_timeout: Duration::from_secs(60 * 60 * 4),
        }
    }
}

pub fn ssh_config(transport: &SshTransportSettings) -> Arc<client::Config> {
    Arc::new(client::Config {
        inactivity_timeout: Some(transport.inactivity_timeout),
        keepalive_interval: Some(transport.keepalive_interval),
        keepalive_max: transport.keepalive_max,
        window_size: 8 * 1024 * 1024,
        ..Default::default()
    })
}

async fn authenticate_custom<H>(
    handle: &mut client::Handle<H>,
    profile: &SshProfile,
    agent_preference: AgentPreference,
) -> Result<(), SshError>
where
    H: client::Handler,
    H::Error: From<russh::Error>,
{
    let authed = match &profile.auth {
        AuthMethod::Password { secret } => handle
            .authenticate_password(&profile.user, secret)
            .await
            .map_err(SshError::from)?,
        AuthMethod::PublicKey {
            key_path,
            passphrase,
        } => {
            authenticate_public_key_with_fallback(
                handle,
                profile,
                key_path,
                passphrase.as_deref(),
                agent_preference,
            )
            .await?
        }
        AuthMethod::Agent => {
            match authenticate_agent_generic(handle, profile, agent_preference).await {
                Ok(authed) => authed,
                Err(SshError::Agent(e))
                    if matches!(
                        agent_preference,
                        AgentPreference::Auto | AgentPreference::System
                    ) =>
                {
                    tracing::debug!("ssh agent unavailable ({e}); trying default private keys");
                    authenticate_default_public_keys(handle, &profile.user).await?
                }
                Err(e) => return Err(e),
            }
        }
        AuthMethod::PrivateKeyMemory { pem, passphrase } => {
            let loaded = Some(
                russh::keys::decode_secret_key(pem, passphrase.as_deref())
                    .map_err(|e| e.to_string()),
            );
            authenticate_loaded_key_with_fallback(
                handle,
                profile,
                loaded,
                "vault key",
                agent_preference,
            )
            .await?
        }
        AuthMethod::VaultRef { .. } => {
            return Err(SshError::Connect(
                "vault auth was not resolved before connect".into(),
            ));
        }
    };
    if !authed {
        Err(SshError::Auth)
    } else {
        Ok(())
    }
}

async fn authenticate_public_key_with_fallback<H>(
    handle: &mut client::Handle<H>,
    profile: &SshProfile,
    key_path: &std::path::Path,
    passphrase: Option<&str>,
    agent_preference: AgentPreference,
) -> Result<bool, SshError>
where
    H: client::Handler,
    H::Error: From<russh::Error>,
{
    let loaded = if key_path.is_file() {
        Some(load_secret_key(key_path, passphrase).map_err(|e| e.to_string()))
    } else {
        tracing::debug!(
            "configured key missing: {}; trying default keys and ssh-agent",
            key_path.display()
        );
        None
    };
    let label = key_path.display().to_string();
    authenticate_loaded_key_with_fallback(handle, profile, loaded, &label, agent_preference).await
}

async fn authenticate_loaded_key_with_fallback<H>(
    handle: &mut client::Handle<H>,
    profile: &SshProfile,
    loaded: Option<Result<key::KeyPair, String>>,
    label: &str,
    agent_preference: AgentPreference,
) -> Result<bool, SshError>
where
    H: client::Handler,
    H::Error: From<russh::Error>,
{
    match loaded {
        Some(Ok(key)) => {
            match handle
                .authenticate_publickey(&profile.user, Arc::new(key))
                .await
                .map_err(SshError::from)
            {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(e) => {
                    tracing::debug!("configured key {label} failed: {e}; trying fallbacks");
                }
            }
        }
        Some(Err(e)) => {
            tracing::debug!("load configured key {label}: {e}; trying fallbacks");
        }
        None => {}
    }

    match authenticate_default_public_keys(handle, &profile.user).await {
        Ok(true) => return Ok(true),
        Ok(false) => {}
        Err(SshError::Agent(e)) => {
            tracing::debug!("default keys failed: {e}; trying ssh-agent");
        }
        Err(e) => return Err(e),
    }

    authenticate_agent_generic(handle, profile, agent_preference).await
}

async fn authenticate_default_public_keys<H>(
    handle: &mut client::Handle<H>,
    user: &str,
) -> Result<bool, SshError>
where
    H: client::Handler,
    H::Error: From<russh::Error>,
{
    let mut last_err: Option<String> = None;
    for key_path in keys::default_ssh_key_candidates() {
        if !key_path.is_file() {
            continue;
        }
        let key = match load_secret_key(&key_path, None) {
            Ok(k) => k,
            Err(e) => {
                last_err = Some(format!("load {}: {e}", key_path.display()));
                continue;
            }
        };
        match handle
            .authenticate_publickey(user, Arc::new(key))
            .await
            .map_err(SshError::from)
        {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    Err(SshError::Agent(last_err.unwrap_or_else(|| {
        "connect openssh agent failed and no default ~/.ssh private keys worked".into()
    })))
}

// Keep the Signer transport concrete: passing Box<dyn LocalAgentStream> directly
// through russh's generic async authentication leaks its object lifetime into
// callers' Send obligations.
struct AuthAgentStream(Box<dyn LocalAgentStream>);

impl AsyncRead for AuthAgentStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.get_mut().0).poll_read(cx, buf)
    }
}

impl AsyncWrite for AuthAgentStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut *self.get_mut().0).poll_write(cx, buf)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.get_mut().0).poll_flush(cx)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.get_mut().0).poll_shutdown(cx)
    }
}

async fn authenticate_agent_generic<H>(
    handle: &mut client::Handle<H>,
    profile: &SshProfile,
    preference: AgentPreference,
) -> Result<bool, SshError>
where
    H: client::Handler,
    H::Error: From<russh::Error>,
{
    let stream = agent::connect(preference)
        .await
        .map_err(|e| SshError::Agent(e.to_string()))?;
    let agent = AgentClient::connect(AuthAgentStream(stream));
    authenticate_agent_client_generic(handle, &profile.user, agent).await
}

async fn authenticate_agent_client_generic<H, R>(
    handle: &mut client::Handle<H>,
    user: &str,
    mut agent: AgentClient<R>,
) -> Result<bool, SshError>
where
    H: client::Handler,
    H::Error: From<russh::Error>,
    R: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| SshError::Agent(format!("list identities: {e}")))?;
    if identities.is_empty() {
        return Err(SshError::Agent("agent has no identities".into()));
    }

    let mut last_error = None;
    for identity in identities {
        let (next_agent, result) = handle
            .authenticate_future(user.to_string(), identity, agent)
            .await;
        agent = next_agent;
        match result {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) => last_error = Some(e.to_string()),
        }
    }

    if let Some(error) = last_error {
        Err(SshError::Agent(format!("signing failed: {error}")))
    } else {
        Ok(false)
    }
}

/// Dials and authenticates against `profile`, walking `jump_via` left-to-right
/// and tunnelling each subsequent hop through a `direct-tcpip` channel on the
/// previous hop. Returns the final authenticated session handle.
///
/// `known_hosts` is consulted for every hop (each hop's `host:port` is keyed
/// independently).
/// Dials and authenticates against `profile`, walking `jump_via` left-to-right.
/// `make_handler` is invoked per hop; `is_final` is true on the last hop.
pub async fn connect_authenticated_custom<H>(
    profile: &SshProfile,
    _known_hosts: Option<KnownHosts>,
    transport: SshTransportSettings,
    mut make_handler: impl FnMut(&SshProfile, bool) -> H,
) -> Result<client::Handle<H>, SshError>
where
    H: client::Handler + Send + 'static,
    H::Error: From<russh::Error> + Send + std::fmt::Debug + std::fmt::Display,
{
    let mut chain: Vec<&SshProfile> = profile.jump_via.iter().collect();
    chain.push(profile);
    let final_idx = chain.len().saturating_sub(1);

    let mut prev_handle: Option<client::Handle<H>> = None;
    for (idx, hop) in chain.into_iter().enumerate() {
        if hop.proxy_id.is_some() && hop.resolved_proxy.is_none() {
            return Err(SshError::Connect(
                "proxy required by profile is not available on this device (fail-closed)".into(),
            ));
        }
        let is_final = idx == final_idx;
        let handler = make_handler(hop, is_final);
        let cfg = ssh_config(&transport);
        let mut handle = match prev_handle.take() {
            None => {
                if let Some(proxy) = &hop.resolved_proxy {
                    let stream = crate::proxy_transport::dial_proxy(
                        &proxy.resource,
                        &hop.host,
                        hop.port,
                        proxy.vault.as_deref(),
                    )
                    .await?;
                    client::connect_stream(cfg, stream, handler)
                        .await
                        .map_err(|e| SshError::Connect(e.to_string()))?
                } else {
                    client::connect(cfg, (hop.host.as_str(), hop.port), handler)
                        .await
                        .map_err(|e| SshError::Connect(e.to_string()))?
                }
            }
            Some(prev) => {
                if hop.resolved_proxy.is_some() {
                    return Err(SshError::Connect(
                        "external proxy must be on the first SSH hop".into(),
                    ));
                }
                let channel = prev
                    .channel_open_direct_tcpip(&hop.host, hop.port as u32, "127.0.0.1", 0)
                    .await
                    .map_err(|e| SshError::Channel(format!("jump tcpip: {e}")))?;
                let stream = channel.into_stream();
                client::connect_stream(cfg, stream, handler)
                    .await
                    .map_err(|e| SshError::Connect(format!("jump connect: {e}")))?
            }
        };
        authenticate_custom(&mut handle, hop, transport.agent).await?;
        prev_handle = Some(handle);
    }

    prev_handle.ok_or_else(|| SshError::Connect("empty connection chain".into()))
}

pub async fn connect_authenticated(
    profile: &SshProfile,
    known_hosts: Option<KnownHosts>,
    transport: SshTransportSettings,
) -> Result<client::Handle<TrustingClient>, SshError> {
    connect_authenticated_with_verifier(profile, known_hosts, None, transport).await
}

pub async fn connect_authenticated_with_verifier(
    profile: &SshProfile,
    known_hosts: Option<KnownHosts>,
    verifier: Option<Arc<dyn HostKeyVerifier>>,
    transport: SshTransportSettings,
) -> Result<client::Handle<TrustingClient>, SshError> {
    let kh = known_hosts.clone();
    connect_authenticated_custom(profile, known_hosts, transport, move |hop, _| {
        TrustingClient::new(
            format!("{}:{}", hop.host, hop.port),
            kh.clone(),
            false,
            None,
            false,
            AgentSource::System,
        )
        .with_verifier(verifier.clone())
    })
    .await
}

/// Connect with agent forwarding accepted on the final hop; forwarded agent
/// channels are bridged to `agent_source`.
pub async fn connect_authenticated_with_agent_forwarding(
    profile: &SshProfile,
    known_hosts: Option<KnownHosts>,
    transport: SshTransportSettings,
    agent_source: AgentSource,
) -> Result<client::Handle<TrustingClient>, SshError> {
    // Existing callers use System to request the user's external agent. Route
    // those through the saved preference, while preserving per-transfer keys.
    let agent_source = match agent_source {
        AgentSource::System => AgentSource::Configured(transport.agent),
        source => source,
    };
    let kh = known_hosts.clone();
    connect_authenticated_custom(profile, known_hosts, transport, move |hop, is_final| {
        TrustingClient::new(
            format!("{}:{}", hop.host, hop.port),
            kh.clone(),
            false,
            None,
            is_final,
            if is_final {
                agent_source.clone()
            } else {
                AgentSource::System
            },
        )
    })
    .await
}

/// Same as [`connect_shell`] but with a persistent host-key store.
pub async fn connect_shell_with_known_hosts(
    profile: &SshProfile,
    cols: u32,
    rows: u32,
    known_hosts: Option<KnownHosts>,
    x11: Option<X11ForwardOptions>,
    transport: SshTransportSettings,
) -> Result<SshShell, SshError> {
    connect_shell_with_verifier(profile, cols, rows, known_hosts, None, x11, transport).await
}

/// Same as [`connect_shell_with_known_hosts`] with an optional custom [`HostKeyVerifier`].
pub async fn connect_shell_with_verifier(
    profile: &SshProfile,
    cols: u32,
    rows: u32,
    known_hosts: Option<KnownHosts>,
    verifier: Option<Arc<dyn HostKeyVerifier>>,
    x11: Option<X11ForwardOptions>,
    transport: SshTransportSettings,
) -> Result<SshShell, SshError> {
    connect_shell_with_prompt(
        profile,
        cols,
        rows,
        known_hosts,
        verifier,
        x11,
        transport,
        None,
        None,
    )
    .await
}

/// Connect an interactive SSH shell with optional non-invasive terminal prompt provisioning.
#[allow(clippy::too_many_arguments)]
pub async fn connect_shell_with_prompt(
    profile: &SshProfile,
    cols: u32,
    rows: u32,
    known_hosts: Option<KnownHosts>,
    verifier: Option<Arc<dyn HostKeyVerifier>>,
    x11: Option<X11ForwardOptions>,
    transport: SshTransportSettings,
    prompt_config: Option<&prompt::TerminalPromptConfig>,
    prompt_cache_dir: Option<&std::path::Path>,
) -> Result<SshShell, SshError> {
    let x11_enabled = x11.as_ref().is_some_and(|o| o.enabled);
    let x11_display = x11
        .as_ref()
        .and_then(|o| if o.enabled { o.display.clone() } else { None });
    let kh = known_hosts.clone();
    let handle =
        connect_authenticated_custom(profile, known_hosts, transport, move |hop, is_final| {
            TrustingClient::new(
                format!("{}:{}", hop.host, hop.port),
                kh.clone(),
                is_final && x11_enabled,
                if is_final { x11_display.clone() } else { None },
                false,
                AgentSource::System,
            )
            .with_verifier(verifier.clone())
        })
        .await?;

    let prompt_cmd = match prompt_config {
        Some(cfg) if cfg.kind != prompt::TerminalPromptKind::None => {
            prompt::prepare_remote_prompt(&handle, cfg, prompt_cache_dir).await
        }
        _ => None,
    };

    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| SshError::Channel(e.to_string()))?;
    channel
        .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
        .await
        .map_err(|e| SshError::Channel(e.to_string()))?;
    if x11_enabled {
        let cookie = random_x11_cookie();
        channel
            .request_x11(true, false, "MIT-MAGIC-COOKIE-1", &cookie, 0)
            .await
            .map_err(|e| SshError::Channel(format!("x11 forward: {e}")))?;
    }
    if let Some(cmd) = prompt_cmd {
        if let Err(err) = channel.exec(true, cmd.as_bytes()).await {
            tracing::warn!(error = %err, "managed prompt exec failed; falling back to default shell");
            channel
                .request_shell(true)
                .await
                .map_err(|e| SshError::Channel(e.to_string()))?;
        }
    } else {
        channel
            .request_shell(true)
            .await
            .map_err(|e| SshError::Channel(e.to_string()))?;
    }

    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>(64);
    let (ops_tx, mut ops_rx) = mpsc::channel::<ShellOp>(64);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                op = ops_rx.recv() => match op {
                    Some(ShellOp::Data(d)) => {
                        if channel.data(&d[..]).await.is_err() { break; }
                    }
                    Some(ShellOp::Resize { cols, rows }) => {
                        let _ = channel.window_change(cols, rows, 0, 0).await;
                    }
                    Some(ShellOp::Close) | None => {
                        let _ = channel.eof().await;
                        break;
                    }
                },
                msg = channel.wait() => match msg {
                    Some(ChannelMsg::Data { ref data })
                        | Some(ChannelMsg::ExtendedData { ref data, ext: _ })
                        if out_tx.send(data.to_vec()).await.is_err() => break,
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                    _ => {}
                }
            }
        }
    });

    Ok(SshShell {
        ops_tx,
        output_rx: Some(out_rx),
        _handle: handle,
    })
}

pub async fn init() -> Result<(), SshError> {
    tracing::debug!("ssh::init");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_packet_parser_extracts_complete_packets_and_keeps_remainder() {
        let mut pending = Vec::new();
        pending.extend_from_slice(&[0, 0, 0, 2, 11, 22, 0, 0, 0, 3, 33]);

        let packet = pop_agent_packet(&mut pending).expect("first packet should be complete");

        assert_eq!(packet, vec![0, 0, 0, 2, 11, 22]);
        assert_eq!(pending, vec![0, 0, 0, 3, 33]);
        assert!(pop_agent_packet(&mut pending).is_none());
    }

    #[tokio::test]
    async fn agent_auth_connects_before_auth() {
        // Use a port no SSH server is listening on so we never actually dial.
        // jump_via is empty, so the function will proceed to the connect step
        // and we expect a Connect error rather than an agent error (since
        // the auth method check happens after connecting).
        let p = SshProfile {
            host: "127.0.0.1".into(),
            port: 1, // reserved, will fail connect
            user: "x".into(),
            auth: AuthMethod::Agent,
            jump_via: vec![],
            jump_profile_ids: vec![],
            proxy_id: None,
            resolved_proxy: None,
            inherit: vec![],
        };
        let err = match connect_shell(&p, 80, 24).await {
            Ok(_) => panic!("unexpected ok"),
            Err(e) => e,
        };
        assert!(matches!(err, SshError::Connect(_)), "got {err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn parse_x11_unix_socket_local_display() {
        assert_eq!(
            super::parse_x11_unix_socket(":0").as_deref(),
            Some("/tmp/.X11-unix/X0")
        );
        assert_eq!(
            super::parse_x11_unix_socket(":1.0").as_deref(),
            Some("/tmp/.X11-unix/X1")
        );
        assert!(super::parse_x11_unix_socket("").is_none());
    }

    #[test]
    fn validate_x11_forward_skips_when_disabled() {
        let opts = X11ForwardOptions::default();
        assert!(super::validate_x11_forward(&opts).is_ok());
    }
}
