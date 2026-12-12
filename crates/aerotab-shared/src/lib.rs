//! Pure-Rust shared core for AeroTab Desktop (`src-tauri`) and Android (`apps/mobile`).
//!
//! Contains domain models, SSH/SFTP/tunnels, and encrypted sync (v2/v3 over
//! WebDAV, S3, and Google Drive) with zero desktop GUI, local PTY, keyring,
//! sled, or git2 dependencies.

pub mod network_resources;
pub mod notes;
pub mod profile;
pub mod profile_inheritance;
pub mod proxy_transport;
pub mod ssh;
pub mod sync;
pub mod vault;
