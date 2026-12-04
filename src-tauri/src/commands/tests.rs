use super::*;
use crate::ipc::Request;

fn req(method: &str, params: Value) -> Request {
    Request {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params,
    }
}

#[tokio::test]
async fn low_level_put_delete_invalidate_pending_but_keep_completed_approval() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let st = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, st.clone());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root,"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    let groups = vec![Group::Appearance];
    let id = Uuid::new_v4();
    for method in ["sync.put", "sync.delete"] {
        let preview = d
            .dispatch(req("sync.preview", json!({"groups":groups})))
            .await
            .result
            .unwrap();
        let token = serde_json::from_value(preview["previewToken"].clone()).unwrap();
        let r = d
            .dispatch(req(
                method,
                json!({"group":"Appearance","id":id,"data":BASE64.encode(b"changed")}),
            ))
            .await;
        assert!(r.error.is_none());
        assert!(require_completed_sync_setup(&st, &groups, Some(token))
            .await
            .is_err());
    }
    let preview = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await
        .result
        .unwrap();
    let token = serde_json::from_value(preview["previewToken"].clone()).unwrap();
    require_completed_sync_setup(&st, &groups, Some(token))
        .await
        .unwrap();
    d.dispatch(req(
        "sync.put",
        json!({"group":"Appearance","id":id,"data":BASE64.encode(b"new")}),
    ))
    .await;
    assert!(require_completed_sync_setup(&st, &groups, None)
        .await
        .is_ok());
}
#[tokio::test]
async fn approved_target_survives_reconfigure_restart_but_not_new_target() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let settings = SettingsStore::open(root.join("settings")).unwrap();
    let groups = vec![Group::Appearance];
    let state = AppState::new();
    *state.settings.lock().await = Some(settings.clone());
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let args = json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true});
    assert!(d
        .dispatch(req("sync.configureGit", args.clone()))
        .await
        .error
        .is_none());
    let preview = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await
        .result
        .unwrap();
    let token = serde_json::from_value(preview["previewToken"].clone()).unwrap();
    require_completed_sync_setup(&state, &groups, Some(token))
        .await
        .unwrap();
    let restarted = AppState::new();
    *restarted.settings.lock().await = Some(settings);
    let d = Dispatcher::new();
    register_all(&d, restarted.clone());
    assert!(d
        .dispatch(req("sync.configureGit", args))
        .await
        .error
        .is_none());
    assert!(
        require_completed_sync_setup(&restarted, &groups, None)
            .await
            .is_ok(),
        "same target approval must survive restart"
    );
    assert!(
        require_completed_sync_setup(&restarted, &[Group::Notes], None)
            .await
            .is_err()
    );
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("other"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    assert!(require_completed_sync_setup(&restarted, &groups, None)
        .await
        .is_err());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    assert!(
        require_completed_sync_setup(&restarted, &groups, None)
            .await
            .is_err(),
        "switching back cannot resurrect old consent"
    );
}

#[tokio::test]
async fn sync_approval_is_server_owned_group_bound_and_invalidated() {
    let st = AppState::new();
    let groups = vec![Group::Connections];
    assert!(require_completed_sync_setup(&st, &groups, None)
        .await
        .is_err());
    let token = Uuid::new_v4();
    st.sync_approval.lock().await.pending = Some((token, groups.clone(), json!({"publish":100})));
    assert!(
        require_completed_sync_setup(&st, &groups, Some(Uuid::new_v4()))
            .await
            .is_err()
    );
    assert!(
        require_completed_sync_setup(&st, &[Group::Appearance], Some(token))
            .await
            .is_err()
    );
    require_completed_sync_setup(&st, &groups, Some(token))
        .await
        .unwrap();
    require_completed_sync_setup(&st, &groups, None)
        .await
        .unwrap();
    invalidate_sync_approval(&st).await;
    assert!(require_completed_sync_setup(&st, &groups, None)
        .await
        .is_err());
    assert!(require_completed_sync_setup(&st, &groups, Some(token))
        .await
        .is_err());
}

#[tokio::test]
async fn core_version_works() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d.dispatch(req("core.version", json!(null))).await;
    assert!(r.result.unwrap().get("version").is_some());
}

#[tokio::test]
async fn core_protocol_version_returns_const() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d.dispatch(req("core.protocolVersion", json!(null))).await;
    assert_eq!(r.result.unwrap(), json!(crate::ipc::PROTOCOL_VERSION));
}

#[tokio::test]
async fn serial_list_ports_returns_array() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d.dispatch(req("serial.listPorts", json!(null))).await;
    assert!(r.result.unwrap().is_array());
}

#[tokio::test]
async fn session_list_starts_empty() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d.dispatch(req("session.list", json!(null))).await;
    assert_eq!(r.result.unwrap(), json!([]));
}

#[tokio::test]
async fn sync_get_requires_configuration() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d
        .dispatch(req(
            "sync.get",
            json!({"group": "Connections", "id": Uuid::nil()}),
        ))
        .await;
    let err = r.error.expect("must error when sync not configured");
    assert!(err.message.contains("sync not configured"));
}

#[tokio::test]
async fn sync_put_get_list_roundtrip_without_remote() {
    // Configure with a bogus WebDAV URL; we never call sync.now, so the
    // backend is never hit — exercises the local read/write path only.
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d
        .dispatch(req(
            "sync.configureWebdav",
            json!({
                "base_url": "http://127.0.0.1:1/dav",
                "master_password": "pw",
                "test_cheap_kdf": true,
            }),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);

    let rid = Uuid::new_v4();
    let payload = BASE64.encode(b"connection-blob");
    let r = d
        .dispatch(req(
            "sync.put",
            json!({"group": "Connections", "id": rid, "data": payload}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);

    let r = d
        .dispatch(req("sync.list", json!({"group": "Connections"})))
        .await;
    let ids = r.result.unwrap();
    assert_eq!(ids.as_array().unwrap().len(), 1);

    let r = d
        .dispatch(req("sync.get", json!({"group": "Connections", "id": rid})))
        .await;
    let got = r.result.unwrap();
    assert_eq!(got["data"], json!(BASE64.encode(b"connection-blob")));

    let r = d
        .dispatch(req(
            "sync.delete",
            json!({"group": "Connections", "id": rid}),
        ))
        .await;
    assert!(r.error.is_none());

    let r = d
        .dispatch(req("sync.get", json!({"group": "Connections", "id": rid})))
        .await;
    assert_eq!(r.result.unwrap(), Value::Null);
}

#[tokio::test]
async fn sync_reconfigure_preserves_device_identity() {
    let dir = std::env::temp_dir().join(format!("aerotab-identity-{}", Uuid::new_v4()));
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let args = json!({"repo_path": dir.join("repo"), "state_dir": dir.join("state"), "master_password": "pw", "test_cheap_kdf": true});
    let response = d.dispatch(req("sync.configureGit", args.clone())).await;
    assert!(response.error.is_none(), "{:?}", response.error);
    let first = response.result.unwrap();
    drop(d);
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let second = d
        .dispatch(req("sync.configureGit", args))
        .await
        .result
        .unwrap();
    assert_eq!(first["device_id"], second["device_id"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn compact_refuses_unproven_full_group_coverage() {
    let root = std::env::temp_dir().join(format!("aerotab-coverage-{}", Uuid::new_v4()));
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path": root, "master_password": "pw", "test_cheap_kdf": true})
        ))
        .await
        .error
        .is_none());
    let response = d.dispatch(req("sync.compact", json!({"groups": ["Connections", "Appearance", "Shortcuts", "PluginCfg", "Credentials"]}))).await;
    assert!(
        response.error.is_some(),
        "Group::ALL is not proof of reconciled coverage"
    );
    assert!(!root.join("v2/snapshots/latest").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn session_only_locked_credentials_skip_cycle_but_other_groups_sync() {
    let root = std::env::temp_dir().join(format!("aerotab-session-sync-{}", Uuid::new_v4()));
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let vault =
        crate::vault::VaultStore::open_with_params(root.join("vault"), KdfParams::test_cheap())
            .unwrap();
    vault.initialize(b"pw").await.unwrap();
    *state.vault.lock().await = Some(vault.clone());
    let configured = d.dispatch(req("sync.configureGit", json!({"repo_path":root.join("git"),"master_password":"sync-password","test_cheap_kdf":true}))).await;
    assert!(configured.error.is_none(), "{:?}", configured.error);
    let groups = vec![Group::Appearance, Group::Credentials];
    let preview = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await;
    assert!(preview.error.is_none(), "{:?}", preview.error);
    let token = serde_json::from_value(preview.result.unwrap()["previewToken"].clone()).unwrap();
    require_completed_sync_setup(&state, &groups, Some(token))
        .await
        .unwrap();
    assert!(d
        .dispatch(req("vault.lock", json!({})))
        .await
        .error
        .is_none());
    let refused = d
        .dispatch(req(
            "sync.ensureVaultUnlock",
            json!({"account":"sync.master"}),
        ))
        .await;
    assert!(
        refused.error.is_some(),
        "no-password compatibility RPC must reject locked vault"
    );
    let engine = require_engine(&state).await.unwrap();
    let cached_id = RecordId(Uuid::new_v4());
    engine
        .put_local(
            Group::Credentials,
            cached_id,
            b"cached plaintext must not upload".to_vec(),
        )
        .await
        .unwrap();
    let (results, bridge) = run_sync_now_cycle(&state, &groups, None).await.unwrap();
    assert!(bridge.credentials_skipped_locked);
    assert!(engine
        .snapshot_group(Group::Credentials)
        .await
        .iter()
        .any(|(id, record)| *id == cached_id && !record.tombstone));
    engine
        .delete_local(Group::Credentials, cached_id)
        .await
        .unwrap();
    assert!(results.iter().any(|(g, _)| *g == Group::Appearance));
    assert!(results.iter().all(|(g, _)| *g != Group::Credentials));
    assert!(!vault.is_unlocked().await);
    assert!(d
        .dispatch(req("sync.ensureVaultUnlock", json!({"password":"pw"})))
        .await
        .error
        .is_none());
    let (results, bridge) = run_sync_now_cycle(&state, &groups, None).await.unwrap();
    assert!(!bridge.credentials_skipped_locked);
    assert!(results.iter().any(|(g, _)| *g == Group::Credentials));
}

#[tokio::test]
async fn notes_preview_revision_and_dirty_auto_group_gate() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let store = crate::notes::NotesStore::open(root.join("notes")).unwrap();
    *state.notes.lock().await = Some(store.clone());
    let r = d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    let groups = vec![Group::Appearance, Group::Notes];
    let preview = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await;
    assert!(preview.error.is_none(), "{:?}", preview.error);
    let token: Uuid =
        serde_json::from_value(preview.result.unwrap()["previewToken"].clone()).unwrap();
    crate::notes::dispatch(&store,"notes.put",json!({"note":{"id":"n","parent_id":null,"title":"N","markdown":"local"},"expectedVersion":0}),&[]).unwrap();
    assert!(require_completed_sync_setup(&state, &groups, Some(token))
        .await
        .is_err());
    let preview = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await;
    let token: Uuid =
        serde_json::from_value(preview.result.unwrap()["previewToken"].clone()).unwrap();
    require_completed_sync_setup(&state, &groups, Some(token))
        .await
        .unwrap();
    let r = d
        .dispatch(req(
            "notes.editState",
            json!({"owner":"editor","dirty":true}),
        ))
        .await;
    assert!(r.error.is_none());
    let (results, bridge) = run_sync_now_cycle(&state, &groups, None).await.unwrap();
    assert!(bridge.notes_paused_dirty);
    assert!(results.iter().any(|(g, _)| *g == Group::Appearance));
    assert!(results.iter().all(|(g, _)| *g != Group::Notes));
    assert!(
        require_engine(&state)
            .await
            .unwrap()
            .list_local(Group::Notes)
            .await
            .is_empty(),
        "preview must not consume persisted export baseline"
    );
    d.dispatch(req(
        "notes.editState",
        json!({"owner":"editor","dirty":false}),
    ))
    .await;
    let (results, bridge) = run_sync_now_cycle(&state, &groups, None).await.unwrap();
    assert!(!bridge.notes_paused_dirty);
    assert!(results.iter().any(|(g, _)| *g == Group::Notes));
    assert_eq!(store.sync_snapshot().unwrap().0.len(), 1);
}

#[tokio::test]
async fn failed_reconfigure_preserves_backend_generation() {
    let root = std::env::temp_dir().join(format!("aerotab-generation-{}", Uuid::new_v4()));
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let args =
        json!({"repo_path": root.join("a"), "master_password": "pw", "test_cheap_kdf": true});
    assert!(d
        .dispatch(req("sync.configureGit", args))
        .await
        .error
        .is_none());
    let bad = root.join("bad");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("device-id"), "invalid UUID").unwrap();
    let args = json!({"repo_path": root.join("b"), "state_dir": bad, "master_password": "pw", "test_cheap_kdf": true});
    assert!(d
        .dispatch(req("sync.configureGit", args))
        .await
        .error
        .is_some());
    let git = state.git_backend.lock().await.clone().unwrap();
    git.put_blob("generation.bin", b"A").await.unwrap();
    assert!(root.join("a/generation.bin").exists());
    assert!(!root.join("b/generation.bin").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn rejoin_committed_identity_rejects_old_approval_before_rpc_cleanup() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let st = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, st.clone());
    let s = SettingsStore::open(root.join("s")).unwrap();
    *st.settings.lock().await = Some(s.clone());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    let groups = vec![Group::Appearance];
    let p = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await
        .result
        .unwrap();
    assert!(d
        .dispatch(req(
            "sync.now",
            json!({"groups":groups,"preview_token":p["previewToken"]})
        ))
        .await
        .error
        .is_none());
    let old = st.oplog.lock().await.clone().unwrap();
    let next = old.rejoin_successor(Uuid::new_v4()).await.unwrap();
    *st.oplog.lock().await = Some(Arc::new(next));
    assert!(
        require_completed_sync_setup(&st, &groups, None)
            .await
            .is_err(),
        "in-memory approval must be identity bound before RPC invalidate"
    );
    let restarted = AppState::new();
    *restarted.settings.lock().await = Some(s);
    let rd = Dispatcher::new();
    register_all(&rd, restarted.clone());
    assert!(rd
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    assert!(
        require_completed_sync_setup(&restarted, &groups, None)
            .await
            .is_err(),
        "persisted approval must not survive rejoin"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn pending_migration_restart_requires_preview_even_after_recovery() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let st = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, st.clone());
    let s = SettingsStore::open(root.join("s")).unwrap();
    *st.settings.lock().await = Some(s.clone());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    let groups = vec![Group::Appearance];
    let p = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await
        .result
        .unwrap();
    assert!(d
        .dispatch(req(
            "sync.now",
            json!({"groups":groups,"preview_token":p["previewToken"]})
        ))
        .await
        .error
        .is_none());
    let live = require_engine(&st).await.unwrap();
    s.local_set("sync.testProjectionFault", &json!("journal"))
        .unwrap();
    assert!(
        projection::commit_projection(&st, &live, &live.preview_copy().await, &groups, true)
            .await
            .is_err()
    );
    let restarted = AppState::new();
    *restarted.settings.lock().await = Some(s);
    let rd = Dispatcher::new();
    register_all(&rd, restarted.clone());
    assert!(rd
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    projection::recover_projection(&restarted).await.unwrap();
    assert!(require_completed_sync_setup(&restarted, &groups, None)
        .await
        .is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn cancel_current_c_dominates_known_profile_tombstone_and_appearance_b() {
    for group in [Group::Connections, Group::Appearance] {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let st = AppState::new();
        let d = Dispatcher::new();
        register_all(&d, st.clone());
        let s = SettingsStore::open(root.join("s")).unwrap();
        *st.settings.lock().await = Some(s.clone());
        let profiles = ProfileStore::open(root.join("p")).unwrap();
        *st.profiles.lock().await = Some(profiles.clone());
        let id = Uuid::new_v4();
        let profile=serde_json::from_value(json!({"id":id,"name":"A","kind":"ssh","ssh":{"host":"host","port":22,"user":"u","auth":"Agent"}})).unwrap();
        profiles.upsert(profile).await.unwrap();
        s.set("terminal", &json!({"fontSize":12})).unwrap();
        assert!(d
            .dispatch(req(
                "sync.configureGit",
                json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
            ))
            .await
            .error
            .is_none());
        let groups = vec![group];
        let p = d
            .dispatch(req("sync.preview", json!({"groups":groups})))
            .await
            .result
            .unwrap();
        assert!(d
            .dispatch(req(
                "sync.now",
                json!({"groups":groups,"preview_token":p["previewToken"]})
            ))
            .await
            .error
            .is_none());
        let live = require_engine(&st).await.unwrap();
        let remote = live.preview_copy().await;
        if group == Group::Connections {
            remote
                .delete_local(group, crate::sync::RecordId(id))
                .await
                .unwrap();
        } else {
            s.set("terminal", &json!({"fontSize":29})).unwrap();
            projection::export_candidate(&st, &remote, &groups)
                .await
                .unwrap();
            s.set("terminal", &json!({"fontSize":12})).unwrap();
        }
        let writer = OplogDriver::new(
            st.oplog.lock().await.as_ref().unwrap().blobs(),
            Uuid::new_v4(),
            b"pw",
            KdfParams::test_cheap(),
        )
        .with_protocol(3)
        .unwrap();
        writer.cycle(&remote, &groups).await.unwrap();
        let (candidate, _) = st
            .oplog
            .lock()
            .await
            .as_ref()
            .unwrap()
            .maintenance_candidate(&live, &groups)
            .await
            .unwrap();
        s.local_set("sync.testProjectionFault", &json!("journal"))
            .unwrap();
        assert!(
            projection::commit_projection(&st, &live, &candidate, &groups, false)
                .await
                .is_err()
        );
        if group == Group::Connections {
            let mut p = profiles.list().await.unwrap().remove(0);
            p.name = "C".into();
            profiles.upsert(p).await.unwrap();
        } else {
            s.set("terminal", &json!({"fontSize":40})).unwrap();
        }
        assert!(d
            .dispatch(req(
                "sync.maintenanceCancel",
                json!({"confirm":"CANCEL MAINTENANCE KEEP LOCAL"})
            ))
            .await
            .error
            .is_none());
        let p = d
            .dispatch(req("sync.preview", json!({"groups":groups})))
            .await
            .result
            .unwrap();
        let r = d
            .dispatch(req(
                "sync.now",
                json!({"groups":groups,"preview_token":p["previewToken"]}),
            ))
            .await;
        assert!(r.error.is_none(), "{:?}", r.error);
        if group == Group::Connections {
            assert_eq!(profiles.list().await.unwrap()[0].name, "C");
        } else {
            assert_eq!(s.get("terminal").unwrap().unwrap()["fontSize"], 40);
        }
        let _ = std::fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn cancelled_migration_keeps_protocol_and_current_store_and_allows_retry() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let st = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, st.clone());
    let s = SettingsStore::open(root.join("s")).unwrap();
    *st.settings.lock().await = Some(s.clone());
    *st.profiles.lock().await = Some(ProfileStore::open(root.join("p")).unwrap());
    s.set("terminal", &json!({"fontSize":12})).unwrap();
    assert!(d.dispatch(req("sync.configureGit",json!({"repo_path":root.join("git"),"master_password":"pw","protocol":2,"test_cheap_kdf":true}))).await.error.is_none());
    let live = require_engine(&st).await.unwrap();
    let candidate = live.preview_copy().await;
    projection::export_candidate(&st, &candidate, &[Group::Appearance])
        .await
        .unwrap();
    s.local_set("sync.testProjectionFault", &json!("journal"))
        .unwrap();
    assert!(
        projection::commit_projection(&st, &live, &candidate, &[Group::Appearance], true)
            .await
            .is_err()
    );
    s.set("terminal", &json!({"fontSize":40})).unwrap();
    assert!(d
        .dispatch(req(
            "sync.maintenanceCancel",
            json!({"confirm":"CANCEL MAINTENANCE KEEP LOCAL"})
        ))
        .await
        .error
        .is_none());
    assert_eq!(st.oplog.lock().await.as_ref().unwrap().protocol(), 2);
    assert_eq!(s.get("terminal").unwrap().unwrap()["fontSize"], 40);
    assert!(d
        .dispatch(req("sync.migrationPreview", json!({})))
        .await
        .error
        .is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn failed_notes_maintenance_cancel_then_sync_preserves_c_and_remote_b() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let st = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, st.clone());
    let s = SettingsStore::open(root.join("s")).unwrap();
    *st.settings.lock().await = Some(s.clone());
    *st.profiles.lock().await = Some(ProfileStore::open(root.join("p")).unwrap());
    let notes = crate::notes::NotesStore::open(root.join("notes")).unwrap();
    *st.notes.lock().await = Some(notes.clone());
    crate::notes::dispatch(&notes,"notes.put",json!({"note":{"id":"n","parent_id":null,"title":"A","markdown":"A","tags":[],"profile_ids":[]},"expectedVersion":0}),&[]).unwrap();
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    let groups = vec![Group::Notes];
    let p = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await
        .result
        .unwrap();
    assert!(d
        .dispatch(req(
            "sync.now",
            json!({"groups":groups,"preview_token":p["previewToken"]})
        ))
        .await
        .error
        .is_none());
    let live = require_engine(&st).await.unwrap();
    let remote = live.preview_copy().await;
    let (mut entities, _, _) = notes.sync_snapshot().unwrap();
    if let crate::notes::SyncEntity::Note(n) = &mut entities[0] {
        n.markdown = "B".into();
        n.version = 0;
        n.updated_at = 0;
    }
    let entity = entities.remove(0);
    remote
        .put_local(
            Group::Notes,
            entity.record_id(),
            serde_json::to_vec(&entity).unwrap(),
        )
        .await
        .unwrap();
    let writer = OplogDriver::new(
        st.oplog.lock().await.as_ref().unwrap().blobs(),
        Uuid::new_v4(),
        b"pw",
        KdfParams::test_cheap(),
    )
    .with_protocol(3)
    .unwrap();
    writer.cycle(&remote, &groups).await.unwrap();
    let (candidate, _) = st
        .oplog
        .lock()
        .await
        .as_ref()
        .unwrap()
        .maintenance_candidate(&live, &groups)
        .await
        .unwrap();
    s.local_set("sync.testProjectionFault", &json!("journal"))
        .unwrap();
    assert!(
        projection::commit_projection(&st, &live, &candidate, &groups, false)
            .await
            .is_err()
    );
    let (mut entities, _, rev) = notes.sync_snapshot().unwrap();
    if let crate::notes::SyncEntity::Note(n) = &mut entities[0] {
        n.markdown = "C".into();
    }
    notes.apply_sync(entities, vec![], rev).unwrap();
    assert!(projection::recover_projection(&st).await.is_err());
    let digest = live.preview_digest().await.unwrap();
    assert!(d
        .dispatch(req("sync.maintenanceCancel", json!({"confirm":"wrong"})))
        .await
        .error
        .is_some());
    assert_eq!(
        require_engine(&st)
            .await
            .unwrap()
            .preview_digest()
            .await
            .unwrap(),
        digest
    );
    assert!(d
        .dispatch(req(
            "sync.maintenanceCancel",
            json!({"confirm":"CANCEL MAINTENANCE KEEP LOCAL"})
        ))
        .await
        .error
        .is_none());
    assert!(require_completed_sync_setup(&st, &groups, None)
        .await
        .is_err());
    let p = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await
        .result
        .unwrap();
    let r = d
        .dispatch(req(
            "sync.now",
            json!({"groups":groups,"preview_token":p["previewToken"]}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    let text = serde_json::to_string(&notes.sync_snapshot().unwrap().0).unwrap();
    assert!(text.contains("C"), "local C lost: {text}");
    assert!(text.contains("B"), "remote B lost: {text}");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn maintenance_credentials_hash_guards_edits_deletes_and_locked_resolution() {
    for delete in [false, true] {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let st = AppState::new();
        let d = Dispatcher::new();
        register_all(&d, st.clone());
        let s = SettingsStore::open(root.join("s")).unwrap();
        *st.settings.lock().await = Some(s.clone());
        *st.profiles.lock().await = Some(ProfileStore::open(root.join("p")).unwrap());
        let vault =
            crate::vault::VaultStore::open_with_params(root.join("vault"), KdfParams::test_cheap())
                .unwrap();
        vault.initialize(b"vpw").await.unwrap();
        let entry: crate::vault::VaultEntry =
            serde_json::from_value(json!({"id":"e","label":"E","kind":"password","secret":"A"}))
                .unwrap();
        vault.put(entry.clone()).await.unwrap();
        *st.vault.lock().await = Some(vault.clone());
        assert!(d
            .dispatch(req(
                "sync.configureGit",
                json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
            ))
            .await
            .error
            .is_none());
        let live = require_engine(&st).await.unwrap();
        let candidate = live.preview_copy().await;
        projection::export_candidate(&st, &candidate, &[Group::Credentials])
            .await
            .unwrap();
        let mut b = entry.clone();
        b.secret = "B".into();
        vault.put(b).await.unwrap();
        projection::export_candidate(&st, &candidate, &[Group::Credentials])
            .await
            .unwrap();
        let writer = OplogDriver::new(
            st.oplog.lock().await.as_ref().unwrap().blobs(),
            Uuid::new_v4(),
            b"pw",
            KdfParams::test_cheap(),
        )
        .with_protocol(3)
        .unwrap();
        writer
            .cycle(&candidate, &[Group::Credentials])
            .await
            .unwrap();
        vault.put(entry.clone()).await.unwrap();
        s.local_set("sync.testProjectionFault", &json!("journal"))
            .unwrap();
        assert!(projection::commit_projection(
            &st,
            &live,
            &candidate,
            &[Group::Credentials],
            false
        )
        .await
        .is_err());
        let j = st
            .oplog
            .lock()
            .await
            .as_ref()
            .unwrap()
            .maintenance_journal()
            .unwrap()
            .unwrap();
        assert!(j["baseline"]["credentialsHash"].is_string());
        assert!(j["baseline"].get("secret").is_none());
        if delete {
            vault.remove("e").await.unwrap();
        } else {
            let mut e = entry;
            e.secret = "C".into();
            vault.put(e).await.unwrap();
        }
        assert!(projection::recover_projection(&st).await.is_err());
        let status = d
            .dispatch(req("sync.maintenanceStatus", json!({})))
            .await
            .result
            .unwrap();
        assert_eq!(status["checkpointChanged"], true);
        assert!(!status.to_string().contains("secret"));
        vault.lock().await;
        let before = require_engine(&st)
            .await
            .unwrap()
            .preview_digest()
            .await
            .unwrap();
        assert!(d
            .dispatch(req(
                "sync.maintenanceCancel",
                json!({"confirm":"CANCEL MAINTENANCE KEEP LOCAL"})
            ))
            .await
            .error
            .is_some());
        assert_eq!(
            require_engine(&st)
                .await
                .unwrap()
                .preview_digest()
                .await
                .unwrap(),
            before
        );
        vault.unlock(b"vpw").await.unwrap();
        assert!(d
            .dispatch(req(
                "sync.maintenanceCancel",
                json!({"confirm":"CANCEL MAINTENANCE KEEP LOCAL"})
            ))
            .await
            .error
            .is_none());
        let groups = vec![Group::Credentials];
        let p = d
            .dispatch(req("sync.preview", json!({"groups":groups})))
            .await
            .result
            .unwrap();
        let r = d
            .dispatch(req(
                "sync.now",
                json!({"groups":groups,"preview_token":p["previewToken"]}),
            ))
            .await;
        assert!(r.error.is_none(), "{:?}", r.error);
        if delete {
            assert!(vault.list().await.unwrap().is_empty());
        } else {
            assert_eq!(vault.get("e").await.unwrap().secret, "C");
        }
        let inspected = d
            .dispatch(req("sync.recoveryInspect", json!({})))
            .await
            .result
            .unwrap();
        assert_eq!(inspected["available"], true);
        assert!(!inspected.to_string().contains("secret"));
        let exported = d
            .dispatch(req("sync.recoveryExport", json!({})))
            .await
            .result
            .unwrap();
        assert_eq!(exported["encrypted"], true);
        let r = d
            .dispatch(req(
                "sync.recoveryRestore",
                json!({"confirm":"RESTORE LOCAL RECOVERY"}),
            ))
            .await;
        assert!(r.error.is_none(), "{:?}", r.error);
        assert!(require_completed_sync_setup(&st, &groups, None)
            .await
            .is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn recovery_stops_for_post_crash_profile_and_notes_tombstones() {
    for group in [Group::Connections, Group::Notes] {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let st = AppState::new();
        let d = Dispatcher::new();
        register_all(&d, st.clone());
        let s = SettingsStore::open(root.join("s")).unwrap();
        *st.settings.lock().await = Some(s.clone());
        let profiles = ProfileStore::open(root.join("p")).unwrap();
        *st.profiles.lock().await = Some(profiles.clone());
        let notes = crate::notes::NotesStore::open(root.join("notes")).unwrap();
        *st.notes.lock().await = Some(notes.clone());
        let id = Uuid::new_v4();
        if group == Group::Connections {
            let p=serde_json::from_value(json!({"id":id,"name":"A","kind":"ssh","ssh":{"host":"host","port":22,"user":"u","auth":"Agent"}})).unwrap();
            profiles.upsert(p).await.unwrap();
        } else {
            crate::notes::dispatch(&notes,"notes.put",json!({"note":{"id":"n","parent_id":null,"title":"A","markdown":"A","tags":[],"profile_ids":[]},"expectedVersion":0}),&[]).unwrap();
        }
        assert!(d
            .dispatch(req(
                "sync.configureGit",
                json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
            ))
            .await
            .error
            .is_none());
        let live = require_engine(&st).await.unwrap();
        let candidate = live.preview_copy().await;
        projection::export_candidate(&st, &candidate, &[group])
            .await
            .unwrap();
        s.local_set("sync.testProjectionFault", &json!("journal"))
            .unwrap();
        assert!(
            projection::commit_projection(&st, &live, &candidate, &[group], false)
                .await
                .is_err()
        );
        if group == Group::Connections {
            let mut edited = profiles.list().await.unwrap().remove(0);
            edited.name = "C".into();
            profiles.upsert(edited).await.unwrap();
            assert!(projection::recover_projection(&st).await.is_err());
            assert_eq!(profiles.list().await.unwrap()[0].name, "C");
            profiles.delete(id).await.unwrap();
        } else {
            let (mut entities, _, rev) = notes.sync_snapshot().unwrap();
            if let crate::notes::SyncEntity::Note(note) = &mut entities[0] {
                note.markdown = "C".into();
            }
            notes.apply_sync(entities, vec![], rev).unwrap();
            assert!(projection::recover_projection(&st).await.is_err());
            let rev = notes.sync_snapshot().unwrap().2;
            notes.apply_sync(vec![], vec!["n".into()], rev).unwrap();
        }
        assert!(
            projection::recover_projection(&st).await.is_err(),
            "post-crash deletion must not resurrect"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn recovery_preserves_post_crash_settings_edit_and_delete() {
    for delete in [false, true] {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let st = AppState::new();
        let d = Dispatcher::new();
        register_all(&d, st.clone());
        let s = SettingsStore::open(root.join("s")).unwrap();
        s.set("terminal", &json!({"fontSize":12})).unwrap();
        *st.settings.lock().await = Some(s.clone());
        *st.profiles.lock().await = Some(ProfileStore::open(root.join("p")).unwrap());
        assert!(d
            .dispatch(req(
                "sync.configureGit",
                json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
            ))
            .await
            .error
            .is_none());
        let live = require_engine(&st).await.unwrap();
        let c = live.preview_copy().await;
        projection::export_candidate(&st, &c, &[Group::Appearance])
            .await
            .unwrap();
        s.local_set("sync.testProjectionFault", &json!("journal"))
            .unwrap();
        assert!(
            projection::commit_projection(&st, &live, &c, &[Group::Appearance], false)
                .await
                .is_err()
        );
        if delete {
            s.remove("terminal").unwrap();
        } else {
            s.set("terminal", &json!({"fontSize":40})).unwrap();
        }
        let before = s.get("terminal").unwrap();
        assert!(
            projection::recover_projection(&st).await.is_err(),
            "must stop rather than overwrite post-crash C"
        );
        assert_eq!(s.get("terminal").unwrap(), before);
        let _ = std::fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn projection_rejects_invalid_record_without_polluting_live_or_stores() {
    let root = std::env::temp_dir().join(format!("aerotab-project-reject-{}", Uuid::new_v4()));
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let settings = SettingsStore::open(root.join("settings")).unwrap();
    settings.set("terminal", &json!({"fontSize":12})).unwrap();
    *state.settings.lock().await = Some(settings.clone());
    *state.profiles.lock().await = Some(ProfileStore::open(root.join("profiles")).unwrap());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    let live = require_engine(&state).await.unwrap();
    let before = live.preview_digest().await.unwrap();
    let candidate = live.preview_copy().await;
    candidate
        .put_local(
            Group::Connections,
            crate::sync::RecordId(Uuid::new_v4()),
            b"invalid".to_vec(),
        )
        .await
        .unwrap();
    assert!(
        projection::commit_projection(&state, &live, &candidate, &Group::ALL, true)
            .await
            .is_err()
    );
    assert_eq!(
        require_engine(&state)
            .await
            .unwrap()
            .preview_digest()
            .await
            .unwrap(),
        before
    );
    assert_eq!(settings.get("terminal").unwrap().unwrap()["fontSize"], 12);
    assert!(state
        .oplog
        .lock()
        .await
        .as_ref()
        .unwrap()
        .maintenance_journal()
        .unwrap()
        .is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn projection_journal_recovers_every_commit_boundary_before_export() {
    for step in ["journal", "projection", "persistence", "install"] {
        let root = std::env::temp_dir().join(format!("aerotab-project-fault-{}", Uuid::new_v4()));
        let state = AppState::new();
        let d = Dispatcher::new();
        register_all(&d, state.clone());
        let settings = SettingsStore::open(root.join("settings")).unwrap();
        settings.set("terminal", &json!({"fontSize":12})).unwrap();
        *state.settings.lock().await = Some(settings.clone());
        let profiles = ProfileStore::open(root.join("profiles")).unwrap();
        *state.profiles.lock().await = Some(profiles.clone());
        assert!(d
            .dispatch(req(
                "sync.configureGit",
                json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
            ))
            .await
            .error
            .is_none());
        let live = require_engine(&state).await.unwrap();
        let candidate = live.preview_copy().await;
        let remote = SettingsStore::open(root.join("remote")).unwrap();
        remote.set("terminal", &json!({"fontSize":29})).unwrap();
        crate::sync::bridge::export_locals(
            &profiles,
            &remote,
            None,
            &[],
            &candidate,
            &[Group::Appearance],
        )
        .await
        .unwrap();
        settings
            .local_set("sync.testProjectionFault", &json!(step))
            .unwrap();
        assert!(projection::commit_projection(
            &state,
            &live,
            &candidate,
            &[Group::Appearance],
            false
        )
        .await
        .is_err());
        settings
            .local_set("sync.testProjectionFault", &Value::Null)
            .unwrap();
        // Recreate AppState and driver: exercise durable restart recovery,
        // not merely a retry against the already-installed candidate.
        let restarted = AppState::new();
        *restarted.settings.lock().await = Some(settings.clone());
        *restarted.profiles.lock().await = Some(profiles.clone());
        let rd = Dispatcher::new();
        register_all(&rd, restarted.clone());
        assert!(rd
            .dispatch(req(
                "sync.configureGit",
                json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
            ))
            .await
            .error
            .is_none());
        projection::recover_projection(&restarted).await.unwrap();
        assert_eq!(settings.get("terminal").unwrap().unwrap()["fontSize"], 29);
        let recovered = require_engine(&restarted).await.unwrap();
        let digest = recovered.preview_digest().await.unwrap();
        crate::sync::bridge::export_locals(
            &profiles,
            &settings,
            None,
            &[],
            &recovered,
            &[Group::Appearance],
        )
        .await
        .unwrap();
        assert_eq!(
            recovered.preview_digest().await.unwrap(),
            digest,
            "boundary {step} must not export stale A"
        );
        let p = rd
            .dispatch(req("sync.preview", json!({"groups":["Appearance"]})))
            .await
            .result
            .unwrap();
        let r = rd
            .dispatch(req(
                "sync.now",
                json!({"groups":["Appearance"],"preview_token":p["previewToken"]}),
            ))
            .await;
        assert!(r.error.is_none(), "{step}: {:?}", r.error);
        assert_eq!(settings.get("terminal").unwrap().unwrap()["fontSize"], 29);
        let _ = std::fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn compact_projects_pulled_setting_before_following_export() {
    let root = std::env::temp_dir().join(format!("aerotab-compact-projection-{}", Uuid::new_v4()));
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let settings = SettingsStore::open(root.join("settings")).unwrap();
    settings.set("terminal", &json!({"fontSize":12})).unwrap();
    *state.settings.lock().await = Some(settings.clone());
    let profiles = ProfileStore::open(root.join("profiles")).unwrap();
    *state.profiles.lock().await = Some(profiles.clone());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    let groups = vec![Group::Appearance];
    let p = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await
        .result
        .unwrap();
    assert!(d
        .dispatch(req(
            "sync.now",
            json!({"groups":groups,"preview_token":p["previewToken"]})
        ))
        .await
        .error
        .is_none());
    let remote = require_engine(&state).await.unwrap().preview_copy().await;
    let rs = SettingsStore::open(root.join("remote")).unwrap();
    rs.set("terminal", &json!({"fontSize":29})).unwrap();
    crate::sync::bridge::export_locals(&profiles, &rs, None, &[], &remote, &groups)
        .await
        .unwrap();
    let driver = OplogDriver::new(
        state.oplog.lock().await.as_ref().unwrap().blobs(),
        Uuid::new_v4(),
        b"pw",
        KdfParams::test_cheap(),
    )
    .with_protocol(3)
    .unwrap();
    driver.cycle(&remote, &groups).await.unwrap();
    let r = d
        .dispatch(req("sync.compact", json!({"groups":groups})))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    assert_eq!(
        settings.get("terminal").unwrap().unwrap()["fontSize"],
        29,
        "compact must import B into app store"
    );
    let r = d.dispatch(req("sync.now", json!({"groups":groups}))).await;
    assert!(r.error.is_none(), "{:?}", r.error);
    assert_eq!(settings.get("terminal").unwrap().unwrap()["fontSize"], 29);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn migration_projects_legacy_remote_setting_before_next_export() {
    let root = std::env::temp_dir().join(format!("aerotab-projection-{}", Uuid::new_v4()));
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let settings = SettingsStore::open(root.join("settings")).unwrap();
    settings.set("terminal", &json!({"fontSize":12})).unwrap();
    *state.settings.lock().await = Some(settings.clone());
    *state.profiles.lock().await = Some(ProfileStore::open(root.join("profiles")).unwrap());
    assert!(d.dispatch(req("sync.configureGit",json!({"repo_path":root.join("git"),"master_password":"pw","test_cheap_kdf":true,"protocol":2}))).await.error.is_none());
    let current = require_engine(&state).await.unwrap();
    let profiles = state.profiles.lock().await.clone().unwrap();
    crate::sync::bridge::export_locals(
        &profiles,
        &settings,
        None,
        &[],
        &current,
        &[Group::Appearance],
    )
    .await
    .unwrap();
    let remote = current.preview_copy().await;
    let remote_settings = SettingsStore::open(root.join("remote-settings")).unwrap();
    remote_settings
        .set("terminal", &json!({"fontSize":29}))
        .unwrap();
    let profiles = state.profiles.lock().await.clone().unwrap();
    crate::sync::bridge::export_locals(
        &profiles,
        &remote_settings,
        None,
        &[],
        &remote,
        &[Group::Appearance],
    )
    .await
    .unwrap();
    let writer = OplogDriver::new(
        state.oplog.lock().await.as_ref().unwrap().blobs(),
        Uuid::new_v4(),
        b"pw",
        KdfParams::test_cheap(),
    );
    writer.cycle(&remote, &[Group::Appearance]).await.unwrap();
    let p = d
        .dispatch(req("sync.migrationPreview", json!({})))
        .await
        .result
        .unwrap();
    let r = d
        .dispatch(req(
            "sync.migrateV3",
            json!({"previewToken":p["previewToken"],"confirm":"MIGRATE TO V3"}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    assert_eq!(
        settings.get("terminal").unwrap().unwrap()["fontSize"],
        29,
        "migration must project B, not leave A for next export"
    );
    let before = require_engine(&state)
        .await
        .unwrap()
        .preview_digest()
        .await
        .unwrap();
    crate::sync::bridge::export_locals(
        &profiles,
        &settings,
        None,
        &[],
        &require_engine(&state).await.unwrap(),
        &[Group::Appearance],
    )
    .await
    .unwrap();
    assert_eq!(
        require_engine(&state)
            .await
            .unwrap()
            .preview_digest()
            .await
            .unwrap(),
        before,
        "next export must not bump old A over B"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn explicit_v3_migration_preserves_legacy_and_enables_approved_compact() {
    let dir = std::env::temp_dir().join(format!("aerotab-migrate-{}", Uuid::new_v4()));
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":dir,"master_password":"pw","test_cheap_kdf":true,"protocol":2})
        ))
        .await
        .error
        .is_none());
    state
        .git_backend
        .lock()
        .await
        .as_ref()
        .unwrap()
        .put_blob("v2/retained", b"keep")
        .await
        .unwrap();
    let preview = d.dispatch(req("sync.migrationPreview", json!({}))).await;
    assert!(preview.error.is_none(), "{:?}", preview.error);
    let token = preview.result.unwrap()["previewToken"].clone();
    assert!(d
        .dispatch(req(
            "sync.migrateV3",
            json!({"previewToken":token,"confirm":"MIGRATE TO V3"})
        ))
        .await
        .error
        .is_none());
    assert_eq!(state.oplog.lock().await.as_ref().unwrap().protocol(), 3);
    assert_eq!(std::fs::read(dir.join("v2/retained")).unwrap(), b"keep");
    let groups = vec![Group::Connections];
    let preview = d
        .dispatch(req("sync.preview", json!({"groups":groups})))
        .await;
    assert!(preview.error.is_none(), "{:?}", preview.error);
    let r = d
        .dispatch(req(
            "sync.now",
            json!({"groups":groups,"preview_token":preview.result.unwrap()["previewToken"]}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    let r = d
        .dispatch(req("sync.compact", json!({"groups":groups})))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    assert_eq!(r.result.unwrap()["compacted"], true);
    assert!(dir.join("v3/snapshots").is_dir());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn v1_purge_compares_payload_and_tombstone_against_durable_v3() {
    let dir = std::env::temp_dir().join(format!("aerotab-v1-proof-{}", Uuid::new_v4()));
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    assert!(d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path":dir,"master_password":"pw","test_cheap_kdf":true})
        ))
        .await
        .error
        .is_none());
    let id = crate::sync::RecordId(Uuid::new_v4());
    let engine = require_engine(&state).await.unwrap();
    engine
        .put_local(Group::Connections, id, b"verified".to_vec())
        .await
        .unwrap();
    let record = engine
        .snapshot_group(Group::Connections)
        .await
        .pop()
        .unwrap()
        .1;
    let wire = serde_json::to_vec(&record).unwrap();
    let encrypted = crate::sync::crypto::encrypt(b"pw", &wire, KdfParams::test_cheap()).unwrap();
    let git = state.git_backend.lock().await.clone().unwrap();
    let path = format!("connections/{}.bin", id.0);
    git.put_blob(&path, &encrypted).await.unwrap();
    let fail = d.dispatch(req("sync.purgeV1", json!({}))).await;
    assert!(fail.error.is_some());
    assert!(dir.join(&path).exists());
    let preview = d
        .dispatch(req("sync.preview", json!({"groups":["Connections"]})))
        .await
        .result
        .unwrap();
    assert!(d
        .dispatch(req(
            "sync.now",
            json!({"groups":["Connections"],"preview_token":preview["previewToken"]})
        ))
        .await
        .error
        .is_none());
    let success = d.dispatch(req("sync.purgeV1", json!({}))).await;
    assert!(success.error.is_none(), "{:?}", success.error);
    assert_eq!(success.result.unwrap()["deleted"], 1);
    assert!(!dir.join(&path).exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn capacity_rpc_and_history_confirmation_are_enforced() {
    let dir = std::env::temp_dir().join(format!("aerotab-maintenance-{}", Uuid::new_v4()));
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let response = d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path": dir, "master_password": "pw", "test_cheap_kdf": true}),
        ))
        .await;
    assert!(response.error.is_none(), "{:?}", response.error);
    let response = d.dispatch(req("sync.capacity", json!({}))).await;
    assert!(response.error.is_none(), "{:?}", response.error);
    let capacity = response.result.unwrap();
    assert!(capacity["gitBytes"].as_u64().unwrap() > 0);
    assert_eq!(capacity["worktreeBytes"], 0);
    let response = d
        .dispatch(req(
            "sync.rewriteHistory",
            json!({"confirmation": "yes", "expectedOid": "invalid"}),
        ))
        .await;
    assert!(response.error.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn purge_v1_refuses_without_verified_migration() {
    let dir = std::env::temp_dir().join(format!("aerotab-purge-{}", Uuid::new_v4()));
    let d = Dispatcher::new();
    let state = AppState::new();
    register_all(&d, state.clone());
    let r = d
        .dispatch(req(
            "sync.configureGit",
            json!({"repo_path": dir, "master_password": "pw", "test_cheap_kdf": true}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    state
        .git_backend
        .lock()
        .await
        .as_ref()
        .unwrap()
        .put_blob(
            &format!("connections/{}.bin", Uuid::new_v4()),
            b"unverifiable legacy envelope",
        )
        .await
        .unwrap();
    let r = d.dispatch(req("sync.purgeV1", Value::Null)).await;
    assert!(
        r.error.is_some(),
        "must verify migration before legacy deletion"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn sync_configure_git_creates_repo() {
    let mut dir = std::env::temp_dir();
    dir.push(format!("aerotab-cmd-git-{}", Uuid::new_v4()));
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d
        .dispatch(req(
            "sync.configureGit",
            json!({
                "repo_path": dir.to_str().unwrap(),
                "master_password": "pw",
                "test_cheap_kdf": true,
            }),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    assert!(dir.join(".git").exists());

    // Local put + sync.now should populate the working tree.
    let rid = Uuid::new_v4();
    let payload = BASE64.encode(b"hello");
    let r = d
        .dispatch(req(
            "sync.put",
            json!({"group": "Connections", "id": rid, "data": payload}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    let preview = d
        .dispatch(req("sync.preview", json!(null)))
        .await
        .result
        .unwrap();
    let r = d
        .dispatch(req(
            "sync.now",
            json!({"preview_token":preview["previewToken"]}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    // Protocol 3 writes encrypted ops under v3/devices/<id>/ops/, not
    // legacy <group>/<uuid>.bin blobs.
    let v2 = dir.join("v3").join("devices");
    assert!(
        v2.is_dir(),
        "expected protocol-3 oplog layout under {}",
        v2.display()
    );
    let mut ops = 0usize;
    if let Ok(devs) = std::fs::read_dir(&v2) {
        for dev in devs.flatten() {
            let ops_dir = dev.path().join("ops");
            if let Ok(files) = std::fs::read_dir(ops_dir) {
                ops += files.count();
            }
        }
    }
    assert!(ops >= 1, "expected at least one op batch for {rid}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sync_persistence_survives_restart() {
    let mut state_dir = std::env::temp_dir();
    state_dir.push(format!("aerotab-cmd-state-{}", Uuid::new_v4()));
    let device = Uuid::new_v4();

    // First "process" — write a record.
    {
        let d = Dispatcher::new();
        register_all(&d, AppState::new());
        let r = d
            .dispatch(req(
                "sync.configureWebdav",
                json!({
                    "base_url": "http://127.0.0.1:1/dav",
                    "master_password": "pw",
                    "test_cheap_kdf": true,
                    "device_id": device,
                    "state_dir": state_dir.to_str().unwrap(),
                }),
            ))
            .await;
        assert!(r.error.is_none(), "{:?}", r.error);
        let r = d
            .dispatch(req(
                "sync.put",
                json!({
                    "group": "Appearance",
                    "id": Uuid::nil(),
                    "data": BASE64.encode(b"persisted"),
                }),
            ))
            .await;
        assert!(r.error.is_none());
    }
    // Second "process" — re-open and read.
    {
        let d = Dispatcher::new();
        register_all(&d, AppState::new());
        let r = d
            .dispatch(req(
                "sync.configureWebdav",
                json!({
                    "base_url": "http://127.0.0.1:1/dav",
                    "master_password": "pw",
                    "test_cheap_kdf": true,
                    "device_id": device,
                    "state_dir": state_dir.to_str().unwrap(),
                }),
            ))
            .await;
        assert!(r.error.is_none(), "{:?}", r.error);
        let r = d
            .dispatch(req(
                "sync.get",
                json!({"group": "Appearance", "id": Uuid::nil()}),
            ))
            .await;
        let got = r.result.unwrap();
        assert_eq!(got["data"], json!(BASE64.encode(b"persisted")));
    }
    let _ = std::fs::remove_dir_all(&state_dir);
}

#[tokio::test]
async fn sync_status_uses_persisted_success_history_after_restart() {
    let mut settings_dir = std::env::temp_dir();
    settings_dir.push(format!("aerotab-cmd-settings-{}", Uuid::new_v4()));
    let history_ms = 1_789_123_456_000_i64;

    // Seed local-only syncHistory before the settings store is opened by RPC.
    {
        let store = crate::settings::SettingsStore::open(&settings_dir).unwrap();
        crate::sync::history::append_success_at(
            &store,
            "manual",
            &[Group::Connections],
            &[(
                Group::Connections,
                crate::sync::SyncStats {
                    pushed: 1,
                    ..Default::default()
                },
            )],
            history_ms,
        )
        .unwrap();
    }

    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d
        .dispatch(req(
            "settings.configure",
            json!({ "path": settings_dir.to_str().unwrap() }),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    let r = d
        .dispatch(req(
            "sync.configureWebdav",
            json!({
                "base_url": "http://127.0.0.1:1/dav",
                "master_password": "pw",
                "test_cheap_kdf": true,
            }),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);

    let r = d.dispatch(req("sync.status", json!(null))).await;
    assert!(r.error.is_none(), "{:?}", r.error);
    assert_eq!(r.result.unwrap()["lastSyncMs"], json!(history_ms));

    let _ = std::fs::remove_dir_all(&settings_dir);
}

#[tokio::test]
async fn auto_sync_start_then_stop() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());

    // Start without configuration -> error.
    let r = d
        .dispatch(req("sync.startAutoSync", json!({"interval_ms": 1000})))
        .await;
    assert!(r.error.is_some());

    // Configure something local-only.
    let sync_dir = std::env::temp_dir().join(format!("aerotab-auto-{}", Uuid::new_v4()));
    let r = d
        .dispatch(req(
            "sync.configureGit",
            json!({
                "repo_path": sync_dir.to_str().unwrap(),
                "master_password": "pw",
                "test_cheap_kdf": true,
            }),
        ))
        .await;
    assert!(r.error.is_none());

    let preview = d
        .dispatch(req("sync.preview", json!(null)))
        .await
        .result
        .unwrap();
    let approved = d
        .dispatch(req(
            "sync.now",
            json!({"preview_token":preview["previewToken"]}),
        ))
        .await;
    assert!(approved.error.is_none());
    let r = d
        .dispatch(req("sync.startAutoSync", json!({"interval_ms": 60000})))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);

    let r = d.dispatch(req("sync.stopAutoSync", json!(null))).await;
    assert_eq!(r.result.unwrap(), json!({"stopped": true}));

    // Second stop is a no-op.
    let r = d.dispatch(req("sync.stopAutoSync", json!(null))).await;
    assert_eq!(r.result.unwrap(), json!({"stopped": false}));
}

#[tokio::test]
async fn group_defaults_effective_rpc_and_secret_rejection() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let dir = std::env::temp_dir().join(format!("group-defaults-{}", Uuid::new_v4()));
    for (method, path) in [
        ("profile.configure", dir.join("profiles.sled")),
        ("settings.configure", dir.clone()),
    ] {
        assert!(d
            .dispatch(req(method, json!({"path":path})))
            .await
            .error
            .is_none());
    }
    let id = Uuid::new_v4();
    let raw = json!({"id":id,"name":"host","group":"team/prod","kind":"ssh","ssh":{"host":"localhost","port":22,"user":"local","auth":"Agent","inherit":["user","port","proxy_id","jump"]}});
    assert!(d.dispatch(req("profile.upsert", raw)).await.error.is_none());
    let defaults = json!({"team":{"user":"parent","port":2222},"team/prod":{"user":"child","proxy_id":null,"jump_profile_ids":[]}});
    assert!(d
        .dispatch(req(
            "settings.set",
            json!({"key":"profile.groupDefaults","value":defaults})
        ))
        .await
        .error
        .is_none());
    let result = d.dispatch(req("profile.effective", json!({"id":id}))).await;
    assert!(result.error.is_none(), "{:?}", result.error);
    let value = result.result.unwrap();
    assert_eq!(value["profile"]["ssh"]["user"], "child");
    assert_eq!(value["profile"]["ssh"]["port"], 2222);
    assert_eq!(value["sources"]["user"], "team/prod");
    assert_eq!(value["sources"]["port"], "team");
    assert_eq!(
        d.dispatch(req("profile.get", json!({"id":id})))
            .await
            .result
            .unwrap()["ssh"]["user"],
        "local"
    );
    for auth in [
        json!({"Password":{"secret":"do-not-store"}}),
        json!({"PublicKey":{"key_path":"key","passphrase":"do-not-store"}}),
    ] {
        assert!(d
            .dispatch(req(
                "settings.set",
                json!({"key":"profile.groupDefaults","value":{"team":{"auth":auth}}})
            ))
            .await
            .error
            .is_some());
    }
}

async fn inheritance_review_state() -> (
    Arc<AppState>,
    Dispatcher,
    ProfileStore,
    SettingsStore,
    crate::network_resources::NetworkResourceStore,
) {
    let state = AppState::new();
    let dir = std::env::temp_dir().join(format!("inherit-review-{}", Uuid::new_v4()));
    let profiles = ProfileStore::open(dir.join("profiles")).unwrap();
    let settings = SettingsStore::open(&dir).unwrap();
    let network = crate::network_resources::NetworkResourceStore::open(&dir).unwrap();
    *state.profiles.lock().await = Some(profiles.clone());
    *state.settings.lock().await = Some(settings.clone());
    *state.network_resources.lock().await = Some(network.clone());
    let dispatcher = Dispatcher::new();
    register_all(&dispatcher, state.clone());
    (state, dispatcher, profiles, settings, network)
}

fn review_profile(id: Uuid, ssh: Value) -> Profile {
    serde_json::from_value(json!({"id":id,"name":"host","group":"team","kind":"ssh","ssh":ssh}))
        .unwrap()
}

#[tokio::test]
async fn inheritance_review_unrelated_broken_nodes_do_not_block_connections_or_deletion() {
    let (state, d, profiles, settings, _) = inheritance_review_state().await;
    let good = Uuid::new_v4();
    let broken = Uuid::new_v4();
    let base = json!({"host":"host","port":22,"user":"local","auth":"Agent"});
    profiles
        .upsert(review_profile(good, base.clone()))
        .await
        .unwrap();
    for extra in [
        json!({"jump_profile_ids":[Uuid::new_v4()]}),
        json!({"proxy_id":Uuid::new_v4()}),
        json!({"inherit":["unknown"]}),
    ] {
        let mut raw = base.clone();
        raw.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        profiles
            .upsert_synced(review_profile(broken, raw))
            .await
            .unwrap();
        assert!(resolve_ssh_profile(&state, good).await.is_ok());
        assert!(
            materialize_ssh_profile(&state, serde_json::from_value(base.clone()).unwrap())
                .await
                .is_ok()
        );
        assert!(d
            .dispatch(req(
                "profile.upsert",
                serde_json::to_value(review_profile(good, base.clone())).unwrap()
            ))
            .await
            .error
            .is_none());
        assert!(d
            .dispatch(req(
                "settings.set",
                json!({"key":"profile.groupDefaults","value":{"other":{"user":"new"}}})
            ))
            .await
            .error
            .is_none());
        let health = d
            .dispatch(req("profile.healthCheck", json!({"ids":[good, broken]})))
            .await;
        assert!(health.error.is_none(), "{:?}", health.error);
        let health = health.result.unwrap();
        assert_eq!(health.as_array().unwrap().len(), 2);
        assert_eq!(
            health
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == json!(broken))
                .unwrap()["status"],
            "error"
        );
        assert!(d
            .dispatch(req("profile.delete", json!({"id":broken})))
            .await
            .error
            .is_none());
    }
    settings
        .set(
            "profile.groupDefaults",
            &json!({"unused":{"jump_profile_ids":[Uuid::new_v4()]}}),
        )
        .unwrap();
    assert!(resolve_ssh_profile(&state, good).await.is_ok());
    assert!(d.dispatch(req("settings.set", json!({"key":"profile.groupDefaults","value":{"unused":settings.get("profile.groupDefaults").unwrap().unwrap()["unused"],"other":{"user":"changed"}}}))).await.error.is_none());
}

#[tokio::test]
async fn inheritance_review_mutations_validate_reverse_dependencies_and_changed_defaults_only() {
    let (_, d, profiles, settings, _) = inheritance_review_state().await;
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let base = json!({"host":"host","port":22,"user":"u","auth":"Agent"});
    profiles
        .upsert(review_profile(a, base.clone()))
        .await
        .unwrap();
    let mut dependent = base.clone();
    dependent["jump_profile_ids"] = json!([a]);
    profiles.upsert(review_profile(b, dependent)).await.unwrap();
    let mut cyclic = base.clone();
    cyclic["jump_profile_ids"] = json!([b]);
    assert!(d
        .dispatch(req(
            "profile.upsert",
            serde_json::to_value(review_profile(a, cyclic)).unwrap()
        ))
        .await
        .error
        .is_some());
    settings
        .set(
            "profile.groupDefaults",
            &json!({"unused":{"jump_profile_ids":[Uuid::new_v4()]}}),
        )
        .unwrap();
    let mut defaults = settings.get("profile.groupDefaults").unwrap().unwrap();
    defaults["unused"]["user"] = json!("updated");
    assert!(d
        .dispatch(req(
            "settings.set",
            json!({"key":"profile.groupDefaults","value":defaults})
        ))
        .await
        .error
        .is_none());
    let mut inherited = base;
    inherited["inherit"] = json!(["jump"]);
    profiles.upsert(review_profile(a, inherited)).await.unwrap();
    assert!(d
        .dispatch(req(
            "settings.set",
            json!({"key":"profile.groupDefaults","value":{"team":{"jump_profile_ids":[b]}}})
        ))
        .await
        .error
        .is_some());
}

#[tokio::test]
async fn inheritance_review_proxy_delete_protects_hidden_raw_and_inline_fallbacks() {
    let (_, d, profiles, settings, network) = inheritance_review_state().await;
    let proxy_id = Uuid::new_v4();
    network
        .save_proxy(crate::network_resources::ProxyResource {
            id: proxy_id,
            name: "proxy".into(),
            config: crate::network_resources::ProxyConfig::Socks5 {
                host: "localhost".into(),
                port: 1080,
                vault_entry_id: None,
            },
        })
        .unwrap();
    let mut ssh = json!({"host":"host","port":22,"user":"local","auth":"Agent","proxy_id":proxy_id,"inherit":["proxy_id"]});
    let id = Uuid::new_v4();
    settings
        .set("profile.groupDefaults", &json!({"team":{"proxy_id":null}}))
        .unwrap();
    profiles
        .upsert(review_profile(id, ssh.clone()))
        .await
        .unwrap();
    assert!(d
        .dispatch(req("proxy.delete", json!({"id":proxy_id})))
        .await
        .error
        .is_some());
    ssh.as_object_mut().unwrap().remove("proxy_id");
    ssh["jump_via"] =
        json!([{ "host":"inline","port":22,"user":"u","auth":"Agent","proxy_id":proxy_id }]);
    profiles.upsert(review_profile(id, ssh)).await.unwrap();
    assert!(d
        .dispatch(req("proxy.delete", json!({"id":proxy_id})))
        .await
        .error
        .is_some());
}

#[tokio::test]
async fn inheritance_review_proxy_ssh_hop_flattens_inherited_jump_chain() {
    let (state, _, profiles, settings, network) = inheritance_review_state().await;
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let t = Uuid::new_v4();
    let proxy = Uuid::new_v4();
    for (id, host, inherit) in [(a, "a", vec![]), (b, "b", vec!["jump"])] {
        profiles
            .upsert(review_profile(
                id,
                json!({"host":host,"port":22,"user":"u","auth":"Agent","inherit":inherit}),
            ))
            .await
            .unwrap();
    }
    settings
        .set(
            "profile.groupDefaults",
            &json!({"team":{"jump_profile_ids":[a]}}),
        )
        .unwrap();
    network
        .save_proxy(crate::network_resources::ProxyResource {
            id: proxy,
            name: "hop".into(),
            config: crate::network_resources::ProxyConfig::SshJump { profile_id: b },
        })
        .unwrap();
    profiles
        .upsert(review_profile(
            t,
            json!({"host":"t","port":22,"user":"u","auth":"Agent","proxy_id":proxy}),
        ))
        .await
        .unwrap();
    let resolved = resolve_ssh_profile(&state, t).await.unwrap();
    assert_eq!(
        resolved
            .jump_via
            .iter()
            .map(|s| s.host.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert!(resolved
        .jump_via
        .iter()
        .all(|s| s.jump_via.is_empty() && s.proxy_id.is_none()));
}

#[tokio::test]
async fn inherited_catalog_reaches_jumps_and_inline_profiles_remain_independent() {
    let state = AppState::new();
    let dir = std::env::temp_dir().join(format!("inherit-catalog-{}", Uuid::new_v4()));
    let profiles = ProfileStore::open(dir.join("profiles")).unwrap();
    let settings = SettingsStore::open(&dir).unwrap();
    *state.profiles.lock().await = Some(profiles.clone());
    *state.settings.lock().await = Some(settings.clone());
    let jump_id = Uuid::new_v4();
    let target_id = Uuid::new_v4();
    for (id, group, inherit, jumps) in [
        (jump_id, "bastions", vec!["user", "port"], vec![]),
        (target_id, "targets", vec!["auth"], vec![jump_id]),
    ] {
        profiles.upsert(serde_json::from_value(json!({"id":id,"name":"host","group":group,"kind":"ssh","ssh":{"host":"host","port":22,"user":"local","auth":"Agent","inherit":inherit,"jump_profile_ids":jumps}})).unwrap()).await.unwrap();
    }
    settings
        .set(
            "profile.groupDefaults",
            &json!({"bastions":{"user":"effective-user","port":2200}}),
        )
        .unwrap();
    let resolved = resolve_ssh_profile(&state, target_id).await.unwrap();
    assert_eq!(resolved.jump_via[0].user, "effective-user");
    assert_eq!(resolved.jump_via[0].port, 2200);
    settings
        .set(
            "profile.groupDefaults",
            &json!({"bastions":{"user":"latest","port":2300}}),
        )
        .unwrap();
    assert_eq!(
        resolve_ssh_profile(&state, target_id)
            .await
            .unwrap()
            .jump_via[0]
            .user,
        "latest"
    );
    let inline: SshProfile = serde_json::from_value(
        json!({"host":"host","port":22,"user":"local","auth":"Agent","inherit":["user","port"]}),
    )
    .unwrap();
    let inline = materialize_ssh_profile(&state, inline).await.unwrap();
    assert_eq!(inline.user, "local");
    assert_eq!(inline.port, 22);
}

#[tokio::test]
async fn group_reference_validation_and_deletion_protection() {
    let d = Dispatcher::new();
    let state = AppState::new();
    register_all(&d, state.clone());
    let dir = std::env::temp_dir().join(format!("inherit-refs-{}", Uuid::new_v4()));
    let profiles = ProfileStore::open(dir.join("profiles")).unwrap();
    let settings = SettingsStore::open(&dir).unwrap();
    let network = crate::network_resources::NetworkResourceStore::open(&dir).unwrap();
    *state.profiles.lock().await = Some(profiles);
    *state.settings.lock().await = Some(settings);
    *state.network_resources.lock().await = Some(network.clone());
    let id = Uuid::new_v4();
    let raw = json!({"id":id,"name":"host","group":"team","kind":"ssh","ssh":{"host":"host","port":22,"user":"local","auth":"Agent","inherit":["jump","proxy_id"]}});
    assert!(d.dispatch(req("profile.upsert", raw)).await.error.is_none());
    for value in [
        json!({"team":{"jump_profile_ids":[id]}}),
        json!({"unused":{"jump_profile_ids":[Uuid::new_v4()]}}),
        json!({"unused":{"proxy_id":Uuid::new_v4()}}),
    ] {
        assert!(d
            .dispatch(req(
                "settings.set",
                json!({"key":"profile.groupDefaults","value":value})
            ))
            .await
            .error
            .is_some());
    }
    let proxy_id = Uuid::new_v4();
    network
        .save_proxy(crate::network_resources::ProxyResource {
            id: proxy_id,
            name: "proxy".into(),
            config: crate::network_resources::ProxyConfig::SshJump { profile_id: id },
        })
        .unwrap();
    assert!(d
        .dispatch(req(
            "settings.set",
            json!({"key":"profile.groupDefaults","value":{"team":{"proxy_id":proxy_id}}})
        ))
        .await
        .error
        .is_some());
    assert!(d.dispatch(req("settings.set", json!({"key":"profile.groupDefaults","value":{"unused":{"jump_profile_ids":[id],"proxy_id":proxy_id}}}))).await.error.is_none());
    assert!(d
        .dispatch(req("profile.delete", json!({"id":id})))
        .await
        .error
        .is_some());
    assert!(d
        .dispatch(req("proxy.delete", json!({"id":proxy_id})))
        .await
        .error
        .is_some());
}

#[tokio::test]
async fn resource_methods_use_configured_stores_and_protect_dependencies() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let dir = std::env::temp_dir().join(format!("resources-rpc-{}", Uuid::new_v4()));
    let configured = d
        .dispatch(req(
            "profile.configure",
            json!({"path":dir.join("profiles.sled")}),
        ))
        .await;
    assert!(configured.error.is_none(), "{:?}", configured.error);
    let id = Uuid::new_v4();
    assert!(d.dispatch(req("profile.upsert", json!({"id":id,"name":"host","kind":"ssh","ssh":{"host":"localhost","port":22,"user":"u","auth":"Agent"}}))).await.error.is_none());
    for method in [
        "notes.list",
        "scripts.list",
        "proxy.list",
        "forwarding.list",
        "forwarding.running",
    ] {
        let result = d.dispatch(req(method, json!({}))).await;
        assert!(result.error.is_none(), "{method}: {:?}", result.error);
    }
    let note = json!({"id":"note","parent_id":null,"title":"dependent","markdown":"safe","tags":[],"profile_ids":[id],"version":0,"updated_at":0});
    let saved = d
        .dispatch(req("notes.put", json!({"note":note,"expectedVersion":0})))
        .await;
    assert!(saved.error.is_none(), "{:?}", saved.error);
    assert!(d
        .dispatch(req("profile.delete", json!({"id":id})))
        .await
        .error
        .is_some());
    assert!(d
        .dispatch(req("ssh.hostStats", json!({"profile_id":Uuid::new_v4()})))
        .await
        .error
        .unwrap()
        .message
        .contains("profile not found"));
}

#[tokio::test]
async fn open_ssh_with_bad_host_reports_error() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    // Port 1 has no SSH server; connect will fail. The handler should
    // surface an `InternalError` rather than crash.
    let r = d
        .dispatch(req(
            "session.openSsh",
            json!({
                "rows": 24,
                "cols": 80,
                "profile": {
                    "host": "127.0.0.1",
                    "port": 1,
                    "user": "nobody",
                    "auth": { "Password": { "secret": "x" } },
                    "jump_via": [],
                },
            }),
        ))
        .await;
    let err = r.error.expect("ssh connect must fail");
    assert_eq!(err.code, ErrorCode::InternalError as i32);

    // No session should have been registered.
    let r = d.dispatch(req("session.list", json!(null))).await;
    assert_eq!(r.result.unwrap(), json!([]));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn open_write_poll_close_local_shell() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    let r = d
        .dispatch(req(
            "session.openLocal",
            json!({"title": "t", "rows": 24, "cols": 80}),
        ))
        .await;
    let id_val = r.result.unwrap();
    let id = id_val["id"].as_str().unwrap().to_string();

    // Write a command + newline.
    let cmd = BASE64.encode("echo aerotab-rpc\n".as_bytes());
    let _ = d
        .dispatch(req("session.write", json!({"id": id, "data": cmd})))
        .await;

    // Poll output until we see the echoed text or timeout.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut all = String::new();
    while std::time::Instant::now() < deadline {
        let r = d
            .dispatch(req(
                "session.pollOutput",
                json!({"id": id, "max_chunks": 32}),
            ))
            .await;
        for chunk in r.result.unwrap().as_array().unwrap() {
            let bytes = BASE64.decode(chunk.as_str().unwrap()).unwrap();
            all.push_str(&String::from_utf8_lossy(&bytes));
        }
        if all.contains("aerotab-rpc") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(all.contains("aerotab-rpc"), "did not see echo, got {all:?}");

    // Close.
    let r = d.dispatch(req("session.close", json!({"id": id}))).await;
    assert!(r.error.is_none());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn last_command_rpc_observes_poll_and_native_bytes_and_clears_on_disable_or_eof() {
    let state = AppState::new();
    let d = Dispatcher::new();
    register_all(&d, state.clone());
    let id = Uuid::new_v4();
    let (tx, rx) = mpsc::channel(4);
    // Inject packets at the common transport boundary, not through shell hooks.
    state.channels.lock().await.insert(
        SessionId(id),
        SessionChannel::Local(LocalPty {
            channel: PtyChannel::spawn_default_shell(PtySize::default()).unwrap(),
            rx: SessionOutput::new(rx),
        }),
    );
    let call = |method, params| {
        let d = &d;
        async move {
            let response = d.dispatch(req(method, params)).await;
            assert!(response.error.is_none(), "{:?}", response.error);
            response.result.unwrap()
        }
    };
    let get = || call("terminal.lastCommand.get", json!({"id":id}));
    let configure = |enabled| {
        call(
            "terminal.lastCommand.configure",
            json!({"id":id,"enabled":enabled}),
        )
    };
    let marker = b"\x1b]633;E;echo captured\x07\x1b]633;C\x07captured\r\n\x1b]633;D;0\x07";
    tx.send(marker.to_vec()).await.unwrap();
    let poll = call("session.poll", json!({"id":id})).await;
    assert_eq!(poll["chunks"], json!([BASE64.encode(marker)]));
    assert!(get().await.is_null());

    assert!(configure(true).await.is_null());
    tx.send(marker.to_vec()).await.unwrap();
    let poll = call("session.pollOutput", json!({"id":id})).await;
    assert_eq!(poll, json!([BASE64.encode(marker)]));
    assert_eq!(
        get().await,
        json!({"command":"echo captured","output":"captured\r\n","exitCode":0,"truncated":false})
    );
    let write = |bytes: &[u8]| {
        call(
            "session.write",
            json!({"id":id,"data":BASE64.encode(bytes)}),
        )
    };
    let write_many = |bytes: &[u8]| {
        call(
            "session.writeMany",
            json!({"ids":[id],"data":BASE64.encode(bytes)}),
        )
    };
    for reply in [
        &b"\x1b[0n"[..],
        b"\x1b[8;24;80t",
        b"\x1b[?1;2c",
        b"\x1b[>0;276;0c",
        b"\x1b[12;3R",
        b"\x1b[?1;2R",
        b"\x1b[?25;1$y",
        b"\x1b]11;rgb:0000/0000/0000\x1b\\",
        b"\x1bP1$r0m\x1b\\",
    ] {
        write(reply).await;
        assert!(!get().await.is_null(), "valid reply {reply:?}");
    }

    let start = b"\x1b]633;E;query\x07\x1b]633;C\x07\x1b[6n";
    let done = b"\x1b]633;D;0\x07";
    tx.send(start.to_vec()).await.unwrap();
    call("session.pollOutput", json!({"id":id})).await;
    write_many(b"\x1b[12;7R").await;
    tx.send(done.to_vec()).await.unwrap();
    call("session.pollOutput", json!({"id":id})).await;
    assert_eq!(get().await["command"], "query");

    for input in [
        &b"x"[..],
        b"\x1b[1;2R", // Shift+F3 is indistinguishable from a CPR here.
        b"\x1b[I",    // FocusIn is not an unambiguous status-query reply.
        b"\x1b[12;3",
        b"\x1b[12;0R",
        b"\x1b[0nx",
        b"\x1b[0n\x1b[?1;2c",
    ] {
        tx.send(marker.to_vec()).await.unwrap();
        call("session.pollOutput", json!({"id":id})).await;
        write(input).await;
        assert!(get().await.is_null(), "unrecognized input {input:?}");
    }
    tx.send(start.to_vec()).await.unwrap();
    call("session.pollOutput", json!({"id":id})).await;
    write_many(b"x").await;
    tx.send(done.to_vec()).await.unwrap();
    call("session.pollOutput", json!({"id":id})).await;
    assert!(get().await.is_null());

    tx.send(marker.to_vec()).await.unwrap();
    call("session.pollOutput", json!({"id":id})).await;
    assert!(!get().await.is_null());
    assert!(configure(false).await.is_null());
    assert!(get().await.is_null());

    call("terminal.attach", json!({"id":id})).await;
    configure(true).await;
    let native_marker = b"\x1b]633;E;echo native\x07\x1b]633;C\x07native\r\n\x1b]633;D\x07";
    tx.send(native_marker.to_vec()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if !get().await.is_null() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        get().await,
        json!({"command":"echo native","output":"native\r\n","truncated":false})
    );
    drop(tx);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !get().await.is_null() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    call("session.close", json!({"id":id})).await;
    assert!(get().await.is_null());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn native_engine_attach_renders_output_and_blocks_poll() {
    let d = Dispatcher::new();
    let state = AppState::new();
    register_all(&d, state.clone());
    let r = d
        .dispatch(req(
            "session.openLocal",
            json!({"title": "t", "rows": 10, "cols": 60}),
        ))
        .await;
    let id = r.result.unwrap()["id"].as_str().unwrap().to_string();

    let r = d
        .dispatch(req(
            "terminal.attach",
            json!({"id": id, "cols": 60, "rows": 10, "scrollback": 500}),
        ))
        .await;
    assert!(r.error.is_none(), "{:?}", r.error);
    assert_eq!(r.result.unwrap()["reused"], json!(false));

    let cmd = BASE64.encode("echo native-engine-ok\n".as_bytes());
    let _ = d
        .dispatch(req("session.write", json!({"id": id, "data": cmd})))
        .await;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut text = String::new();
    while std::time::Instant::now() < deadline {
        let r = d.dispatch(req("terminal.text", json!({"id": id}))).await;
        text = r.result.unwrap()["text"].as_str().unwrap().to_string();
        if text.contains("native-engine-ok") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(text.contains("native-engine-ok"), "viewport: {text:?}");

    let snapshot = d
        .dispatch(req("terminal.snapshotEnvelope", json!({"id": id})))
        .await;
    assert!(snapshot.error.is_none(), "{:?}", snapshot.error);
    let snapshot = snapshot.result.unwrap();
    assert_eq!(snapshot["version"], json!(1));
    assert_eq!(snapshot["frameVersion"], json!(1));
    assert!(
        snapshot["outputSeq"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > 0
    );
    assert_eq!(snapshot["bytes"][0], json!(1));
    assert_eq!(snapshot["bytes"][1], json!(0));
    // Read-only envelope leaves the singleton attached and legacy poll blocked.
    assert!(state
        .terminal_engines
        .get(Uuid::parse_str(&id).unwrap())
        .is_some());

    // Legacy poll must not block or drain the engine's receiver.
    let r = d
        .dispatch(req("session.poll", json!({"id": id, "max_chunks": 4})))
        .await;
    let v = r.result.unwrap();
    assert_eq!(v["native"], json!(true));
    assert_eq!(v["chunks"], json!([]));

    // Search + selection round-trip through RPC.
    let r = d
        .dispatch(req(
            "terminal.search",
            json!({"id": id, "query": "engine-ok", "direction": "next"}),
        ))
        .await;
    assert!(r.result.unwrap()["hit"].is_object());
    let r = d
        .dispatch(req("terminal.selectionText", json!({"id": id})))
        .await;
    assert_eq!(r.result.unwrap()["text"], json!("engine-ok"));

    let r = d.dispatch(req("session.close", json!({"id": id}))).await;
    assert!(r.error.is_none());
    assert!(state.terminal_engines.is_empty());
}

#[test]
fn import_apply_item_accepts_camel_case_source_id() {
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ImportApplyItem {
        source_id: String,
        #[serde(default)]
        overwrite: bool,
        #[serde(default)]
        duplicate_of: Option<uuid::Uuid>,
    }

    let item: ImportApplyItem = serde_json::from_value(json!({
        "sourceId": "windterm-uuid-1",
        "overwrite": true,
        "duplicateOf": "550e8400-e29b-41d4-a716-446655440000"
    }))
    .unwrap();
    assert_eq!(item.source_id, "windterm-uuid-1");
    assert!(item.overwrite);
    assert!(item.duplicate_of.is_some());
}

#[test]
fn import_apply_item_deserializes_vault_auth_and_profile() {
    use crate::profile::Profile;
    use crate::ssh::AuthMethod;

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
        duplicate_of: Option<uuid::Uuid>,
        #[serde(default)]
        profile: Option<Profile>,
    }

    let item: ImportApplyItem = serde_json::from_value(json!({
        "sourceId": "uuid-passbolt",
        "overwrite": true,
        "duplicateOf": "550e8400-e29b-41d4-a716-446655440000",
        "user": "devops",
        "auth": { "VaultRef": { "entry_id": "doocom-devops-privkey" } },
        "profile": {
            "schemaVersion": 1,
            "id": "11111111-1111-1111-1111-111111111111",
            "name": "Doocom-Passbolt",
            "group": "Doocom",
            "tags": [],
            "favorite": false,
            "kind": "ssh",
            "ssh": {
                "host": "10.0.0.8",
                "port": 22,
                "user": "devops",
                "auth": { "VaultRef": { "entry_id": "doocom-devops-privkey" } },
                "jump_via": []
            }
        }
    }))
    .unwrap();
    assert_eq!(item.source_id, "uuid-passbolt");
    assert!(item.overwrite);
    assert!(item.duplicate_of.is_some());
    assert_eq!(item.user.as_deref(), Some("devops"));
    assert!(matches!(item.auth, Some(AuthMethod::VaultRef { .. })));
    assert!(item.profile.is_some());
}

#[tokio::test]
async fn secret_rpc_blocks_protected_accounts() {
    let d = Dispatcher::new();
    register_all(&d, AppState::new());
    for acct in [
        "ai.modelKey",
        "ai.providerKey.p1",
        "ai.mcpAuth.m1",
        "mcp.apiKey",
        "oauth.github",
        "oauth.gitlab",
        "sync.drive.oauth",
        "",
        "bad\naccount",
    ] {
        for method in [
            "secret.getMaster",
            "secret.setMaster",
            "secret.hasMaster",
            "secret.clearMaster",
        ] {
            let params = if method == "secret.setMaster" {
                json!({ "account": acct, "secret": "x" })
            } else {
                json!({ "account": acct })
            };
            let resp = d.dispatch(req(method, params)).await;
            assert_eq!(
                resp.error.as_ref().map(|e| e.code),
                Some(ErrorCode::InvalidParams as i32),
                "{method} should reject {acct:?}"
            );
        }
    }
    let s3_read = d
        .dispatch(req(
            "secret.getMaster",
            json!({ "account": "sync.s3.credentials" }),
        ))
        .await;
    assert_eq!(
        s3_read.error.as_ref().map(|e| e.code),
        Some(ErrorCode::InvalidParams as i32)
    );
}

#[tokio::test]
async fn settings_yaml_validates_writes_and_redacts_legacy_ai_key() {
    let d = Dispatcher::new();
    let state = AppState::new();
    register_all(&d, state.clone());
    let dir = std::env::temp_dir().join(format!("yaml-sec-{}", Uuid::new_v4()));
    assert!(d
        .dispatch(req("settings.configure", json!({ "path": dir })))
        .await
        .error
        .is_none());
    assert!(d
        .dispatch(req(
            "settings.set",
            json!({ "key": "appearance", "value": { "fontSize": 14 } })
        ))
        .await
        .error
        .is_none());

    // loadYaml with replace=true must reject ai.* BEFORE wiping existing settings.
    let bad = d
        .dispatch(req(
            "settings.loadYaml",
            json!({ "yaml": "ai.providers:\n  - id: x\n", "replace": true }),
        ))
        .await;
    assert!(bad.error.is_some());
    let kept = d
        .dispatch(req("settings.get", json!({ "key": "appearance" })))
        .await;
    assert_eq!(kept.result.unwrap()["value"]["fontSize"], json!(14));

    // Direct store legacy ai.apiKey must be redacted by dumpYaml.
    {
        let store = state.settings.lock().await.clone().unwrap();
        store
            .set("ai", &json!({ "apiKey": "sk-secret", "enabled": true }))
            .unwrap();
    }
    let dumped = d.dispatch(req("settings.dumpYaml", json!({}))).await;
    assert!(dumped.error.is_none());
    let yaml = dumped.result.unwrap()["yaml"].as_str().unwrap().to_string();
    assert!(!yaml.contains("sk-secret"));
    assert!(!yaml.contains("apiKey"));
    let _ = std::fs::remove_dir_all(&dir);
}
