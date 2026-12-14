//! Launch external RDP/VNC clients (optionally after SSH local forward).

use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("unsupported remote kind: {0}")]
    UnsupportedKind(String),
    #[error("invalid remote address: {0}")]
    InvalidAddress(String),
    #[error("launch failed: {0}")]
    Launch(String),
}

/// Validates a `host:port` (or `[ipv6]:port`) remote target string.
pub fn validate_address(address: &str) -> Result<(), RemoteError> {
    if address.is_empty()
        || address.starts_with('-')
        || address.chars().any(|ch| {
            ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '\\' | '@' | '?' | '#')
        })
    {
        return Err(RemoteError::InvalidAddress(
            "address contains disallowed characters".into(),
        ));
    }
    let (host, port_str) = if let Some(rest) = address.strip_prefix('[') {
        let Some((ip, port_part)) = rest.split_once("]:") else {
            return Err(RemoteError::InvalidAddress(
                "expected [ipv6]:port address".into(),
            ));
        };
        if ip.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(RemoteError::InvalidAddress("invalid IPv6 host".into()));
        }
        (ip, port_part)
    } else {
        let Some((host, port_part)) = address.rsplit_once(':') else {
            return Err(RemoteError::InvalidAddress(
                "expected host:port address".into(),
            ));
        };
        if host.is_empty()
            || host.starts_with('-')
            || host.contains(':')
            || !host
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        {
            return Err(RemoteError::InvalidAddress("invalid host".into()));
        }
        (host, port_part)
    };
    let _ = host;
    let port: u16 = port_str
        .parse()
        .map_err(|_| RemoteError::InvalidAddress("invalid port".into()))?;
    if port == 0 {
        return Err(RemoteError::InvalidAddress("port must be non-zero".into()));
    }
    Ok(())
}

/// Spawns the platform viewer for `kind` (`rdp` or `vnc`) targeting `address` (`host:port`).
pub fn launch_viewer(kind: &str, address: &str) -> Result<(), RemoteError> {
    validate_address(address)?;
    let kind = kind.to_ascii_lowercase();
    match kind.as_str() {
        "rdp" => launch_rdp(address),
        "vnc" => launch_vnc(address),
        other => Err(RemoteError::UnsupportedKind(other.to_string())),
    }
}

fn launch_rdp(address: &str) -> Result<(), RemoteError> {
    #[cfg(target_os = "windows")]
    {
        Command::new("mstsc")
            .arg(format!("/v:{address}"))
            .spawn()
            .map_err(|e| RemoteError::Launch(e.to_string()))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "macos")]
        {
            let status = Command::new("open")
                .args(["-a", "Microsoft Remote Desktop"])
                .status()
                .map_err(|e| RemoteError::Launch(e.to_string()))?;
            if status.success() {
                return Ok(());
            }
        }
        if Command::new("xfreerdp")
            .args([format!("/v:{address}")])
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
        Command::new("remmina")
            .args(["-c", &format!("rdp://{address}")])
            .spawn()
            .map_err(|e| RemoteError::Launch(format!("xfreerdp/remmina: {e}")))?;
        Ok(())
    }
}

fn launch_vnc(address: &str) -> Result<(), RemoteError> {
    let host_port = address.replace(':', "_");
    #[cfg(target_os = "macos")]
    {
        if Command::new("open")
            .args(["-a", "Screen Sharing", &format!("vnc://{address}")])
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
    }
    if Command::new("vncviewer")
        .args(["--", address])
        .spawn()
        .is_ok()
    {
        return Ok(());
    }
    Command::new("xtightvncviewer")
        .args(["--", address])
        .spawn()
        .map_err(|e| RemoteError::Launch(format!("vncviewer: {e}; tried host {host_port}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_address_accepts_hosts_and_rejects_option_injection() {
        for ok in ["127.0.0.1:3389", "db-01.internal:5901", "[::1]:5900"] {
            assert!(validate_address(ok).is_ok(), "expected ok for {ok}");
        }
        for bad in [
            "",
            "-via=evil:5900",
            "host/path:5900",
            "user@host:5900",
            "host:0",
            "host:abc",
            "host:5900 -passwd x",
            "host:5900\n",
            "host",
        ] {
            assert!(
                validate_address(bad).is_err(),
                "expected rejection for {bad}"
            );
        }
    }
}
