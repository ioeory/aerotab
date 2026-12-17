use super::*;

// --- settings.* ----------------------------------------------------------

pub(super) async fn require_settings(state: &AppState) -> Result<SettingsStore, RpcError> {
    state
        .settings
        .lock()
        .await
        .clone()
        .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "settings not configured"))
}

pub(super) fn redact_settings_entry(key: &str, value: &mut Value) {
    if key == "ai" {
        if let Some(map) = value.as_object_mut() {
            map.remove("apiKey");
        }
    }
}

pub(super) async fn validate_setting_write(
    st: &AppState,
    key: &str,
    value: &Value,
) -> Result<(), RpcError> {
    if key == "ai" || key.starts_with("ai.") {
        return Err(invalid_params(
            "AI configuration must use device-local ai.config / keyring RPCs",
        ));
    }
    if key == "application" {
        let proxy = aerotab_shared::sync::backends::cloud::parse_app_proxy_from_settings(value);
        aerotab_shared::sync::backends::cloud::validate_app_proxy(&proxy)
            .map_err(invalid_params)?;
    }
    if key == crate::profile_inheritance::SETTINGS_KEY {
        let defaults = crate::profile_inheritance::parse_defaults(value).map_err(invalid_params)?;
        let profiles = match st.profiles.lock().await.clone() {
            Some(store) => store.list().await.map_err(|e| internal(e.to_string()))?,
            None => vec![],
        };
        let previous = load_group_defaults(st).await?;
        let changed = defaults
            .iter()
            .map(|(path, fields)| {
                let changed_fields = fields
                    .iter()
                    .filter(|(field, value)| {
                        previous.get(path).and_then(|old| old.get(*field)) != Some(*value)
                    })
                    .map(|(field, value)| (field.clone(), value.clone()))
                    .collect();
                (path.clone(), changed_fields)
            })
            .collect();
        let effective = crate::profile_inheritance::merge_catalog(&profiles, &defaults)
            .map_err(invalid_params)?;
        crate::profile_inheritance::validate_default_references(
            &changed,
            &effective,
            &load_proxies(st).await?,
        )
        .map_err(invalid_params)?;
        let old = crate::profile_inheritance::merge_catalog(&profiles, &previous)
            .map_err(invalid_params)?;
        let affected = effective
            .iter()
            .zip(&old)
            .filter(|(new, old)| serde_json::to_value(new).ok() != serde_json::to_value(old).ok())
            .map(|(p, _)| p.id)
            .collect();
        validate_affected_profiles(st, &effective, affected).await?;
    }
    Ok(())
}

pub(super) fn register_settings(dispatcher: &Dispatcher, state: Arc<AppState>) {
    #[derive(Debug, Deserialize)]
    struct ConfigureParams {
        path: String,
    }
    #[derive(Debug, Deserialize)]
    struct KeyParams {
        key: String,
    }
    #[derive(Debug, Deserialize)]
    struct SetParams {
        key: String,
        value: Value,
    }

    {
        let st = state.clone();
        dispatcher.register("settings.configure", move |params| {
            let st = st.clone();
            async move {
                let p: ConfigureParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = SettingsStore::open(&p.path).map_err(|e| internal(e.to_string()))?;
                *st.settings.lock().await = Some(store);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("settings.get", move |params| {
            let st = st.clone();
            async move {
                let p: KeyParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_settings(&st).await?;
                if p.key == "ai" {
                    crate::ai::migrate(&store).map_err(internal)?;
                }
                let v = store.get(&p.key).map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "value": v }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("settings.set", move |params| {
            let st = st.clone();
            async move {
                let p: SetParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_settings(&st).await?;
                validate_setting_write(&st, &p.key, &p.value).await?;
                store
                    .set(&p.key, &p.value)
                    .map_err(|e| internal(e.to_string()))?;
                if p.key == "application" {
                    let proxy =
                        aerotab_shared::sync::backends::cloud::parse_app_proxy_from_settings(
                            &p.value,
                        );
                    aerotab_shared::sync::backends::cloud::set_app_proxy(proxy);
                }
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("settings.all", move |_params| {
            let st = st.clone();
            async move {
                let store = require_settings(&st).await?;
                let mut entries = store.all().map_err(|e| internal(e.to_string()))?;
                for entry in &mut entries {
                    redact_settings_entry(&entry.key, &mut entry.value);
                }
                serde_json::to_value(entries).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("settings.remove", move |params| {
            let st = st.clone();
            async move {
                let p: KeyParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_settings(&st).await?;
                let removed = store.remove(&p.key).map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "removed": removed }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("settings.reset", move |_params| {
            let st = st.clone();
            async move {
                let store = require_settings(&st).await?;
                store.reset().map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    // --- M8 — full-document YAML editor ---
    {
        let st = state.clone();
        dispatcher.register("settings.dumpYaml", move |_params| {
            let st = st.clone();
            async move {
                let store = require_settings(&st).await?;
                let entries = store.all().map_err(|e| internal(e.to_string()))?;
                let mut map = serde_yaml::Mapping::new();
                for mut e in entries {
                    if e.key == "ai" || e.key.starts_with("ai.") {
                        continue;
                    }
                    redact_settings_entry(&e.key, &mut e.value);
                    let v: serde_yaml::Value =
                        serde_yaml::to_value(&e.value).map_err(|err| internal(err.to_string()))?;
                    map.insert(serde_yaml::Value::String(e.key), v);
                }
                let yaml = serde_yaml::to_string(&serde_yaml::Value::Mapping(map))
                    .map_err(|err| internal(err.to_string()))?;
                Ok(json!({ "yaml": yaml }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("settings.loadYaml", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    yaml: String,
                    #[serde(default)]
                    replace: bool,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let parsed: serde_yaml::Value = serde_yaml::from_str(&p.yaml)
                    .map_err(|e| invalid_params(format!("yaml parse: {e}")))?;
                let map = match parsed {
                    serde_yaml::Value::Mapping(m) => m,
                    serde_yaml::Value::Null => serde_yaml::Mapping::new(),
                    _ => return Err(invalid_params("top-level YAML must be a mapping")),
                };
                let store = require_settings(&st).await?;
                let mut pending = Vec::with_capacity(map.len());
                for (k, v) in map {
                    let key = match k {
                        serde_yaml::Value::String(s) => s,
                        other => serde_yaml::to_string(&other)
                            .map_err(|e| invalid_params(e.to_string()))?
                            .trim()
                            .to_string(),
                    };
                    let json_v: Value =
                        serde_json::to_value(v).map_err(|e| internal(e.to_string()))?;
                    validate_setting_write(&st, &key, &json_v).await?;
                    pending.push((key, json_v));
                }
                if p.replace {
                    store.reset().map_err(|e| internal(e.to_string()))?;
                }
                let mut written = 0usize;
                for (key, json_v) in pending {
                    store
                        .set(&key, &json_v)
                        .map_err(|e| internal(e.to_string()))?;
                    written += 1;
                }
                Ok(json!({ "written": written }))
            }
        });
    }
}

// --- plugin.* ---

#[derive(Debug, Deserialize)]
struct PluginConfigureParams {
    /// Directory containing `*.wasm` plugin bundles.
    path: String,
}

#[derive(Debug, Deserialize)]
struct PluginInvokeParams {
    name: String,
    command: String,
    #[serde(default)]
    args: String,
}

#[derive(Debug, Deserialize)]
struct PluginLoadParams {
    /// Path to a single `.wasm` file to load on demand.
    path: String,
}

pub(super) fn register_plugins(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        let st = state.clone();
        dispatcher.register("plugin.configure", move |params| {
            let st = st.clone();
            async move {
                let p: PluginConfigureParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let n = st
                    .wasm_host
                    .load_dir(std::path::Path::new(&p.path))
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "loaded": n }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("plugin.list", move |_params| {
            let st = st.clone();
            async move {
                let list = st.wasm_host.list().await;
                Ok(json!(list))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("plugin.invoke", move |params| {
            let st = st.clone();
            async move {
                let p: PluginInvokeParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let r = st
                    .wasm_host
                    .invoke(&p.name, &p.command, &p.args)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "result": r }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("plugin.reload", move |_params| {
            let st = st.clone();
            async move {
                let n = st
                    .wasm_host
                    .reload()
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "loaded": n }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("plugin.load", move |params| {
            let st = st.clone();
            async move {
                let p: PluginLoadParams =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let name = st
                    .wasm_host
                    .load_file(std::path::Path::new(&p.path))
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "name": name }))
            }
        });
    }
}
