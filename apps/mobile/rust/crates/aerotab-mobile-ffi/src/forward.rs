//! Local port forwarding rule CRUD + live SSH tunnel manager (-L / -R / -D).

use std::sync::Arc;

use uuid::Uuid;

use aerotab_shared::ssh::tunnel::{TunnelKind, TunnelManager, TunnelMeta, TunnelOpenRequest};
use aerotab_shared::ssh::HostKeyVerifier;

use crate::profiles::resolve_connectable_ssh_profile;
use crate::storage::{MobileDb, StorageError};
use crate::vault::MobileVault;

#[derive(Debug, Clone, uniffi::Record)]
pub struct ForwardingRuleRecord {
    pub id: String,
    pub name: String,
    pub profile_id: String,
    /// One of `"local"`, `"remote"`, `"dynamic"`.
    pub kind: String,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ActiveTunnelInfo {
    pub id: String,
    pub kind: String,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub ssh_host: String,
    pub ssh_user: String,
    pub status: String,
    pub error: Option<String>,
}

impl From<TunnelMeta> for ActiveTunnelInfo {
    fn from(m: TunnelMeta) -> Self {
        let kind = match m.kind {
            TunnelKind::Local => "local",
            TunnelKind::Remote => "remote",
            TunnelKind::Dynamic => "dynamic",
        }
        .to_string();
        Self {
            id: m.id.to_string(),
            kind,
            bind_host: m.bind_host,
            bind_port: m.bind_port,
            target_host: m.target_host,
            target_port: m.target_port,
            ssh_host: m.ssh_host,
            ssh_user: m.ssh_user,
            status: m.status,
            error: m.error,
        }
    }
}

pub fn list_forwarding_rules(
    db: &Arc<MobileDb>,
) -> Result<Vec<ForwardingRuleRecord>, StorageError> {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn.prepare(
        "SELECT id, name, profile_id, kind, bind_host, bind_port, target_host, target_port
         FROM forwarding_rules
         ORDER BY name ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(ForwardingRuleRecord {
            id: row.get(0)?,
            name: row.get(1)?,
            profile_id: row.get(2)?,
            kind: row.get(3)?,
            bind_host: row.get(4)?,
            bind_port: row.get::<_, i64>(5)? as u16,
            target_host: row.get(6)?,
            target_port: row.get::<_, i64>(7)? as u16,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn upsert_forwarding_rule(
    db: &Arc<MobileDb>,
    mut rule: ForwardingRuleRecord,
) -> Result<ForwardingRuleRecord, StorageError> {
    if rule.id.trim().is_empty() {
        rule.id = Uuid::new_v4().to_string();
    }
    let _ = parse_tunnel_kind(&rule.kind).map_err(StorageError::Corrupt)?;
    let conn = db.conn.lock().unwrap();
    conn.execute(
        "INSERT INTO forwarding_rules
         (id, name, profile_id, kind, bind_host, bind_port, target_host, target_port)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET
           name=excluded.name,
           profile_id=excluded.profile_id,
           kind=excluded.kind,
           bind_host=excluded.bind_host,
           bind_port=excluded.bind_port,
           target_host=excluded.target_host,
           target_port=excluded.target_port",
        rusqlite::params![
            rule.id,
            rule.name,
            rule.profile_id,
            rule.kind,
            rule.bind_host,
            i64::from(rule.bind_port),
            rule.target_host,
            i64::from(rule.target_port),
        ],
    )?;
    Ok(rule)
}

pub fn delete_forwarding_rule(db: &Arc<MobileDb>, id: &str) -> Result<(), StorageError> {
    let conn = db.conn.lock().unwrap();
    conn.execute("DELETE FROM forwarding_rules WHERE id = ?1", [id])?;
    Ok(())
}

pub async fn start_forward_rule(
    db: &Arc<MobileDb>,
    vault: &Arc<MobileVault>,
    manager: &Arc<TunnelManager>,
    rule: &ForwardingRuleRecord,
    verifier: Option<Arc<dyn HostKeyVerifier>>,
) -> Result<ActiveTunnelInfo, String> {
    let profile_id =
        Uuid::parse_str(&rule.profile_id).map_err(|e| format!("invalid profile_id: {e}"))?;
    let (_p, ssh) = resolve_connectable_ssh_profile(db, Some(vault.as_ref()), profile_id).await?;
    let kind = parse_tunnel_kind(&rule.kind)?;
    let meta = manager
        .open_with_verifier(
            TunnelOpenRequest {
                profile: ssh,
                kind,
                bind_host: rule.bind_host.clone(),
                bind_port: rule.bind_port,
                target_host: rule.target_host.clone(),
                target_port: rule.target_port,
            },
            None,
            verifier,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(ActiveTunnelInfo::from(meta))
}

pub async fn stop_forward(manager: &Arc<TunnelManager>, tunnel_id: &str) -> Result<bool, String> {
    let id = Uuid::parse_str(tunnel_id).map_err(|e| format!("invalid tunnel_id: {e}"))?;
    Ok(manager.close(id).await)
}

pub async fn list_active_forwards(manager: &Arc<TunnelManager>) -> Vec<ActiveTunnelInfo> {
    manager
        .list()
        .await
        .into_iter()
        .map(ActiveTunnelInfo::from)
        .collect()
}

fn parse_tunnel_kind(kind: &str) -> Result<TunnelKind, String> {
    match kind {
        "local" => Ok(TunnelKind::Local),
        "remote" => Ok(TunnelKind::Remote),
        "dynamic" => Ok(TunnelKind::Dynamic),
        other => Err(format!("invalid tunnel kind: {other}")),
    }
}
