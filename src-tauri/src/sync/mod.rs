//! Config & session sync (desktop layer wrapping `aerotab-shared`).

pub mod backends;
pub mod bridge;
pub mod history;
pub mod oauth;
pub mod persistence;

pub use aerotab_shared::sync::{
    blob, crypto, engine, oplog, version_vector, BlobMeta, BlobStore, Clock, CompactConfig,
    ConflictPolicy, ConflictResolution, ConflictStore, Group, LocalRecord, MemBlobStore,
    OplogDriver, OplogStateStore, OplogStats, PendingConflict, Record, RecordId, SyncBackend,
    SyncEngine, SyncError, SyncStats, SystemClock, VersionVector, VvOrdering,
};
pub use persistence::{OplogDriverSettingsExt, SledStore, SyncStore};

pub async fn init() -> crate::Result<()> {
    aerotab_shared::sync::init()
        .await
        .map_err(|e| crate::CoreError::Sync(e.to_string()))
}
