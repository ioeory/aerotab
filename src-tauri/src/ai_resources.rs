use crate::{
    ai::{ExposedTool, ToolCall},
    commands::AppState,
    network_resources::{ForwardingRule, ProxyConfig, ProxyResource},
    profile::{Profile, ProfileKind},
    profile_inheritance,
    scripts::{ScriptInput, ScriptParam},
    ssh::tunnel::TunnelKind,
};
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_LIST_ITEMS: usize = 100;
const MAX_SCRIPT_PREVIEW: usize = 2048;

const SSH_ALLOWED_FIELDS: &[&str] = &[
    "keepaliveIntervalSecs",
    "keepaliveMax",
    "connectTimeoutSecs",
    "hostStatsEnabled",
    "hostStatsIntervalSecs",
    "agent",
    "jumpHost",
];

const SFTP_ALLOWED_FIELDS: &[&str] = &[
    "localDoubleClick",
    "remoteDoubleClick",
    "externalEditAutoSync",
    "defaultDownloadDir",
];

const PROXY_ALLOWED_FIELDS: &[&str] = &["proxyMode", "proxyUrl"];

pub(super) async fn resources_available(state: &AppState) -> bool {
    state.scripts.lock().await.is_some()
        || state.network_resources.lock().await.is_some()
        || state.data_dir.lock().await.is_some()
}

pub(super) async fn settings_available(state: &AppState) -> bool {
    state.settings.lock().await.is_some() && state.data_dir.lock().await.is_some()
}

pub(super) fn tools_for(has_resources: bool, has_settings: bool) -> Vec<ExposedTool> {
    let mut tools = Vec::new();
    if has_resources {
        tools.push(ExposedTool {
            alias: "resource_list".into(),
            client: "builtin_resources".into(),
            name: "resource_list".into(),
            schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["scripts", "proxies", "forwarding"] },
                    "query": { "type": "string", "maxLength": 256 }
                },
                "required": ["kind"],
                "additionalProperties": false
            }),
            description: "List saved AeroTab scripts, proxy definitions, or SSH port forwarding rules (read-only; secrets excluded).".into(),
            revision: None,
        });

        tools.push(ExposedTool {
            alias: "resource_save".into(),
            client: "builtin_resources".into(),
            name: "resource_save".into(),
            schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["script", "proxy", "forwarding"] },
                    "id": { "type": "string", "maxLength": 128 },
                    "name": { "type": "string", "minLength": 1, "maxLength": 256 },
                    "description": { "type": "string", "maxLength": 1024 },
                    "command": { "type": "string", "maxLength": 65536 },
                    "useSudo": { "type": "boolean" },
                    "defaultArgs": { "type": "string", "maxLength": 4096 },
                    "profileId": { "type": ["string", "null"] },
                    "profileIds": { "type": "array", "items": { "type": "string" }, "maxItems": 64 },
                    "params": {
                        "type": "array",
                        "maxItems": 32,
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "label": { "type": "string" },
                                "defaultValue": { "type": "string" },
                                "required": { "type": "boolean" }
                            },
                            "required": ["name"],
                            "additionalProperties": false
                        }
                    },
                    "proxyKind": { "type": "string", "enum": ["ssh_jump", "socks5", "http_connect"] },
                    "host": { "type": "string", "maxLength": 256 },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "vaultEntryId": { "type": ["string", "null"] },
                    "forwardingKind": { "type": "string", "enum": ["local", "remote", "dynamic"] },
                    "bindHost": { "type": "string", "maxLength": 128 },
                    "bindPort": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "targetHost": { "type": "string", "maxLength": 256 },
                    "targetPort": { "type": "integer", "minimum": 0, "maximum": 65535 }
                },
                "required": ["kind", "name"],
                "additionalProperties": false
            }),
            description: "Create or update a saved script, proxy (no plaintext passwords; use vaultEntryId or unauthenticated), or port forwarding rule (does NOT run scripts or start tunnels). Call directly when requested: the application shows exact-call approval BEFORE saving.".into(),
            revision: None,
        });
    }

    if has_settings {
        tools.push(ExposedTool {
            alias: "setting_get".into(),
            client: "builtin_resources".into(),
            name: "setting_get".into(),
            schema: json!({
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["ssh", "sftp", "hotkeys", "application.proxy"] }
                },
                "required": ["scope"],
                "additionalProperties": false
            }),
            description: "Read allowlisted AeroTab settings for ssh, sftp, hotkeys, or application.proxy (credentials redacted).".into(),
            revision: None,
        });

        tools.push(ExposedTool {
            alias: "setting_set".into(),
            client: "builtin_resources".into(),
            name: "setting_set".into(),
            schema: json!({
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["ssh", "sftp", "hotkeys", "application.proxy"] },
                    "patch": { "type": "object" }
                },
                "required": ["scope", "patch"],
                "additionalProperties": false
            }),
            description: "Merge allowlisted preference fields into ssh, sftp, hotkeys, or application.proxy settings (never overwrites unrelated fields; dangerous paths and proxy URL credentials are forbidden). Call directly when requested: the application shows exact-call approval BEFORE saving.".into(),
            revision: None,
        });
    }

    tools
}

fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(mut parsed) = reqwest::Url::parse(trimmed) {
        if !parsed.username().is_empty() || parsed.password().is_some() {
            let _ = parsed.set_username("***");
            let _ = parsed.set_password(None);
        }
        return parsed.to_string();
    }
    if let Some((_creds, rest)) = trimmed.rsplit_once('@') {
        return format!("***@{rest}");
    }
    trimmed.to_string()
}

fn proxy_url_has_userinfo(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Ok(parsed) = reqwest::Url::parse(trimmed) {
        return !parsed.username().is_empty() || parsed.password().is_some();
    }
    trimmed.contains('@')
}

fn filter_allowed_fields(src: &Value, allowed: &[&str], redact_proxy: bool) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(obj) = src.as_object() {
        for &key in allowed {
            if let Some(val) = obj.get(key) {
                if redact_proxy && key == "proxyUrl" {
                    let s = val.as_str().unwrap_or("");
                    out.insert(key.into(), Value::String(redact_proxy_url(s)));
                } else {
                    out.insert(key.into(), val.clone());
                }
            }
        }
    }
    out
}

fn validate_and_merge_setting(
    scope: &str,
    existing: Option<Value>,
    patch: &Map<String, Value>,
) -> Result<(String, Value, Vec<String>), String> {
    if patch.is_empty() {
        return Err("patch must contain at least one field".into());
    }
    let mut base = existing
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut changed = Vec::new();

    match scope {
        "ssh" => {
            for (k, v) in patch {
                if !SSH_ALLOWED_FIELDS.contains(&k.as_str()) {
                    return Err(format!("Field '{k}' is not editable in ssh settings"));
                }
                match k.as_str() {
                    "keepaliveIntervalSecs"
                    | "keepaliveMax"
                    | "connectTimeoutSecs"
                    | "hostStatsIntervalSecs" => {
                        if !v.is_u64() {
                            return Err(format!("Field '{k}' must be a non-negative integer"));
                        }
                    }
                    "hostStatsEnabled" => {
                        if !v.is_boolean() {
                            return Err(format!("Field '{k}' must be a boolean"));
                        }
                    }
                    "agent" => {
                        let s = v.as_str().ok_or("agent must be a string")?;
                        if !matches!(s, "auto" | "system" | "pageant" | "none") {
                            return Err("agent must be one of auto, system, pageant, none".into());
                        }
                    }
                    "jumpHost" => {
                        if !v.is_string() && !v.is_null() {
                            return Err("jumpHost must be a string or null".into());
                        }
                    }
                    _ => unreachable!(),
                }
                base.insert(k.clone(), v.clone());
                changed.push(k.clone());
            }
            Ok(("ssh".into(), Value::Object(base), changed))
        }
        "sftp" => {
            for (k, v) in patch {
                if !SFTP_ALLOWED_FIELDS.contains(&k.as_str()) {
                    return Err(format!("Field '{k}' is not editable in sftp settings"));
                }
                match k.as_str() {
                    "localDoubleClick" => {
                        let s = v.as_str().ok_or("localDoubleClick must be a string")?;
                        if !matches!(s, "transfer" | "openDefault" | "openEditor" | "none") {
                            return Err("Invalid localDoubleClick value".into());
                        }
                    }
                    "remoteDoubleClick" => {
                        let s = v.as_str().ok_or("remoteDoubleClick must be a string")?;
                        if !matches!(
                            s,
                            "transfer" | "openDefault" | "openEditor" | "builtinEdit" | "none"
                        ) {
                            return Err("Invalid remoteDoubleClick value".into());
                        }
                    }
                    "externalEditAutoSync" => {
                        if !v.is_boolean() {
                            return Err("externalEditAutoSync must be a boolean".into());
                        }
                    }
                    "defaultDownloadDir" => {
                        if !v.is_string() && !v.is_null() {
                            return Err("defaultDownloadDir must be a string or null".into());
                        }
                    }
                    _ => unreachable!(),
                }
                base.insert(k.clone(), v.clone());
                changed.push(k.clone());
            }
            Ok(("sftp".into(), Value::Object(base), changed))
        }
        "hotkeys" => {
            for (k, v) in patch {
                if k.trim().is_empty() || k.len() > 128 {
                    return Err("Invalid hotkey action name".into());
                }
                let arr = v
                    .as_array()
                    .ok_or_else(|| format!("Hotkey '{k}' must be an array of strings"))?;
                if arr.len() > 8 || arr.iter().any(|item| !item.is_string()) {
                    return Err(format!("Hotkey '{k}' entries must be strings (max 8)"));
                }
                base.insert(k.clone(), v.clone());
                changed.push(k.clone());
            }
            Ok(("hotkeys".into(), Value::Object(base), changed))
        }
        "application.proxy" => {
            for (k, v) in patch {
                if !PROXY_ALLOWED_FIELDS.contains(&k.as_str()) {
                    return Err(format!(
                        "Field '{k}' is not editable in application.proxy (allowed: proxyMode, proxyUrl)"
                    ));
                }
                match k.as_str() {
                    "proxyMode" => {
                        let s = v.as_str().ok_or("proxyMode must be a string")?;
                        if !matches!(s, "system" | "direct" | "custom") {
                            return Err("proxyMode must be one of system, direct, custom".into());
                        }
                    }
                    "proxyUrl" => {
                        let s = v.as_str().ok_or("proxyUrl must be a string")?;
                        if proxy_url_has_userinfo(s) {
                            return Err(
                                "proxyUrl with embedded username/password credentials is not permitted via AI"
                                    .into(),
                            );
                        }
                    }
                    _ => unreachable!(),
                }
                base.insert(k.clone(), v.clone());
                changed.push(k.clone());
            }
            let merged = Value::Object(base);
            let proxy =
                aerotab_shared::sync::backends::cloud::parse_app_proxy_from_settings(&merged);
            aerotab_shared::sync::backends::cloud::validate_app_proxy(&proxy)?;
            Ok(("application".into(), merged, changed))
        }
        _ => Err("Unsupported settings scope".into()),
    }
}

fn validate_write_call_shape(call: &ToolCall) -> Result<(), String> {
    let args = call.arguments.as_object().ok_or("Invalid tool arguments")?;
    match call.name.as_str() {
        "resource_save" => {
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .ok_or("kind is required")?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if name.is_empty() || name.len() > 256 {
                return Err("name is required (1..=256 chars)".into());
            }
            match kind {
                "script" => {
                    let cmd = args.get("command").and_then(Value::as_str).unwrap_or("");
                    if cmd.trim().is_empty() || cmd.len() > 65536 || cmd.contains('\0') {
                        return Err("script command is required (max 64KiB, no NUL)".into());
                    }
                }
                "proxy" => {
                    let pk = args
                        .get("proxyKind")
                        .and_then(Value::as_str)
                        .ok_or("proxyKind is required (ssh_jump | socks5 | http_connect)")?;
                    match pk {
                        "ssh_jump" => {
                            let pid = args
                                .get("profileId")
                                .and_then(Value::as_str)
                                .ok_or("profileId is required for ssh_jump proxy")?;
                            Uuid::parse_str(pid).map_err(|_| "Invalid profileId UUID")?;
                        }
                        "socks5" | "http_connect" => {
                            let host = args
                                .get("host")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .unwrap_or("");
                            let port = args.get("port").and_then(Value::as_u64).unwrap_or(0);
                            if host.is_empty() || port == 0 || port > 65535 {
                                return Err("host and port (1..=65535) are required".into());
                            }
                        }
                        _ => return Err("Invalid proxyKind".into()),
                    }
                }
                "forwarding" => {
                    let pid = args
                        .get("profileId")
                        .and_then(Value::as_str)
                        .ok_or("profileId is required for forwarding rule")?;
                    Uuid::parse_str(pid).map_err(|_| "Invalid profileId UUID")?;
                    let fk = args
                        .get("forwardingKind")
                        .and_then(Value::as_str)
                        .ok_or("forwardingKind is required (local | remote | dynamic)")?;
                    if !matches!(fk, "local" | "remote" | "dynamic") {
                        return Err("Invalid forwardingKind".into());
                    }
                    let bind_port = args.get("bindPort").and_then(Value::as_u64).unwrap_or(0);
                    if bind_port == 0 || bind_port > 65535 {
                        return Err("bindPort (1..=65535) is required".into());
                    }
                    if fk != "dynamic" {
                        let target_host = args
                            .get("targetHost")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("");
                        let target_port =
                            args.get("targetPort").and_then(Value::as_u64).unwrap_or(0);
                        if target_host.is_empty() || target_port == 0 || target_port > 65535 {
                            return Err(
                                "targetHost and targetPort (1..=65535) are required for local/remote forwarding"
                                    .into(),
                            );
                        }
                    }
                }
                _ => return Err("Invalid resource kind".into()),
            }
            Ok(())
        }
        "setting_set" => {
            let scope = args
                .get("scope")
                .and_then(Value::as_str)
                .ok_or("scope is required")?;
            let patch = args
                .get("patch")
                .and_then(Value::as_object)
                .ok_or("patch object is required")?;
            let _ = validate_and_merge_setting(scope, None, patch)?;
            Ok(())
        }
        _ => Ok(()),
    }
}

async fn load_profiles_catalog(state: &AppState) -> Result<Vec<Profile>, String> {
    match state.profiles.lock().await.clone() {
        Some(store) => store.list().await.map_err(|e| e.to_string()),
        None => Ok(Vec::new()),
    }
}

pub(super) async fn execute(
    state: &AppState,
    generation: &str,
    call: &ToolCall,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    if cancel.is_cancelled() {
        return Err("Canceled".into());
    }

    match call.name.as_str() {
        "resource_list" => {
            let kind = call
                .arguments
                .get("kind")
                .and_then(Value::as_str)
                .ok_or("kind is required")?;
            let q = call
                .arguments
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            match kind {
                "scripts" => {
                    let svc = state
                        .get_or_open_scripts()
                        .await?
                        .ok_or("Scripts store is unavailable")?;
                    let list = svc.store.list()?;
                    let items: Vec<Value> = list
                        .into_iter()
                        .filter(|s| match &q {
                            None => true,
                            Some(q) => {
                                s.input.name.to_lowercase().contains(q)
                                    || s.input.description.to_lowercase().contains(q)
                            }
                        })
                        .take(MAX_LIST_ITEMS)
                        .map(|s| {
                            let preview: String =
                                s.input.command.chars().take(MAX_SCRIPT_PREVIEW).collect();
                            json!({
                                "id": s.input.id,
                                "name": s.input.name,
                                "description": s.input.description,
                                "command": preview,
                                "useSudo": s.input.use_sudo,
                                "profileId": s.input.profile_id,
                                "profileIds": s.input.profile_ids,
                                "version": s.version,
                            })
                        })
                        .collect();
                    Ok(json!({ "kind": "scripts", "items": items }))
                }
                "proxies" => {
                    let store = state
                        .get_or_open_network_resources()
                        .await?
                        .ok_or("Network resource store is unavailable")?;
                    let list = store.list_proxies().map_err(|e| e.to_string())?;
                    let items: Vec<Value> = list
                        .into_iter()
                        .filter(|p| match &q {
                            None => true,
                            Some(q) => p.name.to_lowercase().contains(q),
                        })
                        .take(MAX_LIST_ITEMS)
                        .map(|p| json!(p))
                        .collect();
                    Ok(json!({ "kind": "proxies", "items": items }))
                }
                "forwarding" => {
                    let store = state
                        .get_or_open_network_resources()
                        .await?
                        .ok_or("Network resource store is unavailable")?;
                    let list = store.list_rules().map_err(|e| e.to_string())?;
                    let items: Vec<Value> = list
                        .into_iter()
                        .filter(|r| match &q {
                            None => true,
                            Some(q) => r.name.to_lowercase().contains(q),
                        })
                        .take(MAX_LIST_ITEMS)
                        .map(|r| json!(r))
                        .collect();
                    Ok(json!({ "kind": "forwarding", "items": items }))
                }
                _ => Err("Invalid resource kind".into()),
            }
        }
        "setting_get" => {
            let scope = call
                .arguments
                .get("scope")
                .and_then(Value::as_str)
                .ok_or("scope is required")?;
            let store = state
                .settings
                .lock()
                .await
                .clone()
                .ok_or("Settings store is unavailable")?;
            let value = match scope {
                "ssh" => {
                    let raw = store
                        .get("ssh")
                        .map_err(|e| e.to_string())?
                        .unwrap_or(json!({}));
                    Value::Object(filter_allowed_fields(&raw, SSH_ALLOWED_FIELDS, false))
                }
                "sftp" => {
                    let raw = store
                        .get("sftp")
                        .map_err(|e| e.to_string())?
                        .unwrap_or(json!({}));
                    Value::Object(filter_allowed_fields(&raw, SFTP_ALLOWED_FIELDS, false))
                }
                "hotkeys" => store
                    .get("hotkeys")
                    .map_err(|e| e.to_string())?
                    .unwrap_or(json!({})),
                "application.proxy" => {
                    let raw = store
                        .get("application")
                        .map_err(|e| e.to_string())?
                        .unwrap_or(json!({}));
                    Value::Object(filter_allowed_fields(&raw, PROXY_ALLOWED_FIELDS, true))
                }
                _ => return Err("Unsupported settings scope".into()),
            };
            Ok(json!({ "scope": scope, "value": value }))
        }
        "resource_save" | "setting_set" => {
            validate_write_call_shape(call)?;
            // Every resource or settings mutation requires one-use runtime approval.
            let allowed = state.ai.approval(generation, call, cancel).await?;
            if cancel.is_cancelled() {
                return Err("Canceled".into());
            }
            if !allowed {
                return Ok(json!({
                    "denied": true,
                    "message": "User refused this exact tool call; do not retry without new user direction."
                }));
            }

            if call.name == "setting_set" {
                let scope = call.arguments["scope"]
                    .as_str()
                    .ok_or("scope is required")?;
                let patch = call.arguments["patch"]
                    .as_object()
                    .ok_or("patch object is required")?;
                let store = state
                    .settings
                    .lock()
                    .await
                    .clone()
                    .ok_or("Settings store is unavailable")?;
                let store_key = if scope == "application.proxy" {
                    "application"
                } else {
                    scope
                };
                let existing = store.get(store_key).map_err(|e| e.to_string())?;
                let (key, merged, changed) = validate_and_merge_setting(scope, existing, patch)?;
                store.set(&key, &merged).map_err(|e| e.to_string())?;
                if scope == "application.proxy" {
                    let proxy =
                        aerotab_shared::sync::backends::cloud::parse_app_proxy_from_settings(
                            &merged,
                        );
                    aerotab_shared::sync::backends::cloud::set_app_proxy(proxy);
                }
                return Ok(json!({
                    "saved": true,
                    "resourceKind": "setting",
                    "scope": scope,
                    "updatedFields": changed,
                }));
            }

            let args = call.arguments.as_object().ok_or("Invalid arguments")?;
            let kind = args["kind"].as_str().ok_or("kind is required")?;
            let name = args["name"].as_str().unwrap_or("").trim().to_string();

            match kind {
                "script" => {
                    let svc = state
                        .get_or_open_scripts()
                        .await?
                        .ok_or("Scripts store is unavailable")?;
                    let id = args
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                    let existing = svc.store.get(&id).ok();
                    let expected_version = existing.as_ref().map_or(0, |s| s.version);

                    let profile_id = args
                        .get("profileId")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from);
                    let profile_ids: Vec<String> = args
                        .get("profileIds")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default();

                    let catalog = load_profiles_catalog(state).await?;
                    for pid in profile_id.iter().chain(profile_ids.iter()) {
                        let uuid = Uuid::parse_str(pid).map_err(|_| "Invalid profileId UUID")?;
                        let found = catalog
                            .iter()
                            .find(|p| p.id == uuid)
                            .ok_or("Referenced profile not found")?;
                        if !matches!(found.spec, ProfileKind::Ssh { .. }) {
                            return Err("Referenced profile is not an SSH profile".into());
                        }
                    }

                    let params: Vec<ScriptParam> = args
                        .get("params")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|item| {
                                    let obj = item.as_object()?;
                                    let pname = obj.get("name")?.as_str()?.trim().to_string();
                                    Some(ScriptParam {
                                        name: pname,
                                        label: obj
                                            .get("label")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string(),
                                        default_value: obj
                                            .get("defaultValue")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string(),
                                        required: obj
                                            .get("required")
                                            .and_then(Value::as_bool)
                                            .unwrap_or(false),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();

                    let input = ScriptInput {
                        id: id.clone(),
                        name: name.clone(),
                        description: args
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        command: args["command"].as_str().unwrap_or("").to_string(),
                        profile_id,
                        profile_ids,
                        use_sudo: args
                            .get("useSudo")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        params,
                        default_args: args
                            .get("defaultArgs")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    };
                    let saved = svc.store.put(input, expected_version)?;
                    Ok(json!({
                        "saved": true,
                        "resourceKind": "script",
                        "id": saved.input.id,
                        "name": saved.input.name,
                        "version": saved.version,
                    }))
                }
                "proxy" => {
                    let store = state
                        .get_or_open_network_resources()
                        .await?
                        .ok_or("Network resource store is unavailable")?;
                    let id = match args
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(raw) => Uuid::parse_str(raw).map_err(|_| "Invalid proxy id UUID")?,
                        None => Uuid::new_v4(),
                    };
                    let existing = store.get_proxy(id).map_err(|e| e.to_string())?;
                    let existing_vault_id = existing.as_ref().and_then(|p| match &p.config {
                        ProxyConfig::Socks5 { vault_entry_id, .. }
                        | ProxyConfig::HttpConnect { vault_entry_id, .. } => vault_entry_id.clone(),
                        ProxyConfig::SshJump { .. } => None,
                    });
                    let vault_entry_id = if args.contains_key("vaultEntryId") {
                        args.get("vaultEntryId")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    } else {
                        existing_vault_id
                    };

                    let config = match args["proxyKind"].as_str().unwrap_or("") {
                        "ssh_jump" => {
                            let pid = Uuid::parse_str(args["profileId"].as_str().unwrap_or(""))
                                .map_err(|_| "Invalid profileId UUID")?;
                            ProxyConfig::SshJump { profile_id: pid }
                        }
                        "socks5" => ProxyConfig::Socks5 {
                            host: args["host"].as_str().unwrap_or("").trim().to_string(),
                            port: args["port"].as_u64().unwrap_or(0) as u16,
                            vault_entry_id,
                        },
                        "http_connect" => ProxyConfig::HttpConnect {
                            host: args["host"].as_str().unwrap_or("").trim().to_string(),
                            port: args["port"].as_u64().unwrap_or(0) as u16,
                            vault_entry_id,
                        },
                        _ => return Err("Invalid proxyKind".into()),
                    };

                    let resource = ProxyResource {
                        id,
                        name: name.clone(),
                        config,
                    };

                    // Run the same SSH profile + cycle validation as commands/profiles.rs.
                    let profiles = load_profiles_catalog(state).await?;
                    let mut proxies = store.list_proxies().map_err(|e| e.to_string())?;
                    proxies.retain(|p| p.id != resource.id);
                    proxies.push(resource.clone());
                    let defaults = match state.settings.lock().await.clone() {
                        Some(s) => s
                            .get(profile_inheritance::SETTINGS_KEY)
                            .map_err(|e| e.to_string())?
                            .map(|v| profile_inheritance::parse_defaults(&v))
                            .transpose()?
                            .unwrap_or_default(),
                        None => Default::default(),
                    };
                    let catalog = profile_inheritance::merge_catalog(&profiles, &defaults)?;
                    let mut affected =
                        profile_inheritance::proxy_dependents_ids(&catalog, resource.id);
                    if let ProxyConfig::SshJump { profile_id } = resource.config {
                        if !catalog.iter().any(|p| {
                            p.id == profile_id && matches!(p.spec, ProfileKind::Ssh { .. })
                        }) {
                            return Err("Proxy target is not a saved SSH profile".into());
                        }
                        affected.insert(profile_id);
                    }
                    profile_inheritance::validate_affected(&catalog, &proxies, affected)?;
                    store.save_proxy(resource).map_err(|e| e.to_string())?;

                    Ok(json!({
                        "saved": true,
                        "resourceKind": "proxy",
                        "id": id.to_string(),
                        "name": name,
                    }))
                }
                "forwarding" => {
                    let store = state
                        .get_or_open_network_resources()
                        .await?
                        .ok_or("Network resource store is unavailable")?;
                    let id = match args
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(raw) => {
                            Uuid::parse_str(raw).map_err(|_| "Invalid forwarding rule id UUID")?
                        }
                        None => Uuid::new_v4(),
                    };
                    let profile_id = Uuid::parse_str(args["profileId"].as_str().unwrap_or(""))
                        .map_err(|_| "Invalid profileId UUID")?;
                    let catalog = load_profiles_catalog(state).await?;
                    if !catalog
                        .iter()
                        .any(|p| p.id == profile_id && matches!(p.spec, ProfileKind::Ssh { .. }))
                    {
                        return Err("Forwarding profileId is not a saved SSH profile".into());
                    }
                    let fk = match args["forwardingKind"].as_str().unwrap_or("") {
                        "local" => TunnelKind::Local,
                        "remote" => TunnelKind::Remote,
                        "dynamic" => TunnelKind::Dynamic,
                        _ => return Err("Invalid forwardingKind".into()),
                    };
                    let bind_host = args
                        .get("bindHost")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("127.0.0.1")
                        .to_string();
                    let bind_port = args["bindPort"].as_u64().unwrap_or(0) as u16;
                    let target_host = args
                        .get("targetHost")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    let target_port =
                        args.get("targetPort").and_then(Value::as_u64).unwrap_or(0) as u16;

                    let rule = ForwardingRule {
                        id,
                        name: name.clone(),
                        profile_id,
                        kind: fk,
                        bind_host,
                        bind_port,
                        target_host,
                        target_port,
                    };
                    store.save_rule(rule).map_err(|e| e.to_string())?;
                    Ok(json!({
                        "saved": true,
                        "resourceKind": "forwarding",
                        "id": id.to_string(),
                        "name": name,
                    }))
                }
                _ => Err("Invalid resource kind".into()),
            }
        }
        _ => Err("Unknown resource tool".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_proxy_url_strips_embedded_credentials() {
        assert_eq!(
            redact_proxy_url("http://alice:s3cr3t@proxy.example.com:8080"),
            "http://***@proxy.example.com:8080/"
        );
        assert_eq!(
            redact_proxy_url("socks5://127.0.0.1:1080"),
            "socks5://127.0.0.1:1080"
        );
        assert!(proxy_url_has_userinfo("http://user:pass@127.0.0.1:8080"));
        assert!(!proxy_url_has_userinfo("http://127.0.0.1:8080"));
    }

    #[test]
    fn setting_merge_blocks_dangerous_fields_and_preserves_siblings() {
        let existing = Some(json!({
            "locale": "zh-CN",
            "proxyMode": "direct",
            "proxyUrl": ""
        }));
        let patch: Map<String, Value> = serde_json::from_value(json!({
            "proxyMode": "custom",
            "proxyUrl": "http://127.0.0.1:7890"
        }))
        .unwrap();
        let (key, merged, changed) =
            validate_and_merge_setting("application.proxy", existing, &patch).unwrap();
        assert_eq!(key, "application");
        assert_eq!(merged["locale"], "zh-CN");
        assert_eq!(merged["proxyMode"], "custom");
        assert_eq!(changed.len(), 2);

        let bad_proxy: Map<String, Value> = serde_json::from_value(json!({
            "proxyUrl": "http://u:p@127.0.0.1:7890"
        }))
        .unwrap();
        assert!(validate_and_merge_setting("application.proxy", None, &bad_proxy).is_err());

        let bad_ssh: Map<String, Value> = serde_json::from_value(json!({
            "winscpPath": "C:\\evil.exe"
        }))
        .unwrap();
        assert!(validate_and_merge_setting("ssh", None, &bad_ssh).is_err());

        let bad_sftp: Map<String, Value> = serde_json::from_value(json!({
            "preferredEditor": "/bin/sh"
        }))
        .unwrap();
        assert!(validate_and_merge_setting("sftp", None, &bad_sftp).is_err());
    }
}
