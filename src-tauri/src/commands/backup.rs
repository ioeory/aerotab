use super::*;
use crate::profile::{Profile, ProfileKind};
use crate::ssh::{AuthMethod, SshProfile};
use crate::sync::bridge::is_local_only_key;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

const BACKUP_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupNotesPayload {
    #[serde(default)]
    pub notes: Vec<Value>,
    #[serde(default)]
    pub folders: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupBundle {
    pub schema_version: u32,
    #[serde(default = "default_app_name")]
    pub app: String,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub exported_at: u64,
    #[serde(default)]
    pub redacted_secrets: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkeys: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Vec<Profile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<BackupNotesPayload>,
}

fn default_app_name() -> String {
    "AeroTab".into()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportParams {
    #[serde(default = "default_true")]
    include_settings: bool,
    #[serde(default = "default_true")]
    include_hotkeys: bool,
    #[serde(default = "default_true")]
    include_profiles: bool,
    #[serde(default = "default_true")]
    include_notes: bool,
    #[serde(default)]
    include_secrets: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewParams {
    bundle: Value,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
enum ImportMode {
    #[default]
    Merge,
    Overwrite,
    Replace,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportParams {
    bundle: Value,
    #[serde(default = "default_true")]
    include_settings: bool,
    #[serde(default = "default_true")]
    include_hotkeys: bool,
    #[serde(default = "default_true")]
    include_profiles: bool,
    #[serde(default = "default_true")]
    include_notes: bool,
    #[serde(default)]
    mode: ImportMode,
}

fn redact_ssh_profile(ssh: &mut SshProfile) {
    match &mut ssh.auth {
        AuthMethod::Password { secret } => {
            secret.clear();
        }
        AuthMethod::PublicKey { passphrase, .. } => {
            *passphrase = None;
        }
        AuthMethod::PrivateKeyMemory { pem, passphrase } => {
            pem.clear();
            *passphrase = None;
        }
        AuthMethod::Agent | AuthMethod::VaultRef { .. } => {}
    }
    for hop in &mut ssh.jump_via {
        redact_ssh_profile(hop);
    }
}

fn redact_profile(profile: &mut Profile) {
    match &mut profile.spec {
        ProfileKind::Ssh { ssh } => redact_ssh_profile(ssh),
        ProfileKind::Rdp { rdp } => {
            rdp.password = None;
        }
        ProfileKind::Vnc { spec } => {
            spec.password = None;
        }
    }
}

fn parse_bundle(raw: Value) -> Result<BackupBundle, RpcError> {
    let bundle: BackupBundle = serde_json::from_value(raw)
        .map_err(|e| invalid_params(format!("invalid backup bundle: {e}")))?;
    if bundle.schema_version != BACKUP_SCHEMA_VERSION {
        return Err(invalid_params(format!(
            "unsupported backup schemaVersion: {} (expected {BACKUP_SCHEMA_VERSION})",
            bundle.schema_version
        )));
    }
    Ok(bundle)
}

/// Order folders so parents always precede children before `notes.putFolder`.
fn sort_folders_topologically(folders: &[Value]) -> Vec<Value> {
    let mut remaining: Vec<Value> = folders.to_vec();
    let mut ordered = Vec::with_capacity(remaining.len());
    let mut placed: HashSet<String> = HashSet::new();
    let known_ids: HashSet<String> = remaining
        .iter()
        .filter_map(|f| f.get("id").and_then(Value::as_str).map(String::from))
        .collect();

    while !remaining.is_empty() {
        let mut next_remaining = Vec::new();
        let mut progressed = false;
        for folder in remaining {
            let parent_id = folder.get("parent_id").and_then(Value::as_str);
            let parent_ready = match parent_id {
                None => true,
                Some(pid) => placed.contains(pid) || !known_ids.contains(pid),
            };
            if parent_ready {
                if let Some(id) = folder.get("id").and_then(Value::as_str) {
                    placed.insert(id.to_string());
                }
                ordered.push(folder);
                progressed = true;
            } else {
                next_remaining.push(folder);
            }
        }
        if !progressed {
            ordered.extend(next_remaining);
            break;
        }
        remaining = next_remaining;
    }
    ordered
}

pub(super) fn register_backup(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        let st = state.clone();
        dispatcher.register("backup.export", move |params| {
            let st = st.clone();
            async move {
                let p: ExportParams = if params.is_null() {
                    serde_json::from_value(json!({})).map_err(|e| invalid_params(e.to_string()))?
                } else {
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?
                };

                let mut settings_map: Option<BTreeMap<String, Value>> = None;
                let mut hotkeys_val: Option<Value> = None;

                if p.include_settings || p.include_hotkeys {
                    if let Some(store) = st.settings.lock().await.clone() {
                        let entries = store.all().map_err(|e| internal(e.to_string()))?;
                        let mut map = BTreeMap::new();
                        for mut entry in entries {
                            if is_local_only_key(&entry.key) {
                                continue;
                            }
                            if entry.key == "hotkeys" {
                                if p.include_hotkeys {
                                    hotkeys_val = Some(entry.value);
                                }
                                continue;
                            }
                            if p.include_settings {
                                settings::redact_settings_entry(&entry.key, &mut entry.value);
                                map.insert(entry.key, entry.value);
                            }
                        }
                        if p.include_settings {
                            settings_map = Some(map);
                        }
                    } else if p.include_settings {
                        settings_map = Some(BTreeMap::new());
                    }
                }

                let profiles_list = if p.include_profiles {
                    let mut list = match st.profiles.lock().await.clone() {
                        Some(store) => store.list().await.map_err(|e| internal(e.to_string()))?,
                        None => Vec::new(),
                    };
                    if !p.include_secrets {
                        for profile in &mut list {
                            redact_profile(profile);
                        }
                    }
                    Some(list)
                } else {
                    None
                };

                let notes_payload = if p.include_notes {
                    match st.get_or_open_notes().await.map_err(internal)? {
                        Some(notes_store) => {
                            let snap =
                                crate::notes::dispatch(&notes_store, "notes.list", json!({}), &[])
                                    .map_err(internal)?;
                            Some(BackupNotesPayload {
                                notes: snap["notes"].as_array().cloned().unwrap_or_default(),
                                folders: snap["folders"].as_array().cloned().unwrap_or_default(),
                            })
                        }
                        None => Some(BackupNotesPayload {
                            notes: Vec::new(),
                            folders: Vec::new(),
                        }),
                    }
                } else {
                    None
                };

                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);

                let counts = json!({
                    "settings": settings_map.as_ref().map_or(0, BTreeMap::len),
                    "hotkeys": usize::from(hotkeys_val.is_some()),
                    "profiles": profiles_list.as_ref().map_or(0, Vec::len),
                    "notes": notes_payload.as_ref().map_or(0, |n| n.notes.len()),
                    "folders": notes_payload.as_ref().map_or(0, |n| n.folders.len()),
                });

                let bundle = BackupBundle {
                    schema_version: BACKUP_SCHEMA_VERSION,
                    app: default_app_name(),
                    app_version: env!("CARGO_PKG_VERSION").to_string(),
                    exported_at: now_ms,
                    redacted_secrets: !p.include_secrets,
                    settings: settings_map,
                    hotkeys: hotkeys_val,
                    profiles: profiles_list,
                    notes: notes_payload,
                };

                Ok(json!({
                    "bundle": bundle,
                    "counts": counts,
                }))
            }
        });
    }

    {
        let st = state.clone();
        dispatcher.register("backup.preview", move |params| {
            let st = st.clone();
            async move {
                let p: PreviewParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let bundle = parse_bundle(p.bundle)?;

                let existing_settings_keys: HashSet<String> = match st.settings.lock().await.clone() {
                    Some(store) => store
                        .all()
                        .map_err(|e| internal(e.to_string()))?
                        .into_iter()
                        .map(|e| e.key)
                        .collect(),
                    None => HashSet::new(),
                };
                let existing_profile_ids: HashSet<Uuid> = match st.profiles.lock().await.clone() {
                    Some(store) => store
                        .list()
                        .await
                        .map_err(|e| internal(e.to_string()))?
                        .into_iter()
                        .map(|pr| pr.id)
                        .collect(),
                    None => HashSet::new(),
                };
                let existing_note_ids: HashSet<String> =
                    match st.get_or_open_notes().await.map_err(internal)? {
                        Some(store) => {
                            let snap =
                                crate::notes::dispatch(&store, "notes.list", json!({}), &[])
                                    .map_err(internal)?;
                            snap["notes"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|n| n.get("id").and_then(Value::as_str).map(String::from))
                                .collect()
                        }
                        None => HashSet::new(),
                    };

                let settings_conflicts = bundle.settings.as_ref().map_or(0, |m| {
                    m.keys()
                        .filter(|k| !is_local_only_key(k) && existing_settings_keys.contains(*k))
                        .count()
                });
                let profile_conflicts = bundle.profiles.as_ref().map_or(0, |list| {
                    list.iter()
                        .filter(|pr| existing_profile_ids.contains(&pr.id))
                        .count()
                });
                let note_conflicts = bundle.notes.as_ref().map_or(0, |n| {
                    n.notes
                        .iter()
                        .filter_map(|item| item.get("id").and_then(Value::as_str))
                        .filter(|id| existing_note_ids.contains(*id))
                        .count()
                });

                Ok(json!({
                    "schemaVersion": bundle.schema_version,
                    "app": bundle.app,
                    "appVersion": bundle.app_version,
                    "exportedAt": bundle.exported_at,
                    "redactedSecrets": bundle.redacted_secrets,
                    "counts": {
                        "settings": bundle.settings.as_ref().map_or(0, |m| m.keys().filter(|k| !is_local_only_key(k)).count()),
                        "hotkeys": usize::from(bundle.hotkeys.is_some()),
                        "profiles": bundle.profiles.as_ref().map_or(0, Vec::len),
                        "notes": bundle.notes.as_ref().map_or(0, |n| n.notes.len()),
                        "folders": bundle.notes.as_ref().map_or(0, |n| n.folders.len()),
                    },
                    "conflicts": {
                        "settings": settings_conflicts,
                        "hotkeys": usize::from(bundle.hotkeys.is_some() && existing_settings_keys.contains("hotkeys")),
                        "profiles": profile_conflicts,
                        "notes": note_conflicts,
                    }
                }))
            }
        });
    }

    {
        let st = state.clone();
        dispatcher.register("backup.import", move |params| {
            let st = st.clone();
            async move {
                let p: ImportParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let bundle = parse_bundle(p.bundle)?;

                let mut settings_written = 0usize;
                let mut settings_skipped = 0usize;
                let mut hotkeys_written = false;
                let mut profiles_added = 0usize;
                let mut profiles_updated = 0usize;
                let mut profiles_skipped = 0usize;
                let mut folders_added = 0usize;
                let mut folders_updated = 0usize;
                let mut notes_added = 0usize;
                let mut notes_updated = 0usize;
                let mut notes_skipped = 0usize;

                // 1. Import profiles first so group-default settings validation sees imported profiles.
                if p.include_profiles {
                    if let Some(imported_profiles) = bundle.profiles {
                        if let Some(store) = st.profiles.lock().await.clone() {
                            let existing =
                                store.list().await.map_err(|e| internal(e.to_string()))?;
                            let existing_ids: HashSet<Uuid> =
                                existing.iter().map(|pr| pr.id).collect();
                            if p.mode == ImportMode::Replace {
                                for pr in &existing {
                                    store
                                        .delete_synced(pr.id)
                                        .await
                                        .map_err(|e| internal(e.to_string()))?;
                                }
                            }
                            for profile in imported_profiles {
                                let exists =
                                    p.mode != ImportMode::Replace && existing_ids.contains(&profile.id);
                                if exists && p.mode == ImportMode::Merge {
                                    profiles_skipped += 1;
                                    continue;
                                }
                                store
                                    .upsert_synced(profile)
                                    .await
                                    .map_err(|e| internal(e.to_string()))?;
                                if exists {
                                    profiles_updated += 1;
                                } else {
                                    profiles_added += 1;
                                }
                            }
                        }
                    }
                }

                // 2. Import settings & hotkeys.
                if p.include_settings || p.include_hotkeys {
                    if let Some(store) = st.settings.lock().await.clone() {
                        let existing_entries = store.all().map_err(|e| internal(e.to_string()))?;
                        let existing_keys: HashSet<String> =
                            existing_entries.iter().map(|e| e.key.clone()).collect();

                        if p.include_settings {
                            if let Some(imported_settings) = bundle.settings {
                                if p.mode == ImportMode::Replace {
                                    for entry in &existing_entries {
                                        if !is_local_only_key(&entry.key) && entry.key != "hotkeys" {
                                            store
                                                .remove(&entry.key)
                                                .map_err(|e| internal(e.to_string()))?;
                                        }
                                    }
                                }
                                for (key, value) in imported_settings {
                                    if is_local_only_key(&key) || key == "hotkeys" {
                                        continue;
                                    }
                                    let exists = p.mode != ImportMode::Replace
                                        && existing_keys.contains(&key);
                                    if exists && p.mode == ImportMode::Merge {
                                        settings_skipped += 1;
                                        continue;
                                    }
                                    settings::validate_setting_write(&st, &key, &value).await?;
                                    store
                                        .set(&key, &value)
                                        .map_err(|e| internal(e.to_string()))?;
                                    if key == "application" {
                                        let proxy = aerotab_shared::sync::backends::cloud::parse_app_proxy_from_settings(&value);
                                        aerotab_shared::sync::backends::cloud::set_app_proxy(proxy);
                                    }
                                    settings_written += 1;
                                }
                            }
                        }

                        if p.include_hotkeys {
                            if let Some(hotkeys) = bundle.hotkeys {
                                let exists = p.mode != ImportMode::Replace
                                    && existing_keys.contains("hotkeys");
                                if !exists || p.mode != ImportMode::Merge {
                                    store
                                        .set("hotkeys", &hotkeys)
                                        .map_err(|e| internal(e.to_string()))?;
                                    hotkeys_written = true;
                                }
                            }
                        }
                    }
                }

                // 3. Import notes & folders.
                if p.include_notes {
                    if let Some(imported_notes) = bundle.notes {
                        if let Some(notes_store) = st.get_or_open_notes().await.map_err(internal)? {
                            let valid_profile_ids: Vec<String> = match st.profiles.lock().await.clone() {
                                Some(store) => store
                                    .list()
                                    .await
                                    .map_err(|e| internal(e.to_string()))?
                                    .into_iter()
                                    .map(|pr| pr.id.to_string())
                                    .collect(),
                                None => Vec::new(),
                            };
                            let snap = crate::notes::dispatch(
                                &notes_store,
                                "notes.list",
                                json!({}),
                                &[],
                            )
                            .map_err(internal)?;
                            let mut existing_folders: HashMap<String, u64> = snap["folders"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|f| {
                                    Some((
                                        f.get("id")?.as_str()?.to_string(),
                                        f.get("version")?.as_u64().unwrap_or(0),
                                    ))
                                })
                                .collect();
                            let mut existing_notes: HashMap<String, u64> = snap["notes"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|n| {
                                    Some((
                                        n.get("id")?.as_str()?.to_string(),
                                        n.get("version")?.as_u64().unwrap_or(0),
                                    ))
                                })
                                .collect();

                            if p.mode == ImportMode::Replace {
                                let rev = snap["revision"].as_u64().unwrap_or(0);
                                let mut current_rev = rev;
                                for (nid, ver) in &existing_notes {
                                    let res = crate::notes::dispatch(
                                        &notes_store,
                                        "notes.delete",
                                        json!({
                                            "id": nid,
                                            "expectedVersion": ver,
                                            "expectedRevision": current_rev,
                                            "confirmCascade": true
                                        }),
                                        &valid_profile_ids,
                                    );
                                    if res.is_ok() {
                                        current_rev += 1;
                                    }
                                }
                                // Delete remaining root folders (cascade cleans descendants).
                                let snap2 = crate::notes::dispatch(
                                    &notes_store,
                                    "notes.list",
                                    json!({}),
                                    &[],
                                )
                                .map_err(internal)?;
                                let mut rev2 = snap2["revision"].as_u64().unwrap_or(0);
                                for folder in snap2["folders"].as_array().into_iter().flatten() {
                                    if folder.get("parent_id").and_then(Value::as_str).is_none() {
                                        if let Some(fid) = folder.get("id").and_then(Value::as_str) {
                                            let ver = folder["version"].as_u64().unwrap_or(0);
                                            if crate::notes::dispatch(
                                                &notes_store,
                                                "notes.delete",
                                                json!({
                                                    "id": fid,
                                                    "expectedVersion": ver,
                                                    "expectedRevision": rev2,
                                                    "confirmCascade": true
                                                }),
                                                &valid_profile_ids,
                                            )
                                            .is_ok()
                                            {
                                                rev2 += 1;
                                            }
                                        }
                                    }
                                }
                                existing_folders.clear();
                                existing_notes.clear();
                            }

                            for folder in sort_folders_topologically(&imported_notes.folders) {
                                let Some(fid) = folder.get("id").and_then(Value::as_str) else {
                                    continue;
                                };
                                let existing_ver = existing_folders.get(fid).copied();
                                if existing_ver.is_some() && p.mode == ImportMode::Merge {
                                    continue;
                                }
                                let expected = existing_ver.unwrap_or(0);
                                let saved = crate::notes::dispatch(
                                    &notes_store,
                                    "notes.putFolder",
                                    json!({ "folder": folder, "expectedVersion": expected }),
                                    &valid_profile_ids,
                                )
                                .map_err(invalid_params)?;
                                existing_folders.insert(
                                    fid.to_string(),
                                    saved["version"].as_u64().unwrap_or(expected + 1),
                                );
                                if existing_ver.is_some() {
                                    folders_updated += 1;
                                } else {
                                    folders_added += 1;
                                }
                            }

                            for mut note in imported_notes.notes {
                                let Some(nid) = note.get("id").and_then(Value::as_str).map(String::from) else {
                                    continue;
                                };
                                let existing_ver = existing_notes.get(&nid).copied();
                                if existing_ver.is_some() && p.mode == ImportMode::Merge {
                                    notes_skipped += 1;
                                    continue;
                                }
                                // Drop references to non-existent profile IDs so import never fails on cross-device links.
                                if let Some(pids) = note.get_mut("profile_ids").and_then(Value::as_array_mut) {
                                    pids.retain(|v| {
                                        v.as_str()
                                            .is_some_and(|s| valid_profile_ids.iter().any(|p| p == s))
                                    });
                                }
                                let expected = existing_ver.unwrap_or(0);
                                let saved = crate::notes::dispatch(
                                    &notes_store,
                                    "notes.put",
                                    json!({ "note": note, "expectedVersion": expected }),
                                    &valid_profile_ids,
                                )
                                .map_err(invalid_params)?;
                                existing_notes.insert(
                                    nid,
                                    saved["version"].as_u64().unwrap_or(expected + 1),
                                );
                                if existing_ver.is_some() {
                                    notes_updated += 1;
                                } else {
                                    notes_added += 1;
                                }
                            }
                        }
                    }
                }

                Ok(json!({
                    "applied": {
                        "settings": settings_written,
                        "settingsSkipped": settings_skipped,
                        "hotkeys": usize::from(hotkeys_written),
                        "profilesAdded": profiles_added,
                        "profilesUpdated": profiles_updated,
                        "profilesSkipped": profiles_skipped,
                        "foldersAdded": folders_added,
                        "foldersUpdated": folders_updated,
                        "notesAdded": notes_added,
                        "notesUpdated": notes_updated,
                        "notesSkipped": notes_skipped,
                    }
                }))
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Profile, ProfileKind};
    use crate::ssh::AuthMethod;

    #[test]
    fn redact_profile_strips_inline_ssh_and_rdp_secrets_by_default() {
        let mut ssh_prof: Profile = serde_json::from_value(json!({
            "id": Uuid::new_v4(),
            "name": "prod",
            "kind": "ssh",
            "ssh": {
                "host": "10.0.0.1",
                "port": 22,
                "user": "root",
                "auth": { "Password": { "secret": "super-secret" } },
                "jump_via": [{
                    "host": "bastion",
                    "port": 22,
                    "user": "ops",
                    "auth": { "PublicKey": { "key_path": "/home/ops/.ssh/id_ed25519", "passphrase": "key-pass" } }
                }]
            }
        }))
        .unwrap();
        redact_profile(&mut ssh_prof);
        match &ssh_prof.spec {
            ProfileKind::Ssh { ssh } => {
                assert!(matches!(&ssh.auth, AuthMethod::Password { secret } if secret.is_empty()));
                assert!(matches!(
                    &ssh.jump_via[0].auth,
                    AuthMethod::PublicKey {
                        passphrase: None,
                        ..
                    }
                ));
            }
            _ => panic!("expected ssh"),
        }

        let mut rdp_prof: Profile = serde_json::from_value(json!({
            "id": Uuid::new_v4(),
            "name": "win",
            "kind": "rdp",
            "rdp": {
                "host": "10.0.0.2",
                "port": 3389,
                "username": "admin",
                "password": "rdp-secret"
            }
        }))
        .unwrap();
        redact_profile(&mut rdp_prof);
        match &rdp_prof.spec {
            ProfileKind::Rdp { rdp } => assert!(rdp.password.is_none()),
            _ => panic!("expected rdp"),
        }
    }

    #[test]
    fn sort_folders_topologically_places_parents_before_children() {
        let folders = vec![
            json!({"id": "child", "parent_id": "parent", "name": "Child"}),
            json!({"id": "grandchild", "parent_id": "child", "name": "Grandchild"}),
            json!({"id": "parent", "parent_id": null, "name": "Parent"}),
        ];
        let sorted = sort_folders_topologically(&folders);
        let ids: Vec<&str> = sorted.iter().map(|f| f["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["parent", "child", "grandchild"]);
    }
}
