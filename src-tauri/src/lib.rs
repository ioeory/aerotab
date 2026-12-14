//! AeroTab core library.
//!
//! Module map (see `docs/architecture.md`):
//!
//! - [`core`]    — session/tab/pane lifecycle, event bus.
//! - [`ipc`]     — JSON-RPC protocol layer and error codes.
//! - [`ssh`]     — russh-based SSH client.
//! - [`terminal`] — PTY I/O bridge.
//! - [`serial`]  — serial port channel.
//! - [`sync`]    — config/session sync (WebDAV + Git, self-hosted only).
//! - [`plugins`] — legacy v1 plugin RPC bridge.

pub mod ai;
pub mod commands;
pub mod core;
pub mod desktop_session;
pub mod error;
pub mod import;
pub mod ipc;
pub mod local_fs_ops;
pub mod mcp;
pub mod mcp_client;
pub mod migrate;
pub mod native_terminal;
pub mod network_resources;
pub mod notes;
pub mod plugins;
pub mod profile;
pub mod profile_health;
pub mod profile_inheritance;
pub mod proxy_transport;
pub mod remote;
pub mod remote_session;
pub mod remote_transfer;
pub mod scripts;
pub mod secret;
pub mod serial;
pub mod settings;
pub mod shell_detect;
mod sled_snapshot;
pub mod ssh;
pub mod ssh_config;
pub mod sync;
pub mod terminal;
pub mod text_encoding;
pub mod vault;
pub mod web;

pub use error::{CoreError, Result};

/// Library-level version, surfaced via IPC for compatibility checks.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
