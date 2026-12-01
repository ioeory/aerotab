//! OS keyring–backed master password store.
//!
//! The master password is the KEK seed for the sync envelope crypto.
//! Persisting it in plaintext (config file, sled, etc.) would defeat the
//! purpose of the E2E layer, so we delegate to the platform credential
//! store via the `keyring` crate:
//!
//! - Linux:   Secret Service (gnome-keyring, kwallet, …)
//! - macOS:   Keychain
//! - Windows: Credential Manager
//!
//! Tests use a per-test entry name and clean up after themselves.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use keyring::Entry;
use rand::RngCore;
use zeroize::Zeroize;

const SERVICE: &str = "com.aerotab";
const LEGACY_SERVICE: &str = "org.tabby.v2";
const DEFAULT_ACCOUNT: &str = "sync.master";
const FILE_MAGIC: &[u8; 6] = b"ATSEC1";

static FILE_STORE: OnceLock<Mutex<FileSecretStore>> = OnceLock::new();

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("keyring: {0}")]
    Keyring(String),
    #[error("not found")]
    NotFound,
}

impl From<keyring::Error> for SecretError {
    fn from(e: keyring::Error) -> Self {
        match e {
            keyring::Error::NoEntry => SecretError::NotFound,
            other => SecretError::Keyring(other.to_string()),
        }
    }
}

fn entry(account: &str) -> Result<Entry, SecretError> {
    Entry::new(SERVICE, account).map_err(SecretError::from)
}

fn legacy_entry(account: &str) -> Result<Entry, SecretError> {
    Entry::new(LEGACY_SERVICE, account).map_err(SecretError::from)
}

fn get_password_with_legacy(
    read: impl Fn(&Entry) -> Result<String, keyring::Error>,
    account: &str,
) -> Result<String, SecretError> {
    match read(&entry(account)?) {
        Ok(s) => Ok(s),
        Err(keyring::Error::NoEntry) => read(&legacy_entry(account)?).map_err(SecretError::from),
        Err(e) => Err(SecretError::from(e)),
    }
}

/// Configure an encrypted file-backed secret store for headless/server deployments
/// where no desktop keyring daemon is available. Must be called at most once at startup.
pub fn configure_file_store(path: impl AsRef<Path>, key: [u8; 32]) -> Result<(), SecretError> {
    let store = FileSecretStore::open(path.as_ref().to_path_buf(), key)?;
    FILE_STORE
        .set(Mutex::new(store))
        .map_err(|_| SecretError::Keyring("file secret store already configured".into()))
}

struct FileSecretStore {
    path: PathBuf,
    key: [u8; 32],
    entries: BTreeMap<String, String>,
}

impl Drop for FileSecretStore {
    fn drop(&mut self) {
        self.key.zeroize();
        for v in self.entries.values_mut() {
            v.zeroize();
        }
    }
}

impl FileSecretStore {
    fn composite_key(service: &str, account: &str) -> String {
        format!("{service}\0{account}")
    }

    fn open(path: PathBuf, key: [u8; 32]) -> Result<Self, SecretError> {
        let entries = if path.exists() {
            let raw = std::fs::read(&path)
                .map_err(|e| SecretError::Keyring(format!("read secret store: {e}")))?;
            Self::decrypt_entries(&raw, &key)?
        } else {
            BTreeMap::new()
        };
        Ok(Self { path, key, entries })
    }

    fn decrypt_entries(
        raw: &[u8],
        key: &[u8; 32],
    ) -> Result<BTreeMap<String, String>, SecretError> {
        if raw.len() < FILE_MAGIC.len() + 12 || &raw[..FILE_MAGIC.len()] != FILE_MAGIC {
            return Err(SecretError::Keyring("invalid secret store header".into()));
        }
        let nonce_start = FILE_MAGIC.len();
        let nonce = Nonce::from_slice(&raw[nonce_start..nonce_start + 12]);
        let ciphertext = &raw[nonce_start + 12..];
        let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
        let mut plaintext = cipher
            .decrypt(nonce, ciphertext)
            .map_err(|_| SecretError::Keyring("secret store decryption failed".into()))?;
        let parsed: Result<BTreeMap<String, String>, _> = serde_json::from_slice(&plaintext);
        plaintext.zeroize();
        parsed.map_err(|e| SecretError::Keyring(format!("corrupt secret store JSON: {e}")))
    }

    fn save(&self) -> Result<(), SecretError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| SecretError::Keyring(format!("mkdir secret store: {e}")))?;
        }
        let mut plaintext = serde_json::to_vec(&self.entries)
            .map_err(|e| SecretError::Keyring(format!("serialize secret store: {e}")))?;
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.key));
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_ref())
            .map_err(|_| SecretError::Keyring("secret store encryption failed".into()));
        plaintext.zeroize();
        let ciphertext = ciphertext?;

        let mut blob = Vec::with_capacity(FILE_MAGIC.len() + 12 + ciphertext.len());
        blob.extend_from_slice(FILE_MAGIC);
        blob.extend_from_slice(&nonce_bytes);
        blob.extend_from_slice(&ciphertext);

        let file_name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("secrets.enc");
        let tmp_path = self
            .path
            .with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
        #[cfg(unix)]
        let mut opts = {
            use std::os::unix::fs::OpenOptionsExt;
            let mut o = std::fs::OpenOptions::new();
            o.mode(0o600);
            o
        };
        #[cfg(not(unix))]
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);

        use std::io::Write;
        let mut file = opts
            .open(&tmp_path)
            .map_err(|e| SecretError::Keyring(format!("create temp secret store: {e}")))?;
        file.write_all(&blob)
            .and_then(|()| file.sync_all())
            .map_err(|e| SecretError::Keyring(format!("write secret store: {e}")))?;
        drop(file);
        std::fs::rename(&tmp_path, &self.path)
            .map_err(|e| SecretError::Keyring(format!("commit secret store: {e}")))?;
        Ok(())
    }

    fn get(&self, account: &str) -> Result<String, SecretError> {
        if let Some(v) = self.entries.get(&Self::composite_key(SERVICE, account)) {
            return Ok(v.clone());
        }
        if let Some(v) = self
            .entries
            .get(&Self::composite_key(LEGACY_SERVICE, account))
        {
            return Ok(v.clone());
        }
        Err(SecretError::NotFound)
    }

    fn set(&mut self, account: &str, secret: &str) -> Result<(), SecretError> {
        let key = Self::composite_key(SERVICE, account);
        let prev = self.entries.insert(key.clone(), secret.to_string());
        if let Err(err) = self.save() {
            if let Some(old) = prev {
                self.entries.insert(key, old);
            } else {
                self.entries.remove(&key);
            }
            return Err(err);
        }
        Ok(())
    }

    fn delete(&mut self, account: &str) -> Result<(), SecretError> {
        let k1 = Self::composite_key(SERVICE, account);
        let k2 = Self::composite_key(LEGACY_SERVICE, account);
        let p1 = self.entries.remove(&k1);
        let p2 = self.entries.remove(&k2);
        if p1.is_none() && p2.is_none() {
            return Ok(());
        }
        if let Err(err) = self.save() {
            if let Some(v) = p1 {
                self.entries.insert(k1, v);
            }
            if let Some(v) = p2 {
                self.entries.insert(k2, v);
            }
            return Err(err);
        }
        Ok(())
    }
}

/// Stores (or replaces) the master password for `account`.
///
/// Passing an empty string is rejected so callers must call
/// [`clear_master`] explicitly to forget the secret.
pub fn set_master(account: Option<&str>, secret: &str) -> Result<(), SecretError> {
    if secret.is_empty() {
        return Err(SecretError::Keyring("empty secret".into()));
    }
    let acct = account.unwrap_or(DEFAULT_ACCOUNT);
    if let Some(store) = FILE_STORE.get() {
        return store
            .lock()
            .map_err(|_| SecretError::Keyring("secret store lock poisoned".into()))?
            .set(acct, secret);
    }
    entry(acct)?.set_password(secret).map_err(SecretError::from)
}

/// Retrieves a previously stored master password.
pub fn get_master(account: Option<&str>) -> Result<String, SecretError> {
    let acct = account.unwrap_or(DEFAULT_ACCOUNT);
    if let Some(store) = FILE_STORE.get() {
        return store
            .lock()
            .map_err(|_| SecretError::Keyring("secret store lock poisoned".into()))?
            .get(acct);
    }
    get_password_with_legacy(|e| e.get_password(), acct)
}

/// Returns true if a secret exists for `account`.
pub fn has_master(account: Option<&str>) -> bool {
    matches!(get_master(account), Ok(s) if !s.is_empty())
}

/// Forgets the secret. Idempotent: returns `Ok(())` when nothing was stored.
pub fn clear_master(account: Option<&str>) -> Result<(), SecretError> {
    clear_secret(account)
}

/// Stores an arbitrary named secret (OAuth tokens, etc.).
pub fn set_secret(account: &str, secret: &str) -> Result<(), SecretError> {
    if account.trim().is_empty() {
        return Err(SecretError::Keyring("empty account".into()));
    }
    set_master(Some(account), secret)
}

pub fn get_secret(account: &str) -> Result<String, SecretError> {
    get_master(Some(account))
}

pub fn has_secret(account: &str) -> bool {
    has_master(Some(account))
}

pub fn clear_secret(account: Option<&str>) -> Result<(), SecretError> {
    let account = account.unwrap_or(DEFAULT_ACCOUNT);
    if let Some(store) = FILE_STORE.get() {
        return store
            .lock()
            .map_err(|_| SecretError::Keyring("secret store lock poisoned".into()))?
            .delete(account);
    }
    match entry(account)?.delete_password() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(SecretError::from(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The OS keyring may not be available in CI (no secret service). We
    // gate the integration tests behind an env-var so local runs still
    // exercise the API but CI doesn't fail on missing dbus.
    fn keyring_available() -> bool {
        // Cheap probe: try a non-destructive read on a throwaway account.
        Entry::new(SERVICE, "probe")
            .and_then(|e| match e.get_password() {
                Ok(_) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(other) => Err(other),
            })
            .is_ok()
    }

    #[test]
    fn empty_secret_rejected() {
        if !keyring_available() {
            eprintln!("skipping: no keyring backend");
            return;
        }
        let err = set_master(Some("aerotab-test-empty"), "").unwrap_err();
        assert!(matches!(err, SecretError::Keyring(_)));
    }

    #[test]
    fn set_get_clear_roundtrip() {
        if !keyring_available() {
            eprintln!("skipping: no keyring backend");
            return;
        }
        let acct = format!("aerotab-test-{}", uuid::Uuid::new_v4());
        // Guarantee a clean slate
        let _ = clear_master(Some(&acct));

        set_master(Some(&acct), "s3cr3t").unwrap();
        assert!(has_master(Some(&acct)));
        assert_eq!(get_master(Some(&acct)).unwrap(), "s3cr3t");

        clear_master(Some(&acct)).unwrap();
        assert!(!has_master(Some(&acct)));
        // Idempotent
        clear_master(Some(&acct)).unwrap();
    }

    #[test]
    fn file_secret_store_roundtrip_and_wrong_key() {
        let dir =
            std::env::temp_dir().join(format!("aerotab-secret-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("secrets.enc");
        let key = [0x42u8; 32];
        let mut store = FileSecretStore::open(path.clone(), key).unwrap();
        assert!(matches!(
            store.get("sync.master"),
            Err(SecretError::NotFound)
        ));
        store.set("sync.master", "hunter2").unwrap();
        store.set("oauth.github", "tok123").unwrap();
        drop(store);

        let reopened = FileSecretStore::open(path.clone(), key).unwrap();
        assert_eq!(reopened.get("sync.master").unwrap(), "hunter2");
        assert_eq!(reopened.get("oauth.github").unwrap(), "tok123");
        drop(reopened);

        let wrong = FileSecretStore::open(path.clone(), [0x99u8; 32]);
        assert!(wrong.is_err());

        let mut store = FileSecretStore::open(path.clone(), key).unwrap();
        store.delete("sync.master").unwrap();
        assert!(matches!(
            store.get("sync.master"),
            Err(SecretError::NotFound)
        ));
        assert_eq!(store.get("oauth.github").unwrap(), "tok123");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
