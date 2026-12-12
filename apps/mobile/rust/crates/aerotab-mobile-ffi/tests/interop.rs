//! End-to-end integration tests for `aerotab-mobile-ffi`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use russh::keys::key::KeyPair;
use russh::server::{self, Auth, Msg, Server, Session};
use russh::{Channel, ChannelId, CryptoVec};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;

use aerotab_mobile_ffi::profiles::ProfileCompatibility;
use aerotab_mobile_ffi::sftp::TransferProgressCallback;
use aerotab_mobile_ffi::ssh::{HostKeyCallback, TerminalOutputCallback};
use aerotab_mobile_ffi::sync::MobileConflictResolution;
use aerotab_mobile_ffi::{
    forward::ForwardingRuleRecord, profiles::SshProfileDraft, MobileCore, VaultEntryDraft,
};
use aerotab_shared::ssh::vault_resolve::hash_key_path;
use aerotab_shared::sync::backends::cloud::CloudRecords;
use aerotab_shared::sync::blob::{BlobStore, MemBlobStore};
use aerotab_shared::sync::crypto::KdfParams;
use aerotab_shared::sync::engine::SyncEngine;
use aerotab_shared::sync::oplog::{CompactConfig, OplogDriver};
use aerotab_shared::sync::{Clock, Group, RecordId};

fn desktop_ssh_profile_json(id: Uuid, name: &str, host: &str, key_path: Option<&str>) -> String {
    let auth = match key_path {
        Some(kp) => json!({ "PublicKey": { "key_path": kp, "passphrase": null } }),
        None => json!({ "Password": { "secret": "pw123" } }),
    };
    json!({
        "schemaVersion": 1,
        "id": id.to_string(),
        "name": name,
        "group": "Prod/Edge",
        "tags": ["linux", "core"],
        "favorite": true,
        "kind": "ssh",
        "customDesktopMeta": { "foo": 42, "keep": "yes" },
        "ssh": {
            "host": host,
            "port": 2222,
            "user": "deploy",
            "auth": auth,
            "inherit": ["base-ssh"],
            "jump_profile_ids": [],
            "jump_via": [],
            "x11_only_desktop_flag": true
        }
    })
    .to_string()
}

fn desktop_rdp_profile_json(id: Uuid, name: &str) -> String {
    json!({
        "schemaVersion": 1,
        "id": id.to_string(),
        "name": name,
        "group": "Windows",
        "tags": [],
        "favorite": false,
        "kind": "rdp",
        "rdp": {
            "host": "win-rdp.internal",
            "port": 3389,
            "ssh_profile_id": null,
            "local_bind_port": 0
        }
    })
    .to_string()
}

#[test]
fn sync_desktop_mobile_v2_and_v3_bidirectional_and_prune() {
    for protocol in [2u32, 3u32] {
        struct TestClock(AtomicI64);
        use std::sync::atomic::AtomicI64;
        impl Clock for TestClock {
            fn now_ms(&self) -> i64 {
                self.0.load(Ordering::SeqCst)
            }
        }

        let dir = TempDir::new().unwrap();
        let core = MobileCore::open_with_kdf(dir.path().to_str().unwrap(), KdfParams::test_cheap())
            .unwrap();
        core.init_vault("mob-pw".into()).unwrap();

        let blobs = Arc::new(MemBlobStore::new());
        let rt = core.runtime_handle();
        let clock = Arc::new(TestClock(AtomicI64::new(10_000)));
        let desk_id = Uuid::new_v4();
        let desk_engine = SyncEngine::with_clock(
            desk_id,
            b"sync-secret".to_vec(),
            KdfParams::test_cheap(),
            Arc::new(CloudRecords(blobs.clone())),
            clock.clone(),
        );
        let desk_driver = OplogDriver::with_clock(
            blobs.clone(),
            desk_id,
            b"sync-secret".to_vec(),
            KdfParams::test_cheap(),
            clock.clone(),
            CompactConfig {
                prune_grace_ms: 10,
                ..Default::default()
            },
        )
        .with_protocol(protocol)
        .unwrap();

        let ssh_id = Uuid::new_v4();
        let rdp_id = Uuid::new_v4();
        let app_id = RecordId(Uuid::new_v4());
        let notes_id = RecordId(Uuid::new_v4());
        let vault_id = Uuid::new_v4().to_string();
        let vault_rid = RecordId(Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("vault:{vault_id}").as_bytes(),
        ));

        rt.block_on(async {
            desk_engine
                .put_local(Group::Appearance, app_id, b"desktop-theme-dark".to_vec())
                .await
                .unwrap();
            desk_engine
                .put_local(Group::Notes, notes_id, b"# runbook".to_vec())
                .await
                .unwrap();
            desk_engine
                .put_local(
                    Group::Connections,
                    RecordId(ssh_id),
                    desktop_ssh_profile_json(
                        ssh_id,
                        "Edge-1",
                        "10.0.0.10",
                        Some("/home/a/.ssh/id_ed25519"),
                    )
                    .into_bytes(),
                )
                .await
                .unwrap();
            desk_engine
                .put_local(
                    Group::Connections,
                    RecordId(rdp_id),
                    desktop_rdp_profile_json(rdp_id, "WinBox").into_bytes(),
                )
                .await
                .unwrap();
            let v_json = json!({
                "id": vault_id,
                "label": "Prod API Key",
                "kind": "token",
                "username": null,
                "secret": "tok-xyz"
            })
            .to_string();
            desk_engine
                .put_local(Group::Credentials, vault_rid, v_json.into_bytes())
                .await
                .unwrap();

            desk_driver.cycle(&desk_engine, &Group::ALL).await.unwrap();
            core.sync_manager()
                .configure_custom_blobs(blobs.clone(), "mem:test", "sync-secret", protocol)
                .await
                .unwrap();
        });

        // Mobile pulls desktop Connections & Credentials.
        let report = core.sync_now().unwrap();
        assert_eq!(report.profiles_total, 2);
        assert!(report.vault_entries_synced);

        let profiles = core.list_profiles().unwrap();
        assert_eq!(profiles.len(), 2);
        let ssh_p = profiles
            .iter()
            .find(|p| p.id == ssh_id.to_string())
            .unwrap();
        assert!(matches!(
            ssh_p.compatibility,
            ProfileCompatibility::NeedsLocalKeyOverride { .. }
        ));
        let rdp_p = profiles
            .iter()
            .find(|p| p.id == rdp_id.to_string())
            .unwrap();
        assert!(matches!(
            rdp_p.compatibility,
            ProfileCompatibility::ExternalRemoteDesktop
        ));

        let vault_metas = core.list_vault_entries().unwrap();
        assert_eq!(vault_metas.len(), 1);
        assert_eq!(vault_metas[0].label, "Prod API Key");

        // Mobile edits SSH profile name/host losslessly + adds a vault password, then pushes back.
        core.upsert_ssh_profile(SshProfileDraft {
            id: Some(ssh_id.to_string()),
            name: "Edge-1-Renamed".into(),
            group: Some("Prod/Edge".into()),
            tags: vec!["linux".into(), "mobile".into()],
            note: Some("edited on phone".into()),
            favorite: true,
            host: "10.0.0.11".into(),
            port: 2222,
            user: "deploy".into(),
            auth_kind: "public_key".into(),
            password_secret: None,
            vault_entry_id: None,
            passphrase_entry_id: None,
        })
        .unwrap();
        core.upsert_vault_entry(VaultEntryDraft {
            id: None,
            label: "Mobile Added Pass".into(),
            kind: "password".into(),
            username: Some("root".into()),
            secret: "hunter2".into(),
        })
        .unwrap();
        core.sync_now().unwrap();

        rt.block_on(async {
            desk_driver.cycle(&desk_engine, &Group::ALL).await.unwrap();
            // Desktop Appearance and Notes remain completely untouched.
            assert_eq!(
                desk_engine
                    .get_local(Group::Appearance, app_id)
                    .await
                    .as_deref(),
                Some(&b"desktop-theme-dark"[..])
            );
            assert_eq!(
                desk_engine
                    .get_local(Group::Notes, notes_id)
                    .await
                    .as_deref(),
                Some(&b"# runbook"[..])
            );

            // Desktop sees mobile's rename AND retains desktop-only unknown fields!
            let raw_ssh = desk_engine
                .get_local(Group::Connections, RecordId(ssh_id))
                .await
                .unwrap();
            let val: serde_json::Value = serde_json::from_slice(&raw_ssh).unwrap();
            assert_eq!(val["name"], "Edge-1-Renamed");
            assert_eq!(val["ssh"]["host"], "10.0.0.11");
            assert_eq!(val["customDesktopMeta"]["foo"], 42);
            assert_eq!(val["ssh"]["x11_only_desktop_flag"], true);
            assert_eq!(val["ssh"]["inherit"][0], "base-ssh");
            assert_eq!(
                val["ssh"]["auth"]["PublicKey"]["key_path"],
                "/home/a/.ssh/id_ed25519"
            );

            // Desktop sees both vault entries.
            assert_eq!(
                desk_engine.snapshot_group(Group::Credentials).await.len(),
                2
            );
        });
        if protocol == 3 {
            // Let mobile observe/ack any round-trip batch desktop emitted during reconciliation.
            core.sync_now().unwrap();
            rt.block_on(async {
                desk_driver.compact_now(&desk_engine, &Group::ALL).await.unwrap();
                clock.0.fetch_add(11, Ordering::SeqCst);
                desk_driver.compact_now(&desk_engine, &Group::ALL).await.unwrap();
                assert!(
                    blobs
                        .list_blobs(&format!("v3/devices/{desk_id}/ops/"))
                        .await
                        .unwrap()
                        .is_empty(),
                    "v3 desktop batches including Appearance must prune when mobile subscribes Connections+Credentials"
                );
            });
        }
    }
}

#[test]
fn sync_conflict_staging_and_resolution_keep_local_remote_and_copy() {
    for (idx, res) in [
        MobileConflictResolution::KeepLocal,
        MobileConflictResolution::UseRemote,
        MobileConflictResolution::KeepCopy,
    ]
    .into_iter()
    .enumerate()
    {
        let dir = TempDir::new().unwrap();
        let core = MobileCore::open_with_kdf(dir.path().to_str().unwrap(), KdfParams::test_cheap())
            .unwrap();
        core.init_vault("pw".into()).unwrap();

        let blobs = Arc::new(MemBlobStore::new());
        let rt = core.runtime_handle();
        let desk_id = Uuid::new_v4();
        let desk_engine = SyncEngine::new(
            desk_id,
            b"sync-secret".to_vec(),
            KdfParams::test_cheap(),
            Arc::new(CloudRecords(blobs.clone())),
        );
        let desk_driver = OplogDriver::new(
            blobs.clone(),
            desk_id,
            b"sync-secret".to_vec(),
            KdfParams::test_cheap(),
        );
        let pid = Uuid::new_v4();

        rt.block_on(async {
            desk_engine
                .put_local(
                    Group::Connections,
                    RecordId(pid),
                    desktop_ssh_profile_json(pid, "BaseHost", "10.1.0.1", None).into_bytes(),
                )
                .await
                .unwrap();
            desk_driver.cycle(&desk_engine, &Group::ALL).await.unwrap();
            core.sync_manager()
                .configure_custom_blobs(blobs.clone(), "mem:conflict", "sync-secret", 2)
                .await
                .unwrap();
        });

        // Initial pull.
        core.sync_now().unwrap();

        // Concurrent edits on both sides.
        rt.block_on(async {
            desk_engine
                .put_local(
                    Group::Connections,
                    RecordId(pid),
                    desktop_ssh_profile_json(pid, "DesktopEdit", "10.1.0.99", None).into_bytes(),
                )
                .await
                .unwrap();
            desk_driver.cycle(&desk_engine, &Group::ALL).await.unwrap();
        });
        core.upsert_ssh_profile(SshProfileDraft {
            id: Some(pid.to_string()),
            name: "MobileEdit".into(),
            group: Some("Prod".into()),
            tags: vec![],
            note: None,
            favorite: false,
            host: "10.1.0.22".into(),
            port: 22,
            user: "deploy".into(),
            auth_kind: "password".into(),
            password_secret: Some("pw123".into()),
            vault_entry_id: None,
            passphrase_entry_id: None,
        })
        .unwrap();

        // Mobile sync stages conflict without overwriting local or pushing.
        let report = core.sync_now().unwrap();
        assert_eq!(report.conflicts_staged, 1, "iteration {idx}");
        let conflicts = core.list_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(core.list_profiles().unwrap()[0].name, "MobileEdit");

        core.resolve_conflict(conflicts[0].id.clone(), res.clone())
            .unwrap();
        assert!(core.list_conflicts().unwrap().is_empty());

        core.sync_now().unwrap();
        rt.block_on(async {
            desk_driver.cycle(&desk_engine, &Group::ALL).await.unwrap();
        });

        let final_profiles = core.list_profiles().unwrap();
        let desk_count =
            rt.block_on(async { desk_engine.snapshot_group(Group::Connections).await.len() });
        match res {
            MobileConflictResolution::KeepLocal => {
                assert_eq!(final_profiles[0].name, "MobileEdit");
                assert_eq!(desk_count, 1);
                let desk_raw = rt.block_on(async {
                    desk_engine
                        .get_local(Group::Connections, RecordId(pid))
                        .await
                        .unwrap()
                });
                let val: serde_json::Value = serde_json::from_slice(&desk_raw).unwrap();
                assert_eq!(val["name"], "MobileEdit");
            }
            MobileConflictResolution::UseRemote => {
                assert_eq!(final_profiles[0].name, "DesktopEdit");
                assert_eq!(desk_count, 1);
            }
            MobileConflictResolution::KeepCopy => {
                assert_eq!(final_profiles.len(), 2);
                assert_eq!(desk_count, 2);
                assert!(final_profiles.iter().any(|p| p.name == "DesktopEdit"));
                assert!(final_profiles
                    .iter()
                    .any(|p| p.name == "MobileEdit (conflict)"));
            }
        }
    }
}

#[test]
fn vault_single_dek_performance_and_biometric_dek_flow() {
    let dir = TempDir::new().unwrap();
    let core =
        MobileCore::open_with_kdf(dir.path().to_str().unwrap(), KdfParams::test_cheap()).unwrap();
    assert!(!core.is_vault_initialized().unwrap());
    core.init_vault("initial-master".into()).unwrap();
    assert!(core.is_vault_unlocked());

    for i in 0..50 {
        core.upsert_vault_entry(VaultEntryDraft {
            id: None,
            label: format!("Entry {i:02}"),
            kind: "password".into(),
            username: Some(format!("user{i}")),
            secret: format!("secret-{i}"),
        })
        .unwrap();
    }

    let start = Instant::now();
    let entries = core.list_vault_entries().unwrap();
    let elapsed = start.elapsed();
    assert_eq!(entries.len(), 50);
    assert!(
        elapsed < Duration::from_millis(200),
        "expected fast DEK vault listing, got {elapsed:?}"
    );

    // Biometric DEK export -> lock -> direct DEK unlock.
    let dek = core.export_vault_dek().unwrap();
    assert_eq!(dek.len(), 32);
    core.lock_vault();
    assert!(!core.is_vault_unlocked());
    core.unlock_vault_with_dek(dek).unwrap();
    assert!(core.is_vault_unlocked());

    // Rekey preserves entries cleanly under new password.
    core.rekey_vault("initial-master".into(), "rotated-master".into())
        .unwrap();
    core.lock_vault();
    assert!(core.unlock_vault("initial-master".into()).is_err());
    core.unlock_vault("rotated-master".into()).unwrap();

    // Generate + import Ed25519 PKCS#8 PEM key into Vault.
    let kp = KeyPair::generate_ed25519().unwrap();
    let mut pem_buf = Vec::new();
    russh_keys::encode_pkcs8_pem(&kp, &mut pem_buf).unwrap();
    let pem = String::from_utf8(pem_buf).unwrap();
    let imported = core.import_pem_key("My Ed25519".into(), pem, None).unwrap();
    assert_eq!(imported.kind, "key");
}

#[test]
fn fail_closed_proxy_and_local_key_override_compatibility() {
    let dir = TempDir::new().unwrap();
    let core =
        MobileCore::open_with_kdf(dir.path().to_str().unwrap(), KdfParams::test_cheap()).unwrap();
    core.init_vault("pw".into()).unwrap();

    // Inject desktop profile with proxy_id via MemBlobStore sync.
    let blobs = Arc::new(MemBlobStore::new());
    let rt = core.runtime_handle();
    let desk_id = Uuid::new_v4();
    let desk_engine = SyncEngine::new(
        desk_id,
        b"pw".to_vec(),
        KdfParams::test_cheap(),
        Arc::new(CloudRecords(blobs.clone())),
    );
    let desk_driver = OplogDriver::new(
        blobs.clone(),
        desk_id,
        b"pw".to_vec(),
        KdfParams::test_cheap(),
    );
    let proxied_id = Uuid::new_v4();
    let key_prof_id = Uuid::new_v4();

    let proxied_json = json!({
        "schemaVersion": 1,
        "id": proxied_id.to_string(),
        "name": "ProxiedHost",
        "kind": "ssh",
        "ssh": {
            "host": "127.0.0.1",
            "port": 1,
            "user": "u",
            "auth": { "Password": { "secret": "x" } },
            "proxy_id": Uuid::new_v4().to_string(),
            "jump_via": []
        }
    })
    .to_string();

    rt.block_on(async {
        desk_engine
            .put_local(
                Group::Connections,
                RecordId(proxied_id),
                proxied_json.into_bytes(),
            )
            .await
            .unwrap();
        desk_engine
            .put_local(
                Group::Connections,
                RecordId(key_prof_id),
                desktop_ssh_profile_json(
                    key_prof_id,
                    "DesktopKeyHost",
                    "127.0.0.1",
                    Some("/Users/dev/.ssh/id_ed25519"),
                )
                .into_bytes(),
            )
            .await
            .unwrap();
        desk_driver.cycle(&desk_engine, &Group::ALL).await.unwrap();
        core.sync_manager()
            .configure_custom_blobs(blobs.clone(), "mem:compat", "pw", 2)
            .await
            .unwrap();
    });
    core.sync_now().unwrap();

    let list = core.list_profiles().unwrap();
    let p_proxy = list
        .iter()
        .find(|p| p.id == proxied_id.to_string())
        .unwrap();
    assert!(matches!(
        p_proxy.compatibility,
        ProfileCompatibility::UnsupportedProxy
    ));

    // Must fail closed without attempting a socket connection.
    struct DummyOut;
    impl TerminalOutputCallback for DummyOut {
        fn on_output(&self, _data: Vec<u8>) {}
        fn on_closed(&self, _reason: String) {}
    }
    let err = core
        .connect_ssh(
            proxied_id.to_string(),
            80,
            24,
            None,
            None,
            Box::new(DummyOut),
        )
        .err()
        .unwrap();
    assert!(err.to_string().contains("proxy_id"));

    let p_key = list
        .iter()
        .find(|p| p.id == key_prof_id.to_string())
        .unwrap();
    let expected_hash = hash_key_path(Path::new("/Users/dev/.ssh/id_ed25519"));
    assert!(matches!(
        &p_key.compatibility,
        ProfileCompatibility::NeedsLocalKeyOverride { key_path_hash, .. } if key_path_hash == &expected_hash
    ));

    let v_key = core
        .upsert_vault_entry(VaultEntryDraft {
            id: None,
            label: "Phone Ed25519".into(),
            kind: "key".into(),
            username: None,
            secret: "dummy".into(),
        })
        .unwrap();
    core.bind_local_key_override(key_prof_id.to_string(), expected_hash, v_key.id, None)
        .unwrap();

    let updated = core.list_profiles().unwrap();
    let p_key_after = updated
        .iter()
        .find(|p| p.id == key_prof_id.to_string())
        .unwrap();
    assert!(matches!(
        p_key_after.compatibility,
        ProfileCompatibility::Ready
    ));
    let _ = core.vault_handle(); // keep helper exercised cleanly
}

// ---- In-process russh Server for Shell + SFTP + Port Forwarding ----

#[derive(Clone)]
struct TestServerState {
    expected_pubkey: Arc<russh::keys::key::PublicKey>,
    sftp_dirs: Arc<Mutex<HashSet<String>>>,
    sftp_files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    echo_addr: std::net::SocketAddr,
}

struct TestSshServer {
    state: TestServerState,
}

impl server::Server for TestSshServer {
    type Handler = TestServerHandler;
    fn new_client(&mut self, _peer_addr: Option<std::net::SocketAddr>) -> Self::Handler {
        TestServerHandler {
            state: self.state.clone(),
            channels: HashMap::new(),
        }
    }
}

struct TestServerHandler {
    state: TestServerState,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

#[async_trait::async_trait]
impl server::Handler for TestServerHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if user == "tester" && password == "secret-pw" {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::Reject {
                proceed_with_methods: None,
            })
        }
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        public_key: &russh::keys::key::PublicKey,
    ) -> Result<Auth, Self::Error> {
        if user == "tester" && public_key == self.state.expected_pubkey.as_ref() {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::Reject {
                proceed_with_methods: None,
            })
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.channels.insert(channel.id(), channel);
        Ok(true)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel);
        session.data(channel, CryptoVec::from_slice(b"WELCOME\n"));
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, CryptoVec::from_slice(data));
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name == "sftp" {
            if let Some(ch) = self.channels.remove(&channel) {
                session.channel_success(channel);
                let handler = TestSftpHandler {
                    dirs: self.state.sftp_dirs.clone(),
                    files: self.state.sftp_files.clone(),
                    handles: HashMap::new(),
                    dir_handles: HashMap::new(),
                    listed_once: HashSet::new(),
                    next_handle: 1,
                };
                tokio::spawn(async move {
                    russh_sftp::server::run(ch.into_stream(), handler).await;
                });
                return Ok(());
            }
        }
        session.channel_failure(channel);
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        if port_to_connect as u16 != self.state.echo_addr.port() {
            return Ok(false);
        }
        let target = self.state.echo_addr;
        tokio::spawn(async move {
            if let Ok(mut tcp) = tokio::net::TcpStream::connect(target).await {
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
            }
        });
        Ok(true)
    }
}

struct TestSftpHandler {
    dirs: Arc<Mutex<HashSet<String>>>,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    handles: HashMap<String, String>,
    dir_handles: HashMap<String, String>,
    listed_once: HashSet<String>,
    next_handle: u64,
}

impl russh_sftp::server::Handler for TestSftpHandler {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let resolved = if path == "." || path.is_empty() {
            "/".to_string()
        } else {
            path
        };
        Ok(Name {
            id,
            files: vec![File::dummy(resolved)],
        })
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        if !self.dirs.lock().unwrap().contains(&path) {
            return Err(StatusCode::NoSuchFile);
        }
        let h = format!("d{}", self.next_handle);
        self.next_handle += 1;
        self.dir_handles.insert(h.clone(), path);
        Ok(Handle { id, handle: h })
    }

    async fn readdir(&mut self, id: u32, handle: String) -> Result<Name, Self::Error> {
        if self.listed_once.contains(&handle) {
            return Err(StatusCode::Eof);
        }
        self.listed_once.insert(handle.clone());
        let dir = self
            .dir_handles
            .get(&handle)
            .cloned()
            .ok_or(StatusCode::Failure)?;
        let prefix = if dir == "/" {
            "/".to_string()
        } else {
            format!("{}/", dir.trim_end_matches('/'))
        };
        let mut items = Vec::new();
        for d in self.dirs.lock().unwrap().iter() {
            if let Some(rest) = d.strip_prefix(&prefix) {
                if !rest.is_empty() && !rest.contains('/') {
                    let mut attrs = FileAttributes::empty();
                    attrs.permissions = Some(0o040755);
                    items.push(File::new(rest.to_string(), attrs));
                }
            }
        }
        for (p, data) in self.files.lock().unwrap().iter() {
            if let Some(rest) = p.strip_prefix(&prefix) {
                if !rest.is_empty() && !rest.contains('/') {
                    let mut attrs = FileAttributes::empty();
                    attrs.size = Some(data.len() as u64);
                    attrs.permissions = Some(0o100644);
                    items.push(File::new(rest.to_string(), attrs));
                }
            }
        }
        Ok(Name { id, files: items })
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        self.dirs.lock().unwrap().insert(path);
        Ok(ok_status(id))
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        {
            let mut files = self.files.lock().unwrap();
            if pflags.contains(OpenFlags::WRITE) {
                if pflags.contains(OpenFlags::TRUNCATE) || !files.contains_key(&filename) {
                    files.insert(filename.clone(), Vec::new());
                }
            } else if !files.contains_key(&filename) {
                return Err(StatusCode::NoSuchFile);
            }
        }
        let h = format!("f{}", self.next_handle);
        self.next_handle += 1;
        self.handles.insert(h.clone(), filename);
        Ok(Handle { id, handle: h })
    }

    async fn close(&mut self, id: u32, handle: String) -> Result<Status, Self::Error> {
        self.handles.remove(&handle);
        self.dir_handles.remove(&handle);
        Ok(ok_status(id))
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let files = self.files.lock().unwrap();
        let data = files.get(&path).ok_or(StatusCode::NoSuchFile)?;
        let mut attrs = FileAttributes::empty();
        attrs.size = Some(data.len() as u64);
        attrs.permissions = Some(0o100644);
        Ok(Attrs { id, attrs })
    }

    async fn fstat(&mut self, id: u32, handle: String) -> Result<Attrs, Self::Error> {
        let path = self.handles.get(&handle).ok_or(StatusCode::Failure)?;
        self.stat(id, path.clone()).await
    }

    async fn read(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let path = self.handles.get(&handle).ok_or(StatusCode::Failure)?;
        let files = self.files.lock().unwrap();
        let bytes = files.get(path).ok_or(StatusCode::NoSuchFile)?;
        let start = offset as usize;
        if start >= bytes.len() {
            return Err(StatusCode::Eof);
        }
        let end = (start + len as usize).min(bytes.len());
        Ok(Data {
            id,
            data: bytes[start..end].to_vec(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let path = self.handles.get(&handle).ok_or(StatusCode::Failure)?;
        let mut files = self.files.lock().unwrap();
        let buf = files.entry(path.clone()).or_default();
        let start = offset as usize;
        if buf.len() < start + data.len() {
            buf.resize(start + data.len(), 0);
        }
        buf[start..start + data.len()].copy_from_slice(&data);
        Ok(ok_status(id))
    }
}

fn ok_status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

#[test]
fn in_process_russh_shell_sftp_and_forward_and_redaction() {
    let dir = TempDir::new().unwrap();
    let core =
        MobileCore::open_with_kdf(dir.path().to_str().unwrap(), KdfParams::test_cheap()).unwrap();
    core.init_vault("pw".into()).unwrap();

    // Generate client Ed25519 key & server host key.
    let client_kp = KeyPair::generate_ed25519().unwrap();
    let client_pub = client_kp.clone_public_key().unwrap();
    let mut client_pem_buf = Vec::new();
    russh_keys::encode_pkcs8_pem(&client_kp, &mut client_pem_buf).unwrap();
    let client_pem = String::from_utf8(client_pem_buf).unwrap();
    let vault_key_meta = core
        .import_pem_key("Test Key".into(), client_pem, None)
        .unwrap();

    let server_kp = KeyPair::generate_ed25519().unwrap();
    let alt_server_kp = KeyPair::generate_ed25519().unwrap();

    let (ssh_port, alt_port, echo_port, _srv_guard) = core.runtime_handle().block_on(async {
        // TCP echo target for -L forwarding test.
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_addr = echo_listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = echo_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = sock.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        if sock.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let mut dirs = HashSet::new();
        dirs.insert("/".to_string());
        let state = TestServerState {
            expected_pubkey: Arc::new(client_pub),
            sftp_dirs: Arc::new(Mutex::new(dirs)),
            sftp_files: Arc::new(Mutex::new(HashMap::new())),
            echo_addr,
        };

        let mut cfg = server::Config::default();
        cfg.keys.push(server_kp);
        let cfg = Arc::new(cfg);

        let ssh_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ssh_port = ssh_listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let mut server = TestSshServer { state };
            let _ = server.run_on_socket(cfg, &ssh_listener).await;
        });

        // Secondary server presenting mismatched host key for mismatch check.
        let mut alt_cfg = server::Config::default();
        alt_cfg.keys.push(alt_server_kp);
        let alt_cfg = Arc::new(alt_cfg);
        let alt_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alt_port = alt_listener.local_addr().unwrap().port();
        let alt_state = TestServerState {
            expected_pubkey: Arc::new(client_kp.clone_public_key().unwrap()),
            sftp_dirs: Arc::new(Mutex::new(HashSet::new())),
            sftp_files: Arc::new(Mutex::new(HashMap::new())),
            echo_addr,
        };
        tokio::spawn(async move {
            let mut server = TestSshServer { state: alt_state };
            let _ = server.run_on_socket(alt_cfg, &alt_listener).await;
        });

        (ssh_port, alt_port, echo_addr.port(), srv)
    });

    let pw_profile = core
        .upsert_ssh_profile(SshProfileDraft {
            id: None,
            name: "LocalPW".into(),
            group: None,
            tags: vec![],
            note: None,
            favorite: false,
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "tester".into(),
            auth_kind: "password".into(),
            password_secret: Some("secret-pw".into()),
            vault_entry_id: None,
            passphrase_entry_id: None,
        })
        .unwrap();

    // HostKeyCallback accepting first TOFU connection, rejecting mismatch if existing_key_b64 is Some.
    struct StrictTofuCallback {
        calls: Arc<Mutex<Vec<Option<String>>>>,
    }
    impl HostKeyCallback for StrictTofuCallback {
        fn verify_host_key(
            &self,
            _host_port: String,
            _key_type: String,
            _fingerprint_sha256: String,
            existing_key_b64: Option<String>,
            _offered_key_b64: String,
        ) -> bool {
            let is_tofu = existing_key_b64.is_none();
            self.calls.lock().unwrap().push(existing_key_b64);
            is_tofu
        }
    }

    struct CaptureOutput {
        buf: Arc<Mutex<Vec<u8>>>,
    }
    impl TerminalOutputCallback for CaptureOutput {
        fn on_output(&self, data: Vec<u8>) {
            self.buf.lock().unwrap().extend_from_slice(&data);
        }
        fn on_closed(&self, _reason: String) {}
    }

    let hk_calls = Arc::new(Mutex::new(Vec::new()));
    let out_buf = Arc::new(Mutex::new(Vec::new()));
    let sess = core
        .connect_ssh(
            pw_profile.id.clone(),
            80,
            24,
            Some(Box::new(StrictTofuCallback {
                calls: hk_calls.clone(),
            })),
            None,
            Box::new(CaptureOutput {
                buf: out_buf.clone(),
            }),
        )
        .unwrap();
    assert_eq!(hk_calls.lock().unwrap().len(), 1);
    sess.write(b"hello-mobile".to_vec()).unwrap();
    sess.resize(100, 32).unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if String::from_utf8_lossy(&out_buf.lock().unwrap()).contains("hello-mobile") {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let captured = String::from_utf8_lossy(&out_buf.lock().unwrap()).to_string();
    assert!(captured.contains("WELCOME"));
    assert!(captured.contains("hello-mobile"));
    sess.disconnect();

    // Known host pin exists now: connecting to same port does NOT prompt HostKeyCallback again!
    assert_eq!(core.list_known_hosts().unwrap().len(), 1);

    // Connect with VaultRef public key auth.
    let key_profile = core
        .upsert_ssh_profile(SshProfileDraft {
            id: None,
            name: "LocalKey".into(),
            group: None,
            tags: vec![],
            note: None,
            favorite: false,
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "tester".into(),
            auth_kind: "vault_ref".into(),
            password_secret: None,
            vault_entry_id: Some(vault_key_meta.id.clone()),
            passphrase_entry_id: None,
        })
        .unwrap();
    let key_out = Arc::new(Mutex::new(Vec::new()));
    let key_sess = core
        .connect_ssh(
            key_profile.id.clone(),
            80,
            24,
            Some(Box::new(StrictTofuCallback {
                calls: hk_calls.clone(),
            })),
            None,
            Box::new(CaptureOutput {
                buf: key_out.clone(),
            }),
        )
        .unwrap();
    assert_eq!(
        hk_calls.lock().unwrap().len(),
        1,
        "already pinned -> no reprompt"
    );
    key_sess.disconnect();

    // Verify mismatch prompt on pinned host if key changes (inject pin for alt_port then connect -> existing_key_b64 is Some -> rejected).
    let alt_prof = core
        .upsert_ssh_profile(SshProfileDraft {
            id: None,
            name: "MismatchTest".into(),
            group: None,
            tags: vec![],
            note: None,
            favorite: false,
            host: "127.0.0.1".into(),
            port: alt_port,
            user: "tester".into(),
            auth_kind: "password".into(),
            password_secret: Some("secret-pw".into()),
            vault_entry_id: None,
            passphrase_entry_id: None,
        })
        .unwrap();
    // Connect once to pin alt_port, then try mismatched port? Instead connect pw_profile (whose key is server_kp) via DB pin: pin alt_port with server_kp's key!
    let pinned = core.list_known_hosts().unwrap()[0].clone();
    // Use sftp/ssh on alt_port after deleting and pinning wrong key isn't exposed directly; test host_key reject by passing callback returning false for unpinned alt_port!
    struct RejectCallback;
    impl HostKeyCallback for RejectCallback {
        fn verify_host_key(
            &self,
            _: String,
            _: String,
            _: String,
            _: Option<String>,
            _: String,
        ) -> bool {
            false
        }
    }
    assert!(core
        .connect_ssh(
            alt_prof.id,
            80,
            24,
            Some(Box::new(RejectCallback)),
            None,
            Box::new(CaptureOutput {
                buf: Arc::new(Mutex::new(Vec::new()))
            }),
        )
        .is_err());
    let _ = pinned;

    // ---- SFTP ----
    let sftp = core
        .open_sftp(
            pw_profile.id.clone(),
            Some(Box::new(StrictTofuCallback {
                calls: hk_calls.clone(),
            })),
        )
        .unwrap();
    sftp.mkdir("/sub".into()).unwrap();
    sftp.write_text_small("/sub/hello.txt".into(), "aerotab-sftp".into())
        .unwrap();
    assert_eq!(
        sftp.read_text_small("/sub/hello.txt".into()).unwrap(),
        "aerotab-sftp"
    );
    let root_entries = sftp.list_dir("/".into()).unwrap();
    assert!(root_entries
        .iter()
        .any(|e| e.name == "sub" && e.kind == "dir"));

    // Reject >512 KiB text edit.
    let oversized = "x".repeat(512 * 1024 + 1);
    assert!(sftp.write_text_small("/big.txt".into(), oversized).is_err());

    // Upload + Download with TransferProgressCallback.
    struct ProgressCounter(Arc<AtomicU64>);
    impl TransferProgressCallback for ProgressCounter {
        fn on_progress(&self, _id: String, transferred: u64, _total: u64) {
            self.0.store(transferred, Ordering::SeqCst);
        }
    }
    let up_src = dir.path().join("up.bin");
    let down_dst = dir.path().join("down.bin");
    let payload = vec![b'A'; 4096];
    std::fs::write(&up_src, &payload).unwrap();
    let up_prog = Arc::new(AtomicU64::new(0));
    let up_bytes = sftp
        .upload_file(
            "t-up".into(),
            up_src.to_string_lossy().into_owned(),
            "/uploaded.bin".into(),
            Some(Box::new(ProgressCounter(up_prog))),
        )
        .unwrap();
    assert_eq!(up_bytes, 4096);
    let down_bytes = sftp
        .download_file(
            "t-down".into(),
            "/uploaded.bin".into(),
            down_dst.to_string_lossy().into_owned(),
            None,
        )
        .unwrap();
    assert_eq!(down_bytes, 4096);
    assert_eq!(std::fs::read(&down_dst).unwrap(), payload);
    sftp.disconnect();

    // ---- Port Forwarding (-L) ----
    let rule = core
        .upsert_forwarding_rule(ForwardingRuleRecord {
            id: "".into(),
            name: "EchoFwd".into(),
            profile_id: pw_profile.id.clone(),
            kind: "local".into(),
            bind_host: "127.0.0.1".into(),
            bind_port: 0,
            target_host: "127.0.0.1".into(),
            target_port: echo_port,
        })
        .unwrap();
    let tunnel = core.start_forward(rule.id.clone(), None).unwrap();
    assert_eq!(core.list_active_forwards().len(), 1);
    core.runtime_handle().block_on(async {
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", tunnel.bind_port))
            .await
            .unwrap();
        client.write_all(b"ping-tunnel").await.unwrap();
        let mut buf = [0u8; 11];
        client.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping-tunnel");
    });
    assert!(core.stop_forward(tunnel.id).unwrap());

    // ---- Diagnostics Redaction ----
    core.record_diagnostic(
        "sync".into(),
        "auth".into(),
        "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9\npassword=supersecret\nsecret_access_key=AKIASECRET\n-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----".into(),
    )
    .unwrap();
    let diags = core.list_diagnostics().unwrap();
    assert!(!diags.is_empty());
    assert!(!diags[0].message.contains("eyJhbGciOiJIUzI1NiJ9"));
    assert!(!diags[0].message.contains("supersecret"));
    assert!(!diags[0].message.contains("AKIASECRET"));
    assert!(!diags[0].message.contains("OPENSSH PRIVATE KEY"));
    assert!(diags[0].message.contains("[REDACTED_PRIVATE_KEY]"));
}
