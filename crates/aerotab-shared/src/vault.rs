//! Pure-Rust vault models and lookup trait.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::sync::crypto::CryptoError;

pub const VERIFIER_KEY: &str = "__verifier";
pub const VERIFIER_PAYLOAD: &[u8] = b"aerotab-vault-v1";

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("vault is locked")]
    Locked,
    #[error("entry not found: {0}")]
    NotFound(String),
    #[error("incorrect master password")]
    BadPassword,
    #[error("vault already initialized — use unlock")]
    AlreadyInitialized,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Password,
    Note,
    Token,
    Key,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultEntry {
    pub id: String,
    pub label: String,
    pub kind: EntryKind,
    #[serde(default)]
    pub username: Option<String>,
    /// Secret value (password / token / private key text / free-form note).
    pub secret: String,
}

/// Public summary returned to the UI (omits the secret).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultEntryMeta {
    pub id: String,
    pub label: String,
    pub kind: EntryKind,
    #[serde(default)]
    pub username: Option<String>,
}

impl From<&VaultEntry> for VaultEntryMeta {
    fn from(e: &VaultEntry) -> Self {
        Self {
            id: e.id.clone(),
            label: e.label.clone(),
            kind: e.kind.clone(),
            username: e.username.clone(),
        }
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
pub trait VaultLookup: Send + Sync {
    async fn is_unlocked(&self) -> bool;
    async fn get_entry(&self, id: &str) -> Result<VaultEntry, VaultError>;
}
