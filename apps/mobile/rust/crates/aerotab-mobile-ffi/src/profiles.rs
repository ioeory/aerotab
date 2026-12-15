//! Profile CRUD with lossless desktop JSON preservation and mobile compatibility checks.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use chrono::Utc;
use serde_json::{Map, Value};
use uuid::Uuid;

use aerotab_shared::profile::{resolve_jump_references, Profile, ProfileKind};
use aerotab_shared::ssh::vault_resolve::{hash_key_path, resolve_profile_with_local_overrides};
use aerotab_shared::ssh::{AuthMethod, SshProfile};
use aerotab_shared::vault::VaultLookup;

use crate::storage::{MobileDb, StorageError};

#[derive(Debug, Clone, uniffi::Enum)]
pub enum ProfileCompatibility {
    Ready,
    NeedsLocalKeyOverride {
        key_path_hash: String,
        key_path_display: String,
    },
    AgentUnavailable,
    UnsupportedProxy,
    ExternalRemoteDesktop,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub group: Option<String>,
    pub tags: Vec<String>,
    pub note: Option<String>,
    pub favorite: bool,
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub auth_kind: String,
    pub vault_entry_id: Option<String>,
    pub passphrase_entry_id: Option<String>,
    pub key_path: Option<String>,
    pub has_jump_chain: bool,
    pub compatibility: ProfileCompatibility,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SshProfileDraft {
    pub id: Option<String>,
    pub name: String,
    pub group: Option<String>,
    pub tags: Vec<String>,
    pub note: Option<String>,
    pub favorite: bool,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// One of `"password"`, `"vault_ref"`, `"public_key"`, `"agent"`.
    pub auth_kind: String,
    pub password_secret: Option<String>,
    pub vault_entry_id: Option<String>,
    pub passphrase_entry_id: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteDesktopProfileDraft {
    pub id: Option<String>,
    pub name: String,
    pub group: Option<String>,
    pub tags: Vec<String>,
    pub note: Option<String>,
    pub favorite: bool,
    /// `"rdp"` or `"vnc"`.
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password_secret: Option<String>,
    pub vault_entry_id: Option<String>,
    pub ignore_cert: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HostGroupNode {
    pub group_name: Option<String>,
    pub profile_ids: Vec<String>,
}

pub fn list_raw_profiles(db: &Arc<MobileDb>) -> Result<Vec<(String, String, i64)>, StorageError> {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn.prepare("SELECT id, raw_json, updated_at_ms FROM profiles")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn load_parsed_profiles(db: &Arc<MobileDb>) -> Result<Vec<(Profile, i64)>, StorageError> {
    let raws = list_raw_profiles(db)?;
    let mut out = Vec::with_capacity(raws.len());
    for (_id, raw, updated_at) in raws {
        if let Ok(p) = serde_json::from_str::<Profile>(&raw) {
            out.push((p, updated_at));
        }
    }
    Ok(out)
}

pub fn list_profile_summaries(db: &Arc<MobileDb>) -> Result<Vec<ProfileSummary>, StorageError> {
    let overrides = db.load_key_overrides()?;
    let mut parsed = load_parsed_profiles(db)?;
    parsed.sort_by(|(a, _), (b, _)| {
        b.favorite
            .cmp(&a.favorite)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let mut out = Vec::with_capacity(parsed.len());
    for (p, updated_at) in parsed {
        out.push(to_summary(&p, updated_at, &overrides));
    }
    Ok(out)
}

pub fn group_profile_summaries(summaries: &[ProfileSummary]) -> Vec<HostGroupNode> {
    let mut by_group: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
    for s in summaries {
        let g = s
            .group
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToString::to_string);
        by_group.entry(g).or_default().push(s.id.clone());
    }
    by_group
        .into_iter()
        .map(|(group_name, profile_ids)| HostGroupNode {
            group_name,
            profile_ids,
        })
        .collect()
}

pub fn get_raw_profile(db: &Arc<MobileDb>, id: &str) -> Result<Option<String>, StorageError> {
    let conn = db.conn.lock().unwrap();
    match conn.query_row("SELECT raw_json FROM profiles WHERE id = ?1", [id], |row| {
        row.get::<_, String>(0)
    }) {
        Ok(raw) => Ok(Some(raw)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn upsert_raw_profile(
    db: &Arc<MobileDb>,
    id: &str,
    raw_json: &str,
    updated_at_ms: i64,
    clear_tombstone: bool,
) -> Result<(), StorageError> {
    let conn = db.conn.lock().unwrap();
    conn.execute(
        "INSERT INTO profiles (id, raw_json, updated_at_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET raw_json=excluded.raw_json, updated_at_ms=excluded.updated_at_ms",
        rusqlite::params![id, raw_json, updated_at_ms],
    )?;
    if clear_tombstone {
        conn.execute("DELETE FROM profile_deletions WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// Upsert an SSH profile from mobile UI while preserving any existing desktop-only fields in `raw_json`.
pub fn upsert_ssh_profile_lossless(
    db: &Arc<MobileDb>,
    draft: SshProfileDraft,
) -> Result<ProfileSummary, StorageError> {
    let uuid = match draft.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            Uuid::parse_str(raw).map_err(|e| StorageError::Corrupt(format!("invalid uuid: {e}")))?
        }
        None => Uuid::new_v4(),
    };
    let id_str = uuid.to_string();
    let existing_raw = get_raw_profile(db, &id_str)?;

    let mut root_obj: Map<String, Value> = match existing_raw.as_deref() {
        Some(raw) => serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default(),
        None => Map::new(),
    };

    if !root_obj.contains_key("schemaVersion") {
        root_obj.insert("schemaVersion".into(), Value::from(1));
    }
    root_obj.insert("id".into(), Value::String(id_str.clone()));
    root_obj.insert("name".into(), Value::String(draft.name));
    match draft
        .group
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(g) => {
            root_obj.insert("group".into(), Value::String(g.to_string()));
        }
        None => {
            root_obj.remove("group");
        }
    }
    root_obj.insert(
        "tags".into(),
        Value::Array(draft.tags.into_iter().map(Value::String).collect()),
    );
    match draft
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(n) => {
            root_obj.insert("note".into(), Value::String(n.to_string()));
        }
        None => {
            root_obj.remove("note");
        }
    }
    root_obj.insert("favorite".into(), Value::Bool(draft.favorite));
    root_obj.insert("kind".into(), Value::String("ssh".into()));

    let mut ssh_obj: Map<String, Value> = root_obj
        .get("ssh")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    ssh_obj.insert("host".into(), Value::String(draft.host));
    ssh_obj.insert("port".into(), Value::from(draft.port));
    ssh_obj.insert("user".into(), Value::String(draft.user));

    let auth_value = match draft.auth_kind.as_str() {
        "vault_ref" => serde_json::to_value(AuthMethod::VaultRef {
            entry_id: draft
                .vault_entry_id
                .ok_or_else(|| StorageError::Corrupt("vault_entry_id required".into()))?,
            passphrase_entry_id: draft.passphrase_entry_id,
        })
        .map_err(|e| StorageError::Corrupt(e.to_string()))?,
        "password" => serde_json::to_value(AuthMethod::Password {
            secret: draft.password_secret.unwrap_or_default(),
        })
        .map_err(|e| StorageError::Corrupt(e.to_string()))?,
        "agent" => serde_json::to_value(AuthMethod::Agent)
            .map_err(|e| StorageError::Corrupt(e.to_string()))?,
        "public_key" => {
            // Preserve existing desktop PublicKey struct unchanged when untouched.
            ssh_obj
                .get("auth")
                .cloned()
                .ok_or_else(|| StorageError::Corrupt("missing desktop public key auth".into()))?
        }
        other => {
            return Err(StorageError::Corrupt(format!(
                "unsupported auth_kind: {other}"
            )))
        }
    };
    ssh_obj.insert("auth".into(), auth_value);
    if !ssh_obj.contains_key("jump_via") {
        ssh_obj.insert("jump_via".into(), Value::Array(Vec::new()));
    }
    root_obj.insert("ssh".into(), Value::Object(ssh_obj));

    let raw_json = serde_json::to_string(&Value::Object(root_obj))
        .map_err(|e| StorageError::Corrupt(e.to_string()))?;
    let parsed: Profile =
        serde_json::from_str(&raw_json).map_err(|e| StorageError::Corrupt(e.to_string()))?;
    let now_ms = Utc::now().timestamp_millis();
    upsert_raw_profile(db, &id_str, &raw_json, now_ms, true)?;

    let overrides = db.load_key_overrides()?;
    Ok(to_summary(&parsed, now_ms, &overrides))
}

pub fn delete_profile(db: &Arc<MobileDb>, id: &str, now_ms: i64) -> Result<(), StorageError> {
    let conn = db.conn.lock().unwrap();
    conn.execute("DELETE FROM profiles WHERE id = ?1", [id])?;
    conn.execute(
        "INSERT INTO profile_deletions (id, deleted_at_ms) VALUES (?1, ?2)
         ON CONFLICT(id) DO UPDATE SET deleted_at_ms=excluded.deleted_at_ms",
        rusqlite::params![id, now_ms],
    )?;
    Ok(())
}

pub fn delete_synced_profile(db: &Arc<MobileDb>, id: &str) -> Result<(), StorageError> {
    let conn = db.conn.lock().unwrap();
    conn.execute("DELETE FROM profiles WHERE id = ?1", [id])?;
    conn.execute("DELETE FROM profile_deletions WHERE id = ?1", [id])?;
    Ok(())
}

pub fn list_profile_deletions(db: &Arc<MobileDb>) -> Result<Vec<(String, i64)>, StorageError> {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn.prepare("SELECT id, deleted_at_ms FROM profile_deletions")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn ack_profile_deletion(db: &Arc<MobileDb>, id: &str) -> Result<(), StorageError> {
    let conn = db.conn.lock().unwrap();
    conn.execute("DELETE FROM profile_deletions WHERE id = ?1", [id])?;
    Ok(())
}

/// Resolve an SSH profile ready for `aerotab_shared::ssh` (jump references, fail-closed proxy check, local key overrides, VaultRef resolution).
pub async fn resolve_connectable_ssh_profile<V: VaultLookup + ?Sized>(
    db: &Arc<MobileDb>,
    vault: Option<&V>,
    profile_id: Uuid,
) -> Result<(Profile, SshProfile), String> {
    let all: Vec<Profile> = load_parsed_profiles(db)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    let profile = all
        .iter()
        .find(|p| p.id == profile_id)
        .cloned()
        .ok_or_else(|| format!("profile {profile_id} not found"))?;

    let mut ssh = match &profile.spec {
        ProfileKind::Ssh { ssh } => ssh.clone(),
        ProfileKind::Rdp { .. } | ProfileKind::Vnc { .. } => {
            return Err("RDP/VNC profiles are not directly connectable on mobile".into());
        }
    };
    if ssh.proxy_id.is_some() {
        return Err("SOCKS/HTTP proxy_id is not yet supported on mobile".into());
    }
    let mut jump_trail = vec![profile_id];
    ssh = resolve_jump_references(&ssh, &all, &mut jump_trail)
        .map_err(|e| format!("jump chain error: {e}"))?;
    check_fail_closed_hops(&ssh)?;

    let overrides = db.load_key_overrides().map_err(|e| e.to_string())?;
    resolve_profile_with_local_overrides(vault, profile_id, &mut ssh, &overrides)
        .await
        .map_err(|e| e.to_string())?;

    Ok((profile, ssh))
}

fn check_fail_closed_hops(ssh: &SshProfile) -> Result<(), String> {
    if ssh.proxy_id.is_some() && ssh.resolved_proxy.is_none() {
        return Err("SOCKS/HTTP proxy_id is not yet supported on mobile".into());
    }
    for hop in &ssh.jump_via {
        check_fail_closed_hops(hop)?;
    }
    Ok(())
}

pub fn to_summary(
    profile: &Profile,
    updated_at_ms: i64,
    overrides: &HashMap<(Uuid, String), aerotab_shared::ssh::vault_resolve::LocalKeyOverride>,
) -> ProfileSummary {
    match &profile.spec {
        ProfileKind::Ssh { ssh } => {
            let (auth_kind, vault_entry_id, passphrase_entry_id, key_path, compat) =
                inspect_ssh_compat(profile.id, ssh, overrides);
            ProfileSummary {
                id: profile.id.to_string(),
                name: profile.name.clone(),
                group: profile.group.clone(),
                tags: profile.tags.clone(),
                note: profile.note.clone(),
                favorite: profile.favorite,
                kind: "ssh".into(),
                host: ssh.host.clone(),
                port: ssh.port,
                user: Some(ssh.user.clone()),
                auth_kind,
                vault_entry_id,
                passphrase_entry_id,
                key_path,
                has_jump_chain: !ssh.jump_via.is_empty() || !ssh.jump_profile_ids.is_empty(),
                compatibility: compat,
                updated_at_ms,
            }
        }
        ProfileKind::Rdp { rdp } => ProfileSummary {
            id: profile.id.to_string(),
            name: profile.name.clone(),
            group: profile.group.clone(),
            tags: profile.tags.clone(),
            note: profile.note.clone(),
            favorite: profile.favorite,
            kind: "rdp".into(),
            host: rdp.host.clone(),
            port: rdp.port,
            user: (!rdp.username.is_empty()).then(|| rdp.username.clone()),
            auth_kind: if rdp.vault_entry_id.is_some() {
                "vault_ref".into()
            } else if rdp.password.as_deref().is_some_and(|p| !p.is_empty()) {
                "password".into()
            } else {
                "prompt".into()
            },
            vault_entry_id: rdp.vault_entry_id.clone(),
            passphrase_entry_id: None,
            key_path: None,
            has_jump_chain: rdp.ssh_profile_id.is_some(),
            compatibility: ProfileCompatibility::Ready,
            updated_at_ms,
        },
        ProfileKind::Vnc { spec } => ProfileSummary {
            id: profile.id.to_string(),
            name: profile.name.clone(),
            group: profile.group.clone(),
            tags: profile.tags.clone(),
            note: profile.note.clone(),
            favorite: profile.favorite,
            kind: "vnc".into(),
            host: spec.host.clone(),
            port: spec.port,
            user: (!spec.username.is_empty()).then(|| spec.username.clone()),
            auth_kind: if spec.vault_entry_id.is_some() {
                "vault_ref".into()
            } else if spec.password.as_deref().is_some_and(|p| !p.is_empty()) {
                "password".into()
            } else {
                "prompt".into()
            },
            vault_entry_id: spec.vault_entry_id.clone(),
            passphrase_entry_id: None,
            key_path: None,
            has_jump_chain: spec.ssh_profile_id.is_some(),
            compatibility: ProfileCompatibility::Ready,
            updated_at_ms,
        },
    }
}

/// Upsert an RDP/VNC profile from mobile UI while preserving any existing desktop-only fields.
pub fn upsert_remote_profile_lossless(
    db: &Arc<MobileDb>,
    draft: RemoteDesktopProfileDraft,
) -> Result<ProfileSummary, StorageError> {
    let kind_norm = draft.kind.trim().to_ascii_lowercase();
    if kind_norm != "rdp" && kind_norm != "vnc" {
        return Err(StorageError::Corrupt(format!(
            "unsupported remote desktop kind: {}",
            draft.kind
        )));
    }
    let uuid = match draft.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            Uuid::parse_str(raw).map_err(|e| StorageError::Corrupt(format!("invalid uuid: {e}")))?
        }
        None => Uuid::new_v4(),
    };
    let id_str = uuid.to_string();
    let existing_raw = get_raw_profile(db, &id_str)?;

    let mut root_obj: Map<String, Value> = match existing_raw.as_deref() {
        Some(raw) => serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default(),
        None => Map::new(),
    };

    if !root_obj.contains_key("schemaVersion") {
        root_obj.insert("schemaVersion".into(), Value::from(1));
    }
    root_obj.insert("id".into(), Value::String(id_str.clone()));
    root_obj.insert("name".into(), Value::String(draft.name.trim().to_string()));
    match draft
        .group
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(g) => {
            root_obj.insert("group".into(), Value::String(g.to_string()));
        }
        None => {
            root_obj.remove("group");
        }
    }
    root_obj.insert(
        "tags".into(),
        Value::Array(
            draft
                .tags
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .map(Value::String)
                .collect(),
        ),
    );
    match draft
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(n) => {
            root_obj.insert("note".into(), Value::String(n.to_string()));
        }
        None => {
            root_obj.remove("note");
        }
    }
    root_obj.insert("favorite".into(), Value::Bool(draft.favorite));
    root_obj.insert("kind".into(), Value::String(kind_norm.clone()));
    root_obj.remove("ssh");

    let spec_key = if kind_norm == "rdp" { "rdp" } else { "spec" };
    let other_key = if kind_norm == "rdp" { "spec" } else { "rdp" };
    root_obj.remove(other_key);

    let mut spec_obj: Map<String, Value> = root_obj
        .get(spec_key)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    spec_obj.insert("host".into(), Value::String(draft.host.trim().to_string()));
    let default_port = if kind_norm == "rdp" { 3389 } else { 5900 };
    spec_obj.insert(
        "port".into(),
        Value::from(if draft.port == 0 {
            default_port
        } else {
            draft.port
        }),
    );
    match draft
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(u) => {
            spec_obj.insert("username".into(), Value::String(u.to_string()));
        }
        None => {
            spec_obj.remove("username");
        }
    }
    match draft
        .vault_entry_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(vid) => {
            spec_obj.insert("vault_entry_id".into(), Value::String(vid.to_string()));
        }
        None => {
            spec_obj.remove("vault_entry_id");
        }
    }
    match draft.password_secret {
        Some(pw) if !pw.is_empty() => {
            spec_obj.insert("password".into(), Value::String(pw));
        }
        Some(_) => {
            spec_obj.remove("password");
        }
        None => {}
    }
    spec_obj.insert("ignore_cert".into(), Value::Bool(draft.ignore_cert));
    root_obj.insert(spec_key.into(), Value::Object(spec_obj));

    let raw_json = serde_json::to_string(&Value::Object(root_obj))
        .map_err(|e| StorageError::Corrupt(e.to_string()))?;
    let parsed: Profile = serde_json::from_str(&raw_json)
        .map_err(|e| StorageError::Corrupt(format!("invalid remote profile: {e}")))?;
    let now = Utc::now().timestamp_millis();
    upsert_raw_profile(db, &id_str, &raw_json, now, true)?;
    let overrides = db.load_key_overrides()?;
    Ok(to_summary(&parsed, now, &overrides))
}

fn inspect_ssh_compat(
    profile_id: Uuid,
    ssh: &SshProfile,
    overrides: &HashMap<(Uuid, String), aerotab_shared::ssh::vault_resolve::LocalKeyOverride>,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    ProfileCompatibility,
) {
    if ssh.proxy_id.is_some() {
        return (
            "proxy".into(),
            None,
            None,
            None,
            ProfileCompatibility::UnsupportedProxy,
        );
    }
    match &ssh.auth {
        AuthMethod::Password { .. } => (
            "password".into(),
            None,
            None,
            None,
            ProfileCompatibility::Ready,
        ),
        AuthMethod::VaultRef {
            entry_id,
            passphrase_entry_id,
        } => (
            "vault_ref".into(),
            Some(entry_id.clone()),
            passphrase_entry_id.clone(),
            None,
            ProfileCompatibility::Ready,
        ),
        AuthMethod::PublicKey { key_path, .. } => {
            let hash = hash_key_path(key_path);
            let display = key_path.to_string_lossy().into_owned();
            if let Some(ovr) = overrides.get(&(profile_id, hash.clone())) {
                (
                    "public_key".into(),
                    Some(ovr.entry_id.clone()),
                    ovr.passphrase_entry_id.clone(),
                    Some(display),
                    ProfileCompatibility::Ready,
                )
            } else {
                (
                    "public_key".into(),
                    None,
                    None,
                    Some(display.clone()),
                    ProfileCompatibility::NeedsLocalKeyOverride {
                        key_path_hash: hash,
                        key_path_display: display,
                    },
                )
            }
        }
        AuthMethod::Agent => {
            if let Some(ovr) = overrides.get(&(profile_id, "__agent__".to_string())) {
                (
                    "agent".into(),
                    Some(ovr.entry_id.clone()),
                    ovr.passphrase_entry_id.clone(),
                    None,
                    ProfileCompatibility::Ready,
                )
            } else {
                (
                    "agent".into(),
                    None,
                    None,
                    None,
                    ProfileCompatibility::AgentUnavailable,
                )
            }
        }
        AuthMethod::PrivateKeyMemory { .. } => (
            "memory_key".into(),
            None,
            None,
            None,
            ProfileCompatibility::Ready,
        ),
    }
}
