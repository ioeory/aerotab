//! Pure-Rust proxy & port-forwarding definitions and endpoint validation.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ssh::tunnel::TunnelKind;

pub type Result<T> = std::result::Result<T, NetworkError>;

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("network storage: {0}")]
    Storage(String),
    #[error("invalid network resource: {0}")]
    Invalid(String),
    #[error("resource is referenced by: {0}")]
    Referenced(String),
}

impl From<serde_json::Error> for NetworkError {
    fn from(e: serde_json::Error) -> Self {
        Self::Storage(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProxyConfig {
    SshJump {
        profile_id: Uuid,
    },
    Socks5 {
        host: String,
        port: u16,
        #[serde(default)]
        vault_entry_id: Option<String>,
    },
    HttpConnect {
        host: String,
        port: u16,
        #[serde(default)]
        vault_entry_id: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyResource {
    pub id: Uuid,
    pub name: String,
    pub config: ProxyConfig,
}

impl ProxyResource {
    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        match &self.config {
            ProxyConfig::SshJump { .. } => Ok(()),
            ProxyConfig::Socks5 {
                host,
                port,
                vault_entry_id,
            }
            | ProxyConfig::HttpConnect {
                host,
                port,
                vault_entry_id,
            } => {
                validate_endpoint(host, *port)?;
                if vault_entry_id
                    .as_ref()
                    .is_some_and(|id| id.trim().is_empty())
                {
                    return Err(NetworkError::Invalid("empty Vault reference".into()));
                }
                Ok(())
            }
        }
    }
}

fn loopback() -> String {
    "127.0.0.1".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForwardingRule {
    pub id: Uuid,
    pub name: String,
    pub profile_id: Uuid,
    pub kind: TunnelKind,
    #[serde(default = "loopback")]
    pub bind_host: String,
    pub bind_port: u16,
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
}

impl ForwardingRule {
    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        self.bind_host
            .parse::<std::net::IpAddr>()
            .map_err(|_| NetworkError::Invalid("bind_host must be an IP address".into()))?;
        if self.kind != TunnelKind::Dynamic {
            validate_endpoint(&self.target_host, self.target_port)?;
        }
        Ok(())
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.len() > 256 {
        Err(NetworkError::Invalid(
            "name required (max 256 bytes)".into(),
        ))
    } else {
        Ok(())
    }
}

pub fn validate_endpoint(host: &str, port: u16) -> Result<()> {
    if host.is_empty()
        || host.len() > 255
        || host
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '@' | '[' | ']'))
        || port == 0
    {
        Err(NetworkError::Invalid(
            "valid host and nonzero port required".into(),
        ))
    } else {
        Ok(())
    }
}
