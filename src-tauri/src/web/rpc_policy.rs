//! Fail-closed JSON-RPC capability allowlist for `aerotab-web`.
//!
//! Desktop-only surfaces (native terminal embedding, OS RDP/VNC spawn,
//! raw secret retrieval, MCP management, arbitrary WASM plugin paths)
//! remain unreachable from HTTP clients, while host-privileged capabilities
//! (local shell, serial ports, port forwarding, local filesystem import)
//! require explicit opt-in CLI flags.

use serde::{Deserialize, Serialize};

/// Feature flags exposed to the browser via `GET /api/capabilities` and
/// enforced server-side before dispatching `/rpc`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WebCapabilities {
    pub local_shell: bool,
    pub serial: bool,
    pub tunnels: bool,
    pub mcp: bool,
    pub desktop: bool,
}

/// Returns `true` only if `method` is explicitly permitted under `caps`.
pub fn is_rpc_allowed(method: &str, caps: &WebCapabilities) -> bool {
    match method {
        // Explicit denials even if future wildcards are tempting.
        "secret.getMaster"
        | "remote.open"
        | "remote.openProfile"
        | "remoteDesktop.getLocalDrives"
        | "remoteDesktop.setLocalDrives"
        | "plugin.load" => false,

        // Built-in browser-streamed RDP/VNC (audio/local drives disabled by web_mode).
        "remoteDesktop.openProfile" | "remoteDesktop.close" | "remoteDesktop.list" => true,

        // Core & session discovery (read-only).
        "core.version" | "core.protocolVersion" | "desktop.sessionInfo" | "session.list" => true,

        // Interactive sessions.
        "session.openSsh"
        | "session.openSshProfile"
        | "session.write"
        | "session.writeMany"
        | "session.resize"
        | "session.close"
        | "session.pollOutput"
        | "session.poll" => true,
        "session.openLocal" => caps.local_shell,
        "serial.listPorts" | "session.openSerial" => caps.serial,

        // Native terminal engine & scrollback / selection / search.
        "terminal.attach"
        | "terminal.detach"
        | "terminal.resize"
        | "terminal.scroll"
        | "terminal.snapshot"
        | "terminal.snapshotEnvelope"
        | "terminal.exportText"
        | "terminal.setVisible"
        | "terminal.selectionStart"
        | "terminal.selectionUpdate"
        | "terminal.selectionClear"
        | "terminal.selectAll"
        | "terminal.selectionText"
        | "terminal.search"
        | "terminal.hyperlinkAt"
        | "terminal.setRawBypass"
        | "terminal.setTransferDetect"
        | "terminal.feed"
        | "terminal.text"
        | "terminal.lastCommand.configure"
        | "terminal.lastCommand.get" => true,

        // SFTP remote operations and remote-to-remote relay.
        "sftp.open"
        | "sftp.openForSession"
        | "sftp.close"
        | "sftp.list"
        | "sftp.read"
        | "sftp.write"
        | "sftp.stat"
        | "sftp.readChunk"
        | "sftp.writeChunk"
        | "sftp.mkdir"
        | "sftp.removeFile"
        | "sftp.removeDir"
        | "sftp.rename"
        | "sftp.realpath"
        | "sftp.chmod"
        | "sftp.chmodBatch"
        | "sftp.chown"
        | "sftp.chgrp"
        | "sftp.compress"
        | "sftp.extract"
        | "sftp.copyPaths"
        | "sftp.symlink"
        | "sftp.createFile"
        | "sftp.relayFile"
        | "sftp.cancelTransfer"
        | "sftp.relayTransfer"
        | "sftp.cancelRelayTransfer" => true,
        // Direct transfers access the server host filesystem; gate behind local_shell.
        "sftp.directPreflight"
        | "sftp.rememberDirectConsent"
        | "sftp.directTransfer"
        | "sftp.cancelDirectTransfer" => caps.local_shell,

        // SSH diagnostics & known_hosts.
        "ssh.hostStats"
        | "ssh.inspectHost"
        | "ssh.knownHosts.configure"
        | "ssh.knownHosts.list"
        | "ssh.knownHosts.remove" => true,

        // Profiles & network proxies.
        "profile.configure"
        | "profile.list"
        | "profile.get"
        | "profile.effective"
        | "profile.upsert"
        | "profile.delete"
        | "profile.discover"
        | "profile.healthCheck"
        | "proxy.list"
        | "proxy.save"
        | "proxy.delete" => true,
        // Local profile import scans the server host's home directory.
        "profile.importDetect" | "profile.importPreview" | "profile.importApply" => {
            caps.local_shell
        }

        // SSH port forwarding & tunnels (opens sockets on the server host).
        "tunnel.open" | "tunnel.close" | "tunnel.list" | "forwarding.list" | "forwarding.save"
        | "forwarding.delete" | "forwarding.start" | "forwarding.stop" | "forwarding.running" => {
            caps.tunnels
        }

        // Notes, scripts, settings, encrypted vault.
        "notes.list"
        | "notes.put"
        | "notes.delete"
        | "notes.deleteImpact"
        | "notes.putFolder"
        | "notes.editState"
        | "scripts.list"
        | "scripts.get"
        | "scripts.put"
        | "scripts.delete"
        | "scripts.preview"
        | "scripts.prepare"
        | "scripts.run"
        | "scripts.tasks"
        | "scripts.status"
        | "scripts.cancel"
        | "scripts.cancelBatch"
        | "settings.all"
        | "settings.configure"
        | "settings.dumpYaml"
        | "settings.get"
        | "settings.loadYaml"
        | "settings.remove"
        | "settings.reset"
        | "settings.set"
        | "vault.configure"
        | "vault.status"
        | "vault.initialize"
        | "vault.unlock"
        | "vault.lock"
        | "vault.list"
        | "vault.get"
        | "vault.put"
        | "vault.remove"
        | "vault.changePassword" => true,

        // Secret status / update only (plaintext retrieval forbidden).
        "secret.hasMaster" | "secret.setMaster" | "secret.clearMaster" => true,

        // Config sync & OAuth device flows.
        "sync.status"
        | "sync.now"
        | "sync.startAutoSync"
        | "sync.stopAutoSync"
        | "sync.configureGit"
        | "sync.configureWebdav"
        | "sync.oauthDeviceStart"
        | "sync.oauthDevicePoll"
        | "sync.oauthStatus"
        | "sync.oauthClear"
        | "sync.ensureVaultUnlock"
        | "sync.capacity"
        | "sync.compact"
        | "sync.purgeV1"
        | "sync.history"
        | "sync.historyClear"
        | "sync.put"
        | "sync.get"
        | "sync.list"
        | "sync.delete"
        | "sync.rewriteHistory"
        | "sync.preview"
        | "sync.rejoin"
        | "sync.maintenanceCancel"
        | "sync.migrationPreview"
        | "sync.testProvider"
        | "sync.testCloud"
        | "sync.driveAuthorize"
        | "sync.driveFinishAuthorization"
        | "sync.recoveryExport" => true,

        // AI assistant (providers, config, keys, chat, MCP client) & read-only WASM plugins.
        "ai.providers.list"
        | "ai.providers.save"
        | "ai.providers.remove"
        | "ai.providers.models"
        | "ai.providers.test"
        | "ai.providers.default"
        | "ai.config.get"
        | "ai.config.set"
        | "ai.key.set"
        | "ai.key.clear"
        | "ai.send"
        | "ai.poll"
        | "ai.stop"
        | "ai.approve"
        | "ai.mcp.list"
        | "ai.mcp.save"
        | "ai.mcp.trust"
        | "ai.mcp.connect"
        | "ai.mcp.disconnect"
        | "ai.mcp.discover"
        | "ai.mcp.auth"
        | "ai.mcp.readResource"
        | "ai.mcp.getPrompt"
        | "plugin.list"
        | "plugin.configure"
        | "plugin.invoke"
        | "plugin.reload" => true,

        // Built-in AeroTab MCP server management & batch execution approval.
        "mcp.status" | "mcp.configure" | "mcp.rotateToken" | "mcp.getToken"
        | "mcp.batchPending" | "mcp.batchApprove" => caps.mcp,

        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denies_privileged_and_secret_read_methods_by_default() {
        let caps = WebCapabilities::default();
        assert!(!is_rpc_allowed("secret.getMaster", &caps));
        assert!(!is_rpc_allowed("session.openLocal", &caps));
        assert!(!is_rpc_allowed("session.openSerial", &caps));
        assert!(!is_rpc_allowed("serial.listPorts", &caps));
        assert!(!is_rpc_allowed("tunnel.open", &caps));
        assert!(!is_rpc_allowed("forwarding.start", &caps));
        assert!(!is_rpc_allowed("nativeTerminal.spawn", &caps));
        assert!(!is_rpc_allowed("remote.openProfile", &caps));
        assert!(!is_rpc_allowed("remoteDesktop.getLocalDrives", &caps));
        assert!(!is_rpc_allowed("remoteDesktop.setLocalDrives", &caps));
        assert!(is_rpc_allowed("remoteDesktop.openProfile", &caps));
        assert!(is_rpc_allowed("remoteDesktop.close", &caps));
        assert!(is_rpc_allowed("remoteDesktop.list", &caps));
        assert!(!is_rpc_allowed("mcp.getToken", &caps));
        assert!(!is_rpc_allowed("plugin.load", &caps));
        assert!(!is_rpc_allowed("sftp.directTransfer", &caps));
        assert!(!is_rpc_allowed("sftp.downloadFile", &caps));
        assert!(!is_rpc_allowed("sftp.uploadFile", &caps));
        assert!(!is_rpc_allowed("sftp.openRemoteEdit", &caps));
        assert!(!is_rpc_allowed("profile.importDetect", &caps));
        assert!(!is_rpc_allowed("unknown.method", &caps));
    }

    #[test]
    fn enables_capability_gated_methods_when_opted_in() {
        let default_caps = WebCapabilities::default();
        assert!(is_rpc_allowed("ai.providers.list", &default_caps));
        assert!(is_rpc_allowed("ai.config.get", &default_caps));
        assert!(is_rpc_allowed("ai.key.set", &default_caps));
        assert!(is_rpc_allowed("ai.mcp.list", &default_caps));
        assert!(is_rpc_allowed("sftp.chmod", &default_caps));
        assert!(is_rpc_allowed("sftp.chmodBatch", &default_caps));
        assert!(is_rpc_allowed("sftp.chown", &default_caps));
        assert!(is_rpc_allowed("sftp.chgrp", &default_caps));
        assert!(is_rpc_allowed("sftp.compress", &default_caps));
        assert!(is_rpc_allowed("sftp.extract", &default_caps));
        assert!(is_rpc_allowed("sftp.copyPaths", &default_caps));
        assert!(is_rpc_allowed("sftp.symlink", &default_caps));
        assert!(is_rpc_allowed("sftp.createFile", &default_caps));
        assert!(is_rpc_allowed("sftp.relayFile", &default_caps));
        assert!(is_rpc_allowed("sftp.cancelTransfer", &default_caps));

        let caps = WebCapabilities {
            local_shell: true,
            serial: true,
            tunnels: true,
            mcp: true,
            desktop: false,
        };
        assert!(is_rpc_allowed("session.openLocal", &caps));
        assert!(is_rpc_allowed("session.openSerial", &caps));
        assert!(is_rpc_allowed("tunnel.open", &caps));
        assert!(is_rpc_allowed("forwarding.start", &caps));
        assert!(is_rpc_allowed("mcp.status", &caps));
        assert!(is_rpc_allowed("mcp.configure", &caps));
        assert!(is_rpc_allowed("mcp.batchPending", &caps));
        // Still denied even with all web opt-ins.
        assert!(!is_rpc_allowed("secret.getMaster", &caps));
        assert!(!is_rpc_allowed("nativeTerminal.spawn", &caps));
        assert!(!is_rpc_allowed("sftp.downloadFile", &caps));
        assert!(!is_rpc_allowed("sftp.uploadFile", &caps));
        assert!(!is_rpc_allowed("sftp.openRemoteEdit", &caps));
    }
}
