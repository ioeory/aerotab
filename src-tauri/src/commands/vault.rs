use super::*;

// --- vault.* (M10) ---

pub(super) async fn require_vault(
    state: &Arc<AppState>,
) -> Result<crate::vault::VaultStore, RpcError> {
    state
        .vault
        .lock()
        .await
        .clone()
        .ok_or_else(|| internal("vault store not configured"))
}

pub(super) fn register_vault(dispatcher: &Dispatcher, state: Arc<AppState>) {
    {
        let st = state.clone();
        dispatcher.register("vault.configure", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    path: String,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store =
                    crate::vault::VaultStore::open(&p.path).map_err(|e| internal(e.to_string()))?;
                *st.vault.lock().await = Some(store);
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.status", move |_p| {
            let st = st.clone();
            async move {
                let store = match st.vault.lock().await.clone() {
                    Some(s) => s,
                    None => {
                        return Ok(
                            json!({ "configured": false, "initialized": false, "unlocked": false }),
                        )
                    }
                };
                let initialized = store
                    .is_initialized()
                    .map_err(|e| internal(e.to_string()))?;
                let unlocked = store.is_unlocked().await;
                Ok(json!({ "configured": true, "initialized": initialized, "unlocked": unlocked }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.initialize", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    password: String,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_vault(&st).await?;
                store
                    .initialize(p.password.as_bytes())
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.unlock", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    password: String,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_vault(&st).await?;
                store
                    .unlock(p.password.as_bytes())
                    .await
                    .map_err(|e| match e {
                        crate::vault::VaultError::BadPassword => invalid_params("bad password"),
                        other => internal(other.to_string()),
                    })?;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.lock", move |_p| {
            let st = st.clone();
            async move {
                // Finish an in-flight credential cycle before acknowledging manual lock.
                let _operation = st.sync_operation.lock().await;
                let store = require_vault(&st).await?;
                store.lock().await;
                Ok(Value::Null)
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.list", move |_p| {
            let st = st.clone();
            async move {
                let store = require_vault(&st).await?;
                let list = store.list().await.map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(list).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.get", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_vault(&st).await?;
                let entry = store
                    .get(&p.id)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(entry).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.put", move |params| {
            let st = st.clone();
            async move {
                let entry: crate::vault::VaultEntry =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_vault(&st).await?;
                let saved = store
                    .put(entry)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                serde_json::to_value(saved).map_err(|e| internal(e.to_string()))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.remove", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_vault(&st).await?;
                let profile_store = st.profiles.lock().await.clone();
                if let Some(profiles) = profile_store {
                    let mut list = profiles.list().await.map_err(|e| internal(e.to_string()))?;
                    list.extend(load_effective_catalog(&st).await?);
                    let mut dependencies = crate::profile::vault_dependents(&list, &p.id);
                    dependencies.extend(crate::profile_inheritance::group_dependents(
                        &load_group_defaults(&st).await?,
                        "auth",
                        &p.id,
                    ));
                    if let Some(network) =
                        st.get_or_open_network_resources().await.map_err(internal)?
                    {
                        dependencies.extend(
                            network
                                .vault_dependents(&p.id)
                                .map_err(|e| internal(e.to_string()))?,
                        );
                    }
                    if !dependencies.is_empty() {
                        return Err(invalid_params(format!(
                            "vault entry {} is used by {}",
                            p.id,
                            dependencies.join(", ")
                        )));
                    }
                }
                let removed = store
                    .remove(&p.id)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({ "removed": removed }))
            }
        });
    }
    {
        let st = state.clone();
        dispatcher.register("vault.changePassword", move |params| {
            let st = st.clone();
            async move {
                #[derive(Deserialize)]
                struct P {
                    old: String,
                    new: String,
                }
                let p: P =
                    serde_json::from_value(params).map_err(|e| invalid_params(e.to_string()))?;
                let store = require_vault(&st).await?;
                store
                    .change_password(p.old.as_bytes(), p.new.as_bytes())
                    .await
                    .map_err(|e| match e {
                        crate::vault::VaultError::BadPassword => invalid_params("bad password"),
                        other => internal(other.to_string()),
                    })?;
                Ok(Value::Null)
            }
        });
    }
}
