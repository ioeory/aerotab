//! Connection profile store (sled-backed).
//!
//! A profile is a saveable connection blueprint — currently SSH only. This
//! lives outside the [`sync`](crate::sync) layer because:
//!
//! 1. Not every install enables sync (it's opt-in).
//! 2. Profiles change at human-keystroke rate; we don't need a CRDT here.
//! 3. They're scoped to one device; the sync layer (when configured)
//!    handles cross-device propagation by syncing the same bytes.
//!
//! Layout: one `sled::Tree` named `"profiles"` inside the state DB.
//! Key = profile UUID bytes; value = JSON-serialised [`Profile`].

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sled::Db;
use uuid::Uuid;

pub use aerotab_shared::profile::{
    profile_dependents, resolve_jump_references, vault_dependents, Profile, ProfileError,
    ProfileIcon, ProfileKind, RemoteDesktopSpec, PROFILE_SCHEMA_VERSION,
};

fn sled_err(e: sled::Error) -> ProfileError {
    ProfileError::Sled(e.to_string())
}

const TREE_NAME: &str = "profiles";

#[derive(Clone)]
pub struct ProfileStore {
    inner: Arc<Inner>,
}

struct Inner {
    db: Db,
    read_only: bool,
    /// Serialize sled access — concurrent `spawn_blocking` callers can deadlock on Windows.
    op_lock: Mutex<()>,
}

impl ProfileStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ProfileError> {
        Self::open_with_mode(path, false)
    }

    /// Opens the store read-only (for a second AeroTab process while another holds the lock).
    pub fn open_readonly(path: impl AsRef<Path>) -> Result<Self, ProfileError> {
        Self::open_with_mode(path, true)
    }

    fn open_with_mode(path: impl AsRef<Path>, read_only: bool) -> Result<Self, ProfileError> {
        let open_path = if read_only {
            crate::sled_snapshot::temp_snapshot(path.as_ref(), "profiles")
                .map_err(|e| ProfileError::Sled(format!("profile snapshot: {e}")))?
        } else {
            path.as_ref().to_path_buf()
        };
        let db = crate::sled_snapshot::open_lean(&open_path).map_err(sled_err)?;
        let _ = db.open_tree(TREE_NAME).map_err(sled_err)?;
        Ok(Self {
            inner: Arc::new(Inner {
                db,
                read_only,
                op_lock: Mutex::new(()),
            }),
        })
    }

    fn ensure_writable(&self) -> Result<(), ProfileError> {
        if self.inner.read_only {
            return Err(ProfileError::Sled(
                "profile store is read-only (another AeroTab instance holds the database lock)"
                    .into(),
            ));
        }
        Ok(())
    }

    fn tree(&self) -> Result<sled::Tree, ProfileError> {
        self.inner.db.open_tree(TREE_NAME).map_err(sled_err)
    }

    fn with_tree<T>(
        &self,
        f: impl FnOnce(&sled::Tree) -> Result<T, ProfileError>,
    ) -> Result<T, ProfileError> {
        let _guard = self
            .inner
            .op_lock
            .lock()
            .map_err(|e| ProfileError::Sled(format!("profile store lock: {e}")))?;
        let tree = self.tree()?;
        f(&tree)
    }

    pub async fn list(&self) -> Result<Vec<Profile>, ProfileError> {
        let me = self.clone();
        const TIMEOUT: Duration = Duration::from_secs(12);
        tokio::time::timeout(TIMEOUT, async {
            tokio::task::spawn_blocking(move || {
                me.with_tree(|tree| {
                    let started = Instant::now();
                    const MAX_SCAN: Duration = Duration::from_secs(10);
                    let mut out = Vec::new();
                    for kv in tree.iter() {
                        if started.elapsed() > MAX_SCAN {
                            tracing::warn!("profile list: scan time limit reached");
                            break;
                        }
                        let (_, v) = match kv {
                            Ok(pair) => pair,
                            Err(e) => {
                                tracing::warn!(error = %e, "profile list: skip corrupt sled key");
                                continue;
                            }
                        };
                        match serde_json::from_slice::<Profile>(&v) {
                            Ok(p) => out.push(p),
                            Err(e) => {
                                tracing::warn!(error = %e, "profile list: skip corrupt profile JSON");
                            }
                        }
                    }
                    Ok(out)
                })
            })
            .await
            .map_err(|e| ProfileError::Sled(format!("join: {e}")))?
        })
        .await
        .map_err(|_| {
            ProfileError::Sled(
                "profile list timed out (close other AeroTab instances or check antivirus locking profiles.sled)".into(),
            )
        })?
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<Profile>, ProfileError> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            me.with_tree(|tree| match tree.get(id.as_bytes()).map_err(sled_err)? {
                Some(v) => Ok(Some(serde_json::from_slice(&v)?)),
                None => Ok(None),
            })
        })
        .await
        .map_err(|e| ProfileError::Sled(format!("join: {e}")))?
    }

    pub async fn upsert(&self, profile: Profile) -> Result<(), ProfileError> {
        self.write_profile(profile, true).await
    }

    /// Sync batches may arrive before their referenced bastions. References are
    /// still checked at connection time; never rewrite IDs based on names.
    pub(crate) async fn upsert_synced(&self, profile: Profile) -> Result<(), ProfileError> {
        self.write_profile(profile, false).await
    }

    async fn write_profile(&self, profile: Profile, validate: bool) -> Result<(), ProfileError> {
        self.ensure_writable()?;
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            me.with_tree(|tree| {
                let mut catalog = read_catalog(tree)?;
                catalog.retain(|p| p.id != profile.id);
                catalog.push(profile.clone());
                if validate {
                    if let ProfileKind::Ssh { ssh } = &profile.spec {
                        resolve_jump_references(ssh, &catalog, &mut vec![profile.id])?;
                    }
                }
                let bytes = serde_json::to_vec(&profile)?;
                tree.insert(profile.id.as_bytes(), bytes)
                    .map_err(sled_err)?;
                me.inner
                    .db
                    .open_tree("profile_deletions")
                    .map_err(sled_err)?
                    .remove(profile.id.as_bytes())
                    .map_err(sled_err)?;
                tree.flush().map_err(sled_err)?;
                Ok(())
            })
        })
        .await
        .map_err(|e| ProfileError::Sled(format!("join: {e}")))?
    }

    pub async fn delete(&self, id: Uuid) -> Result<bool, ProfileError> {
        self.delete_with_check(id, true).await
    }

    /// Force-delete synced tombstones regardless of cross-profile deletion order.
    pub(crate) async fn delete_synced(&self, id: Uuid) -> Result<bool, ProfileError> {
        self.delete_with_check(id, false).await
    }

    async fn delete_with_check(&self, id: Uuid, check_refs: bool) -> Result<bool, ProfileError> {
        self.ensure_writable()?;
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            me.with_tree(|tree| {
                if check_refs {
                    let dependencies = profile_dependents(&read_catalog(tree)?, id);
                    if !dependencies.is_empty() {
                        return Err(ProfileError::Reference(format!(
                            "profile {id} is used by {}",
                            dependencies.join(", ")
                        )));
                    }
                }
                let removed = tree.remove(id.as_bytes()).map_err(sled_err)?.is_some();
                if removed {
                    me.inner
                        .db
                        .open_tree("profile_deletions")
                        .map_err(sled_err)?
                        .insert(id.as_bytes(), &[])
                        .map_err(sled_err)?;
                    me.inner.db.flush().map_err(sled_err)?;
                }
                tree.flush().map_err(sled_err)?;
                Ok(removed)
            })
        })
        .await
        .map_err(|e| ProfileError::Sled(format!("join: {e}")))?
    }
}

fn read_catalog(tree: &sled::Tree) -> Result<Vec<Profile>, ProfileError> {
    tree.iter()
        .map(|row| {
            let (_, bytes) = row.map_err(sled_err)?;
            serde_json::from_slice(&bytes).map_err(Into::into)
        })
        .collect()
}

impl ProfileStore {
    pub async fn explicit_deletions(&self) -> Result<Vec<Uuid>, ProfileError> {
        let tree = self
            .inner
            .db
            .open_tree("profile_deletions")
            .map_err(sled_err)?;
        tree.iter()
            .map(|row| {
                let (key, _) = row.map_err(sled_err)?;
                Uuid::from_slice(&key).map_err(|e| ProfileError::Json(e.to_string()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::{AuthMethod, SshProfile};

    fn tmp() -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("aerotab-profile-{}", Uuid::new_v4()));
        p
    }

    fn ssh_profile(id: Uuid, name: &str) -> Profile {
        Profile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id,
            name: name.into(),
            group: None,
            tags: vec![],
            icon: None,
            favorite: false,
            note: None,
            spec: ProfileKind::Ssh {
                ssh: SshProfile {
                    host: "example.com".into(),
                    port: 22,
                    user: "root".into(),
                    auth: AuthMethod::Password { secret: "x".into() },
                    jump_via: vec![],
                    jump_profile_ids: vec![],
                    proxy_id: None,
                    resolved_proxy: None,
                    inherit: vec![],
                },
            },
        }
    }

    fn with_refs(mut profile: Profile, ids: &[Uuid]) -> Profile {
        let ProfileKind::Ssh { ssh } = &mut profile.spec else {
            unreachable!()
        };
        let mut raw = serde_json::to_value(&*ssh).unwrap();
        raw["jump_profile_ids"] = serde_json::to_value(ids).unwrap();
        *ssh = serde_json::from_value(raw).unwrap();
        profile
    }

    #[tokio::test]
    async fn stable_jump_reference_blocks_deletion() {
        let s = ProfileStore::open(tmp()).unwrap();
        let jump = ssh_profile(Uuid::new_v4(), "jump");
        s.upsert(jump.clone()).await.unwrap();
        let target = with_refs(ssh_profile(Uuid::new_v4(), "target"), &[jump.id]);
        s.upsert(target).await.unwrap();
        assert!(
            s.delete(jump.id).await.is_err(),
            "referenced jump must not be deleted"
        );
    }

    #[tokio::test]
    async fn stable_jump_references_reject_missing_and_cycles() {
        let s = ProfileStore::open(tmp()).unwrap();
        let a = ssh_profile(Uuid::new_v4(), "a");
        let b = ssh_profile(Uuid::new_v4(), "b");
        assert!(
            s.upsert(with_refs(a.clone(), &[b.id])).await.is_err(),
            "missing jump must fail"
        );
        s.upsert(b.clone()).await.unwrap();
        s.upsert(with_refs(a.clone(), &[b.id])).await.unwrap();
        assert!(
            s.upsert(with_refs(b, &[a.id])).await.is_err(),
            "cycle must fail"
        );
    }

    #[test]
    fn stable_jump_resolution_uses_latest_profile_and_preserves_snapshots() {
        let mut jump = ssh_profile(Uuid::new_v4(), "renamed");
        let ProfileKind::Ssh { ssh } = &mut jump.spec else {
            unreachable!()
        };
        ssh.host = "latest.example".into();
        let target = with_refs(ssh_profile(Uuid::new_v4(), "target"), &[jump.id]);
        let ProfileKind::Ssh { ssh } = target.spec else {
            unreachable!()
        };
        let resolved = resolve_jump_references(&ssh, &[jump], &mut vec![]).unwrap();
        assert_eq!(resolved.jump_via[0].host, "latest.example");
        assert!(resolved.jump_profile_ids.is_empty());
        let mut legacy = resolved;
        legacy.jump_via[0].host = "snapshot.example".into();
        assert_eq!(
            resolve_jump_references(&legacy, &[], &mut vec![])
                .unwrap()
                .jump_via[0]
                .host,
            "snapshot.example"
        );
        legacy.jump_profile_ids.push(Uuid::new_v4());
        assert!(resolve_jump_references(&legacy, &[], &mut vec![]).is_err());
    }

    #[test]
    fn vault_dependencies_include_passphrase_and_legacy_hops() {
        let mut p = ssh_profile(Uuid::new_v4(), "target");
        let ProfileKind::Ssh { ssh } = &mut p.spec else {
            unreachable!()
        };
        let mut hop = ssh.clone();
        hop.auth = AuthMethod::VaultRef {
            entry_id: "key".into(),
            passphrase_entry_id: Some("passphrase".into()),
        };
        ssh.jump_via.push(hop);
        assert_eq!(vault_dependents(&[p.clone()], "key").len(), 1);
        assert_eq!(vault_dependents(&[p.clone()], "passphrase").len(), 1);
        assert!(vault_dependents(&[p], "unrelated").is_empty());
    }

    #[tokio::test]
    async fn list_empty() {
        let dir = tmp();
        let s = ProfileStore::open(&dir).unwrap();
        assert!(s.list().await.unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn upsert_list_get_delete() {
        let dir = tmp();
        let s = ProfileStore::open(&dir).unwrap();
        let id = Uuid::new_v4();
        s.upsert(ssh_profile(id, "prod")).await.unwrap();
        let listed = s.list().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "prod");

        let got = s.get(id).await.unwrap().unwrap();
        assert_eq!(got.name, "prod");

        // Update
        let mut updated = got.clone();
        updated.name = "prod2".into();
        s.upsert(updated).await.unwrap();
        assert_eq!(s.get(id).await.unwrap().unwrap().name, "prod2");

        // Delete
        assert!(s.delete(id).await.unwrap());
        assert!(!s.delete(id).await.unwrap());
        assert!(s.list().await.unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn survives_reopen() {
        let dir = tmp();
        let id = Uuid::new_v4();
        {
            let s = ProfileStore::open(&dir).unwrap();
            s.upsert(ssh_profile(id, "p")).await.unwrap();
        }
        let s = ProfileStore::open(&dir).unwrap();
        assert_eq!(s.list().await.unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_profile_defaults_new_metadata() {
        let id = Uuid::new_v4();
        let raw = serde_json::json!({
            "id": id,
            "name": "legacy",
            "kind": "ssh",
            "ssh": {
                "host": "example.com",
                "port": 22,
                "user": "root",
                "auth": { "Password": { "secret": "x" } },
                "jump_via": []
            }
        });
        let profile: Profile = serde_json::from_value(raw).unwrap();
        assert_eq!(profile.schema_version, PROFILE_SCHEMA_VERSION);
        assert!(profile.tags.is_empty());
        assert!(profile.icon.is_none());
        assert!(!profile.favorite);
    }
}
