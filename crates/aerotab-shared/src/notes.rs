//! Pure-Rust sync entity models for Notes conflict preservation.

use serde::{Deserialize, Serialize};

/// Stable, per-entity plaintext inside the encrypted sync envelope.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum SyncEntity {
    Note(Note),
    Folder(Folder),
}

impl SyncEntity {
    pub fn id(&self) -> &str {
        match self {
            Self::Note(n) => &n.id,
            Self::Folder(f) => &f.id,
        }
    }

    pub fn record_id(&self) -> crate::sync::RecordId {
        entity_record_id(self.id())
    }

    pub fn canonical(&self) -> Result<Vec<u8>, String> {
        let mut entity = self.clone();
        match &mut entity {
            Self::Note(n) => {
                n.version = 0;
                n.updated_at = 0;
            }
            Self::Folder(f) => {
                f.version = 0;
                f.updated_at = 0;
            }
        }
        serde_json::to_vec(&entity).map_err(|e| e.to_string())
    }
}

pub fn entity_record_id(id: &str) -> crate::sync::RecordId {
    crate::sync::RecordId(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("aerotab:notes:{id}").as_bytes(),
    ))
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub markdown: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub profile_ids: Vec<String>,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    /// Original edge cut during deterministic sync graph recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_parent_id: Option<String>,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub updated_at: u64,
}
