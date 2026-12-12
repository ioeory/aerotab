//! Local-only scripts, independent of settings/Appearance sync. No auth is persisted.
//! Integration: declare `pub mod scripts`, initialize `ScriptsService::new(
//! ScriptsStore::open(data_dir.join("scripts"))?)` once in AppState (Arc is fine).
//! Route scripts.* to `service.dispatch(method, params, &resolver).await`.
//! Resolver MUST load a current SSH profile by stable ID, resolve jump/proxy/Vault
//! references using the same path as session.openSshProfile, and supply the app's
//! KnownHosts and current transport settings. Never accept frontend SSH snapshots.
//! Before profile deletion consult `service.store.references(id)` and reject in-use IDs.
//! On application shutdown await `service.shutdown()`. Do not grant MCP script access
//! implicitly. Definitions, confirmations, task output and runtime state are not synced.

use crate::ssh::{self, known_hosts::KnownHosts, SshProfile, SshTransportSettings};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize;

const OUTPUT_LIMIT: usize = 256 * 1024;
const MAX_TASKS: usize = 256;
const MAX_ACTIVE: usize = 6;
const MAX_TARGETS: usize = 128;
const MAX_TIMEOUT_SECONDS: u64 = 3600;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScriptParam {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptInput {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub profile_ids: Vec<String>,
    #[serde(default)]
    pub use_sudo: bool,
    #[serde(default)]
    pub params: Vec<ScriptParam>,
    #[serde(default)]
    pub default_args: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Script {
    #[serde(flatten)]
    pub input: ScriptInput,
    pub version: u64,
    pub updated_at: u64,
}

fn valid_param_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && name.len() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn normalize_profile_ids(profile_id: Option<String>, profile_ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in profile_ids {
        let id = raw.trim();
        if !id.is_empty() && seen.insert(id.to_string()) {
            out.push(id.to_string());
        }
    }
    if out.is_empty() {
        if let Some(raw) = profile_id {
            let id = raw.trim();
            if !id.is_empty() {
                out.push(id.to_string());
            }
        }
    }
    out
}

fn normalize_script(mut script: Script) -> Script {
    let normalized = normalize_profile_ids(
        script.input.profile_id.take(),
        std::mem::take(&mut script.input.profile_ids),
    );
    script.input.profile_id = normalized.first().cloned();
    script.input.profile_ids = normalized;
    script
}

#[derive(Clone)]
pub struct ScriptsStore {
    db: sled::Db,
    lock: Arc<Mutex<()>>,
}
impl ScriptsStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::from_db(
            crate::sled_snapshot::open_lean(path).map_err(|_| "scripts database unavailable")?,
        )
    }
    pub fn temporary() -> Result<Self, String> {
        Self::from_db(
            sled::Config::new()
                .temporary(true)
                .open()
                .map_err(|_| "scripts database unavailable")?,
        )
    }
    fn from_db(db: sled::Db) -> Result<Self, String> {
        Ok(Self {
            db,
            lock: Arc::new(Mutex::new(())),
        })
    }
    pub fn list(&self) -> Result<Vec<Script>, String> {
        self.db
            .iter()
            .map(|entry| {
                let (_, value) = entry.map_err(|_| "scripts read failed")?;
                serde_json::from_slice::<Script>(&value)
                    .map(normalize_script)
                    .map_err(|_| "invalid script record".into())
            })
            .collect()
    }
    pub fn get(&self, id: &str) -> Result<Script, String> {
        let value = self
            .db
            .get(id)
            .map_err(|_| "scripts read failed")?
            .ok_or("script not found")?;
        serde_json::from_slice::<Script>(&value)
            .map(normalize_script)
            .map_err(|_| "invalid script record".into())
    }
    pub fn put(&self, mut input: ScriptInput, expected: u64) -> Result<Script, String> {
        let _lock = self.lock.lock().map_err(|_| "scripts lock failed")?;
        input.name = input.name.trim().into();
        let normalized_ids = normalize_profile_ids(
            input.profile_id.take(),
            std::mem::take(&mut input.profile_ids),
        );
        input.profile_id = normalized_ids.first().cloned();
        input.profile_ids = normalized_ids;

        if input.id.is_empty()
            || input.id.len() > 128
            || input.name.is_empty()
            || input.name.len() > 256
            || input.command.trim().is_empty()
            || input.command.len() > 64 * 1024
            || input.description.len() > 16 * 1024
            || input.command.contains('\0')
            || input.description.contains('\0')
            || input.default_args.len() > 4096
            || input.default_args.contains('\0')
            || input.profile_ids.len() > 256
            || input
                .profile_ids
                .iter()
                .any(|id| id.is_empty() || id.len() > 128 || id.contains('\0'))
            || input.params.len() > 32
        {
            return Err("invalid script fields".into());
        }
        let mut param_names = HashSet::new();
        for param in &mut input.params {
            param.name = param.name.trim().to_string();
            param.label = param.label.trim().to_string();
            if !valid_param_name(&param.name)
                || !param_names.insert(param.name.clone())
                || param.label.len() > 128
                || param.label.contains('\0')
                || param.default_value.len() > 4096
                || param.default_value.contains('\0')
            {
                return Err("invalid script parameter definition".into());
            }
        }
        if !input.default_args.trim().is_empty() {
            split_shell_args(&input.default_args)?;
        }

        let old = self.db.get(&input.id).map_err(|_| "scripts read failed")?;
        let version = old
            .as_ref()
            .map(|v| serde_json::from_slice::<Script>(v).map(|s| s.version))
            .transpose()
            .map_err(|_| "invalid script record")?
            .unwrap_or(0);
        if expected != version {
            return Err("script version conflict".into());
        }
        let script = Script {
            input,
            version: version.checked_add(1).ok_or("script version overflow")?,
            updated_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        };
        self.db
            .insert(
                script.input.id.as_bytes(),
                serde_json::to_vec(&script).map_err(|_| "script encoding failed")?,
            )
            .map_err(|_| "scripts write failed")?;
        self.db.flush().map_err(|_| "scripts flush failed")?;
        Ok(script)
    }
    pub fn delete(&self, id: &str, expected: u64) -> Result<(), String> {
        let _lock = self.lock.lock().map_err(|_| "scripts lock failed")?;
        if self.get(id)?.version != expected {
            return Err("script version conflict".into());
        }
        self.db.remove(id).map_err(|_| "scripts delete failed")?;
        self.db.flush().map_err(|_| "scripts flush failed")?;
        Ok(())
    }
    pub fn references(&self, id: &str) -> Result<Vec<String>, String> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|s| {
                s.input.profile_id.as_deref() == Some(id)
                    || s.input.profile_ids.iter().any(|p| p == id)
            })
            .map(|s| s.input.name)
            .collect())
    }
}

pub struct ResolvedTarget {
    pub profile: SshProfile,
    pub known_hosts: KnownHosts,
    pub transport: SshTransportSettings,
}
fn target(profile: &SshProfile) -> String {
    format!("{}@{}:{}", profile.user, profile.host, profile.port)
}
fn route(profile: &SshProfile) -> Vec<String> {
    let mut result: Vec<_> = profile.jump_via.iter().flat_map(route).collect();
    result.push(target(profile));
    result
}

pub fn shell_quote(value: &str) -> String {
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

pub fn split_shell_args(input: &str) -> Result<Vec<String>, String> {
    if input.contains('\0') {
        return Err("invalid null byte in arguments".into());
    }
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            c if c.is_whitespace() => {
                if in_token {
                    args.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '\'' => {
                in_token = true;
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(c);
                }
                if !closed {
                    return Err("unterminated single quote in script arguments".into());
                }
            }
            '"' => {
                in_token = true;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '"' {
                        closed = true;
                        break;
                    }
                    if c == '\\' {
                        match chars.peek().copied() {
                            Some(next @ ('"' | '\\' | '$' | '`')) => {
                                chars.next();
                                current.push(next);
                            }
                            Some('\n') => {
                                chars.next();
                            }
                            _ => current.push('\\'),
                        }
                    } else {
                        current.push(c);
                    }
                }
                if !closed {
                    return Err("unterminated double quote in script arguments".into());
                }
            }
            '\\' => {
                in_token = true;
                match chars.next() {
                    Some('\n') => {}
                    Some(next) => current.push(next),
                    None => current.push('\\'),
                }
            }
            c => {
                in_token = true;
                current.push(c);
            }
        }
    }
    if in_token {
        args.push(current);
    }
    Ok(args)
}

#[derive(Clone)]
struct PreparedPlan {
    final_script: String,
    parsed_args: Vec<String>,
    use_sudo: bool,
    has_params: bool,
    preview_command: String,
}

fn prepare_script_plan(
    script: &ScriptInput,
    param_values: &HashMap<String, String>,
    args_str: &str,
    use_sudo: bool,
) -> Result<PreparedPlan, String> {
    let mut resolved_params = Vec::with_capacity(script.params.len());
    for param in &script.params {
        let value = param_values
            .get(&param.name)
            .cloned()
            .unwrap_or_else(|| param.default_value.clone());
        if value.contains('\0') || value.len() > 8192 {
            return Err(format!("invalid parameter value: {}", param.name));
        }
        if param.required && value.trim().is_empty() {
            return Err(format!("missing required parameter: {}", param.name));
        }
        resolved_params.push((param.name.clone(), value));
    }

    let mut body = script.command.clone();
    for (name, value) in &resolved_params {
        let token = format!("{{{{{name}}}}}");
        if body.contains(&token) {
            body = body.replace(&token, value);
        }
    }
    if body.contains('\0') {
        return Err("invalid null byte in command".into());
    }

    let parsed_args = if args_str.trim().is_empty() {
        Vec::new()
    } else {
        split_shell_args(args_str)?
    };

    let mut exports = String::new();
    for (name, value) in &resolved_params {
        exports.push_str(&format!("{name}={}; export {name}\n", shell_quote(value)));
    }
    let final_script = if exports.is_empty() {
        body.clone()
    } else if body.starts_with("#!") {
        if let Some(pos) = body.find('\n') {
            format!("{}\n{exports}{}", &body[..pos], &body[pos + 1..])
        } else {
            format!("{body}\n{exports}")
        }
    } else {
        format!("{exports}{body}")
    };

    let mut preview_command = String::new();
    if use_sudo {
        preview_command.push_str("# sudo: enabled\n");
    }
    if !resolved_params.is_empty() {
        for (name, value) in &resolved_params {
            preview_command.push_str(&format!("{name}={}\n", shell_quote(value)));
        }
    }
    preview_command.push_str(&body);
    if !parsed_args.is_empty() {
        let rendered_args: Vec<_> = parsed_args.iter().map(|a| shell_quote(a)).collect();
        preview_command.push_str(&format!("\n# args: {}", rendered_args.join(" ")));
    }

    Ok(PreparedPlan {
        final_script,
        parsed_args,
        use_sudo,
        has_params: !resolved_params.is_empty(),
        preview_command,
    })
}

fn build_remote_exec_command(
    script_name: &str,
    plan: &PreparedPlan,
    has_sudo_password: bool,
) -> String {
    let needs_wrapper = plan.use_sudo || !plan.parsed_args.is_empty() || plan.has_params;
    if !needs_wrapper {
        return plan.final_script.clone();
    }
    let runner = "s=\"$1\"; n=\"$2\"; shift 2; if command -v bash >/dev/null 2>&1; then exec bash -c \"$s\" \"$n\" \"$@\"; else exec sh -c \"$s\" \"$n\" \"$@\"; fi";
    let mut parts = vec![
        "sh".to_string(),
        "-c".to_string(),
        shell_quote(runner),
        shell_quote("_"),
        shell_quote(&plan.final_script),
        shell_quote(script_name),
    ];
    for arg in &plan.parsed_args {
        parts.push(shell_quote(arg));
    }
    let inner = parts.join(" ");
    if !plan.use_sudo {
        inner
    } else if has_sudo_password {
        format!("sudo -S -p '' -- {inner}")
    } else {
        format!("sudo -n -- {inner}")
    }
}

struct ConfirmationTarget {
    profile_id: String,
    route: Vec<String>,
}

struct Confirmation {
    script: Script,
    targets: Vec<ConfirmationTarget>,
    plan: PreparedPlan,
    multi: bool,
    expires: Instant,
    timeout: Duration,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskState {
    pub id: String,
    pub script_id: String,
    #[serde(default)]
    pub script_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    pub profile_id: String,
    pub target: String,
    pub status: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<u32>,
    pub error: Option<String>,
    pub truncated: bool,
}
struct Task {
    seq: u64,
    state: Arc<Mutex<TaskState>>,
    cancel: CancellationToken,
    done: CancellationToken,
}
#[derive(Clone)]
pub struct ScriptsService {
    pub store: ScriptsStore,
    confirmations: Arc<Mutex<HashMap<String, Confirmation>>>,
    tasks: Arc<Mutex<HashMap<String, Arc<Task>>>>,
    semaphore: Arc<Semaphore>,
    next_seq: Arc<AtomicU64>,
}
impl ScriptsService {
    pub fn new(store: ScriptsStore) -> Self {
        Self {
            store,
            confirmations: Arc::default(),
            tasks: Arc::default(),
            semaphore: Arc::new(Semaphore::new(MAX_ACTIVE)),
            next_seq: Arc::new(AtomicU64::new(1)),
        }
    }
    pub async fn dispatch<F, Fut>(
        &self,
        method: &str,
        params: Value,
        resolve: &F,
    ) -> Result<Value, String>
    where
        F: Fn(String) -> Fut + Sync,
        Fut: Future<Output = Result<ResolvedTarget, String>> + Send,
    {
        let text = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("missing {key}"))
        };
        let version = || {
            params
                .get("expectedVersion")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing expectedVersion".to_string())
        };
        match method {
            "scripts.list" => serde_json::to_value(self.store.list()?)
                .map_err(|_| "script encoding failed".into()),
            "scripts.get" => serde_json::to_value(self.store.get(&text("id")?)?)
                .map_err(|_| "script encoding failed".into()),
            "scripts.put" => {
                let mut input: ScriptInput =
                    serde_json::from_value(params.get("script").cloned().ok_or("missing script")?)
                        .map_err(|_| "invalid script fields")?;
                let normalized_ids = normalize_profile_ids(
                    input.profile_id.take(),
                    std::mem::take(&mut input.profile_ids),
                );
                input.profile_id = normalized_ids.first().cloned();
                input.profile_ids = normalized_ids;
                serde_json::to_value(self.store.put(input, version()?)?)
                    .map_err(|_| "script encoding failed".into())
            }
            "scripts.delete" => {
                self.store.delete(&text("id")?, version()?)?;
                Ok(json!(true))
            }
            "scripts.preview" => {
                let script = self.store.get(&text("id")?)?;
                let profile_id = text("profile_id")?;
                let resolved = resolve(profile_id.clone()).await?;
                Ok(
                    json!({"script_name":script.input.name,"profile_id":profile_id,"target":target(&resolved.profile)}),
                )
            }
            "scripts.prepare" => {
                let script = self.store.get(&text("id")?)?;
                let seconds = params
                    .get("timeout_seconds")
                    .and_then(Value::as_u64)
                    .unwrap_or(30);
                if !(1..=MAX_TIMEOUT_SECONDS).contains(&seconds) {
                    return Err(format!("timeout must be 1..{MAX_TIMEOUT_SECONDS} seconds"));
                }
                let (profile_ids, multi) =
                    if let Some(arr) = params.get("profile_ids").and_then(Value::as_array) {
                        let mut seen = HashSet::new();
                        let mut ids = Vec::new();
                        for entry in arr {
                            let id = entry
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .ok_or("invalid profile_ids entry")?;
                            if seen.insert(id.to_string()) {
                                ids.push(id.to_string());
                            }
                        }
                        if ids.is_empty() || ids.len() > MAX_TARGETS {
                            return Err(format!("select 1..={MAX_TARGETS} targets"));
                        }
                        (ids, true)
                    } else {
                        (vec![text("profile_id")?], false)
                    };

                let mut resolved_targets = Vec::with_capacity(profile_ids.len());
                for pid in &profile_ids {
                    let resolved = resolve(pid.clone()).await?;
                    resolved_targets.push((pid.clone(), resolved));
                }

                let use_sudo = params
                    .get("use_sudo")
                    .and_then(Value::as_bool)
                    .unwrap_or(script.input.use_sudo);
                let param_values: HashMap<String, String> = params
                    .get("param_values")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|_| "invalid param_values")?
                    .unwrap_or_default();
                let args_str = params
                    .get("args")
                    .and_then(Value::as_str)
                    .unwrap_or(&script.input.default_args);

                let plan = prepare_script_plan(&script.input, &param_values, args_str, use_sudo)?;

                let token = uuid::Uuid::new_v4().to_string();
                let mut confirmations = self
                    .confirmations
                    .lock()
                    .map_err(|_| "scripts lock failed")?;
                confirmations.retain(|_, c| c.expires > Instant::now());
                if confirmations.len() >= 32 {
                    return Err("too many pending confirmations".into());
                }

                let target_summaries: Vec<_> = resolved_targets
                    .iter()
                    .map(|(pid, r)| json!({ "profile_id": pid, "target": target(&r.profile) }))
                    .collect();
                let primary_id = resolved_targets[0].0.clone();
                let primary_target = if resolved_targets.len() == 1 {
                    target(&resolved_targets[0].1.profile)
                } else {
                    format!(
                        "{} (+{})",
                        target(&resolved_targets[0].1.profile),
                        resolved_targets.len() - 1
                    )
                };

                let response = json!({
                    "token": token,
                    "script_name": script.input.name,
                    "command": plan.preview_command,
                    "profile_id": primary_id,
                    "target": primary_target,
                    "targets": target_summaries,
                    "timeout_seconds": seconds,
                    "output_limit": OUTPUT_LIMIT,
                    "use_sudo": plan.use_sudo,
                    "multi": multi,
                });
                let confirmation_targets = resolved_targets
                    .into_iter()
                    .map(|(pid, r)| ConfirmationTarget {
                        profile_id: pid,
                        route: route(&r.profile),
                    })
                    .collect();
                confirmations.insert(
                    token,
                    Confirmation {
                        script,
                        targets: confirmation_targets,
                        plan,
                        multi,
                        expires: Instant::now() + Duration::from_secs(60),
                        timeout: Duration::from_secs(seconds),
                    },
                );
                Ok(response)
            }
            "scripts.run" => {
                let mut sudo_password = params
                    .get("sudo_password")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if let Some(pw) = &sudo_password {
                    if pw.contains('\0') || pw.len() > 4096 {
                        return Err("invalid sudo password".into());
                    }
                }
                let confirmation = self
                    .confirmations
                    .lock()
                    .map_err(|_| "scripts lock failed")?
                    .remove(&text("token")?)
                    .ok_or("confirmation missing or already consumed")?;
                if confirmation.expires <= Instant::now() {
                    return Err("confirmation expired; confirm again".into());
                }
                let current = self.store.get(&confirmation.script.input.id)?;
                if current.version != confirmation.script.version {
                    return Err("script or target changed; confirm again".into());
                }

                let mut resolved_targets = Vec::with_capacity(confirmation.targets.len());
                for ct in &confirmation.targets {
                    let resolved = resolve(ct.profile_id.clone()).await?;
                    if route(&resolved.profile) != ct.route {
                        return Err("script or target changed; confirm again".into());
                    }
                    resolved_targets.push((ct.profile_id.clone(), resolved));
                }

                let has_sudo_password = sudo_password.as_ref().is_some_and(|p| !p.is_empty());
                let exec_command = build_remote_exec_command(
                    &current.input.name,
                    &confirmation.plan,
                    has_sudo_password,
                );
                let batch_id = if confirmation.multi {
                    Some(uuid::Uuid::new_v4().to_string())
                } else {
                    None
                };

                let single_permit = if !confirmation.multi {
                    Some(
                        self.semaphore
                            .clone()
                            .try_acquire_owned()
                            .map_err(|_| "too many active script tasks".to_string())?,
                    )
                } else {
                    None
                };
                let mut created_tasks = Vec::with_capacity(resolved_targets.len());
                {
                    let mut tasks = self.tasks.lock().map_err(|_| "scripts lock failed")?;
                    let active_or_queued =
                        tasks.values().filter(|t| !t.done.is_cancelled()).count();
                    if active_or_queued + resolved_targets.len() > MAX_TASKS {
                        return Err("too many active or queued script tasks".into());
                    }
                    while tasks.len() + resolved_targets.len() > MAX_TASKS {
                        let Some(oldest) = tasks
                            .iter()
                            .filter(|(_, t)| t.done.is_cancelled())
                            .min_by_key(|(_, t)| t.seq)
                            .map(|(id, _)| id.clone())
                        else {
                            break;
                        };
                        tasks.remove(&oldest);
                    }

                    let initial_status = if confirmation.multi {
                        "queued"
                    } else {
                        "running"
                    };
                    for (profile_id, resolved) in &resolved_targets {
                        let id = uuid::Uuid::new_v4().to_string();
                        let state = TaskState {
                            id: id.clone(),
                            script_id: current.input.id.clone(),
                            script_name: current.input.name.clone(),
                            batch_id: batch_id.clone(),
                            profile_id: profile_id.clone(),
                            target: target(&resolved.profile),
                            status: initial_status.into(),
                            stdout: String::new(),
                            stderr: String::new(),
                            exit_code: None,
                            error: None,
                            truncated: false,
                        };
                        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
                        let task = Arc::new(Task {
                            seq,
                            state: Arc::new(Mutex::new(state.clone())),
                            cancel: CancellationToken::new(),
                            done: CancellationToken::new(),
                        });
                        tasks.insert(id, task.clone());
                        created_tasks.push((task, state));
                    }
                }

                let response = if confirmation.multi {
                    let states: Vec<_> = created_tasks.iter().map(|(_, s)| s.clone()).collect();
                    json!({ "batch_id": batch_id, "tasks": states })
                } else {
                    json!(created_tasks[0].1)
                };

                let mut single_permit = single_permit;
                for ((task, _), (_, resolved)) in created_tasks.into_iter().zip(resolved_targets) {
                    let semaphore = self.semaphore.clone();
                    let command = exec_command.clone();
                    let mut pw = sudo_password.clone();
                    let timeout = confirmation.timeout;
                    let used_sudo = confirmation.plan.use_sudo;
                    let multi = confirmation.multi;
                    let held_permit = single_permit.take();
                    tokio::spawn(async move {
                        if multi {
                            let permit = tokio::select! {
                                biased;
                                _ = task.cancel.cancelled() => {
                                    if let Some(mut s) = pw.take() { s.zeroize(); }
                                    if let Ok(mut state) = task.state.lock() {
                                        state.status = "cancelled".into();
                                    }
                                    task.done.cancel();
                                    return;
                                }
                                p = semaphore.acquire_owned() => p,
                            };
                            let Ok(_permit) = permit else {
                                if let Some(mut s) = pw.take() {
                                    s.zeroize();
                                }
                                if let Ok(mut state) = task.state.lock() {
                                    state.status = "failed".into();
                                    state.error = Some("task runner closed".into());
                                }
                                task.done.cancel();
                                return;
                            };
                            if task.cancel.is_cancelled() {
                                if let Some(mut s) = pw.take() {
                                    s.zeroize();
                                }
                                if let Ok(mut state) = task.state.lock() {
                                    state.status = "cancelled".into();
                                }
                                task.done.cancel();
                                return;
                            }
                            if let Ok(mut state) = task.state.lock() {
                                state.status = "running".into();
                            }
                            run_task(task, resolved, command, timeout, pw, used_sudo).await;
                        } else {
                            let _permit = held_permit;
                            run_task(task, resolved, command, timeout, pw, used_sudo).await;
                        }
                    });
                }
                if let Some(mut pw) = sudo_password.take() {
                    pw.zeroize();
                }
                Ok(response)
            }
            "scripts.tasks" => {
                let tasks = self.tasks.lock().map_err(|_| "scripts lock failed")?;
                let mut items: Vec<_> = tasks.values().cloned().collect();
                items.sort_by_key(|t| t.seq);
                let states: Result<Vec<_>, _> = items
                    .into_iter()
                    .map(|task| {
                        task.state
                            .lock()
                            .map(|state| state.clone())
                            .map_err(|_| "scripts lock failed")
                    })
                    .collect();
                Ok(json!(states?))
            }
            "scripts.status" | "scripts.cancel" => {
                let task = self
                    .tasks
                    .lock()
                    .map_err(|_| "scripts lock failed")?
                    .get(&text("id")?)
                    .cloned()
                    .ok_or("script task not found")?;
                if method == "scripts.cancel" {
                    task.cancel.cancel();
                    task.done.cancelled().await;
                }
                let state = task
                    .state
                    .lock()
                    .map_err(|_| "scripts lock failed")?
                    .clone();
                Ok(json!(state))
            }
            "scripts.cancelBatch" => {
                let batch_id = text("batch_id")?;
                let matching: Vec<_> = self
                    .tasks
                    .lock()
                    .map_err(|_| "scripts lock failed")?
                    .values()
                    .filter(|t| {
                        t.state
                            .lock()
                            .ok()
                            .is_some_and(|s| s.batch_id.as_deref() == Some(batch_id.as_str()))
                    })
                    .cloned()
                    .collect();
                for t in &matching {
                    t.cancel.cancel();
                }
                for t in &matching {
                    t.done.cancelled().await;
                }
                let mut states = Vec::with_capacity(matching.len());
                for t in matching {
                    let s = t.state.lock().map_err(|_| "scripts lock failed")?.clone();
                    states.push(s);
                }
                Ok(json!(states))
            }
            _ => Err("unknown scripts method".into()),
        }
    }
    pub async fn shutdown(&self) {
        let tasks: Vec<_> = self
            .tasks
            .lock()
            .expect("scripts lock")
            .values()
            .cloned()
            .collect();
        for task in &tasks {
            task.cancel.cancel();
        }
        for task in tasks {
            task.done.cancelled().await;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum StopReason {
    Cancelled,
    TimedOut,
    Failed,
}
pub async fn controlled<T>(
    future: impl Future<Output = Result<T, String>>,
    cancel: CancellationToken,
    timeout: Duration,
) -> Result<T, StopReason> {
    tokio::select! { biased; _ = cancel.cancelled() => Err(StopReason::Cancelled), result = tokio::time::timeout(timeout,future) => match result { Ok(Ok(value)) => Ok(value), Ok(Err(_)) => Err(StopReason::Failed), Err(_) => Err(StopReason::TimedOut) } }
}
pub struct BoundedOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    limit: usize,
}
impl BoundedOutput {
    pub fn new(limit: usize) -> Self {
        Self {
            stdout: Vec::new(),
            stderr: Vec::new(),
            limit,
        }
    }
    pub fn push(&mut self, stderr: bool, bytes: &[u8]) -> bool {
        let remaining = self
            .limit
            .saturating_sub(self.stdout.len() + self.stderr.len());
        let destination = if stderr {
            &mut self.stderr
        } else {
            &mut self.stdout
        };
        destination.extend_from_slice(&bytes[..remaining.min(bytes.len())]);
        bytes.len() > remaining
    }
}
async fn run_task(
    task: Arc<Task>,
    resolved: ResolvedTarget,
    command: String,
    timeout: Duration,
    mut sudo_password: Option<String>,
    used_sudo: bool,
) {
    let deadline = tokio::time::Instant::now() + timeout;
    let connect = async {
        ssh::connect_authenticated(
            &resolved.profile,
            Some(resolved.known_hosts),
            resolved.transport,
        )
        .await
        .map_err(|_| "SSH connection failed".into())
    };
    let result = controlled(connect, task.cancel.clone(), timeout).await;
    let outcome = match result {
        Err(reason) => Err(reason),
        Ok(handle) => {
            let execution = async {
                let mut channel = handle
                    .channel_open_session()
                    .await
                    .map_err(|_| "exec channel failed".to_string())?;
                channel
                    .exec(true, command.as_bytes())
                    .await
                    .map_err(|_| "exec request failed".to_string())?;
                // No PTY, shell injection into an existing session, or agent forwarding.
                if let Some(mut pw) = sudo_password.take() {
                    let mut line = Vec::with_capacity(pw.len() + 1);
                    line.extend_from_slice(pw.as_bytes());
                    line.push(b'\n');
                    pw.zeroize();
                    let send_res = channel.data(&line[..]).await;
                    line.zeroize();
                    send_res.map_err(|_| "exec sudo password send failed".to_string())?;
                }
                channel
                    .eof()
                    .await
                    .map_err(|_| "exec stdin close failed".to_string())?;
                let mut output = BoundedOutput::new(OUTPUT_LIMIT);
                let mut exit_code = None;
                let mut truncated = false;
                while let Some(message) = channel.wait().await {
                    match message {
                        russh::ChannelMsg::Data { data } => truncated = output.push(false, &data),
                        russh::ChannelMsg::ExtendedData { data, .. } => {
                            truncated = output.push(true, &data)
                        }
                        russh::ChannelMsg::ExitStatus { exit_status } => {
                            exit_code = Some(exit_status)
                        }
                        russh::ChannelMsg::Failure => return Err("exec rejected".into()),
                        russh::ChannelMsg::Close => break,
                        _ => {}
                    }
                    {
                        let mut state = task
                            .state
                            .lock()
                            .map_err(|_| "scripts lock failed".to_string())?;
                        state.stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                        state.stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                        state.exit_code = exit_code;
                        state.truncated = truncated;
                    }
                    if truncated {
                        break;
                    }
                }
                Ok((truncated, exit_code))
            };
            let result = controlled(
                execution,
                task.cancel.clone(),
                deadline.saturating_duration_since(tokio::time::Instant::now()),
            )
            .await;
            // Disconnect the dedicated connection for every outcome. Closing SSH cannot
            // guarantee termination of a remote command that deliberately daemonizes.
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                handle.disconnect(russh::Disconnect::ByApplication, "script finished", "en"),
            )
            .await;
            result
        }
    };
    if let Some(mut pw) = sudo_password.take() {
        pw.zeroize();
    }
    if let Ok(mut state) = task.state.lock() {
        state.status = match outcome {
            Ok((true, _)) => "output_limit",
            Ok((false, Some(_))) => {
                if used_sudo
                    && state.exit_code != Some(0)
                    && state.stderr.to_ascii_lowercase().contains("password is required")
                {
                    state.error = Some(
                        "sudo requires a password on this host; provide a one-time sudo password or configure NOPASSWD"
                            .into(),
                    );
                }
                "completed"
            }
            Ok((false, None)) => {
                state.error = Some("Connection closed without exit status".into());
                "failed"
            }
            Err(StopReason::Cancelled) => "cancelled",
            Err(StopReason::TimedOut) => "timed_out",
            Err(StopReason::Failed) => {
                state.error = Some(
                    "SSH connection or exec failed; check host trust and authentication".into(),
                );
                "failed"
            }
        }
        .into();
    }
    task.done.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::AuthMethod;

    fn dummy_target(name: &str) -> ResolvedTarget {
        let dir = std::env::temp_dir().join(format!("scripts-test-kh-{}", uuid::Uuid::new_v4()));
        ResolvedTarget {
            profile: SshProfile {
                host: format!("{name}.internal"),
                port: 22,
                user: "devops".into(),
                auth: AuthMethod::Agent,
                inherit: vec![],
                jump_via: vec![],
                jump_profile_ids: vec![],
                proxy_id: None,
                resolved_proxy: None,
            },
            known_hosts: KnownHosts::open(&dir).unwrap(),
            transport: SshTransportSettings::default(),
        }
    }

    #[test]
    fn shell_args_splitter_handles_quotes_and_errors() {
        assert_eq!(
            split_shell_args(r#"-c 5 -p "hello world" 'a b' foo\ bar"#).unwrap(),
            vec!["-c", "5", "-p", "hello world", "a b", "foo bar"]
        );
        assert!(split_shell_args("echo 'unclosed").is_err());
        assert!(split_shell_args("echo \"unclosed").is_err());
    }

    #[test]
    fn parameter_plan_substitutes_and_builds_sudo_wrapper() {
        let script = ScriptInput {
            id: "s1".into(),
            name: "my script".into(),
            command: "#!/bin/bash\necho {{svc}} $1".into(),
            description: String::new(),
            profile_id: None,
            profile_ids: vec!["h1".into(), "h2".into()],
            use_sudo: true,
            params: vec![ScriptParam {
                name: "svc".into(),
                label: "Service".into(),
                default_value: "nginx".into(),
                required: true,
            }],
            default_args: "--status".into(),
        };
        let plan = prepare_script_plan(
            &script,
            &HashMap::from([("svc".into(), "a'b".into())]),
            "--flag 'val'",
            true,
        )
        .unwrap();
        assert!(plan.preview_command.contains("echo a'b $1"));
        assert!(plan
            .final_script
            .starts_with("#!/bin/bash\nsvc='a'\\''b'; export svc\n"));
        let cmd_no_pw = build_remote_exec_command("my script", &plan, false);
        assert!(cmd_no_pw.starts_with("sudo -n -- sh -c "));
        let cmd_with_pw = build_remote_exec_command("my script", &plan, true);
        assert!(cmd_with_pw.starts_with("sudo -S -p '' -- sh -c "));
    }

    #[test]
    fn store_normalizes_legacy_profile_id_and_tracks_multi_references() {
        let store = ScriptsStore::temporary().unwrap();
        let saved = store
            .put(
                ScriptInput {
                    id: "s1".into(),
                    name: "test".into(),
                    command: "uptime".into(),
                    description: String::new(),
                    profile_id: Some("p1".into()),
                    profile_ids: vec![],
                    use_sudo: false,
                    params: vec![],
                    default_args: String::new(),
                },
                0,
            )
            .unwrap();
        assert_eq!(saved.input.profile_ids, vec!["p1"]);
        assert_eq!(saved.input.profile_id.as_deref(), Some("p1"));

        let updated = store
            .put(
                ScriptInput {
                    id: "s1".into(),
                    name: "test".into(),
                    command: "uptime".into(),
                    description: String::new(),
                    profile_id: None,
                    profile_ids: vec!["p2".into(), "p3".into()],
                    use_sudo: true,
                    params: vec![],
                    default_args: String::new(),
                },
                saved.version,
            )
            .unwrap();
        assert_eq!(updated.input.profile_ids, vec!["p2", "p3"]);
        assert!(store.references("p1").unwrap().is_empty());
        assert_eq!(store.references("p2").unwrap(), vec!["test"]);
        assert_eq!(store.references("p3").unwrap(), vec!["test"]);
    }

    #[tokio::test]
    async fn prepare_accepts_3600_timeout_and_multi_targets() {
        let store = ScriptsStore::temporary().unwrap();
        store
            .put(
                ScriptInput {
                    id: "s1".into(),
                    name: "multi".into(),
                    command: "echo {{msg}}".into(),
                    description: String::new(),
                    profile_id: None,
                    profile_ids: vec!["p1".into(), "p2".into()],
                    use_sudo: false,
                    params: vec![ScriptParam {
                        name: "msg".into(),
                        label: String::new(),
                        default_value: String::new(),
                        required: true,
                    }],
                    default_args: String::new(),
                },
                0,
            )
            .unwrap();
        let service = ScriptsService::new(store);
        let resolve = |id: String| async move { Ok(dummy_target(&id)) };

        // Missing required param rejected
        assert!(service
            .dispatch(
                "scripts.prepare",
                json!({"id": "s1", "profile_ids": ["p1", "p2"], "timeout_seconds": 3600}),
                &resolve,
            )
            .await
            .is_err());

        // Timeout 3601 rejected
        assert!(service
            .dispatch(
                "scripts.prepare",
                json!({"id": "s1", "profile_ids": ["p1"], "timeout_seconds": 3601, "param_values": {"msg": "hi"}}),
                &resolve,
            )
            .await
            .is_err());

        // Timeout 3600 with multi targets succeeds
        let prepared = service
            .dispatch(
                "scripts.prepare",
                json!({
                    "id": "s1",
                    "profile_ids": ["p1", "p2"],
                    "timeout_seconds": 3600,
                    "param_values": {"msg": "ok"}
                }),
                &resolve,
            )
            .await
            .unwrap();
        assert_eq!(prepared["timeout_seconds"], 3600);
        assert_eq!(prepared["targets"].as_array().unwrap().len(), 2);
        assert_eq!(prepared["multi"], true);
    }

    #[cfg(unix)]
    #[test]
    fn remote_exec_wrapper_executes_real_shell_preserving_name_params_and_args() {
        let script = ScriptInput {
            id: "s-exec".into(),
            name: "my_script".into(),
            command: "printf '%s|%s|%s' \"$0\" \"$svc\" \"$1/$2\"".into(),
            description: String::new(),
            profile_id: None,
            profile_ids: vec![],
            use_sudo: false,
            params: vec![ScriptParam {
                name: "svc".into(),
                label: String::new(),
                default_value: "nginx".into(),
                required: false,
            }],
            default_args: String::new(),
        };
        let plan = prepare_script_plan(
            &script,
            &HashMap::from([("svc".into(), "api'v1".into())]),
            "arg1 'arg two'",
            false,
        )
        .unwrap();
        let cmd = build_remote_exec_command(&script.name, &plan, false);
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .output()
            .expect("run sh");
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "my_script|api'v1|arg1/arg two"
        );
    }
}
