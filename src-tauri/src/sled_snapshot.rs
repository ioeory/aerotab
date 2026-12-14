//! Copy a sled database directory/file into a per-process temp path so a
//! second AeroTab instance can read profiles/settings while the primary holds the lock.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const SLED_CACHE_BYTES: u64 = 512 * 1024;
const SLED_FLUSH_EVERY_MS: u64 = 2000;

/// Open a sled database tuned for small desktop config/metadata stores (512 KiB cache, LowSpace)
/// instead of sled's 1 GiB HighThroughput default.
pub fn open_lean(path: impl AsRef<Path>) -> sled::Result<sled::Db> {
    sled::Config::new()
        .path(path)
        .cache_capacity(SLED_CACHE_BYTES)
        .flush_every_ms(Some(SLED_FLUSH_EVERY_MS))
        .mode(sled::Mode::LowSpace)
        .open()
}

fn copy_entry(src: &Path, dest: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.is_dir() {
        fs::create_dir_all(dest)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_entry(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dest)?;
        Ok(())
    }
}

/// Deep-copy `src` sled data to a fresh temp directory for read-only secondary instances.
pub fn temp_snapshot(src: &Path, label: &str) -> io::Result<PathBuf> {
    let dest = std::env::temp_dir().join(format!(
        "aerotab-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    if dest.exists() {
        let _ = fs::remove_dir_all(&dest);
    }
    if src.exists() {
        copy_entry(src, &dest)?;
    } else {
        fs::create_dir_all(&dest)?;
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::open_lean;

    #[test]
    fn open_lean_persists_entries() {
        let dir = std::env::temp_dir().join(format!("aerotab-lean-{}", uuid::Uuid::new_v4()));
        {
            let db = open_lean(&dir).expect("open lean");
            db.insert("k", "v").expect("insert");
            db.flush().expect("flush");
        }
        {
            let db = open_lean(&dir).expect("reopen lean");
            assert_eq!(db.get("k").expect("get").as_deref(), Some(b"v".as_slice()));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
