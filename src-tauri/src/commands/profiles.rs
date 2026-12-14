use super::*;

// --- secret.* -------------------------------------------------------------

pub(super) fn validate_rpc_secret_account(
    account: Option<&str>,
    is_read: bool,
) -> Result<(), RpcError> {
    let Some(raw) = account else {
        return Ok(());
    };
    if raw.chars().any(char::is_control) || raw.trim().is_empty() {
        return Err(invalid_params("invalid secret account"));
    }
    let lower = raw.trim().to_ascii_lowercase();
    let protected = lower == "ai"
        || lower.starts_with("ai.")
        || lower == "mcp"
        || lower.starts_with("mcp.")
        || lower == "oauth"
        || lower.starts_with("oauth.")
        || lower == "sync.drive.oauth";
    if protected || (is_read && lower == "sync.s3.credentials") {
        return Err(invalid_params(
            "protected keyring account cannot be accessed via secret RPC",
        ));
    }
    Ok(())
}

pub(super) fn register_secret(dispatcher: &Dispatcher, _state: Arc<AppState>) {
    #[derive(Debug, Deserialize)]
    struct AcctSecret {
        #[serde(default)]
        account: Option<String>,
        secret: String,
    }
    #[derive(Debug, Deserialize)]
    struct Acct {
        #[serde(default)]
        account: Option<String>,
    }

    dispatcher.register("secret.setMaster", |params| async move {
        let p: AcctSecret =
            serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        validate_rpc_secret_account(p.account.as_deref(), false)?;
        secret::set_master(p.account.as_deref(), &p.secret).map_err(|e| internal(e.to_string()))?;
        Ok(Value::Null)
    });
    dispatcher.register("secret.getMaster", |params| async move {
        let p: Acct = serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        validate_rpc_secret_account(p.account.as_deref(), true)?;
        let s = secret::get_master(p.account.as_deref()).map_err(|e| internal(e.to_string()))?;
        Ok(json!({ "secret": s }))
    });
    dispatcher.register("secret.hasMaster", |params| async move {
        let p: Acct = serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        validate_rpc_secret_account(p.account.as_deref(), false)?;
        Ok(json!({ "has": secret::has_master(p.account.as_deref()) }))
    });
    dispatcher.register("secret.clearMaster", |params| async move {
        let p: Acct = serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
        validate_rpc_secret_account(p.account.as_deref(), false)?;
        secret::clear_master(p.account.as_deref()).map_err(|e| internal(e.to_string()))?;
        Ok(Value::Null)
    });
}

// --- profile.* ------------------------------------------------------------

pub(super) async fn require_profiles(state: &AppState) -> Result<ProfileStore, RpcError> {
    state
        .profiles
        .lock()
        .await
        .clone()
        .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "profile store not configured"))
}

pub(super) fn register_resources(dispatcher: &Dispatcher, state: Arc<AppState>) {
    crate::mcp::batch::register_rpc(dispatcher, state.clone());
    {
        let st = state.clone();
        dispatcher.register("notes.editState", move |params| {
            let st = st.clone();
            async move {
                let owner = params["owner"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() < 128)
                    .ok_or_else(|| invalid_params("editor owner required"))?;
                let dirty = params["dirty"]
                    .as_bool()
                    .ok_or_else(|| invalid_params("dirty required"))?;
                let store = st
                    .get_or_open_notes()
                    .await
                    .map_err(internal)?
                    .ok_or_else(|| internal("notes store unavailable"))?;
                store
                    .edit_state(owner.to_string(), dirty)
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({"paused":store.sync_paused()}))
            }
        });
    }
    for method in [
        "notes.list",
        "notes.put",
        "notes.delete",
        "notes.deleteImpact",
        "notes.putFolder",
    ] {
        let st = state.clone();
        dispatcher.register(method, move |params| {
            let st = st.clone();
            async move {
                let _operation = st.sync_operation.lock().await;
                let store = st
                    .get_or_open_notes()
                    .await
                    .map_err(internal)?
                    .ok_or_else(|| internal("notes store not configured"))?;
                let ids = require_profiles(&st)
                    .await?
                    .list()
                    .await
                    .map_err(|e| internal(e.to_string()))?
                    .into_iter()
                    .map(|p| p.id.to_string())
                    .collect::<Vec<_>>();
                crate::notes::dispatch(&store, method, params, &ids).map_err(invalid_params)
            }
        });
    }
    for method in [
        "scripts.list",
        "scripts.get",
        "scripts.put",
        "scripts.delete",
        "scripts.preview",
        "scripts.prepare",
        "scripts.run",
        "scripts.tasks",
        "scripts.status",
        "scripts.cancel",
        "scripts.cancelBatch",
    ] {
        let st = state.clone();
        dispatcher.register(method, move |params| {
            let st = st.clone();
            async move {
                let service = st
                    .get_or_open_scripts()
                    .await
                    .map_err(internal)?
                    .ok_or_else(|| internal("scripts store not configured"))?;
                if method == "scripts.put" {
                    if let Some(script_val) = params.get("script") {
                        let profiles_store = require_profiles(&st).await?;
                        let existing_ids: std::collections::HashSet<String> = script_val
                            .get("id")
                            .and_then(Value::as_str)
                            .and_then(|sid| service.store.get(sid).ok())
                            .map(|s| s.input.profile_ids.into_iter().collect())
                            .unwrap_or_default();
                        let mut check_ids = Vec::new();
                        if let Some(pid) = script_val.get("profile_id").and_then(Value::as_str) {
                            if !pid.trim().is_empty() {
                                check_ids.push(pid.trim().to_string());
                            }
                        }
                        if let Some(pids) = script_val.get("profile_ids").and_then(Value::as_array)
                        {
                            for v in pids {
                                if let Some(pid) = v.as_str() {
                                    if !pid.trim().is_empty() {
                                        check_ids.push(pid.trim().to_string());
                                    }
                                }
                            }
                        }
                        for id_str in check_ids {
                            if existing_ids.contains(&id_str) {
                                continue;
                            }
                            let uuid = Uuid::parse_str(&id_str)
                                .map_err(|_| invalid_params("invalid profile id"))?;
                            let profile = profiles_store
                                .get(uuid)
                                .await
                                .map_err(|e| internal(e.to_string()))?
                                .ok_or_else(|| invalid_params("profile not found"))?;
                            if !matches!(profile.spec, ProfileKind::Ssh { .. }) {
                                return Err(invalid_params("profile is not SSH"));
                            }
                        }
                    }
                }
                let resolve = |id: String| {
                    let st = st.clone();
                    async move {
                        let id =
                            Uuid::parse_str(&id).map_err(|_| "invalid profile id".to_string())?;
                        let profile = resolve_ssh_profile(&st, id).await.map_err(|e| e.message)?;
                        let known_hosts = st
                            .known_hosts
                            .lock()
                            .await
                            .clone()
                            .ok_or_else(|| "SSH trust store not configured".to_string())?;
                        Ok(crate::scripts::ResolvedTarget {
                            profile,
                            known_hosts,
                            transport: load_ssh_transport_settings(&st).await,
                        })
                    }
                };
                service
                    .dispatch(method, params, &resolve)
                    .await
                    .map_err(invalid_params)
            }
        });
    }
    for method in [
        "proxy.list",
        "proxy.save",
        "proxy.delete",
        "forwarding.list",
        "forwarding.save",
        "forwarding.delete",
        "forwarding.start",
        "forwarding.stop",
        "forwarding.running",
    ] {
        let st = state.clone();
        dispatcher.register(method, move |params: Value| {
            let st = st.clone();
            async move {
                let store = st
                    .get_or_open_network_resources()
                    .await
                    .map_err(internal)?
                    .ok_or_else(|| internal("network resource store not configured"))?;
                let id = || -> Result<Uuid, RpcError> { serde_json::from_value(params.get("id").cloned().unwrap_or(Value::Null)).map_err(|e| invalid_params(e.to_string())) };
                match method {
                    "proxy.list" => serde_json::to_value(store.list_proxies().map_err(|e| internal(e.to_string()))?).map_err(|e| internal(e.to_string())),
                    "forwarding.list" => serde_json::to_value(store.list_rules().map_err(|e| internal(e.to_string()))?).map_err(|e| internal(e.to_string())),
                    "proxy.save" => {
                        let resource: crate::network_resources::ProxyResource = serde_json::from_value(params.get("resource").cloned().unwrap_or(Value::Null)).map_err(|e| invalid_params(e.to_string()))?;
                        let profiles = require_profiles(&st).await?.list().await.map_err(|e| internal(e.to_string()))?;
                        let mut proxies = store.list_proxies().map_err(|e| internal(e.to_string()))?;
                        proxies.retain(|p| p.id != resource.id);
                        proxies.push(resource.clone());
                        let catalog = crate::profile_inheritance::merge_catalog(&profiles, &load_group_defaults(&st).await?).map_err(invalid_params)?;
                        let mut affected = crate::profile_inheritance::proxy_dependents_ids(&catalog, resource.id);
                        if let crate::network_resources::ProxyConfig::SshJump { profile_id } = resource.config {
                            if !catalog.iter().any(|p| p.id == profile_id && matches!(p.spec, ProfileKind::Ssh { .. })) { return Err(invalid_params("proxy target is not a saved SSH profile")); }
                            affected.insert(profile_id);
                        }
                        crate::profile_inheritance::validate_affected(&catalog, &proxies, affected).map_err(invalid_params)?;
                        store.save_proxy(resource).map_err(|e| invalid_params(e.to_string()))?;
                        Ok(Value::Null)
                    }
                    "proxy.delete" => {
                        let id = id()?;
                        let mut profiles = require_profiles(&st).await?.list().await.map_err(|e| internal(e.to_string()))?;
                        profiles.extend(load_effective_catalog(&st).await?);
                        let mut deps = crate::profile_inheritance::proxy_dependents(&profiles, id);
                        deps.extend(crate::profile_inheritance::group_dependents(&load_group_defaults(&st).await?, "proxy_id", &id.to_string()));
                        Ok(json!({"removed": store.delete_proxy(id, &deps).map_err(|e| invalid_params(e.to_string()))?}))
                    }
                    "forwarding.save" => {
                        let rule: crate::network_resources::ForwardingRule = serde_json::from_value(params.get("rule").cloned().unwrap_or(Value::Null)).map_err(|e| invalid_params(e.to_string()))?;
                        resolve_ssh_profile(&st, rule.profile_id).await?;
                        store.save_rule(rule).map_err(|e| invalid_params(e.to_string()))?;
                        Ok(Value::Null)
                    }
                    "forwarding.delete" => {
                        let id = id()?;
                        Ok(json!({"removed": store.delete_rule(id, &st.forwarding.dependents(id).await).map_err(|e| invalid_params(e.to_string()))?}))
                    }
                    "forwarding.start" => {
                        let rule = store.get_rule(id()?).map_err(|e| internal(e.to_string()))?.ok_or_else(|| invalid_params("forwarding rule not found"))?;
                        let profile = resolve_ssh_profile(&st, rule.profile_id).await?;
                        let kh = st.known_hosts.lock().await.clone();
                        serde_json::to_value(st.forwarding.start(&rule, profile, &st.tunnels, kh).await.map_err(|e| internal(e.to_string()))?).map_err(|e| internal(e.to_string()))
                    }
                    "forwarding.stop" => Ok(json!({"stopped": st.forwarding.stop(id()?, &st.tunnels).await})),
                    "forwarding.running" => serde_json::to_value(st.forwarding.running(&st.tunnels).await).map_err(|e| internal(e.to_string())),
                    _ => unreachable!(),
                }
            }
        });
    }
}

pub(super) fn register_profiles(dispatcher: &Dispatcher, state: Arc<AppState>) {
    #[derive(Debug, Deserialize)]
    struct ConfigureParams {
        path: String,
    }
    #[derive(Debug, Deserialize)]
    struct IdParams {
        id: Uuid,
    }
    #[derive(Debug, Deserialize)]
    struct HealthCheckParams {
        #[serde(default)]
        ids: Vec<Uuid>,
        #[serde(default)]
        connect: bool,
    }

    {
        let st = state.clone();
        dispatcher.register("profile.configure", move |params| {
            let st = st.clone();
            async move {
                let p: ConfigureParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = ProfileStore::open(&p.path).map_err(|e| internal(e.to_string()))?;
                let dir = std::path::Path::new(&p.path)
                    .parent()
                    .ok_or_else(|| invalid_params("invalid profile path"))?;
                *st.notes.lock().await = Some(
                    crate::notes::NotesStore::open(dir.join("notes"))
                        .map_err(|e| internal(e.to_string()))?,
                );
                *st.scripts.lock().await = Some(Arc::new(crate::scripts::ScriptsService::new(
                    crate::scripts::ScriptsStore::open(dir.join("scripts"))
                        .map_err(|e| internal(e.to_string()))?,
                )));
                *st.network_resources.lock().await = Some(
                    crate::network_resources::NetworkResourceStore::open(dir)
                        .map_err(|e| internal(e.to_string()))?,
                );
                *st.profiles.lock().await = Some(store);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.list", move |_params| {
            let st = st.clone();
            async move {
                let Some(store) = st.profiles.lock().await.clone() else {
                    tracing::warn!("profile.list: store not configured");
                    return Ok(json!([]));
                };
                let list = store.list().await.map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(list).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.get", move |params| {
            let st = st.clone();
            async move {
                let p: IdParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_profiles(&st).await?;
                let v = store.get(p.id).await.map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(v).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.effective", move |params| {
            let st = st.clone();
            async move {
                let p: IdParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_profiles(&st).await?;
                let raw = store
                    .get(p.id)
                    .await
                    .map_err(|e| internal(e.to_string()))?
                    .ok_or_else(|| invalid_params("profile not found"))?;
                let defaults = load_group_defaults(&st).await?;
                serde_json::to_value(
                    crate::profile_inheritance::effective_profile(&raw, &defaults)
                        .map_err(invalid_params)?,
                )
                .map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.upsert", move |params| {
            let st = st.clone();
            async move {
                let profile: Profile =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_profiles(&st).await?;
                let mut catalog = store.list().await.map_err(|e| internal(e.to_string()))?;
                catalog.retain(|p| p.id != profile.id);
                catalog.push(profile.clone());
                let effective = crate::profile_inheritance::merge_catalog(
                    &catalog,
                    &load_group_defaults(&st).await?,
                )
                .map_err(invalid_params)?;
                validate_affected_profiles(
                    &st,
                    &effective,
                    std::collections::HashSet::from([profile.id]),
                )
                .await?;
                if let ProfileKind::Ssh { ssh } = &profile.spec {
                    if let Some(id) = ssh
                        .proxy_id
                        .filter(|_| !ssh.inherit.iter().any(|field| field == "proxy_id"))
                    {
                        let network = st
                            .get_or_open_network_resources()
                            .await
                            .map_err(internal)?
                            .ok_or_else(|| internal("proxy store not configured"))?;
                        if network
                            .get_proxy(id)
                            .map_err(|e| internal(e.to_string()))?
                            .is_none()
                        {
                            return Err(invalid_params("proxy resource not found"));
                        }
                    }
                }
                store
                    .upsert_synced(profile)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.delete", move |params| {
            let st = st.clone();
            async move {
                let p: IdParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_profiles(&st).await?;
                let mut dependencies = crate::profile_inheritance::group_dependents(
                    &load_group_defaults(&st).await?,
                    "jump",
                    &p.id.to_string(),
                );
                dependencies.extend(crate::profile::profile_dependents(
                    &load_effective_catalog(&st).await?,
                    p.id,
                ));
                if let Some(notes) = st.get_or_open_notes().await.map_err(internal)? {
                    dependencies.extend(
                        notes
                            .profile_references(&p.id.to_string())
                            .map_err(|e| internal(e.to_string()))?,
                    );
                }
                if let Some(scripts) = st.get_or_open_scripts().await.map_err(internal)? {
                    dependencies.extend(
                        scripts
                            .store
                            .references(&p.id.to_string())
                            .map_err(|e| internal(e.to_string()))?,
                    );
                }
                if let Some(network) = st.get_or_open_network_resources().await.map_err(internal)? {
                    dependencies.extend(
                        network
                            .profile_dependents(p.id)
                            .map_err(|e| internal(e.to_string()))?,
                    );
                }
                if !dependencies.is_empty() {
                    return Err(invalid_params(format!(
                        "profile is referenced by: {}",
                        dependencies.join(", ")
                    )));
                }
                let removed = store
                    .delete(p.id)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "removed": removed }))
            }
        });
    }
    {
        // M2 — built-in shells + ~/.ssh/config import. Stateless; doesn't
        // require the profile store to be configured.
        dispatcher.register("profile.discover", move |_params| async move {
            use std::time::Duration;
            let result = tokio::time::timeout(
                Duration::from_secs(8),
                tokio::task::spawn_blocking(|| {
                    let shells = crate::shell_detect::detect();
                    let ssh_config = crate::ssh_config::load_default();
                    (shells, ssh_config)
                }),
            )
            .await
            .map_err(|_| internal("profile.discover timed out (check ~/.ssh/config is readable)"))?
            .map_err(|e| internal(format!("profile.discover join: {e}")))?;
            let (shells, ssh_config) = result;
            Ok(json!({
                "shells": shells,
                "sshConfig": ssh_config,
            }))
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.healthCheck", move |params| {
            let st = st.clone();
            async move {
                let p: HealthCheckParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let mut profiles = require_profiles(&st)
                    .await?
                    .list()
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                if !p.ids.is_empty() {
                    profiles.retain(|profile| p.ids.contains(&profile.id));
                }
                let defaults = load_group_defaults(&st).await?;
                let catalog = crate::profile_inheritance::merge_catalog(&profiles, &defaults)
                    .map_err(invalid_params)?;
                let all_catalog = load_effective_catalog(&st).await?;
                let proxies = load_proxies(&st).await?;
                let kh = st.known_hosts.lock().await.clone();
                let vault = st.vault.lock().await.clone();
                let mut results = Vec::new();
                for mut profile in catalog {
                    let preparation = async {
                        if let ProfileKind::Ssh { ssh } = &mut profile.spec {
                            crate::profile_inheritance::validate_ssh_graph(
                                ssh,
                                &all_catalog,
                                &proxies,
                                Some(profile.id),
                            )
                            .map_err(invalid_params)?;
                            if p.connect {
                                *ssh = materialize_ssh_profile(&st, ssh.clone()).await?;
                            }
                        }
                        Ok::<_, RpcError>(())
                    }
                    .await;
                    if preparation.is_err() {
                        use crate::profile_health::{
                            HealthStatus, ProfileHealthCheck, ProfileHealthResult,
                        };
                        results.push(ProfileHealthResult {
                            id: profile.id,
                            name: profile.name,
                            status: HealthStatus::Error,
                            checks: vec![ProfileHealthCheck {
                                name: "Configuration".into(),
                                status: HealthStatus::Error,
                                message: "Invalid SSH inheritance or resource reference".into(),
                            }],
                        });
                    } else {
                        results.extend(
                            crate::profile_health::check_profiles(
                                vec![profile],
                                kh.clone(),
                                p.connect,
                                vault.clone(),
                            )
                            .await,
                        );
                    }
                }
                serde_json::to_value(results).map_err(|e| internal(e.to_string()))
            }
        });
    }
    register_profile_import(dispatcher, state.clone());
}

fn register_profile_import(dispatcher: &Dispatcher, state: Arc<AppState>) {
    use crate::import::{
        apply_import_items, import_detect, load_import_preview, mark_duplicates,
        ImportApplyItemInput, ImportPreviewResult,
    };
    use crate::profile::Profile;
    use crate::ssh::AuthMethod;

    #[derive(Debug, Deserialize)]
    struct ImportSourceParams {
        source: String,
    }

    #[derive(Debug, Deserialize)]
    struct ImportPreviewParams {
        source: String,
        #[serde(default)]
        path: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ImportApplyItem {
        source_id: String,
        #[serde(default)]
        overwrite: bool,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        auth: Option<AuthMethod>,
        #[serde(default)]
        duplicate_of: Option<Uuid>,
        #[serde(default)]
        profile: Option<Profile>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ImportApplyParams {
        source: String,
        #[serde(default)]
        path: Option<String>,
        items: Vec<ImportApplyItem>,
    }

    fn load_preview(source: &str, path: Option<&str>) -> Result<ImportPreviewResult, RpcError> {
        load_import_preview(source, path).map_err(invalid_params)
    }

    {
        dispatcher.register("profile.importDetect", move |params| async move {
            let p: ImportSourceParams =
                serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
            let result = import_detect(&p.source).map_err(invalid_params)?;
            serde_json::to_value(result).map_err(|e| internal(e.to_string()))
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.importPreview", move |params| {
            let st = st.clone();
            async move {
                let p: ImportPreviewParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let mut preview = load_preview(&p.source, p.path.as_deref())?;
                if let Ok(store) = require_profiles(&st).await {
                    if let Ok(existing) = store.list().await {
                        mark_duplicates(&mut preview.candidates, &existing);
                        preview.stats = crate::import::preview_stats(&preview.candidates);
                    }
                }
                serde_json::to_value(preview).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("profile.importApply", move |params| {
            let st = st.clone();
            async move {
                let p: ImportApplyParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_profiles(&st).await?;
                let mut preview = load_preview(&p.source, p.path.as_deref())?;
                let existing = store.list().await.map_err(|e| internal(e.to_string()))?;
                mark_duplicates(&mut preview.candidates, &existing);
                let by_id: std::collections::HashMap<String, _> = preview
                    .candidates
                    .into_iter()
                    .map(|c| (c.source_id.clone(), c))
                    .collect();
                let inputs: Vec<ImportApplyItemInput> = p
                    .items
                    .into_iter()
                    .map(|item| ImportApplyItemInput {
                        source_id: item.source_id,
                        overwrite: item.overwrite,
                        user: item.user,
                        auth: item.auth,
                        duplicate_of: item.duplicate_of,
                        profile: item.profile,
                    })
                    .collect();
                let result = apply_import_items(&store, &existing, &by_id, inputs).await;
                Ok(json!(result))
            }
        });
    }
}

// --- ssh.knownHosts.* -----------------------------------------------------

pub(super) fn register_known_hosts(dispatcher: &Dispatcher, state: Arc<AppState>) {
    #[derive(Debug, Deserialize)]
    struct ConfigureParams {
        dir: String,
    }
    #[derive(Debug, Deserialize)]
    struct HostParams {
        host: String,
    }

    {
        let st = state.clone();
        dispatcher.register("ssh.knownHosts.configure", move |params| {
            let st = st.clone();
            async move {
                let p: ConfigureParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let kh = KnownHosts::open(&p.dir).map_err(|e| internal(e.to_string()))?;
                *st.known_hosts.lock().await = Some(kh);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("ssh.knownHosts.list", move |_params| {
            let st = st.clone();
            async move {
                let kh = match st.known_hosts.lock().await.clone() {
                    Some(k) => k,
                    None => return Ok(Value::Array(vec![])),
                };
                let entries = kh
                    .list()
                    .into_iter()
                    .map(|(host, key)| {
                        json!({
                            "host": host,
                            "key_type": key.key_type,
                            "key_b64": key.key_b64,
                        })
                    })
                    .collect::<Vec<_>>();
                Ok(Value::Array(entries))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("ssh.knownHosts.remove", move |params| {
            let st = st.clone();
            async move {
                let p: HostParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let kh = st
                    .known_hosts
                    .lock()
                    .await
                    .clone()
                    .ok_or_else(|| invalid_params("known_hosts not configured"))?;
                let removed = kh.remove(&p.host).map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "removed": removed }))
            }
        });
    }
}
