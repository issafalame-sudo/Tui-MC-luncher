//! Bounded metadata reads and durable, atomic, no-clobber initial publication.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

use crate::{Error, Result};

pub const MAX_DOCUMENT_BYTES: u64 = 64 * 1024;

pub fn read_document(path: &Path) -> Result<Option<String>> {
    let file = match open_regular(path, false) {
        Ok(file) => file,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io("read", path, e))?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(Error::Document {
            path: path.into(),
            reason: "document exceeds 64 KiB limit",
        });
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Error::Document {
            path: path.into(),
            reason: "document is not UTF-8",
        })
}

pub fn create_document(path: &Path, contents: &str) -> Result<()> {
    if contents.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(Error::Invalid("document exceeds 64 KiB limit".into()));
    }
    let parent = path
        .parent()
        .ok_or_else(|| Error::Invalid("document needs a parent directory".into()))?;
    ensure_directory(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| Error::io("create temporary file", parent, e))?;
    temp.write_all(contents.as_bytes())
        .map_err(|e| Error::io("write temporary file", path, e))?;
    temp.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync temporary file", path, e))?;
    temp.persist_noclobber(path)
        .map_err(|e| Error::io("publish without replacing existing file", path, e.error))?;
    sync_directory(parent)?;
    Ok(())
}

/// Open first, then validate the opened object. On Unix O_NOFOLLOW removes the
/// old check/open race; O_NONBLOCK prevents a substituted FIFO from hanging.
pub fn open_regular(path: &Path, lock: bool) -> Result<File> {
    #[cfg(unix)]
    let file: File = {
        use rustix::fs::{Mode, OFlags};
        let access = if lock {
            OFlags::RDWR | OFlags::CREATE
        } else {
            OFlags::RDONLY
        };
        rustix::fs::open(
            path,
            access | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|e| Error::io("open regular file", path, e.into()))?
        .into()
    };
    #[cfg(not(unix))]
    let file = {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(lock).create(lock);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_OPEN_REPARSE_POINT: inspect the entry, not its target.
            options.custom_flags(0x0020_0000);
        }
        options
            .open(path)
            .map_err(|e| Error::io("open regular file", path, e))?
    };
    let metadata = file
        .metadata()
        .map_err(|e| Error::io("inspect open file", path, e))?;
    if !metadata.file_type().is_file() {
        return Err(Error::Invalid(format!(
            "expected a regular file, not a symlink, pipe or directory: {}",
            path.display()
        )));
    }
    Ok(file)
}

/// Create private directories one level at a time and sync each new parent.
/// Existing symlink components are refused. Same-user hostile directory swaps
/// are not a sandbox boundary; all stores must remain user-controlled.
pub fn ensure_directory(path: &Path) -> Result<()> {
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|e| Error::io("resolve directory", path, e))?
            .join(path)
    };
    let mut current = std::path::PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_dir() => continue,
            Ok(_) => {
                return Err(Error::Invalid(format!(
                    "directory component is a symlink or non-directory: {}",
                    current.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("inspect directory", &current, e)),
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&current) {
            Ok(()) => {
                if let Some(parent) = current.parent() {
                    sync_directory(parent)?;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&current)
                    .map_err(|e| Error::io("inspect raced directory", &current, e))?;
                if !meta.file_type().is_dir() {
                    return Err(Error::Invalid(
                        "concurrent directory replacement refused".into(),
                    ));
                }
            }
            Err(e) => return Err(Error::io("create private directory", &current, e)),
        }
    }
    Ok(())
}

/// Owned OS lock; process termination releases it automatically. Never unlink
/// the lock file: doing so would allow different processes to lock two inodes.
#[derive(Debug)]
pub struct FileLock {
    _file: File,
    released: bool,
}

impl Drop for FileLock {
    /// Locks dropped without `finish` (early returns, `?`, guards held for a
    /// scope) must still unlock explicitly: a process forked concurrently by
    /// another thread may hold a duplicate of this open-file description until
    /// its exec closes it, which would otherwise keep the lock briefly held.
    fn drop(&mut self) {
        if !self.released {
            let _best_effort = self._file.unlock();
        }
    }
}

impl FileLock {
    pub fn shared(path: &Path) -> Result<Self> {
        let file = open_regular(path, true)?;
        match file.try_lock_shared() {
            Ok(()) => Ok(Self {
                _file: file,
                released: false,
            }),
            Err(std::fs::TryLockError::WouldBlock) => Err(Error::Busy { path: path.into() }),
            Err(std::fs::TryLockError::Error(e)) => Err(Error::io("share lock", path, e)),
        }
    }
    pub fn acquire(path: &Path) -> Result<Self> {
        let file = open_regular(path, true)?;
        match file.try_lock() {
            Ok(()) => Ok(Self {
                _file: file,
                released: false,
            }),
            Err(std::fs::TryLockError::WouldBlock) => Err(Error::Busy { path: path.into() }),
            Err(std::fs::TryLockError::Error(e)) => Err(Error::io("lock", path, e)),
        }
    }

    pub fn finish<T>(mut self, result: Result<T>) -> Result<T> {
        // Explicit unlock matters: a concurrent fork may briefly inherit this
        // open-file description before exec closes its CLOEXEC descriptor.
        self.released = true;
        let unlock = self
            ._file
            .unlock()
            .map_err(|e| Error::io("release file lock", "lock", e));
        match (result, unlock) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(operation), Err(cleanup)) => Err(Error::Cleanup {
                operation: operation.to_string(),
                cleanup: cleanup.to_string(),
            }),
        }
    }
}

pub fn publish_directory(stage: &Path, destination: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        stage,
        rustix::fs::CWD,
        destination,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(|e| {
        Error::io(
            "atomically publish directory without replacement",
            destination,
            e.into(),
        )
    })?;
    #[cfg(not(target_os = "linux"))]
    {
        // Cooperating writers hold the store lock. Other platforms remain
        // experimental pending real runtime/race tests; never overwrite a known path.
        match fs::symlink_metadata(destination) {
            Ok(_) => return Err(Error::Invalid("destination already exists".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("inspect destination", destination, e)),
        }
        fs::rename(stage, destination)
            .map_err(|e| Error::io("publish directory", destination, e))?;
    }
    Ok(())
}

/// Unix directory sync makes publication durable; no portable Windows equivalent in std.
pub fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| Error::io("sync directory", path, e))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Create a new file `dir/<stem>-<unix ms>[_n]<ext>` that did not exist
/// (never overwrites; a same-millisecond collision gets a counter).
pub fn create_unique(dir: &Path, stem: &str, ext: &str) -> Result<(std::path::PathBuf, File)> {
    ensure_directory(dir)?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Unsupported("system clock before Unix epoch"))?
        .as_millis();
    for n in 0..1000u32 {
        let name = if n == 0 {
            format!("{stem}-{ms}{ext}")
        } else {
            format!("{stem}-{ms}_{n}{ext}")
        };
        let path = dir.join(name);
        match File::create_new(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::io("create file", &path, e)),
        }
    }
    Err(Error::Unsupported("could not find a free backup name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_never_overwrites() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let path = dir.path().join("config.toml");
        create_document(&path, "original")?;
        assert!(create_document(&path, "replacement").is_err());
        assert_eq!(read_document(&path)?.as_deref(), Some("original"));
        Ok(())
    }

    #[test]
    fn oversized_and_non_utf8_files_are_rejected() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let path = dir.path().join("bad");
        fs::write(&path, vec![b'a'; MAX_DOCUMENT_BYTES as usize + 1])
            .map_err(|e| Error::io("write test", &path, e))?;
        assert!(read_document(&path).is_err());
        fs::write(&path, [0xff]).map_err(|e| Error::io("write test", &path, e))?;
        assert!(read_document(&path).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn regular_file_open_refuses_fifos_and_symlinks()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let fifo = root.path().join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )?;
        assert!(read_document(&fifo).is_err());
        let target = root.path().join("target");
        fs::write(&target, "private")?;
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&target, &link)?;
        assert!(read_document(&link).is_err());
        let dirlink = root.path().join("directory-link");
        std::os::unix::fs::symlink(root.path(), &dirlink)?;
        assert!(ensure_directory(&dirlink.join("child")).is_err());
        assert!(!root.path().join("child").exists());
        Ok(())
    }

    #[test]
    fn explicit_unlock_releases_a_duplicated_description()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("lock");
        let lock = FileLock::acquire(&path)?;
        let duplicate = lock._file.try_clone()?;
        lock.finish(Ok(()))?;
        FileLock::acquire(&path)?.finish(Ok(()))?;
        drop(duplicate);
        Ok(())
    }
}
