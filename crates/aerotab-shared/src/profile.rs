//! Pure-Rust connection profile models and reference graph helpers.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ssh::SshProfile;

pub const PROFILE_SCHEMA_VERSION: u32 = 1;

fn default_profile_schema_version() -> u32 {
    PROFILE_SCHEMA_VERSION
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("store: {0}")]
    Sled(String),
    #[error("json: {0}")]
    Json(String),
    #[error("not found")]
    NotFound,
    #[error("invalid resource reference: {0}")]
    Reference(String),
}

impl From<serde_json::Error> for ProfileError {
    fn from(e: serde_json::Error) -> Self {
        ProfileError::Json(e.to_string())
    }
}

/// Remote desktop target (RDP or VNC), optionally reached via SSH tunnel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteDesktopSpec {
    pub host: String,
    #[serde(default = "default_rdp_port")]
    pub port: u16,
    /// When set, a local `-L` forward is opened through this SSH profile id.
    #[serde(default)]
    pub ssh_profile_id: Option<Uuid>,
    #[serde(default)]
    pub local_bind_port: u16,
}

fn default_rdp_port() -> u16 {
    3389
}

/// Connection profile variants (`#[serde(tag)]` wire format).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProfileKind {
    Ssh {
        ssh: SshProfile,
    },
    Rdp {
        rdp: RemoteDesktopSpec,
    },
    Vnc {
        #[serde(rename = "vnc")]
        spec: RemoteDesktopSpec,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    /// Frontend-facing schema marker used for non-breaking metadata
    /// migrations. Older stored profiles default to the current schema.
    #[serde(default = "default_profile_schema_version", rename = "schemaVersion")]
    pub schema_version: u32,
    pub id: Uuid,
    pub name: String,
    /// Optional grouping label for the UI sidebar.
    #[serde(default)]
    pub group: Option<String>,
    /// Searchable labels used by profile picker/sidebar/settings summaries.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional user note shown in profile details and context menus.
    #[serde(default)]
    pub note: Option<String>,
    /// Optional icon metadata. The frontend decides how to render built-in,
    /// emoji, file, or data icons.
    #[serde(default)]
    pub icon: Option<ProfileIcon>,
    /// User-pinned profile, sorted first in UI lists.
    #[serde(default)]
    pub favorite: bool,
    #[serde(flatten)]
    pub spec: ProfileKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileIcon {
    pub kind: String,
    pub value: String,
}

fn ssh_references(ssh: &SshProfile, id: Uuid) -> bool {
    ssh.jump_profile_ids.contains(&id) || ssh.jump_via.iter().any(|hop| ssh_references(hop, id))
}

pub fn profile_dependents(profiles: &[Profile], id: Uuid) -> Vec<String> {
    profiles
        .iter()
        .filter(|p| p.id != id)
        .filter(|p| match &p.spec {
            ProfileKind::Ssh { ssh } => ssh_references(ssh, id),
            ProfileKind::Rdp { rdp } => rdp.ssh_profile_id == Some(id),
            ProfileKind::Vnc { spec } => spec.ssh_profile_id == Some(id),
        })
        .map(|p| format!("{} ({})", p.name, p.id))
        .collect()
}

pub fn vault_dependents(profiles: &[Profile], id: &str) -> Vec<String> {
    fn uses(ssh: &SshProfile, id: &str) -> bool {
        matches!(&ssh.auth, crate::ssh::AuthMethod::VaultRef { entry_id, passphrase_entry_id }
            if entry_id == id || passphrase_entry_id.as_deref() == Some(id))
            || ssh.jump_via.iter().any(|hop| uses(hop, id))
    }
    profiles
        .iter()
        .filter(|p| matches!(&p.spec, ProfileKind::Ssh { ssh } if uses(ssh, id)))
        .map(|p| format!("{} ({})", p.name, p.id))
        .collect()
}

/// Resolve only explicit IDs. Legacy inline snapshots are retained, never name-matched.
pub fn resolve_jump_references(
    ssh: &SshProfile,
    profiles: &[Profile],
    path: &mut Vec<Uuid>,
) -> Result<SshProfile, ProfileError> {
    if path.len() > 32 {
        return Err(ProfileError::Reference(
            "jump chain exceeds 32 levels".into(),
        ));
    }
    if !ssh.jump_profile_ids.is_empty() && !ssh.jump_via.is_empty() {
        return Err(ProfileError::Reference(
            "jump_profile_ids and jump_via are mutually exclusive".into(),
        ));
    }
    let mut resolved = ssh.clone();
    resolved.jump_profile_ids.clear();
    resolved.jump_via.clear();
    for id in &ssh.jump_profile_ids {
        if path.contains(id) {
            return Err(ProfileError::Reference(format!("jump cycle at {id}")));
        }
        let p = profiles
            .iter()
            .find(|p| p.id == *id)
            .ok_or_else(|| ProfileError::Reference(format!("missing jump profile {id}")))?;
        let ProfileKind::Ssh { ssh: hop } = &p.spec else {
            return Err(ProfileError::Reference(format!(
                "jump profile {id} is not SSH"
            )));
        };
        path.push(*id);
        let hop = resolve_jump_references(hop, profiles, path)?;
        path.pop();
        // The transport consumes a flat left-to-right chain.
        resolved.jump_via.extend(hop.jump_via.clone());
        let mut hop = hop;
        hop.jump_via.clear();
        resolved.jump_via.push(hop);
    }
    for hop in &ssh.jump_via {
        resolved
            .jump_via
            .push(resolve_jump_references(hop, profiles, path)?);
    }
    Ok(resolved)
}
