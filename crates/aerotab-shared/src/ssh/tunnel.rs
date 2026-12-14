//! SSH port forwarding (`-L` / `-R` / `-D`) on top of the shared russh client.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use async_trait::async_trait;
use russh::client;
use russh::keys::key;
use russh::{Channel, Disconnect};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::known_hosts::KnownHosts;
use super::{
    connect_authenticated_custom, AgentSource, HostKeyVerifier, SshError, SshProfile,
    SshTransportSettings, TrustingClient,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TunnelKind {
    Local,
    Remote,
    Dynamic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelOpenRequest {
    pub profile: SshProfile,
    pub kind: TunnelKind,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelMeta {
    pub id: Uuid,
    pub kind: TunnelKind,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub ssh_host: String,
    pub ssh_user: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct RunningTunnel {
    meta: TunnelMeta,
    shutdown_tx: watch::Sender<()>,
    #[allow(dead_code)]
    task: JoinHandle<()>,
}

pub struct TunnelManager {
    tunnels: Mutex<HashMap<Uuid, RunningTunnel>>,
}

impl Default for TunnelManager {
    fn default() -> Self {
        Self {
            tunnels: Mutex::new(HashMap::new()),
        }
    }
}

impl TunnelManager {
    pub async fn open(
        &self,
        req: TunnelOpenRequest,
        known_hosts: Option<KnownHosts>,
    ) -> Result<TunnelMeta, SshError> {
        self.open_with_verifier(req, known_hosts, None).await
    }

    pub async fn open_with_verifier(
        &self,
        req: TunnelOpenRequest,
        known_hosts: Option<KnownHosts>,
        verifier: Option<Arc<dyn HostKeyVerifier>>,
    ) -> Result<TunnelMeta, SshError> {
        self.open_with_transport(req, known_hosts, verifier, SshTransportSettings::default())
            .await
    }

    pub async fn open_with_transport(
        &self,
        req: TunnelOpenRequest,
        known_hosts: Option<KnownHosts>,
        verifier: Option<Arc<dyn HostKeyVerifier>>,
        transport: SshTransportSettings,
    ) -> Result<TunnelMeta, SshError> {
        let id = Uuid::new_v4();
        let (shutdown_tx, shutdown_rx) = watch::channel(());

        let ssh_host = req.profile.host.clone();
        let ssh_user = req.profile.user.clone();

        let mut meta = TunnelMeta {
            id,
            kind: req.kind,
            bind_host: req.bind_host.clone(),
            bind_port: req.bind_port,
            target_host: req.target_host.clone(),
            target_port: req.target_port,
            ssh_host,
            ssh_user,
            status: "running".into(),
            error: None,
        };

        let task = match req.kind {
            TunnelKind::Local => spawn_local_tunnel(
                req,
                known_hosts,
                verifier,
                transport.clone(),
                &mut meta,
                shutdown_rx,
            )
            .await
            .map_err(|e| SshError::Io(e.to_string()))?,
            TunnelKind::Remote => spawn_remote_tunnel(
                req,
                known_hosts,
                verifier,
                transport,
                &mut meta,
                shutdown_rx,
            )
            .await
            .map_err(|e| SshError::Io(e.to_string()))?,
            TunnelKind::Dynamic => spawn_dynamic_tunnel(
                req,
                known_hosts,
                verifier,
                transport,
                &mut meta,
                shutdown_rx,
            )
            .await
            .map_err(|e| SshError::Io(e.to_string()))?,
        };

        let running = RunningTunnel {
            meta: meta.clone(),
            shutdown_tx,
            task,
        };
        self.tunnels.lock().await.insert(id, running);
        Ok(meta)
    }

    pub async fn close_all(&self) {
        let ids: Vec<Uuid> = self.tunnels.lock().await.keys().copied().collect();
        for id in ids {
            self.close(id).await;
        }
    }

    pub async fn close(&self, id: Uuid) -> bool {
        let tunnel = self.tunnels.lock().await.remove(&id);
        if let Some(mut t) = tunnel {
            let _ = t.shutdown_tx.send(());
            // Let remote forwards cancel their server-side listener and disconnect.
            // Aborting immediately would skip cancel_tcpip_forward entirely.
            if tokio::time::timeout(std::time::Duration::from_secs(3), &mut t.task)
                .await
                .is_err()
            {
                t.task.abort();
                let _ = t.task.await;
            }
            true
        } else {
            false
        }
    }

    pub async fn list(&self) -> Vec<TunnelMeta> {
        self.tunnels
            .lock()
            .await
            .values()
            .map(|t| {
                let mut meta = t.meta.clone();
                if t.task.is_finished() {
                    meta.status = "stopped".into();
                }
                meta
            })
            .collect()
    }
}

/// Handler used for `-R` on the final SSH hop: bridges server-initiated forwards to a local socket.
struct ForwardingClient {
    trusting: TrustingClient,
    local_target: Option<(String, u16)>,
}

#[async_trait]
impl client::Handler for ForwardingClient {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &key::PublicKey,
    ) -> Result<bool, Self::Error> {
        self.trusting.check_server_key(server_public_key).await
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        originator_address: &str,
        originator_port: u32,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some((host, port)) = self.local_target.clone() else {
            tracing::debug!(
                "ignore remote forward on jump hop ({connected_address}:{connected_port} from {originator_address}:{originator_port})"
            );
            return Ok(());
        };
        match TcpStream::connect((host.as_str(), port)).await {
            Ok(tcp) => {
                tokio::spawn(async move {
                    bridge_tcp_channel(tcp, channel).await;
                });
            }
            Err(e) => {
                tracing::warn!("tunnel local target {host}:{port}: {e}");
            }
        }
        Ok(())
    }
}

async fn bridge_tcp_channel(mut tcp: TcpStream, channel: Channel<client::Msg>) {
    let mut stream = channel.into_stream();
    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
}

async fn bridge_direct<H>(
    handle: Arc<Mutex<client::Handle<H>>>,
    remote_host: String,
    remote_port: u16,
    tcp: TcpStream,
) where
    H: client::Handler + Send + 'static,
    H::Error: From<russh::Error> + Send + std::fmt::Debug + std::fmt::Display,
{
    let channel = {
        let h = handle.lock().await;
        h.channel_open_direct_tcpip(&remote_host, remote_port as u32, "127.0.0.1", 0)
            .await
    };
    match channel {
        Ok(ch) => bridge_tcp_channel(tcp, ch).await,
        Err(e) => tracing::warn!("tunnel direct-tcpip {remote_host}:{remote_port}: {e}"),
    }
}

fn parse_bind_addr(host: &str, port: u16) -> Result<SocketAddr, SshError> {
    let host = if host.is_empty() || host == "*" {
        "127.0.0.1"
    } else {
        host
    };
    host.parse::<std::net::IpAddr>()
        .map(|ip| SocketAddr::new(ip, port))
        .map_err(|e| SshError::Connect(format!("bind address: {e}")))
}

async fn spawn_local_tunnel(
    req: TunnelOpenRequest,
    known_hosts: Option<KnownHosts>,
    verifier: Option<Arc<dyn HostKeyVerifier>>,
    transport: SshTransportSettings,
    meta: &mut TunnelMeta,
    mut shutdown: watch::Receiver<()>,
) -> Result<JoinHandle<()>, SshError> {
    let bind = parse_bind_addr(&req.bind_host, req.bind_port)?;
    let remote_host = req.target_host.clone();
    let remote_port = req.target_port;
    let profile = req.profile;

    let kh = known_hosts.clone();
    let handle = connect_authenticated_custom(&profile, known_hosts, transport, move |hop, _| {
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
    .map_err(|e| SshError::Io(e.to_string()))?;
    let handle = Arc::new(Mutex::new(handle));
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|e| SshError::Connect(format!("tunnel local bind: {e}")))?;
    meta.bind_host = bind.ip().to_string();
    meta.bind_port = listener
        .local_addr()
        .map_err(|e| SshError::Io(e.to_string()))?
        .port();

    Ok(tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        let mut health_tick = tokio::time::interval(std::time::Duration::from_secs(2));
        health_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = health_tick.tick() => {
                    if handle.lock().await.is_closed() {
                        tracing::warn!(host = %remote_host, port = remote_port, "SSH tunnel underlying session closed; stopping listener");
                        break;
                    }
                }
                _ = connections.join_next(), if !connections.is_empty() => {},
                accept = listener.accept(), if connections.len() < 256 => {
                    let Ok((tcp, _)) = accept else { continue };
                    let h = handle.clone();
                    let rh = remote_host.clone();
                    connections.spawn(async move {
                        bridge_direct(h, rh, remote_port, tcp).await;
                    });
                }
            }
        }
        connections.abort_all();
        while connections.join_next().await.is_some() {}
        let h = handle.lock().await;
        let _ = h
            .disconnect(Disconnect::ByApplication, "tunnel closed", "en")
            .await;
    }))
}

async fn spawn_remote_tunnel(
    req: TunnelOpenRequest,
    known_hosts: Option<KnownHosts>,
    verifier: Option<Arc<dyn HostKeyVerifier>>,
    transport: SshTransportSettings,
    meta: &mut TunnelMeta,
    mut shutdown: watch::Receiver<()>,
) -> Result<JoinHandle<()>, SshError> {
    let remote_bind_host = if req.bind_host.is_empty() {
        "127.0.0.1".to_string()
    } else {
        req.bind_host.clone()
    };
    let remote_bind_port = req.bind_port;
    let local_host = if req.target_host.is_empty() {
        "127.0.0.1".to_string()
    } else {
        req.target_host.clone()
    };
    let local_port = req.target_port;
    let profile = req.profile;
    let kh = known_hosts.clone();

    let mut handle =
        connect_authenticated_custom(&profile, known_hosts, transport, |hop, is_final| {
            let trusting = TrustingClient::new(
                format!("{}:{}", hop.host, hop.port),
                kh.clone(),
                false,
                None,
                false,
                AgentSource::System,
            )
            .with_verifier(verifier.clone());
            ForwardingClient {
                trusting,
                local_target: if is_final {
                    Some((local_host.clone(), local_port))
                } else {
                    None
                },
            }
        })
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;

    let bound_port = handle
        .tcpip_forward(&remote_bind_host, remote_bind_port as u32)
        .await
        .map_err(|e| SshError::Channel(format!("tcpip_forward: {e}")))?;
    if remote_bind_port == 0 {
        meta.bind_port = bound_port as u16;
    }

    let cancel_addr = remote_bind_host.clone();
    Ok(tokio::spawn(async move {
        let _ = shutdown.changed().await;
        let _ = handle.cancel_tcpip_forward(&cancel_addr, bound_port).await;
        let _ = handle
            .disconnect(Disconnect::ByApplication, "tunnel closed", "en")
            .await;
    }))
}

async fn spawn_dynamic_tunnel(
    req: TunnelOpenRequest,
    known_hosts: Option<KnownHosts>,
    verifier: Option<Arc<dyn HostKeyVerifier>>,
    transport: SshTransportSettings,
    meta: &mut TunnelMeta,
    mut shutdown: watch::Receiver<()>,
) -> Result<JoinHandle<()>, SshError> {
    let bind = parse_bind_addr(&req.bind_host, req.bind_port)?;
    let profile = req.profile;

    let kh = known_hosts.clone();
    let handle = connect_authenticated_custom(&profile, known_hosts, transport, move |hop, _| {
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
    .map_err(|e| SshError::Io(e.to_string()))?;
    let handle = Arc::new(Mutex::new(handle));
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|e| SshError::Connect(format!("tunnel dynamic bind: {e}")))?;
    meta.bind_host = bind.ip().to_string();
    meta.bind_port = listener
        .local_addr()
        .map_err(|e| SshError::Io(e.to_string()))?
        .port();

    Ok(tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = connections.join_next(), if !connections.is_empty() => {},
                accept = listener.accept(), if connections.len() < 256 => {
                    let Ok((tcp, _)) = accept else { continue };
                    let h = handle.clone();
                    connections.spawn(async move {
                        if let Err(e) = socks5_relay(h, tcp).await {
                            tracing::debug!("socks5: {e}");
                        }
                    });
                }
            }
        }
        connections.abort_all();
        while connections.join_next().await.is_some() {}
        let h = handle.lock().await;
        let _ = h
            .disconnect(Disconnect::ByApplication, "tunnel closed", "en")
            .await;
    }))
}

async fn socks5_relay<H>(
    handle: Arc<Mutex<client::Handle<H>>>,
    mut client: TcpStream,
) -> Result<(), SshError>
where
    H: client::Handler + Send + 'static,
    H::Error: From<russh::Error> + Send + std::fmt::Debug + std::fmt::Display,
{
    let (host, port) = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        read_socks_connect(&mut client),
    )
    .await
    .map_err(|_| SshError::Channel("socks handshake timeout".into()))??;
    let channel = handle
        .lock()
        .await
        .channel_open_direct_tcpip(&host, port as u32, "127.0.0.1", 0)
        .await;
    let channel = match channel {
        Ok(channel) => channel,
        Err(_) => {
            client
                .write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .map_err(|e| SshError::Io(e.to_string()))?;
            return Err(SshError::Channel("socks target connection failed".into()));
        }
    };
    client
        .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
    bridge_tcp_channel(client, channel).await;
    Ok(())
}

async fn read_socks_connect(client: &mut TcpStream) -> Result<(String, u16), SshError> {
    let mut greeting = [0; 2];
    client
        .read_exact(&mut greeting)
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
    if greeting[0] != 5 || greeting[1] == 0 {
        return Err(SshError::Channel("invalid socks greeting".into()));
    }
    let mut methods = vec![0; greeting[1] as usize];
    client
        .read_exact(&mut methods)
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
    if !methods.contains(&0) {
        client
            .write_all(&[5, 255])
            .await
            .map_err(|e| SshError::Io(e.to_string()))?;
        return Err(SshError::Channel(
            "socks no supported authentication".into(),
        ));
    }
    client
        .write_all(&[5, 0])
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
    let mut header = [0; 4];
    client
        .read_exact(&mut header)
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
    if header[..3] != [5, 1, 0] {
        return Err(SshError::Channel("socks CONNECT required".into()));
    }
    let (len, mut address) = match header[3] {
        1 => (6, Vec::new()),
        4 => (18, Vec::new()),
        3 => {
            let len = client
                .read_u8()
                .await
                .map_err(|e| SshError::Io(e.to_string()))?;
            if len == 0 {
                return Err(SshError::Channel("empty socks domain".into()));
            }
            (len as usize + 2, vec![len])
        }
        _ => return Err(SshError::Channel("unsupported socks address".into())),
    };
    let start = address.len();
    address.resize(start + len, 0);
    client
        .read_exact(&mut address[start..])
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
    let (host, port, _) = parse_socks_addr(&address, header[3])?;
    if port == 0 {
        return Err(SshError::Channel("invalid socks target port".into()));
    }
    Ok((host, port))
}

fn parse_socks_addr(buf: &[u8], atyp: u8) -> Result<(String, u16, usize), SshError> {
    match atyp {
        1 => {
            if buf.len() < 6 {
                return Err(SshError::Channel("socks ipv4 too short".into()));
            }
            let host = format!("{}.{}.{}.{}", buf[0], buf[1], buf[2], buf[3]);
            let port = u16::from_be_bytes([buf[4], buf[5]]);
            Ok((host, port, 6))
        }
        3 => {
            if buf.is_empty() {
                return Err(SshError::Channel("socks domain too short".into()));
            }
            let len = buf[0] as usize;
            if buf.len() < 1 + len + 2 {
                return Err(SshError::Channel("socks domain truncated".into()));
            }
            let host = String::from_utf8_lossy(&buf[1..1 + len]).into_owned();
            let port = u16::from_be_bytes([buf[1 + len], buf[1 + len + 1]]);
            Ok((host, port, 1 + len + 2))
        }
        4 => {
            if buf.len() < 18 {
                return Err(SshError::Channel("socks ipv6 too short".into()));
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&buf[0..16]);
            let host = format!(
                "{:x}:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}",
                u16::from_be_bytes(octets[0..2].try_into().unwrap()),
                u16::from_be_bytes(octets[2..4].try_into().unwrap()),
                u16::from_be_bytes(octets[4..6].try_into().unwrap()),
                u16::from_be_bytes(octets[6..8].try_into().unwrap()),
                u16::from_be_bytes(octets[8..10].try_into().unwrap()),
                u16::from_be_bytes(octets[10..12].try_into().unwrap()),
                u16::from_be_bytes(octets[12..14].try_into().unwrap()),
                u16::from_be_bytes(octets[14..16].try_into().unwrap()),
            );
            let port = u16::from_be_bytes([buf[16], buf[17]]);
            Ok((host, port, 18))
        }
        _ => Err(SshError::Channel(format!("unsupported socks ATYP {atyp}"))),
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;
    #[tokio::test]
    async fn socks_greeting_fragmentation_and_pipelined_payload_are_preserved() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let mut socket = TcpStream::connect(addr).await.unwrap();
            socket.write_all(&[5]).await.unwrap();
            tokio::task::yield_now().await;
            socket.write_all(&[1, 0]).await.unwrap();
            let mut selection = [0; 2];
            socket.read_exact(&mut selection).await.unwrap();
            assert_eq!(selection, [5, 0]);
            socket
                .write_all(&[5, 1, 0, 3, 3, b'f', b'o', b'o', 0, 22, b'S', b'S', b'H'])
                .await
                .unwrap();
        });
        let (mut socket, _) = listener.accept().await.unwrap();
        let (host, port) = read_socks_connect(&mut socket).await.unwrap();
        assert_eq!((host.as_str(), port), ("foo", 22));
        let mut banner = [0; 3];
        socket.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH");
        client.await.unwrap();
    }
    #[test]
    fn ipv6_loopback_bind_is_supported() {
        assert_eq!(
            parse_bind_addr("::1", 8080).unwrap(),
            "[::1]:8080".parse::<SocketAddr>().unwrap()
        );
    }
}
