//! Small, bounded persistent TUI state (selection queues, task history):
//! atomic replacement, an advisory lock against concurrent launcher
//! processes, and invalid files kept aside instead of destroyed.
use super::i18n::t;
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tui_mc_core::{Error, Result, storage};

/// Largest state file read back (selection queues and history stay small).
pub const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;

/// `<data>/tui/<name>`.
pub fn state_path(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join("tui").join(name)
}

/// The advisory lock for `path`, retried briefly (another launcher process
/// saving the same file holds it for milliseconds).
pub fn lock(path: &Path) -> Result<storage::FileLock> {
    let lock = path.with_extension("lock");
    if let Some(dir) = lock.parent() {
        storage::ensure_directory(dir)?;
    }
    let mut last = None;
    for _ in 0..20 {
        match storage::FileLock::acquire(&lock) {
            Ok(l) => return Ok(l),
            Err(e @ Error::Busy { .. }) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or(Error::Busy { path: lock }))
}

/// Read a state file: `None` when absent. Links and oversized files are
/// refused (an error the caller reports).
pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let file = match storage::open_regular(path, false) {
        Ok(f) => f,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io("read state", path, e))?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(Error::Document {
            path: path.into(),
            reason: "state file exceeds 4 MiB",
        });
    }
    Ok(Some(bytes))
}

/// Replace `path` atomically (temporary file, fsync, rename).
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::Invalid(t("state.needs_directory").into()))?;
    storage::ensure_directory(dir)?;
    let mut t = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| Error::io("create temporary file", dir, e))?;
    t.write_all(bytes)
        .map_err(|e| Error::io("write state", path, e))?;
    t.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync state", path, e))?;
    t.persist(path)
        .map_err(|e| Error::io("publish state", path, e.error))?;
    Ok(())
}

/// Keep an unreadable file aside under a unique name (never overwrites an
/// earlier copy); returns where it went.
pub fn keep_aside(path: &Path) -> Result<PathBuf> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::Invalid(t("state.needs_directory").into()))?;
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    for n in 0..100u32 {
        let aside = dir.join(format!("{stem}.invalid-{}-{n}", crate::tui::now_secs()));
        if !aside.exists() {
            std::fs::rename(path, &aside)
                .map_err(|e| Error::io("keep invalid state aside", &aside, e))?;
            return Ok(aside);
        }
    }
    Err(Error::Invalid(t("state.too_many_copies").into()))
}
