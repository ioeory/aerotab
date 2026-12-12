//! Single-DEK local mobile Vault with ChaCha20-Poly1305 entry encryption and Argon2id key wrapping.

use std::sync::Arc;

use async_trait::async_trait;
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use rand::RngCore;
use tokio::sync::RwLock;
use zeroize::{Zeroize, Zeroizing};

use aerotab_shared::sync::crypto::{decrypt_async, encrypt_async, KdfParams};
use aerotab_shared::vault::{
    EntryKind, VaultEntry, VaultEntryMeta, VaultError, VaultLookup, VERIFIER_KEY, VERIFIER_PAYLOAD,
};

use crate::storage::MobileDb;

const META_VAULT_WRAPPED_DEK: &str = "vault.wrapped_dek";
const META_VAULT_VERIFIER: &str = "vault.verifier";
const ENTRY_ENVELOPE_MAGIC: &[u8; 4] = b"AMV1";
const NONCE_LEN: usize = 12;

/// Local encrypted Vault storing entries in SQLite encrypted with one random 32-byte DEK.
#[derive(Clone)]
pub struct MobileVault {
    db: Arc<MobileDb>,
    kdf: KdfParams,
    dek: Arc<RwLock<Option<Zeroizing<[u8; 32]>>>>,
}

impl MobileVault {
    pub fn new(db: Arc<MobileDb>) -> Self {
        Self::with_kdf(db, KdfParams::default())
    }

    pub fn with_kdf(db: Arc<MobileDb>, kdf: KdfParams) -> Self {
        Self {
            db,
            kdf,
            dek: Arc::new(RwLock::new(None)),
        }
    }

    pub fn is_initialized(&self) -> Result<bool, VaultError> {
        Ok(self
            .db
            .get_meta(META_VAULT_VERIFIER)
            .map_err(|e| VaultError::Storage(e.to_string()))?
            .is_some())
    }

    /// Initialize an uninitialized vault with `master_password` and leave it unlocked.
    pub async fn init(&self, master_password: &str) -> Result<(), VaultError> {
        if self.is_initialized()? {
            return Err(VaultError::AlreadyInitialized);
        }
        let mut raw_dek = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw_dek);
        let dek = Zeroizing::new(raw_dek);
        raw_dek.zeroize();

        let wrapped =
            encrypt_async(master_password.as_bytes().to_vec(), dek.to_vec(), self.kdf).await?;
        let verifier = seal_with_dek(&dek, VERIFIER_PAYLOAD)?;

        {
            let conn = self.db.conn.lock().unwrap();
            if conn
                .query_row(
                    "SELECT value FROM kv_meta WHERE key = ?1",
                    [META_VAULT_VERIFIER],
                    |r| r.get::<_, String>(0),
                )
                .is_ok()
            {
                return Err(VaultError::AlreadyInitialized);
            }
            let wrapped_hex = bytes_to_hex(&wrapped);
            let verifier_hex = bytes_to_hex(&verifier);
            conn.execute(
                "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                rusqlite::params![META_VAULT_WRAPPED_DEK, wrapped_hex],
            )
            .map_err(sql_err)?;
            conn.execute(
                "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                rusqlite::params![META_VAULT_VERIFIER, verifier_hex],
            )
            .map_err(sql_err)?;
        }

        *self.dek.write().await = Some(dek);
        Ok(())
    }

    /// Unlock the vault using `master_password`.
    pub async fn unlock(&self, master_password: &str) -> Result<(), VaultError> {
        let wrapped_hex = self
            .db
            .get_meta(META_VAULT_WRAPPED_DEK)
            .map_err(|e| VaultError::Storage(e.to_string()))?
            .ok_or_else(|| VaultError::NotFound(VERIFIER_KEY.to_string()))?;
        let verifier_hex = self
            .db
            .get_meta(META_VAULT_VERIFIER)
            .map_err(|e| VaultError::Storage(e.to_string()))?
            .ok_or_else(|| VaultError::NotFound(VERIFIER_KEY.to_string()))?;

        let wrapped = hex_to_bytes(&wrapped_hex)?;
        let verifier = hex_to_bytes(&verifier_hex)?;

        let plain = decrypt_async(master_password.as_bytes().to_vec(), wrapped, self.kdf)
            .await
            .map_err(|_| VaultError::BadPassword)?;
        if plain.len() != 32 {
            return Err(VaultError::BadPassword);
        }
        let mut raw_dek = [0u8; 32];
        raw_dek.copy_from_slice(&plain);
        let dek = Zeroizing::new(raw_dek);
        raw_dek.zeroize();

        let opened = open_with_dek(&dek, &verifier).map_err(|_| VaultError::BadPassword)?;
        if opened.as_slice() != VERIFIER_PAYLOAD {
            return Err(VaultError::BadPassword);
        }
        *self.dek.write().await = Some(dek);
        Ok(())
    }

    /// Unlock directly using a raw 32-byte DEK unwrapped by Android Keystore biometric auth.
    pub async fn unlock_with_dek(&self, raw: &[u8]) -> Result<(), VaultError> {
        if raw.len() != 32 {
            return Err(VaultError::BadPassword);
        }
        let verifier_hex = self
            .db
            .get_meta(META_VAULT_VERIFIER)
            .map_err(|e| VaultError::Storage(e.to_string()))?
            .ok_or_else(|| VaultError::NotFound(VERIFIER_KEY.to_string()))?;
        let verifier = hex_to_bytes(&verifier_hex)?;

        let mut arr = [0u8; 32];
        arr.copy_from_slice(raw);
        let dek = Zeroizing::new(arr);
        arr.zeroize();

        let opened = open_with_dek(&dek, &verifier).map_err(|_| VaultError::BadPassword)?;
        if opened.as_slice() != VERIFIER_PAYLOAD {
            return Err(VaultError::BadPassword);
        }
        *self.dek.write().await = Some(dek);
        Ok(())
    }

    /// Export a copy of the 32-byte DEK when currently unlocked (for Android Keystore wrapping).
    pub async fn export_dek_if_unlocked(&self) -> Result<Vec<u8>, VaultError> {
        let guard = self.dek.read().await;
        let dek = guard.as_ref().ok_or(VaultError::Locked)?;
        Ok(dek.to_vec())
    }

    /// Re-wrap the DEK under a new master password without rewriting every stored entry.
    pub async fn rekey(&self, old_password: &str, new_password: &str) -> Result<(), VaultError> {
        self.unlock(old_password).await?;
        let dek_bytes = self.export_dek_if_unlocked().await?;
        let wrapped = encrypt_async(new_password.as_bytes().to_vec(), dek_bytes, self.kdf).await?;
        let wrapped_hex = bytes_to_hex(&wrapped);
        self.db
            .set_meta(META_VAULT_WRAPPED_DEK, &wrapped_hex)
            .map_err(|e| VaultError::Storage(e.to_string()))?;
        Ok(())
    }

    pub async fn lock(&self) {
        *self.dek.write().await = None;
    }

    pub async fn list_metas(&self) -> Result<Vec<VaultEntryMeta>, VaultError> {
        let dek = self.require_dek().await?;
        let rows: Vec<Vec<u8>> = {
            let conn = self.db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT ciphertext FROM vault_entries ORDER BY label ASC")
                .map_err(sql_err)?;
            let mapped = stmt
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .map_err(sql_err)?;
            let mut out = Vec::new();
            for r in mapped {
                out.push(r.map_err(sql_err)?);
            }
            out
        };
        let mut metas = Vec::with_capacity(rows.len());
        for ct in rows {
            let plain = Zeroizing::new(open_with_dek(&dek, &ct)?);
            let entry: VaultEntry = serde_json::from_slice(&plain)?;
            metas.push(VaultEntryMeta::from(&entry));
        }
        Ok(metas)
    }

    pub async fn list_entries(&self) -> Result<Vec<VaultEntry>, VaultError> {
        let dek = self.require_dek().await?;
        let rows: Vec<Vec<u8>> = {
            let conn = self.db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT ciphertext FROM vault_entries ORDER BY label ASC")
                .map_err(sql_err)?;
            let mapped = stmt
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .map_err(sql_err)?;
            let mut out = Vec::new();
            for r in mapped {
                out.push(r.map_err(sql_err)?);
            }
            out
        };
        let mut entries = Vec::with_capacity(rows.len());
        for ct in rows {
            let plain = Zeroizing::new(open_with_dek(&dek, &ct)?);
            entries.push(serde_json::from_slice(&plain)?);
        }
        Ok(entries)
    }

    pub async fn upsert(&self, entry: &VaultEntry) -> Result<(), VaultError> {
        let dek = self.require_dek().await?;
        let json = Zeroizing::new(serde_json::to_vec(entry)?);
        let ct = seal_with_dek(&dek, &json)?;
        let kind_str = serde_json::to_string(&entry.kind)?
            .trim_matches('"')
            .to_string();
        let conn = self.db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO vault_entries (id, label, kind, username, ciphertext) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET label=excluded.label, kind=excluded.kind, username=excluded.username, ciphertext=excluded.ciphertext",
            rusqlite::params![entry.id, entry.label, kind_str, entry.username, ct],
        )
        .map_err(sql_err)?;
        conn.execute("DELETE FROM vault_deletions WHERE id = ?1", [&entry.id])
            .map_err(sql_err)?;
        Ok(())
    }

    pub async fn delete(&self, id: &str, now_ms: i64) -> Result<(), VaultError> {
        let _ = self.require_dek().await?;
        let conn = self.db.conn.lock().unwrap();
        conn.execute("DELETE FROM vault_entries WHERE id = ?1", [id])
            .map_err(sql_err)?;
        conn.execute(
            "INSERT INTO vault_deletions (id, deleted_at_ms) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET deleted_at_ms=excluded.deleted_at_ms",
            rusqlite::params![id, now_ms],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub async fn delete_synced(&self, id: &str) -> Result<(), VaultError> {
        let _ = self.require_dek().await?;
        let conn = self.db.conn.lock().unwrap();
        conn.execute("DELETE FROM vault_entries WHERE id = ?1", [id])
            .map_err(sql_err)?;
        conn.execute("DELETE FROM vault_deletions WHERE id = ?1", [id])
            .map_err(sql_err)?;
        Ok(())
    }

    pub fn list_deletions(&self) -> Result<Vec<(String, i64)>, VaultError> {
        let conn = self.db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT id, deleted_at_ms FROM vault_deletions")
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(sql_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(sql_err)?);
        }
        Ok(out)
    }

    pub fn ack_deletion(&self, id: &str) -> Result<(), VaultError> {
        let conn = self.db.conn.lock().unwrap();
        conn.execute("DELETE FROM vault_deletions WHERE id = ?1", [id])
            .map_err(sql_err)?;
        Ok(())
    }

    /// Validate a PEM private key (optionally encrypted with `passphrase`) and store it in the Vault.
    pub async fn import_pem_key(
        &self,
        label: String,
        pem_text: String,
        passphrase: Option<&str>,
    ) -> Result<VaultEntryMeta, VaultError> {
        russh_keys::decode_secret_key(&pem_text, passphrase)
            .map_err(|e| VaultError::Storage(format!("invalid private key: {e}")))?;
        let entry = VaultEntry {
            id: uuid::Uuid::new_v4().to_string(),
            label,
            kind: EntryKind::Key,
            username: None,
            secret: pem_text,
        };
        self.upsert(&entry).await?;
        Ok(VaultEntryMeta::from(&entry))
    }

    async fn require_dek(&self) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        let guard = self.dek.read().await;
        let dek = guard.as_ref().ok_or(VaultError::Locked)?;
        Ok(Zeroizing::new(**dek))
    }
}

#[async_trait]
impl VaultLookup for MobileVault {
    async fn is_unlocked(&self) -> bool {
        self.dek.read().await.is_some()
    }

    async fn get_entry(&self, id: &str) -> Result<VaultEntry, VaultError> {
        let dek = self.require_dek().await?;
        let ct: Vec<u8> = {
            let conn = self.db.conn.lock().unwrap();
            conn.query_row(
                "SELECT ciphertext FROM vault_entries WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => VaultError::NotFound(id.to_string()),
                other => sql_err(other),
            })?
        };
        let plain = Zeroizing::new(open_with_dek(&dek, &ct)?);
        Ok(serde_json::from_slice(&plain)?)
    }
}

fn seal_with_dek(dek: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>, VaultError> {
    let cipher = ChaCha20Poly1305::new(dek.into());
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| VaultError::Storage(format!("encrypt failed: {e}")))?;
    let mut out = Vec::with_capacity(ENTRY_ENVELOPE_MAGIC.len() + NONCE_LEN + ct.len());
    out.extend_from_slice(ENTRY_ENVELOPE_MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn open_with_dek(dek: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>, VaultError> {
    let hdr = ENTRY_ENVELOPE_MAGIC.len() + NONCE_LEN;
    if blob.len() < hdr || &blob[..ENTRY_ENVELOPE_MAGIC.len()] != ENTRY_ENVELOPE_MAGIC {
        return Err(VaultError::Storage("corrupt vault entry envelope".into()));
    }
    let nonce = Nonce::from_slice(&blob[ENTRY_ENVELOPE_MAGIC.len()..hdr]);
    let cipher = ChaCha20Poly1305::new(dek.into());
    cipher
        .decrypt(nonce, &blob[hdr..])
        .map_err(|_| VaultError::BadPassword)
}

fn sql_err(e: rusqlite::Error) -> VaultError {
    VaultError::Storage(e.to_string())
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_to_bytes(hex: &str) -> Result<Vec<u8>, VaultError> {
    if !hex.len().is_multiple_of(2) {
        return Err(VaultError::Storage("corrupt hex value".into()));
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&hex[i..i + 2], 16)
                .map_err(|e| VaultError::Storage(format!("invalid hex: {e}")))
        })
        .collect()
}
