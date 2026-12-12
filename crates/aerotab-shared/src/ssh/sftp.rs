//! SFTP client built on top of an established russh session, via the SFTP
//! subsystem. Wraps [`russh_sftp::client::RawSftpSession`] in a slim API with
//! server-limit negotiation and single-handle request pipelining.
//!
//! A session is created off the same authenticated `client::Handle` produced
//! by [`super::connect_authenticated`] (so jump-host chains are honoured).

use std::{
    collections::VecDeque,
    io::SeekFrom,
    path::Path,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use russh_sftp::{
    client::{
        error::Error as SftpClientError,
        rawsession::{Limits, SftpResult},
        Config, RawSftpSession,
    },
    extensions,
    protocol::{FileAttributes, FileType, OpenFlags, Status, StatusCode},
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use super::known_hosts::KnownHosts;
use super::{
    connect_authenticated, connect_authenticated_with_verifier, HostKeyVerifier, SshError,
    SshProfile, SshTransportSettings, TrustingClient,
};

const DEFAULT_FALLBACK_CHUNK_LEN: u32 = 32_768;
const MAX_CHUNK_LEN: u32 = 255 * 1024;
const PACKET_ENVELOPE_RESERVE: u32 = 256;
const TARGET_INFLIGHT_BYTES: usize = 4 * 1024 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Default)]
pub struct SftpOpenOptions {
    pub sudo: bool,
}

#[derive(Debug, Serialize, Clone)]
pub struct SftpEntry {
    pub name: String,
    pub kind: SftpKind,
    pub size: u64,
    /// Unix-style mode bits (0o644 etc.). May be zero if the server does not
    /// report them (rare in practice).
    pub mode: u32,
    /// Last-modified time in seconds since the Unix epoch, if known.
    pub mtime: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum SftpKind {
    File,
    Dir,
    Symlink,
    Other,
}

impl From<FileType> for SftpKind {
    fn from(t: FileType) -> Self {
        match t {
            FileType::Dir => SftpKind::Dir,
            FileType::File => SftpKind::File,
            FileType::Symlink => SftpKind::Symlink,
            _ => SftpKind::Other,
        }
    }
}

/// An open SFTP session. Drops automatically when the handle is gone.
pub struct Sftp {
    raw: Arc<RawSftpSession>,
    read_len: u32,
    write_len: u32,
    sudo: bool,
    /// Standalone SFTP connections own the SSH link; sessions opened on an existing
    /// terminal reuse that shell's connection (`None` here).
    _owned_handle: Option<russh::client::Handle<TrustingClient>>,
}

fn negotiate_chunk_lens(limits: Option<Limits>, max_packet_len: u32) -> (u32, u32) {
    let Some(limits) = limits else {
        return (DEFAULT_FALLBACK_CHUNK_LEN, DEFAULT_FALLBACK_CHUNK_LEN);
    };
    let max_payload = limits
        .packet_len
        .and_then(|p| u32::try_from(p).ok())
        .map(|p| p.min(max_packet_len))
        .unwrap_or(max_packet_len)
        .saturating_sub(PACKET_ENVELOPE_RESERVE)
        .clamp(1, MAX_CHUNK_LEN);

    let read_len = limits
        .read_len
        .and_then(|v| u32::try_from(v).ok())
        .map(|v| v.min(max_payload).clamp(1, MAX_CHUNK_LEN))
        .unwrap_or_else(|| DEFAULT_FALLBACK_CHUNK_LEN.min(max_payload).max(1));

    let write_len = limits
        .write_len
        .and_then(|v| u32::try_from(v).ok())
        .map(|v| v.min(max_payload).clamp(1, MAX_CHUNK_LEN))
        .unwrap_or_else(|| DEFAULT_FALLBACK_CHUNK_LEN.min(max_payload).max(1));

    (read_len, write_len)
}

fn pipeline_depth(chunk_len: u32) -> usize {
    (TARGET_INFLIGHT_BYTES / chunk_len.max(1) as usize).clamp(8, 32)
}

fn is_eof(err: &SftpClientError) -> bool {
    matches!(err, SftpClientError::Status(status) if status.status_code == StatusCode::Eof)
}

fn is_canceled(cancel: Option<&CancellationToken>) -> bool {
    cancel.is_some_and(CancellationToken::is_cancelled)
}

fn map_sftp_err(context: &str, err: SftpClientError) -> SshError {
    SshError::Channel(format!("{context}: {err}"))
}

async fn await_cancellable<T>(
    fut: impl std::future::Future<Output = T>,
    cancel: Option<&CancellationToken>,
) -> Option<T> {
    match cancel {
        Some(token) => {
            if token.is_cancelled() {
                return None;
            }
            tokio::select! {
                biased;
                _ = token.cancelled() => None,
                val = fut => Some(val),
            }
        }
        None => Some(fut.await),
    }
}

fn abort_tasks<T>(queue: &mut VecDeque<(u64, u32, JoinHandle<T>)>) {
    while let Some((_, _, handle)) = queue.pop_front() {
        handle.abort();
    }
}

fn abort_write_tasks<T>(queue: &mut VecDeque<JoinHandle<T>>) {
    while let Some(handle) = queue.pop_front() {
        handle.abort();
    }
}

/// Open the SFTP subsystem on an already-authenticated SSH handle (no extra TCP dial).
pub async fn open_subsystem_on_handle(
    handle: &russh::client::Handle<TrustingClient>,
    options: SftpOpenOptions,
) -> Result<Sftp, SshError> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|e| SshError::Channel(e.to_string()))?;

    if options.sudo {
        let command = "sudo -n sh -c 'if command -v sftp-server >/dev/null 2>&1; then exec sftp-server; elif [ -x /usr/lib/openssh/sftp-server ]; then exec /usr/lib/openssh/sftp-server; elif [ -x /usr/lib/ssh/sftp-server ]; then exec /usr/lib/ssh/sftp-server; else echo sftp-server-not-found >&2; exit 127; fi'";
        channel
            .exec(true, command)
            .await
            .map_err(|e| SshError::Channel(format!("sudo sftp exec: {e}")))?;
    } else {
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| SshError::Channel(format!("sftp subsystem: {e}")))?;
    }

    let cfg = Config {
        max_packet_len: 262_144,
        max_concurrent_writes: 32,
        request_timeout_secs: 60,
    };
    let max_packet_len = cfg.max_packet_len;
    let mut raw = RawSftpSession::new_with_config(channel.into_stream(), cfg);
    let version = raw.init().await.map_err(|e| {
        if options.sudo {
            SshError::Channel(format!(
                "sudo sftp session: {e}; target must allow passwordless sudo for sftp-server"
            ))
        } else {
            SshError::Channel(format!("sftp session: {e}"))
        }
    })?;

    let mut negotiated_limits = None;
    if version
        .extensions
        .get(extensions::LIMITS)
        .is_some_and(|v| v == "1")
    {
        if let Ok(ext) = raw.limits().await {
            let limits = Limits::from(ext);
            raw.set_limits(limits);
            negotiated_limits = Some(limits);
        }
    }
    let (read_len, write_len) = negotiate_chunk_lens(negotiated_limits, max_packet_len);

    Ok(Sftp {
        raw: Arc::new(raw),
        read_len,
        write_len,
        sudo: options.sudo,
        _owned_handle: None,
    })
}

impl Sftp {
    /// Dials `profile` (honouring jump chains) and opens an SFTP session.
    pub async fn open(
        profile: &SshProfile,
        known_hosts: Option<KnownHosts>,
    ) -> Result<Self, SshError> {
        Self::open_with_options(
            profile,
            known_hosts,
            SftpOpenOptions::default(),
            SshTransportSettings::default(),
        )
        .await
    }

    pub async fn open_with_options(
        profile: &SshProfile,
        known_hosts: Option<KnownHosts>,
        options: SftpOpenOptions,
        transport: SshTransportSettings,
    ) -> Result<Self, SshError> {
        let handle = connect_authenticated(profile, known_hosts, transport).await?;
        let mut sftp = open_subsystem_on_handle(&handle, options).await?;
        sftp._owned_handle = Some(handle);
        Ok(sftp)
    }

    pub async fn open_with_verifier(
        profile: &SshProfile,
        known_hosts: Option<KnownHosts>,
        verifier: Option<Arc<dyn HostKeyVerifier>>,
        options: SftpOpenOptions,
        transport: SshTransportSettings,
    ) -> Result<Self, SshError> {
        let handle =
            connect_authenticated_with_verifier(profile, known_hosts, verifier, transport).await?;
        let mut sftp = open_subsystem_on_handle(&handle, options).await?;
        sftp._owned_handle = Some(handle);
        Ok(sftp)
    }

    pub async fn read_dir(&self, path: &str) -> Result<Vec<SftpEntry>, SshError> {
        let handle = self
            .raw
            .opendir(path)
            .await
            .map_err(|e| map_sftp_err("readdir", e))?
            .handle;
        let mut out = Vec::new();
        let res = loop {
            match self.raw.readdir(handle.as_str()).await {
                Ok(name) => {
                    for f in name.files {
                        if f.filename == "." || f.filename == ".." {
                            continue;
                        }
                        out.push(entry_from_meta(f.filename, &f.attrs));
                    }
                }
                Err(ref e) if is_eof(e) => break Ok(()),
                Err(e) => break Err(map_sftp_err("readdir", e)),
            }
        };
        let _ = self.raw.close(handle).await;
        res.map(|()| out)
    }

    pub async fn read_file(&self, path: &str) -> Result<Vec<u8>, SshError> {
        let handle = self
            .raw
            .open(path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(|e| map_sftp_err("read", e))?
            .handle;
        let mut buf = Vec::new();
        let mut offset = 0_u64;
        let res = loop {
            match self.raw.read(handle.as_str(), offset, self.read_len).await {
                Ok(packet) => {
                    if packet.data.is_empty() {
                        break Ok(());
                    }
                    offset += packet.data.len() as u64;
                    buf.extend_from_slice(&packet.data);
                }
                Err(ref e) if is_eof(e) => break Ok(()),
                Err(e) => break Err(map_sftp_err("read", e)),
            }
        };
        let _ = self.raw.close(handle).await;
        res.map(|()| buf)
    }

    pub async fn stat(&self, path: &str) -> Result<SftpEntry, SshError> {
        let meta = self
            .raw
            .stat(path)
            .await
            .map_err(|e| map_sftp_err("stat", e))?
            .attrs;
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        Ok(entry_from_meta(name, &meta))
    }

    pub async fn read_file_chunk(
        &self,
        path: &str,
        offset: u64,
        len: u32,
    ) -> Result<Vec<u8>, SshError> {
        let handle = self
            .raw
            .open(path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(|e| map_sftp_err("open read", e))?
            .handle;
        let mut out = Vec::with_capacity(len.min(self.read_len.saturating_mul(4)) as usize);
        let mut cur = offset;
        let mut remaining = len;
        let res = loop {
            if remaining == 0 {
                break Ok(());
            }
            let req_len = remaining.min(self.read_len);
            match self.raw.read(handle.as_str(), cur, req_len).await {
                Ok(packet) => {
                    if packet.data.is_empty() {
                        break Ok(());
                    }
                    let got = packet.data.len() as u32;
                    cur += u64::from(got);
                    remaining = remaining.saturating_sub(got);
                    out.extend_from_slice(&packet.data);
                }
                Err(ref e) if is_eof(e) => break Ok(()),
                Err(e) => break Err(map_sftp_err("read chunk", e)),
            }
        };
        let _ = self.raw.close(handle).await;
        res.map(|()| out)
    }

    async fn write_slice_with_handle(
        &self,
        handle: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<(), SshError> {
        if data.is_empty() {
            return Ok(());
        }
        let step = self.write_len as usize;
        let mut pos = 0_usize;
        while pos < data.len() {
            let end = (pos + step).min(data.len());
            let status = self
                .raw
                .write(handle, offset + pos as u64, data[pos..end].to_vec())
                .await
                .map_err(|e| map_sftp_err("write", e))?;
            if status.status_code != StatusCode::Ok {
                return Err(SshError::Channel(format!(
                    "write: {}",
                    status.error_message
                )));
            }
            pos = end;
        }
        Ok(())
    }

    /// Create a remote file exclusively; never truncate an existing path.
    pub async fn create_file_exclusive(&self, path: &str, data: &[u8]) -> Result<(), SshError> {
        let handle = self
            .raw
            .open(
                path,
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                FileAttributes::empty(),
            )
            .await
            .map_err(|e| map_sftp_err("exclusive create", e))?
            .handle;
        let write_res = self.write_slice_with_handle(&handle, 0, data).await;
        let close_res = self
            .raw
            .close(handle)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("close write", e));
        write_res.and(close_res)
    }

    pub async fn write_file(&self, path: &str, data: &[u8]) -> Result<(), SshError> {
        let handle = self
            .raw
            .open(path, OpenFlags::WRITE, FileAttributes::empty())
            .await
            .map_err(|e| map_sftp_err("write", e))?
            .handle;
        let write_res = self.write_slice_with_handle(&handle, 0, data).await;
        let close_res = self
            .raw
            .close(handle)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("close write", e));
        write_res.and(close_res)
    }

    pub async fn write_file_chunk(
        &self,
        path: &str,
        offset: u64,
        data: &[u8],
        create: bool,
    ) -> Result<(), SshError> {
        let flags = if create {
            OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE
        } else {
            OpenFlags::WRITE
        };
        let handle = self
            .raw
            .open(path, flags, FileAttributes::empty())
            .await
            .map_err(|e| map_sftp_err(if create { "create write" } else { "open write" }, e))?
            .handle;
        let write_res = self.write_slice_with_handle(&handle, offset, data).await;
        let close_res = self
            .raw
            .close(handle)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("close write", e));
        write_res.and(close_res)
    }

    async fn resolve_remote_size(&self, handle: &str, remote_path: &str) -> Option<u64> {
        let fstat_size = self
            .raw
            .fstat(handle)
            .await
            .ok()
            .and_then(|attrs| attrs.attrs.size);
        if fstat_size.is_some_and(|s| s > 0) {
            return fstat_size;
        }
        let stat_size = self
            .raw
            .stat(remote_path)
            .await
            .ok()
            .and_then(|attrs| attrs.attrs.size);
        stat_size.or(fstat_size)
    }

    async fn open_local_dest_file(
        local_path: &Path,
        start_offset: u64,
        create: bool,
    ) -> Result<tokio::fs::File, SshError> {
        if let Some(parent) = local_path.parent() {
            if !parent.as_os_str().is_empty() && !parent.is_dir() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| SshError::Channel(format!("mkdir local: {e}")))?;
            }
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true);
        if create && start_offset == 0 {
            options.truncate(true);
        }
        let mut local_file = options
            .open(local_path)
            .await
            .map_err(|e| SshError::Channel(format!("open local dest: {e}")))?;
        local_file
            .seek(SeekFrom::Start(start_offset))
            .await
            .map_err(|e| SshError::Channel(format!("seek local dest: {e}")))?;
        Ok(local_file)
    }

    /// Stream a remote file to a local file using a single handle and read pipelining.
    pub async fn download_to_local<F>(
        &self,
        remote_path: &str,
        local_path: &Path,
        start_offset: u64,
        create: bool,
        cancel: Option<&CancellationToken>,
        mut on_progress: F,
    ) -> Result<(u64, u64), SshError>
    where
        F: FnMut(u64, u64),
    {
        if is_canceled(cancel) {
            return Err(SshError::Channel("transfer canceled".into()));
        }
        let handle = self
            .raw
            .open(remote_path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(|e| map_sftp_err("open download", e))?
            .handle;

        let res = async {
            let total_opt = self.resolve_remote_size(handle.as_str(), remote_path).await;
            let declared_total = total_opt.unwrap_or(0);

            if total_opt == Some(0) {
                let mut local_file =
                    Self::open_local_dest_file(local_path, start_offset, create).await?;
                local_file
                    .flush()
                    .await
                    .map_err(|e| SshError::Channel(format!("flush local dest: {e}")))?;
                on_progress(0, 0);
                return Ok((0, 0));
            }
            if let Some(total) = total_opt {
                if start_offset >= total {
                    let mut local_file =
                        Self::open_local_dest_file(local_path, start_offset, create).await?;
                    local_file
                        .flush()
                        .await
                        .map_err(|e| SshError::Channel(format!("flush local dest: {e}")))?;
                    on_progress(start_offset, total);
                    return Ok((start_offset, total));
                }
            }

            let mut local_file: Option<tokio::fs::File> = None;
            let mut written = start_offset;
            let mut last_emit = Instant::now();
            on_progress(written, declared_total);

            let mut run_sequential = total_opt.is_none();

            if let Some(total) = total_opt {
                let chunk_len = self.read_len;
                let depth = pipeline_depth(chunk_len);
                let mut next_req = start_offset;
                let mut inflight: VecDeque<(u64, u32, JoinHandle<_>)> =
                    VecDeque::with_capacity(depth);

                'download: while next_req < total || !inflight.is_empty() {
                    while next_req < total && inflight.len() < depth {
                        if is_canceled(cancel) {
                            abort_tasks(&mut inflight);
                            if let Some(file) = local_file.as_mut() {
                                let _ = file.flush().await;
                            }
                            return Err(SshError::Channel("transfer canceled".into()));
                        }
                        let req_len = u32::try_from((total - next_req).min(u64::from(chunk_len)))
                            .unwrap_or(chunk_len);
                        let raw = self.raw.clone();
                        let h = handle.clone();
                        let off = next_req;
                        inflight.push_back((
                            off,
                            req_len,
                            tokio::spawn(async move { raw.read(h, off, req_len).await }),
                        ));
                        next_req += u64::from(req_len);
                    }

                    let Some((req_off, req_len, task)) = inflight.pop_front() else {
                        break;
                    };
                    let joined = match await_cancellable(task, cancel).await {
                        Some(joined) => joined,
                        None => {
                            abort_tasks(&mut inflight);
                            if let Some(file) = local_file.as_mut() {
                                let _ = file.flush().await;
                            }
                            return Err(SshError::Channel("transfer canceled".into()));
                        }
                    };
                    let read_res = joined
                        .map_err(|e| SshError::Channel(format!("read task panicked: {e}")))?;
                    match read_res {
                        Ok(packet) => {
                            if packet.data.is_empty() {
                                abort_tasks(&mut inflight);
                                if written == start_offset && chunk_len > DEFAULT_FALLBACK_CHUNK_LEN
                                {
                                    run_sequential = true;
                                }
                                break;
                            }
                            let file = match local_file.as_mut() {
                                Some(f) => f,
                                None => local_file.insert(
                                    Self::open_local_dest_file(local_path, start_offset, create)
                                        .await?,
                                ),
                            };
                            file.write_all(&packet.data)
                                .await
                                .map_err(|e| SshError::Channel(format!("write local dest: {e}")))?;
                            written += packet.data.len() as u64;

                            // Fill short reads before advancing to the next pipelined range.
                            let mut short_pos = packet.data.len() as u64;
                            while short_pos < u64::from(req_len) {
                                if is_canceled(cancel) {
                                    abort_tasks(&mut inflight);
                                    let _ = file.flush().await;
                                    return Err(SshError::Channel("transfer canceled".into()));
                                }
                                let rem = (u64::from(req_len) - short_pos) as u32;
                                let Some(tail_res) = await_cancellable(
                                    self.raw.read(handle.as_str(), req_off + short_pos, rem),
                                    cancel,
                                )
                                .await
                                else {
                                    abort_tasks(&mut inflight);
                                    let _ = file.flush().await;
                                    return Err(SshError::Channel("transfer canceled".into()));
                                };
                                match tail_res {
                                    Ok(tail) if !tail.data.is_empty() => {
                                        file.write_all(&tail.data).await.map_err(|e| {
                                            SshError::Channel(format!("write local dest: {e}"))
                                        })?;
                                        written += tail.data.len() as u64;
                                        short_pos += tail.data.len() as u64;
                                    }
                                    Ok(_) => {
                                        abort_tasks(&mut inflight);
                                        break 'download;
                                    }
                                    Err(ref e) if is_eof(e) => {
                                        abort_tasks(&mut inflight);
                                        break 'download;
                                    }
                                    Err(e) => {
                                        abort_tasks(&mut inflight);
                                        return Err(map_sftp_err("download read", e));
                                    }
                                }
                            }
                        }
                        Err(ref e) if is_eof(e) => {
                            abort_tasks(&mut inflight);
                            if written == start_offset && chunk_len > DEFAULT_FALLBACK_CHUNK_LEN {
                                run_sequential = true;
                            }
                            break;
                        }
                        Err(e) => {
                            abort_tasks(&mut inflight);
                            if written == start_offset && chunk_len > DEFAULT_FALLBACK_CHUNK_LEN {
                                tracing::warn!(
                                    "pipelined sftp read (chunk={chunk_len}) failed at start ({e}); falling back to sequential {}B reads",
                                    DEFAULT_FALLBACK_CHUNK_LEN
                                );
                                run_sequential = true;
                                break;
                            }
                            return Err(map_sftp_err("download read", e));
                        }
                    }

                    if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                        on_progress(written, total);
                        last_emit = Instant::now();
                    }
                }
            }

            if run_sequential {
                let seq_len = self.read_len.min(DEFAULT_FALLBACK_CHUNK_LEN);
                loop {
                    let Some(read_res) = await_cancellable(
                        self.raw.read(handle.as_str(), written, seq_len),
                        cancel,
                    )
                    .await
                    else {
                        if let Some(file) = local_file.as_mut() {
                            let _ = file.flush().await;
                        }
                        return Err(SshError::Channel("transfer canceled".into()));
                    };
                    match read_res {
                        Ok(packet) => {
                            if packet.data.is_empty() {
                                break;
                            }
                            let file = match local_file.as_mut() {
                                Some(f) => f,
                                None => local_file.insert(
                                    Self::open_local_dest_file(local_path, start_offset, create)
                                        .await?,
                                ),
                            };
                            file.write_all(&packet.data)
                                .await
                                .map_err(|e| SshError::Channel(format!("write local dest: {e}")))?;
                            written += packet.data.len() as u64;
                            if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                                on_progress(written, total_opt.unwrap_or(written));
                                last_emit = Instant::now();
                            }
                        }
                        Err(ref e) if is_eof(e) => break,
                        Err(e) => return Err(map_sftp_err("download read", e)),
                    }
                }
            }

            if let Some(total) = total_opt {
                if written < total {
                    if let Some(file) = local_file.as_mut() {
                        let _ = file.flush().await;
                    }
                    return Err(SshError::Channel(format!(
                        "download incomplete: wrote {written}/{total} bytes (chunk={})",
                        self.read_len
                    )));
                }
            }

            let file = match local_file.as_mut() {
                Some(f) => f,
                None => local_file.insert(
                    Self::open_local_dest_file(local_path, start_offset, create).await?,
                ),
            };
            file.flush()
                .await
                .map_err(|e| SshError::Channel(format!("flush local dest: {e}")))?;
            let final_total = total_opt.unwrap_or(written);
            on_progress(written, final_total);
            Ok((written, final_total))
        }
        .await;

        let _ = self.raw.close(handle).await;
        res
    }

    /// Stream a local file to a remote destination using a single handle and write pipelining.
    pub async fn upload_from_local<F>(
        &self,
        local_path: &Path,
        remote_path: &str,
        start_offset: u64,
        create: bool,
        cancel: Option<&CancellationToken>,
        mut on_progress: F,
    ) -> Result<(u64, u64), SshError>
    where
        F: FnMut(u64, u64),
    {
        if is_canceled(cancel) {
            return Err(SshError::Channel("transfer canceled".into()));
        }
        let mut local_file = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| SshError::Channel(format!("open local source: {e}")))?;
        let total = local_file
            .metadata()
            .await
            .map_err(|e| SshError::Channel(format!("stat local source: {e}")))?
            .len();
        local_file
            .seek(SeekFrom::Start(start_offset))
            .await
            .map_err(|e| SshError::Channel(format!("seek local source: {e}")))?;

        let flags = if create && start_offset == 0 {
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE
        } else {
            OpenFlags::WRITE | OpenFlags::CREATE
        };
        let handle = self
            .raw
            .open(remote_path, flags, FileAttributes::empty())
            .await
            .map_err(|e| map_sftp_err("open upload", e))?
            .handle;

        let res = async {
            if total == 0 || start_offset >= total {
                on_progress(start_offset.min(total), total);
                return Ok((start_offset.min(total), total));
            }

            let chunk_len = self.write_len as usize;
            let depth = pipeline_depth(self.write_len);
            let mut inflight: VecDeque<(usize, JoinHandle<_>)> = VecDeque::with_capacity(depth);
            let mut offset = start_offset;
            let mut acked = start_offset;
            let mut eof = false;
            let mut last_emit = Instant::now();
            on_progress(acked, total);

            while !eof || !inflight.is_empty() {
                while !eof && inflight.len() < depth {
                    if is_canceled(cancel) {
                        while let Some((_, task)) = inflight.pop_front() {
                            task.abort();
                        }
                        return Err(SshError::Channel("transfer canceled".into()));
                    }
                    let mut buf = vec![0_u8; chunk_len];
                    let n = local_file
                        .read(&mut buf)
                        .await
                        .map_err(|e| SshError::Channel(format!("read local source: {e}")))?;
                    if n == 0 {
                        eof = true;
                        break;
                    }
                    buf.truncate(n);
                    let raw = self.raw.clone();
                    let h = handle.clone();
                    let write_off = offset;
                    offset += n as u64;
                    inflight.push_back((
                        n,
                        tokio::spawn(async move { raw.write(h, write_off, buf).await }),
                    ));
                }

                let Some((n, task)) = inflight.pop_front() else {
                    break;
                };
                let joined = match await_cancellable(task, cancel).await {
                    Some(joined) => joined,
                    None => {
                        while let Some((_, t)) = inflight.pop_front() {
                            t.abort();
                        }
                        return Err(SshError::Channel("transfer canceled".into()));
                    }
                };
                let status = joined
                    .map_err(|e| SshError::Channel(format!("write task panicked: {e}")))?
                    .map_err(|e| map_sftp_err("upload write", e))?;
                if status.status_code != StatusCode::Ok {
                    while let Some((_, t)) = inflight.pop_front() {
                        t.abort();
                    }
                    return Err(SshError::Channel(format!(
                        "upload write: {}",
                        status.error_message
                    )));
                }
                acked += n as u64;
                if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                    on_progress(acked, total);
                    last_emit = Instant::now();
                }
            }

            on_progress(acked, total);
            Ok((acked, total))
        }
        .await;

        let close_res = self
            .raw
            .close(handle)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("close upload", e));
        match res {
            Ok(pair) => close_res.map(|()| pair),
            Err(err) => Err(err),
        }
    }

    /// Stream a file directly between two SFTP sessions with single handles and pipelining.
    #[allow(clippy::too_many_arguments)]
    pub async fn stream_copy_to<F>(
        &self,
        src_path: &str,
        dest: &Sftp,
        dest_path: &str,
        start_offset: u64,
        create: bool,
        cancel: Option<&CancellationToken>,
        mut on_progress: F,
    ) -> Result<(u64, u64), SshError>
    where
        F: FnMut(u64, u64),
    {
        if is_canceled(cancel) {
            return Err(SshError::Channel("transfer canceled".into()));
        }
        let src_handle = self
            .raw
            .open(src_path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(|e| map_sftp_err("open relay source", e))?
            .handle;
        let dest_flags = if create && start_offset == 0 {
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE
        } else {
            OpenFlags::WRITE | OpenFlags::CREATE
        };
        let dest_handle = match dest
            .raw
            .open(dest_path, dest_flags, FileAttributes::empty())
            .await
        {
            Ok(h) => h.handle,
            Err(e) => {
                let _ = self.raw.close(src_handle).await;
                return Err(map_sftp_err("open relay dest", e));
            }
        };

        let res = async {
            let total_opt = self
                .resolve_remote_size(src_handle.as_str(), src_path)
                .await;
            let declared_total = total_opt.unwrap_or(0);
            if total_opt == Some(0) {
                on_progress(0, 0);
                return Ok((0, 0));
            }
            if let Some(total) = total_opt {
                if start_offset >= total {
                    on_progress(total, total);
                    return Ok((total, total));
                }
            }

            let chunk_len = self.read_len.min(dest.write_len);
            let read_depth = pipeline_depth(chunk_len);
            let write_depth = pipeline_depth(chunk_len);
            let mut read_inflight: VecDeque<(u64, u32, JoinHandle<_>)> =
                VecDeque::with_capacity(read_depth);
            let mut write_inflight: VecDeque<JoinHandle<SftpResult<Status>>> =
                VecDeque::with_capacity(write_depth);
            let mut next_req = start_offset;
            let mut written = start_offset;
            let mut last_emit = Instant::now();
            on_progress(written, declared_total);

            if let Some(total) = total_opt {
                'relay: while next_req < total || !read_inflight.is_empty() {
                    while next_req < total && read_inflight.len() < read_depth {
                        if is_canceled(cancel) {
                            abort_tasks(&mut read_inflight);
                            abort_write_tasks(&mut write_inflight);
                            return Err(SshError::Channel("transfer canceled".into()));
                        }
                        let req_len = u32::try_from((total - next_req).min(u64::from(chunk_len)))
                            .unwrap_or(chunk_len);
                        let raw = self.raw.clone();
                        let h = src_handle.clone();
                        let off = next_req;
                        read_inflight.push_back((
                            off,
                            req_len,
                            tokio::spawn(async move { raw.read(h, off, req_len).await }),
                        ));
                        next_req += u64::from(req_len);
                    }

                    let Some((req_off, req_len, task)) = read_inflight.pop_front() else {
                        break;
                    };
                    let joined = match await_cancellable(task, cancel).await {
                        Some(joined) => joined,
                        None => {
                            abort_tasks(&mut read_inflight);
                            abort_write_tasks(&mut write_inflight);
                            return Err(SshError::Channel("transfer canceled".into()));
                        }
                    };
                    let read_res = joined
                        .map_err(|e| SshError::Channel(format!("relay read panicked: {e}")))?;
                    let data = match read_res {
                        Ok(packet) if !packet.data.is_empty() => packet.data,
                        Ok(_) => {
                            abort_tasks(&mut read_inflight);
                            break 'relay;
                        }
                        Err(ref e) if is_eof(e) => {
                            abort_tasks(&mut read_inflight);
                            break 'relay;
                        }
                        Err(e) => {
                            abort_tasks(&mut read_inflight);
                            abort_write_tasks(&mut write_inflight);
                            return Err(map_sftp_err("relay read", e));
                        }
                    };

                    let mut segments = vec![(req_off, data)];
                    let mut short_pos = segments[0].1.len() as u64;
                    let mut hit_eof = false;
                    while short_pos < u64::from(req_len) {
                        if is_canceled(cancel) {
                            abort_tasks(&mut read_inflight);
                            abort_write_tasks(&mut write_inflight);
                            return Err(SshError::Channel("transfer canceled".into()));
                        }
                        let rem = (u64::from(req_len) - short_pos) as u32;
                        let Some(tail_res) = await_cancellable(
                            self.raw.read(src_handle.as_str(), req_off + short_pos, rem),
                            cancel,
                        )
                        .await
                        else {
                            abort_tasks(&mut read_inflight);
                            abort_write_tasks(&mut write_inflight);
                            return Err(SshError::Channel("transfer canceled".into()));
                        };
                        match tail_res {
                            Ok(tail) if !tail.data.is_empty() => {
                                let len = tail.data.len() as u64;
                                segments.push((req_off + short_pos, tail.data));
                                short_pos += len;
                            }
                            Ok(_) => {
                                abort_tasks(&mut read_inflight);
                                hit_eof = true;
                                break;
                            }
                            Err(ref e) if is_eof(e) => {
                                abort_tasks(&mut read_inflight);
                                hit_eof = true;
                                break;
                            }
                            Err(e) => {
                                abort_tasks(&mut read_inflight);
                                abort_write_tasks(&mut write_inflight);
                                return Err(map_sftp_err("relay read", e));
                            }
                        }
                    }

                    for (write_off, seg) in segments {
                        if write_inflight.len() >= write_depth {
                            let Some(wt) = write_inflight.pop_front() else {
                                continue;
                            };
                            let w_joined = match await_cancellable(wt, cancel).await {
                                Some(j) => j,
                                None => {
                                    abort_tasks(&mut read_inflight);
                                    abort_write_tasks(&mut write_inflight);
                                    return Err(SshError::Channel("transfer canceled".into()));
                                }
                            };
                            let status = w_joined
                                .map_err(|e| {
                                    SshError::Channel(format!("relay write panicked: {e}"))
                                })?
                                .map_err(|e| map_sftp_err("relay write", e))?;
                            if status.status_code != StatusCode::Ok {
                                abort_tasks(&mut read_inflight);
                                abort_write_tasks(&mut write_inflight);
                                return Err(SshError::Channel(format!(
                                    "relay write: {}",
                                    status.error_message
                                )));
                            }
                        }

                        let len = seg.len() as u64;
                        let dest_raw = dest.raw.clone();
                        let dh = dest_handle.clone();
                        write_inflight.push_back(tokio::spawn(async move {
                            dest_raw.write(dh, write_off, seg).await
                        }));
                        written += len;
                    }
                    if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                        on_progress(written, total);
                        last_emit = Instant::now();
                    }
                    if hit_eof {
                        break 'relay;
                    }
                }
            } else {
                loop {
                    let Some(read_res) = await_cancellable(
                        self.raw.read(src_handle.as_str(), written, chunk_len),
                        cancel,
                    )
                    .await
                    else {
                        abort_write_tasks(&mut write_inflight);
                        return Err(SshError::Channel("transfer canceled".into()));
                    };
                    let data = match read_res {
                        Ok(packet) if !packet.data.is_empty() => packet.data,
                        Ok(_) => break,
                        Err(ref e) if is_eof(e) => break,
                        Err(e) => {
                            abort_write_tasks(&mut write_inflight);
                            return Err(map_sftp_err("relay read", e));
                        }
                    };
                    let len = data.len() as u64;
                    let status = dest
                        .raw
                        .write(dest_handle.as_str(), written, data)
                        .await
                        .map_err(|e| map_sftp_err("relay write", e))?;
                    if status.status_code != StatusCode::Ok {
                        return Err(SshError::Channel(format!(
                            "relay write: {}",
                            status.error_message
                        )));
                    }
                    written += len;
                    if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                        on_progress(written, written);
                        last_emit = Instant::now();
                    }
                }
            }

            while let Some(wt) = write_inflight.pop_front() {
                let w_joined = match await_cancellable(wt, cancel).await {
                    Some(j) => j,
                    None => {
                        abort_write_tasks(&mut write_inflight);
                        return Err(SshError::Channel("transfer canceled".into()));
                    }
                };
                let status = w_joined
                    .map_err(|e| SshError::Channel(format!("relay write panicked: {e}")))?
                    .map_err(|e| map_sftp_err("relay write", e))?;
                if status.status_code != StatusCode::Ok {
                    abort_write_tasks(&mut write_inflight);
                    return Err(SshError::Channel(format!(
                        "relay write: {}",
                        status.error_message
                    )));
                }
            }

            if let Some(total) = total_opt {
                if written < total {
                    return Err(SshError::Channel(format!(
                        "relay incomplete: wrote {written}/{total} bytes"
                    )));
                }
            }

            let final_total = total_opt.unwrap_or(written);
            on_progress(written, final_total);
            Ok((written, final_total))
        }
        .await;

        let _ = self.raw.close(src_handle).await;
        let close_dest = dest
            .raw
            .close(dest_handle)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("close relay dest", e));
        match res {
            Ok(pair) => close_dest.map(|()| pair),
            Err(err) => Err(err),
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<(), SshError> {
        self.raw
            .mkdir(path, FileAttributes::empty())
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("mkdir", e))
    }

    pub async fn remove_file(&self, path: &str) -> Result<(), SshError> {
        self.raw
            .remove(path)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("rm", e))
    }

    pub async fn remove_dir(&self, path: &str) -> Result<(), SshError> {
        self.raw
            .rmdir(path)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("rmdir", e))
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<(), SshError> {
        self.raw
            .rename(from, to)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("rename", e))
    }

    pub async fn canonicalize(&self, path: &str) -> Result<String, SshError> {
        let name = self
            .raw
            .realpath(path)
            .await
            .map_err(|e| map_sftp_err("realpath", e))?;
        name.files
            .first()
            .map(|file| file.filename.to_owned())
            .ok_or_else(|| SshError::Channel("realpath: no file".into()))
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<(), SshError> {
        if mode > 0o7777 {
            return Err(SshError::Channel(format!("chmod: invalid mode {mode:#o}")));
        }
        // Use empty() so only SSH_FILEXFER_ATTR_PERMISSIONS is sent (Default zeroes size/uid/mtime).
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(mode);
        self.raw
            .setstat(path, attrs)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("chmod", e))
    }

    pub async fn symlink(&self, target: &str, link_path: &str) -> Result<(), SshError> {
        // OpenSSH sftp-server (PROTOCOL §4.1) expects targetpath first, linkpath second.
        self.raw
            .symlink(target, link_path)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("symlink", e))
    }

    pub fn is_sudo(&self) -> bool {
        self.sudo
    }

    pub fn has_exec_handle(&self) -> bool {
        self._owned_handle.is_some()
    }

    /// Execute a command on an isolated exec channel on this SFTP connection's SSH handle.
    pub async fn exec_command(&self, command: &str) -> Result<(), SshError> {
        let Some(ref handle) = self._owned_handle else {
            return Err(SshError::Channel(
                "ssh exec handle unavailable on shared SFTP session".into(),
            ));
        };
        exec_on_handle(handle, command).await
    }

    /// Set UID/GID directly via SFTP v3 `setstat` when numeric IDs are supplied.
    pub async fn set_uid_gid(
        &self,
        path: &str,
        uid: Option<u32>,
        gid: Option<u32>,
    ) -> Result<(), SshError> {
        let mut attrs = FileAttributes::empty();
        attrs.uid = uid;
        attrs.gid = gid;
        self.raw
            .setstat(path, attrs)
            .await
            .map(|_| ())
            .map_err(|e| map_sftp_err("setstat uid/gid", e))
    }
}

/// Strictly POSIX-shell-quote a single argument using single quotes.
pub fn quote_posix_arg(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) async fn exec_on_handle(
    handle: &russh::client::Handle<TrustingClient>,
    command: &str,
) -> Result<(), SshError> {
    let mut channel = tokio::time::timeout(Duration::from_secs(10), handle.channel_open_session())
        .await
        .map_err(|_| SshError::Channel("exec channel open timed out".into()))?
        .map_err(|e| SshError::Channel(format!("exec channel: {e}")))?;

    channel
        .exec(true, command)
        .await
        .map_err(|e| SshError::Channel(format!("exec command: {e}")))?;

    let mut stderr = Vec::new();
    let mut exit_code: Option<u32> = None;
    let deadline = Duration::from_secs(300);
    let wait_res = tokio::time::timeout(deadline, async {
        while let Some(msg) = channel.wait().await {
            match msg {
                russh::ChannelMsg::ExtendedData { ext: 1, data } if stderr.len() < 16 * 1024 => {
                    stderr.extend_from_slice(&data);
                }
                russh::ChannelMsg::ExitStatus { exit_status } => {
                    exit_code = Some(exit_status);
                }
                russh::ChannelMsg::Eof | russh::ChannelMsg::Close if exit_code.is_some() => {
                    break;
                }
                _ => {}
            }
        }
    })
    .await;
    let _ = channel.close().await;

    if wait_res.is_err() {
        return Err(SshError::Channel("remote command timed out".into()));
    }
    match exit_code {
        Some(0) | None => Ok(()),
        Some(code) => {
            let msg = String::from_utf8_lossy(&stderr).trim().to_string();
            Err(SshError::Channel(if msg.is_empty() {
                format!("remote command exited with status {code}")
            } else {
                msg
            }))
        }
    }
}

fn validate_owner_or_group_spec(spec: &str, label: &str) -> Result<String, SshError> {
    let trimmed = spec.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
    {
        return Err(SshError::Channel(format!("invalid {label}")));
    }
    if trimmed.starts_with('-') {
        return Err(SshError::Channel(format!(
            "{label} must not start with '-'"
        )));
    }
    Ok(trimmed.to_string())
}

pub fn build_chown_command(paths: &[String], owner: &str, sudo: bool) -> Result<String, SshError> {
    if paths.is_empty() {
        return Err(SshError::Channel("no paths specified".into()));
    }
    let owner = validate_owner_or_group_spec(owner, "owner")?;
    let mut parts = Vec::with_capacity(paths.len() + 3);
    if sudo {
        parts.push("sudo".to_string());
        parts.push("-n".to_string());
    }
    parts.push("chown".to_string());
    parts.push("--".to_string());
    parts.push(quote_posix_arg(&owner));
    for p in paths {
        parts.push(quote_posix_arg(p));
    }
    Ok(parts.join(" "))
}

pub fn build_chgrp_command(paths: &[String], group: &str, sudo: bool) -> Result<String, SshError> {
    if paths.is_empty() {
        return Err(SshError::Channel("no paths specified".into()));
    }
    let group = validate_owner_or_group_spec(group, "group")?;
    let mut parts = Vec::with_capacity(paths.len() + 3);
    if sudo {
        parts.push("sudo".to_string());
        parts.push("-n".to_string());
    }
    parts.push("chgrp".to_string());
    parts.push("--".to_string());
    parts.push(quote_posix_arg(&group));
    for p in paths {
        parts.push(quote_posix_arg(p));
    }
    Ok(parts.join(" "))
}

pub fn build_copy_command(
    sources: &[String],
    dest_dir: &str,
    sudo: bool,
) -> Result<String, SshError> {
    if sources.is_empty() {
        return Err(SshError::Channel("no source paths specified".into()));
    }
    let mut parts = Vec::with_capacity(sources.len() + 5);
    if sudo {
        parts.push("sudo".to_string());
        parts.push("-n".to_string());
    }
    parts.push("cp".to_string());
    parts.push("-a".to_string());
    parts.push("--".to_string());
    for s in sources {
        parts.push(quote_posix_arg(s));
    }
    parts.push(quote_posix_arg(dest_dir));
    Ok(parts.join(" "))
}

pub fn build_compress_command(
    base_dir: &str,
    names: &[String],
    archive_name: &str,
    format: &str,
    sudo: bool,
) -> Result<String, SshError> {
    if names.is_empty() {
        return Err(SshError::Channel(
            "select at least one item to compress".into(),
        ));
    }
    if archive_name.trim().is_empty() || archive_name.contains('/') || archive_name.contains('\0') {
        return Err(SshError::Channel("invalid archive_name".into()));
    }
    for name in names {
        if name.trim().is_empty() || name.contains('/') || name.contains('\0') {
            return Err(SshError::Channel(format!("invalid member name '{name}'")));
        }
    }
    let prefix = if sudo { "sudo -n " } else { "" };
    let quoted_names = names
        .iter()
        .map(|n| quote_posix_arg(n))
        .collect::<Vec<_>>()
        .join(" ");
    match format {
        "tar_gz" | "tar.gz" => Ok(format!(
            "{prefix}tar -czf {} -C {} -- {quoted_names}",
            quote_posix_arg(&format!(
                "{}/{}",
                base_dir.trim_end_matches('/'),
                archive_name
            )),
            quote_posix_arg(base_dir),
        )),
        "zip" => Ok(format!(
            "cd {} && {prefix}zip -rq {} -- {quoted_names}",
            quote_posix_arg(base_dir),
            quote_posix_arg(archive_name),
        )),
        _ => Err(SshError::Channel(format!(
            "unsupported archive format '{format}'"
        ))),
    }
}

pub fn build_extract_command(
    archive_path: &str,
    dest_dir: &str,
    sudo: bool,
) -> Result<String, SshError> {
    let prefix = if sudo { "sudo -n " } else { "" };
    let lower = archive_path.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        return Ok(format!(
            "{prefix}unzip -oq {} -d {}",
            quote_posix_arg(archive_path),
            quote_posix_arg(dest_dir)
        ));
    }
    let flag = if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        "-xzf"
    } else if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") {
        "-xjf"
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        "-xJf"
    } else {
        "-xf"
    };
    Ok(format!(
        "{prefix}tar {flag} {} -C {}",
        quote_posix_arg(archive_path),
        quote_posix_arg(dest_dir)
    ))
}

fn entry_from_meta(name: String, meta: &FileAttributes) -> SftpEntry {
    // shortcut: russh-sftp 2.1.2 sets user=None and drops longname; Owner falls back to [uid].
    let owner = meta
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    SftpEntry {
        name,
        kind: meta.file_type().into(),
        size: meta.len(),
        mode: meta.permissions.unwrap_or(0),
        mtime: meta.mtime.map(|m| m as i64),
        uid: meta.uid,
        gid: meta.gid,
        owner,
    }
}

#[allow(dead_code)]
fn _system_time_into_unix(t: SystemTime) -> Option<i64> {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chmod_attrs_only_sets_permissions() {
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(0o644);
        assert_eq!(attrs.permissions, Some(0o644));
        assert!(attrs.size.is_none());
        assert!(attrs.uid.is_none());
        assert!(attrs.gid.is_none());
        assert!(attrs.mtime.is_none());
    }

    #[test]
    fn entry_from_meta_trims_empty_owner() {
        let mut meta = FileAttributes::empty();
        meta.uid = Some(1001);
        meta.user = Some("  ".into());
        let entry = entry_from_meta("test".into(), &meta);
        assert_eq!(entry.uid, Some(1001));
        assert_eq!(entry.owner, None);
    }

    #[test]
    fn negotiate_chunk_lens_handles_default_and_openssh_limits() {
        assert_eq!(negotiate_chunk_lens(None, 262_144), (32_768, 32_768));

        let openssh = Limits {
            packet_len: Some(262_144),
            read_len: Some(261_120),
            write_len: Some(261_120),
            open_handles: Some(128),
        };
        assert_eq!(
            negotiate_chunk_lens(Some(openssh), 262_144),
            (255 * 1024, 255 * 1024)
        );

        let tight = Limits {
            packet_len: Some(65_536),
            read_len: Some(32_768),
            write_len: Some(100_000),
            open_handles: None,
        };
        assert_eq!(
            negotiate_chunk_lens(Some(tight), 262_144),
            (32_768, 65_536 - PACKET_ENVELOPE_RESERVE)
        );

        let tiny = Limits {
            packet_len: Some(8_192),
            read_len: Some(4_096),
            write_len: Some(4_096),
            open_handles: None,
        };
        assert_eq!(negotiate_chunk_lens(Some(tiny), 262_144), (4_096, 4_096));
    }

    #[test]
    fn pipeline_depth_scales_and_clamps() {
        assert_eq!(pipeline_depth(255 * 1024), 16);
        assert_eq!(pipeline_depth(32_768), 32);
        assert_eq!(pipeline_depth(1024 * 1024), 8);
    }

    struct MockSftpServer {
        files: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>,
        handles: std::collections::HashMap<String, String>,
        next_handle: u32,
        max_read_reply: Option<usize>,
        force_eof_on_read: bool,
        declared_size_override: Option<u64>,
    }

    impl MockSftpServer {
        fn new(files: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>) -> Self {
            Self {
                files,
                handles: std::collections::HashMap::new(),
                next_handle: 1,
                max_read_reply: None,
                force_eof_on_read: false,
                declared_size_override: None,
            }
        }
    }

    impl russh_sftp::server::Handler for MockSftpServer {
        type Error = StatusCode;

        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported
        }

        async fn open(
            &mut self,
            id: u32,
            filename: String,
            pflags: OpenFlags,
            _attrs: FileAttributes,
        ) -> Result<russh_sftp::protocol::Handle, Self::Error> {
            let mut map = self.files.lock().unwrap();
            if pflags.contains(OpenFlags::WRITE) {
                if pflags.contains(OpenFlags::TRUNCATE) || !map.contains_key(&filename) {
                    map.insert(filename.clone(), Vec::new());
                }
            } else if !map.contains_key(&filename) {
                return Err(StatusCode::NoSuchFile);
            }
            let h = format!("h{}", self.next_handle);
            self.next_handle += 1;
            self.handles.insert(h.clone(), filename);
            Ok(russh_sftp::protocol::Handle { id, handle: h })
        }

        async fn close(&mut self, id: u32, handle: String) -> Result<Status, Self::Error> {
            self.handles.remove(&handle);
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: String::new(),
                language_tag: String::new(),
            })
        }

        async fn fstat(
            &mut self,
            id: u32,
            handle: String,
        ) -> Result<russh_sftp::protocol::Attrs, Self::Error> {
            let path = self.handles.get(&handle).ok_or(StatusCode::Failure)?;
            let map = self.files.lock().unwrap();
            let size = self
                .declared_size_override
                .unwrap_or_else(|| map.get(path).map_or(0, Vec::len) as u64);
            let mut attrs = FileAttributes::empty();
            attrs.size = Some(size);
            Ok(russh_sftp::protocol::Attrs { id, attrs })
        }

        async fn stat(
            &mut self,
            id: u32,
            path: String,
        ) -> Result<russh_sftp::protocol::Attrs, Self::Error> {
            let map = self.files.lock().unwrap();
            if !map.contains_key(&path) {
                return Err(StatusCode::NoSuchFile);
            }
            let size = self
                .declared_size_override
                .unwrap_or_else(|| map.get(&path).map_or(0, Vec::len) as u64);
            let mut attrs = FileAttributes::empty();
            attrs.size = Some(size);
            Ok(russh_sftp::protocol::Attrs { id, attrs })
        }

        async fn read(
            &mut self,
            id: u32,
            handle: String,
            offset: u64,
            len: u32,
        ) -> Result<russh_sftp::protocol::Data, Self::Error> {
            if self.force_eof_on_read {
                return Err(StatusCode::Eof);
            }
            let path = self.handles.get(&handle).ok_or(StatusCode::Failure)?;
            let map = self.files.lock().unwrap();
            let content = map.get(path).ok_or(StatusCode::NoSuchFile)?;
            let start = offset as usize;
            if start >= content.len() {
                return Err(StatusCode::Eof);
            }
            let mut take = (len as usize).min(content.len() - start);
            if let Some(cap) = self.max_read_reply {
                take = take.min(cap);
            }
            Ok(russh_sftp::protocol::Data {
                id,
                data: content[start..start + take].to_vec(),
            })
        }

        async fn write(
            &mut self,
            id: u32,
            handle: String,
            offset: u64,
            data: Vec<u8>,
        ) -> Result<Status, Self::Error> {
            let path = self.handles.get(&handle).ok_or(StatusCode::Failure)?;
            let mut map = self.files.lock().unwrap();
            let entry = map.entry(path.clone()).or_default();
            let end = offset as usize + data.len();
            if entry.len() < end {
                entry.resize(end, 0);
            }
            entry[offset as usize..end].copy_from_slice(&data);
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: String::new(),
                language_tag: String::new(),
            })
        }
    }

    async fn spawn_mock_sftp(server: MockSftpServer, read_len: u32, write_len: u32) -> Sftp {
        let (client_io, server_io) = tokio::io::duplex(1024 * 1024);
        tokio::spawn(async move {
            russh_sftp::server::run(server_io, server).await;
        });
        let raw = RawSftpSession::new_with_config(
            client_io,
            Config {
                max_packet_len: 262_144,
                max_concurrent_writes: 32,
                request_timeout_secs: 10,
            },
        );
        raw.init().await.expect("mock sftp init");
        Sftp {
            raw: Arc::new(raw),
            read_len,
            write_len,
            sudo: false,
            _owned_handle: None,
        }
    }

    struct TestTempDir(std::path::PathBuf);

    impl TestTempDir {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("aerotab-sftp-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn download_to_local_handles_short_reads_and_resume() {
        let payload: Vec<u8> = (0..(512 * 1024 + 123)).map(|i| (i % 251) as u8).collect();
        let files = Arc::new(std::sync::Mutex::new(std::collections::HashMap::from([(
            "/mnt/data/video.mp4".to_string(),
            payload.clone(),
        )])));
        let mut server = MockSftpServer::new(files);
        server.max_read_reply = Some(17 * 1024);
        let sftp = spawn_mock_sftp(server, 64 * 1024, 64 * 1024).await;

        let dir = TestTempDir::new();
        let dest = dir.path().join("video.mp4");
        let (written, total) = sftp
            .download_to_local("/mnt/data/video.mp4", &dest, 0, true, None, |_, _| {})
            .await
            .expect("full download");
        assert_eq!(written, payload.len() as u64);
        assert_eq!(total, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);

        // Truncate to midpoint and resume.
        let mid = 200_000_u64;
        std::fs::write(&dest, &payload[..mid as usize]).unwrap();
        let (written2, total2) = sftp
            .download_to_local("/mnt/data/video.mp4", &dest, mid, false, None, |_, _| {})
            .await
            .expect("resume download");
        assert_eq!(written2, payload.len() as u64);
        assert_eq!(total2, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
    }

    #[tokio::test]
    async fn download_to_local_errors_on_premature_eof_without_leaving_zero_byte_file() {
        let files = Arc::new(std::sync::Mutex::new(std::collections::HashMap::from([(
            "/mnt/data/broken.mp4".to_string(),
            vec![1_u8; 4096],
        )])));
        let mut server = MockSftpServer::new(files);
        server.force_eof_on_read = true;
        server.declared_size_override = Some(4096);
        let sftp = spawn_mock_sftp(server, 64 * 1024, 64 * 1024).await;

        let dir = TestTempDir::new();
        let dest = dir.path().join("broken.mp4");
        let err = sftp
            .download_to_local("/mnt/data/broken.mp4", &dest, 0, true, None, |_, _| {})
            .await
            .expect_err("premature EOF must fail");
        assert!(err.to_string().contains("download incomplete"), "{err}");
        assert!(
            !dest.exists(),
            "failed download must not leave a 0-byte local file"
        );
    }

    #[tokio::test]
    async fn upload_from_local_streams_full_file() {
        let payload: Vec<u8> = (0..(384 * 1024 + 77))
            .map(|i| ((i * 7) % 253) as u8)
            .collect();
        let files = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let server = MockSftpServer::new(files.clone());
        let sftp = spawn_mock_sftp(server, 64 * 1024, 64 * 1024).await;

        let dir = TestTempDir::new();
        let src = dir.path().join("upload.bin");
        std::fs::write(&src, &payload).unwrap();

        let (written, total) = sftp
            .upload_from_local(&src, "/mnt/data/upload.bin", 0, true, None, |_, _| {})
            .await
            .expect("upload");
        assert_eq!(written, payload.len() as u64);
        assert_eq!(total, payload.len() as u64);
        assert_eq!(
            files.lock().unwrap().get("/mnt/data/upload.bin"),
            Some(&payload)
        );
    }

    #[test]
    fn command_builders_quote_and_reject_unsafe_inputs() {
        assert_eq!(quote_posix_arg("a'b c"), "'a'\\''b c'");
        let chown = build_chown_command(&["/tmp/a 'b".into()], "alice:staff", true).unwrap();
        assert_eq!(chown, "sudo -n chown -- 'alice:staff' '/tmp/a '\\''b'");
        assert!(build_chown_command(&["/tmp/a".into()], "-bad", false).is_err());

        let chgrp =
            build_chgrp_command(&["/tmp/a".into(), "/tmp/b".into()], "docker", false).unwrap();
        assert_eq!(chgrp, "chgrp -- 'docker' '/tmp/a' '/tmp/b'");

        let cp = build_copy_command(&["/src/a".into()], "/dest", false).unwrap();
        assert_eq!(cp, "cp -a -- '/src/a' '/dest'");

        let tar = build_compress_command(
            "/mnt/data",
            &["file 1.txt".into(), "dir".into()],
            "out.tar.gz",
            "tar_gz",
            false,
        )
        .unwrap();
        assert_eq!(
            tar,
            "tar -czf '/mnt/data/out.tar.gz' -C '/mnt/data' -- 'file 1.txt' 'dir'"
        );
        assert!(build_compress_command("/mnt", &["../bad".into()], "a.zip", "zip", false).is_err());

        let unzip = build_extract_command("/mnt/a b.zip", "/mnt/out", true).unwrap();
        assert_eq!(unzip, "sudo -n unzip -oq '/mnt/a b.zip' -d '/mnt/out'");
    }
}
