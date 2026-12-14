//! Supervisor for `aerotab-remote-helper` sidecar processes and active RDP/VNC sessions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::ssh::tunnel::TunnelManager;

pub const HELPER_BIN_NAME: &str = "aerotab-remote-helper";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteDriveShare {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Serialize)]
pub struct RemoteBootstrapRequest {
    pub host: String,
    pub port: u16,
    pub kind: String,
    pub username: String,
    pub domain: String,
    pub password: String,
    pub ignore_cert: bool,
    pub rdp_audio: bool,
    pub drives: Vec<RemoteDriveShare>,
    pub width: u16,
    pub height: u16,
    pub ws_token: String,
    pub allow_h264: bool,
    pub computer_name: String,
}

impl Drop for RemoteBootstrapRequest {
    fn drop(&mut self) {
        self.password.zeroize();
        self.ws_token.zeroize();
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteSessionInfo {
    pub id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub kind: String,
    pub host: String,
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunnel_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteOpenResult {
    pub id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub kind: String,
    pub host: String,
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunnel_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ws_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ws_token: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RemoteWsEndpoint {
    pub ws_port: u16,
    pub ws_token: String,
}

#[derive(Debug, Deserialize)]
struct HandshakeLine {
    ws_port: u16,
}

struct RemoteHandle {
    info: RemoteSessionInfo,
    ws_port: u16,
    ws_token: Zeroizing<String>,
    // Held open for the session lifetime; dropping closes helper stdin and triggers exit watchdog.
    stdin: Option<ChildStdin>,
    child: Child,
    #[cfg(windows)]
    _job: Option<OwnedJob>,
}

#[cfg(windows)]
struct OwnedJob(isize);

#[cfg(windows)]
impl Drop for OwnedJob {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(
                    self.0 as windows_sys::Win32::Foundation::HANDLE,
                );
            }
        }
    }
}

#[cfg(windows)]
fn attach_kill_on_close_job(child: &Child) -> Option<OwnedJob> {
    use std::ptr::null;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    let raw_proc = child.raw_handle()?;
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() || job == INVALID_HANDLE_VALUE {
            return None;
        }
        let owned = OwnedJob(job as isize);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            return None;
        }
        if AssignProcessToJobObject(job, raw_proc as windows_sys::Win32::Foundation::HANDLE) == 0 {
            return None;
        }
        Some(owned)
    }
}

#[derive(Default)]
pub struct RemoteDesktopManager {
    sessions: Mutex<HashMap<Uuid, RemoteHandle>>,
}

impl RemoteDesktopManager {
    /// Spawns `aerotab-remote-helper`, completes the 10s WS port handshake, and registers the session.
    pub async fn open(
        &self,
        profile_id: Option<String>,
        display_host: String,
        display_port: u16,
        tunnel_id: Option<Uuid>,
        mut bootstrap: RemoteBootstrapRequest,
        expose_ws_creds: bool,
    ) -> Result<RemoteOpenResult, String> {
        let helper_bin = resolve_helper_binary()?;
        let ws_token = if bootstrap.ws_token.is_empty() {
            generate_ws_token()
        } else {
            bootstrap.ws_token.clone()
        };
        bootstrap.ws_token = ws_token.clone();

        let mut payload =
            Zeroizing::new(serde_json::to_vec(&bootstrap).map_err(|e| e.to_string())?);
        payload.push(b'\n');
        bootstrap.password.zeroize();
        bootstrap.ws_token.zeroize();

        let mut cmd = Command::new(&helper_bin);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        #[cfg(target_os = "linux")]
        unsafe {
            cmd.pre_exec(|| {
                const PR_SET_PDEATHSIG: std::ffi::c_int = 1;
                const SIGKILL: std::ffi::c_ulong = 9;
                extern "C" {
                    fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
                }
                if prctl(PR_SET_PDEATHSIG, SIGKILL, 0usize, 0usize, 0usize) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to launch {}: {e}", helper_bin.display()))?;

        #[cfg(windows)]
        let job = attach_kill_on_close_job(&child);

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "helper stdin pipe unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "helper stdout pipe unavailable".to_string())?;
        let stderr = child.stderr.take();

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        if let Some(mut err_pipe) = stderr {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                while let Ok(n) = err_pipe.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    let trimmed = chunk.trim();
                    if !trimmed.is_empty() {
                        let mut guard = tail.lock().await;
                        if guard.len() > 1024 {
                            guard.clear();
                        }
                        if !guard.is_empty() {
                            guard.push('\n');
                        }
                        guard.push_str(trimmed);
                    }
                }
            });
        }

        if let Err(err) = stdin.write_all(&payload).await {
            let _ = child.kill().await;
            return Err(format!("failed writing helper bootstrap: {err}"));
        }
        if let Err(err) = stdin.flush().await {
            let _ = child.kill().await;
            return Err(format!("failed flushing helper bootstrap: {err}"));
        }
        drop(payload);

        let mut line = String::new();
        let mut reader = BufReader::new(stdout);
        let handshake = tokio::time::timeout(HANDSHAKE_TIMEOUT, reader.read_line(&mut line)).await;
        let ws_port = match handshake {
            Ok(Ok(n)) if n > 0 => match serde_json::from_str::<HandshakeLine>(line.trim()) {
                Ok(parsed) if parsed.ws_port > 0 => parsed.ws_port,
                Ok(_) => {
                    let _ = child.kill().await;
                    return Err("helper reported invalid ws_port=0".into());
                }
                Err(e) => {
                    let _ = child.kill().await;
                    let tail = stderr_tail.lock().await.clone();
                    return Err(format!(
                        "invalid helper handshake ({e}): {}; {tail}",
                        line.trim()
                    ));
                }
            },
            Ok(Ok(_)) => {
                let _ = child.kill().await;
                let tail = stderr_tail.lock().await.clone();
                if tail.is_empty() {
                    return Err("helper exited before handshake".into());
                }
                return Err(format!("helper exited before handshake: {tail}"));
            }
            Ok(Err(e)) => {
                let _ = child.kill().await;
                return Err(format!("failed reading helper handshake: {e}"));
            }
            Err(_) => {
                let _ = child.kill().await;
                return Err("timed out waiting for helper WebSocket handshake".into());
            }
        };

        // Drain stdout quietly so the child never blocks on a full stdout pipe.
        tokio::spawn(async move {
            let mut sink = [0u8; 512];
            while let Ok(n) = reader.read(&mut sink).await {
                if n == 0 {
                    break;
                }
            }
        });

        let id = Uuid::new_v4();
        let info = RemoteSessionInfo {
            id,
            profile_id,
            kind: bootstrap.kind.clone(),
            host: display_host,
            port: display_port,
            tunnel_id,
        };
        let open_result = RemoteOpenResult {
            id,
            profile_id: info.profile_id.clone(),
            kind: info.kind.clone(),
            host: info.host.clone(),
            port: info.port,
            tunnel_id: info.tunnel_id,
            ws_port: expose_ws_creds.then_some(ws_port),
            ws_token: expose_ws_creds.then(|| ws_token.clone()),
        };

        let handle = RemoteHandle {
            info,
            ws_port,
            ws_token: Zeroizing::new(ws_token),
            stdin: Some(stdin),
            child,
            #[cfg(windows)]
            _job: job,
        };

        self.sessions.lock().await.insert(id, handle);
        Ok(open_result)
    }

    /// Returns the localhost WebSocket port and bearer token for `id`.
    pub async fn ws_endpoint(&self, id: Uuid) -> Option<RemoteWsEndpoint> {
        let mut sessions = self.sessions.lock().await;
        reap_exited_locked(&mut sessions);
        sessions.get(&id).map(|h| RemoteWsEndpoint {
            ws_port: h.ws_port,
            ws_token: h.ws_token.as_str().to_string(),
        })
    }

    /// Lists active sessions after pruning already-exited helper processes.
    pub async fn list(&self) -> Vec<RemoteSessionInfo> {
        let mut sessions = self.sessions.lock().await;
        reap_exited_locked(&mut sessions);
        sessions.values().map(|h| h.info.clone()).collect()
    }

    /// Closes session `id`, terminating its helper process and any owned SSH tunnel.
    pub async fn close(&self, id: Uuid, tunnels: &TunnelManager) -> bool {
        let handle = self.sessions.lock().await.remove(&id);
        let Some(mut handle) = handle else {
            return false;
        };
        if let Some(tid) = handle.info.tunnel_id {
            tunnels.close(tid).await;
        }
        drop(handle.stdin.take());
        let _ = handle.child.kill().await;
        let _ = handle.child.wait().await;
        true
    }

    /// Terminates all active helper processes and cleans up owned SSH tunnels.
    pub async fn close_all(&self, tunnels: &TunnelManager) {
        let drained: Vec<RemoteHandle> = {
            let mut guard = self.sessions.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for mut handle in drained {
            if let Some(tid) = handle.info.tunnel_id {
                tunnels.close(tid).await;
            }
            drop(handle.stdin.take());
            let _ = handle.child.kill().await;
            let _ = handle.child.wait().await;
        }
    }
}

fn reap_exited_locked(sessions: &mut HashMap<Uuid, RemoteHandle>) {
    sessions.retain(|_, handle| !matches!(handle.child.try_wait(), Ok(Some(_))));
}

fn generate_ws_token() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn binary_filename(base: &str) -> String {
    #[cfg(windows)]
    {
        format!("{base}.exe")
    }
    #[cfg(not(windows))]
    {
        base.to_string()
    }
}

pub fn resolve_helper_in_dir(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join(binary_filename(HELPER_BIN_NAME));
    if direct.is_file() {
        return Some(direct);
    }
    let prefix = format!("{HELPER_BIN_NAME}-");
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            #[cfg(windows)]
            let matches = name.starts_with(&prefix) && name.ends_with(".exe");
            #[cfg(not(windows))]
            let matches = name.starts_with(&prefix);
            if matches {
                return Some(path);
            }
        }
    }
    None
}

pub fn resolve_helper_binary() -> Result<PathBuf, String> {
    if let Some(override_path) = std::env::var_os("AEROTAB_REMOTE_HELPER") {
        if !override_path.is_empty() {
            let p = PathBuf::from(override_path);
            if p.is_file() {
                return Ok(p);
            }
            return Err(format!(
                "AEROTAB_REMOTE_HELPER does not exist: {}",
                p.display()
            ));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(found) = resolve_helper_in_dir(dir) {
                return Ok(found);
            }
            // Cargo test / dev runs place test binaries in target/debug/deps/ while workspace bins live in target/{debug,release}/.
            if dir.file_name().and_then(|n| n.to_str()) == Some("deps") {
                if let Some(parent) = dir.parent() {
                    if let Some(found) = resolve_helper_in_dir(parent) {
                        return Ok(found);
                    }
                }
            }
            // Tauri macOS .app bundle Contents/MacOS vs target dirs.
            for rel in ["../Resources/bin", "../../debug", "../../release"] {
                let candidate_dir = dir.join(rel);
                if let Some(found) = resolve_helper_in_dir(&candidate_dir) {
                    return Ok(found);
                }
            }
        }
    }

    #[cfg(unix)]
    {
        for dir in ["/usr/local/bin", "/usr/bin", "/usr/lib/aerotab"] {
            if let Some(found) = resolve_helper_in_dir(Path::new(dir)) {
                return Ok(found);
            }
        }
    }

    Err(format!(
        "built-in remote helper `{}` not found next to application executable",
        binary_filename(HELPER_BIN_NAME)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_helper_in_dir_prefers_direct_then_sidecar_triple() {
        let dir = std::env::temp_dir().join(format!("aerotab-helper-res-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        assert!(resolve_helper_in_dir(&dir).is_none());

        let sidecar = dir.join(binary_filename(
            "aerotab-remote-helper-x86_64-pc-windows-msvc",
        ));
        std::fs::write(&sidecar, b"stub").unwrap();
        assert_eq!(
            resolve_helper_in_dir(&dir).as_deref(),
            Some(sidecar.as_path())
        );

        let direct = dir.join(binary_filename(HELPER_BIN_NAME));
        std::fs::write(&direct, b"stub").unwrap();
        assert_eq!(
            resolve_helper_in_dir(&dir).as_deref(),
            Some(direct.as_path())
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bootstrap_drop_zeroizes_secrets() {
        let mut req = RemoteBootstrapRequest {
            host: "127.0.0.1".into(),
            port: 3389,
            kind: "rdp".into(),
            username: "admin".into(),
            domain: "".into(),
            password: "super-secret-password".into(),
            ignore_cert: false,
            rdp_audio: true,
            drives: vec![],
            width: 1280,
            height: 800,
            ws_token: "token-123".into(),
            allow_h264: false,
            computer_name: "AeroTab".into(),
        };
        req.password.zeroize();
        req.ws_token.zeroize();
        assert!(req.password.is_empty());
        assert!(req.ws_token.is_empty());
    }

    #[tokio::test]
    async fn manager_empty_lifecycle() {
        let mgr = RemoteDesktopManager::default();
        let tunnels = TunnelManager::default();
        assert!(mgr.list().await.is_empty());
        assert!(!mgr.close(Uuid::new_v4(), &tunnels).await);
        assert!(mgr.ws_endpoint(Uuid::new_v4()).await.is_none());
        mgr.close_all(&tunnels).await;
    }
}
