//! World management for one instance (`<game>/saves/<folder>`).
//!
//! Safety model:
//! - Every operation runs under the instance operation lock and is refused
//!   while the game holds the instance's process lock (a world in use is
//!   never copied, modified or removed).
//! - Nothing is overwritten: new folders are staged and published with an
//!   atomic no-replace rename; archives are created with `create_new`.
//! - Destructive operations (delete) make a ZIP backup first.
//! - Archives being imported are untrusted: the shared archive policy
//!   (safe names, no links, bounded sizes and expansion ratio) applies, and
//!   symbolic links in source folders are refused, never followed.
//! - `level.dat` is parsed with the bounded NBT reader; edits keep every
//!   unknown field.
use crate::{
    Error, Result, archives, console, downloads::Cancellation, instances::InstanceStore, nbt,
    storage,
};
use serde::Serialize;
pub mod policy;
pub mod transfer;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Limits for world archives (worlds are large but compress modestly).
pub const WORLD_LIMITS: archives::ArchiveLimits = archives::ArchiveLimits {
    max_entries: 200_000,
    max_entry_bytes: 4 * 1024 * 1024 * 1024,
    max_total_bytes: 64 * 1024 * 1024 * 1024,
    max_ratio: 1000,
};
const MAX_WALK: usize = 1_000_000;
const BACKUPS: &str = "world-backups";

#[derive(Debug, Clone, Serialize)]
pub struct WorldInfo {
    /// Folder name under `saves/` (the identifier used by commands).
    pub folder: String,
    /// Display name from level.dat (`LevelName`), sanitized.
    pub name: Option<String>,
    pub game_mode: Option<String>,
    pub hardcore: Option<bool>,
    /// `Version.Name` (written by 1.9+).
    pub version: Option<String>,
    pub last_played_unix_ms: Option<i64>,
    pub size_bytes: u64,
    /// Why metadata is missing (unreadable or corrupt level.dat).
    pub metadata_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Backup {
    pub world: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub created_unix_s: u64,
}

fn saves(store: &InstanceStore, id: &str) -> Result<PathBuf> {
    store.get(id)?;
    Ok(store.root().join(id).join("minecraft/saves"))
}
pub(crate) fn backups_dir(store: &InstanceStore, id: &str) -> PathBuf {
    store.root().join(id).join(BACKUPS)
}
/// A world folder name: one plain component, no hidden/launcher names.
pub fn valid_folder(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && !name.chars().any(|c| {
            matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
        })
        && !name.ends_with(' ')
        && !name.ends_with('.');
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!(
            "{name:?} is not a valid world folder name"
        )))
    }
}
/// Whether Minecraft (from any launcher) holds the world's `session.lock`.
///
/// Minecraft locks `<world>/session.lock` with `FileChannel.tryLock` while
/// the world is open: a POSIX `fcntl` record lock on Linux/macOS and
/// `LockFileEx` on Windows. Probing the same kind of lock detects worlds in
/// use by other launchers too. The file is opened without following links,
/// never truncated or written; a successful probe is released at once.
/// Very old versions wrote a timestamp instead of locking; they are not
/// detected this way (the launcher's own process lock still applies).
pub fn session_locked(dir: &Path) -> Result<bool> {
    let path = dir.join("session.lock");
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    // A read-only session.lock (copied from read-only media) cannot take a
    // write lock: probe with a shared (read) lock instead, which still
    // conflicts with Minecraft's exclusive lock.
    let (file, shared) = match options.open(&path) {
        Ok(f) => (f, false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let mut ro = fs::OpenOptions::new();
            ro.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                ro.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
            }
            match ro.open(&path) {
                Ok(f) => (f, true),
                Err(e) => return Err(Error::io("inspect session.lock", &path, e)),
            }
        }
        Err(e) => return Err(Error::io("inspect session.lock", &path, e)),
    };
    #[cfg(unix)]
    {
        let op = if shared {
            rustix::fs::FlockOperation::NonBlockingLockShared
        } else {
            rustix::fs::FlockOperation::NonBlockingLockExclusive
        };
        match rustix::fs::fcntl_lock(&file, op) {
            Ok(()) => {
                let _ =
                    rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingUnlock);
                Ok(false)
            }
            Err(rustix::io::Errno::AGAIN | rustix::io::Errno::ACCESS) => Ok(true),
            Err(e) => Err(Error::io("probe session.lock", &path, e.into())),
        }
    }
    #[cfg(not(unix))]
    {
        let probe = if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match probe {
            Ok(()) => {
                let _ = file.unlock();
                Ok(false)
            }
            Err(std::fs::TryLockError::WouldBlock) => Ok(true),
            Err(std::fs::TryLockError::Error(e)) => Err(Error::io("probe session.lock", &path, e)),
        }
    }
}
/// A world directory that is not open in Minecraft (any launcher).
pub(crate) fn free_world_dir(store: &InstanceStore, id: &str, folder: &str) -> Result<PathBuf> {
    let dir = world_dir(store, id, folder)?;
    if session_locked(&dir)? {
        return Err(Error::Invalid(format!(
            "{folder:?} is open in Minecraft (its session.lock is held, possibly by another launcher); close the world first"
        )));
    }
    Ok(dir)
}
fn world_dir(store: &InstanceStore, id: &str, folder: &str) -> Result<PathBuf> {
    valid_folder(folder)?;
    let dir = saves(store, id)?.join(folder);
    let meta = fs::symlink_metadata(&dir)
        .map_err(|_| Error::Invalid(format!("world {folder:?} not found in {id}")))?;
    if !meta.is_dir() {
        return Err(Error::Invalid(format!(
            "{folder:?} is not a world folder (links are refused)"
        )));
    }
    if !dir.join("level.dat").is_file() {
        return Err(Error::Invalid(format!(
            "{folder:?} has no level.dat; not a world"
        )));
    }
    Ok(dir)
}

/// Run `f` under the instance operation lock, refusing while the game runs.
pub(crate) fn locked<T>(
    store: &InstanceStore,
    id: &str,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    store.get(id)?;
    let root = store.root().join(id);
    let op = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = (|| {
        let process =
            storage::FileLock::acquire(&root.join(".prism-process.lock")).map_err(|_| {
                Error::Invalid(format!(
                    "{id} is running: worlds are never changed while the game may have them open"
                ))
            })?;
        let r = f();
        process.finish(r)
    })();
    op.finish(result)
}

pub(crate) fn read_level(dir: &Path) -> Result<nbt::Root> {
    let path = dir.join("level.dat");
    let mut file = storage::open_regular(&path, false)?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(nbt::MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io("read level.dat", &path, e))?;
    nbt::read(&bytes)
}

pub(crate) fn info(folder: &str, dir: &Path, cancel: &Cancellation) -> Result<WorldInfo> {
    let mut w = WorldInfo {
        folder: folder.to_owned(),
        name: None,
        game_mode: None,
        hardcore: None,
        version: None,
        last_played_unix_ms: None,
        size_bytes: tree_size(dir, cancel)?,
        metadata_error: None,
    };
    match read_level(dir) {
        Ok(root) => {
            if let Some(d) = root.value.compound("Data") {
                w.name = d.string("LevelName").map(crate::shader_settings::sanitize);
                w.game_mode = d.int("GameType").map(|g| {
                    match g {
                        0 => "survival",
                        1 => "creative",
                        2 => "adventure",
                        3 => "spectator",
                        _ => "unknown",
                    }
                    .to_owned()
                });
                w.hardcore = d.int("hardcore").map(|h| h != 0);
                w.version = d
                    .compound("Version")
                    .and_then(|v| v.string("Name"))
                    .map(crate::shader_settings::sanitize);
                w.last_played_unix_ms = d.int("LastPlayed");
            } else {
                w.metadata_error = Some("level.dat has no Data compound".into());
            }
        }
        Err(e) => w.metadata_error = Some(e.to_string()),
    }
    Ok(w)
}

/// Bounded size walk; links are not followed (counted as 0).
fn tree_size(dir: &Path, cancel: &Cancellation) -> Result<u64> {
    let mut total = 0u64;
    let mut stack = vec![dir.to_owned()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        cancel.check()?;
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            seen += 1;
            if seen > MAX_WALK {
                return Ok(total);
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                total += e.metadata().map_or(0, |m| m.len());
            }
        }
    }
    Ok(total)
}

/// All worlds of an instance (folders with a level.dat), newest first.
pub fn list(store: &InstanceStore, id: &str, cancel: &Cancellation) -> Result<Vec<WorldInfo>> {
    let dir = saves(store, id)?;
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io("list worlds", &dir, e)),
    };
    let mut out = Vec::new();
    for e in entries.take(10_000) {
        cancel.check()?;
        let e = e.map_err(|e| Error::io("read worlds", &dir, e))?;
        let name = e.file_name().to_string_lossy().into_owned();
        if valid_folder(&name).is_err()
            || !e.file_type().is_ok_and(|t| t.is_dir())
            || !e.path().join("level.dat").is_file()
        {
            continue;
        }
        out.push(info(&name, &e.path(), cancel)?);
    }
    out.sort_by(|a, b| {
        b.last_played_unix_ms
            .cmp(&a.last_played_unix_ms)
            .then(a.folder.cmp(&b.folder))
    });
    Ok(out)
}

pub fn get(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    cancel: &Cancellation,
) -> Result<WorldInfo> {
    let dir = world_dir(store, id, folder)?;
    info(folder, &dir, cancel)
}

/// Copy a world folder through a stage, published without replacement.
pub(crate) fn publish_copy(
    saves: &Path,
    from: &Path,
    folder: &str,
    cancel: &Cancellation,
) -> Result<()> {
    valid_folder(folder)?;
    let dest = saves.join(folder);
    if fs::symlink_metadata(&dest).is_ok() {
        return Err(Error::Invalid(format!(
            "{folder:?} already exists; nothing was overwritten"
        )));
    }
    let stage = saves.join(format!(".prism-stage-{folder}"));
    if fs::symlink_metadata(&stage).is_ok() {
        crate::files::remove_owned_tree(&stage)?;
    }
    let result = (|| {
        crate::instances::copy_tree(from, &stage, false, cancel)?;
        let _ = fs::remove_file(stage.join("session.lock"));
        storage::publish_directory(&stage, &dest)?;
        storage::sync_directory(saves)
    })();
    if result.is_err() && fs::symlink_metadata(&stage).is_ok() {
        let _ = crate::files::remove_owned_tree(&stage);
    }
    result
}

pub fn duplicate(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    new_folder: &str,
    cancel: &Cancellation,
) -> Result<WorldInfo> {
    locked(store, id, || {
        let from = free_world_dir(store, id, folder)?;
        let saves = saves(store, id)?;
        publish_copy(&saves, &from, new_folder, cancel)?;
        info(new_folder, &saves.join(new_folder), cancel)
    })
}

/// Rename the folder (no replacement) and optionally the display name.
pub fn rename(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    new_folder: Option<&str>,
    display: Option<&str>,
) -> Result<WorldInfo> {
    locked(store, id, || {
        let mut dir = free_world_dir(store, id, folder)?;
        let mut current = folder.to_owned();
        if let Some(n) = new_folder.filter(|n| *n != folder) {
            valid_folder(n)?;
            let saves = saves(store, id)?;
            storage::publish_directory(&dir, &saves.join(n))?;
            storage::sync_directory(&saves)?;
            dir = saves.join(n);
            current = n.to_owned();
        }
        if let Some(name) = display {
            if name.trim().is_empty()
                || name.chars().count() > 128
                || name.chars().any(char::is_control)
            {
                return Err(Error::Invalid(
                    "the display name must be 1–128 printable characters".into(),
                ));
            }
            let old = {
                // Bounded and without following links (like read_level).
                let mut f = storage::open_regular(&dir.join("level.dat"), false)?;
                let mut b = Vec::new();
                (&mut f)
                    .take(nbt::MAX_BYTES + 1)
                    .read_to_end(&mut b)
                    .map_err(|e| Error::io("read level.dat", &dir, e))?;
                b
            };
            let mut root = read_level(&dir)?;
            let Some(nbt::Tag::Compound(data)) = root.value.get_mut("Data") else {
                return Err(Error::Invalid(
                    "level.dat has no Data compound; not changed".into(),
                ));
            };
            data.insert("LevelName", nbt::Tag::String(name.to_owned()));
            let bytes = nbt::write(&root)?;
            // Keep the previous level.dat as a launcher backup first.
            let (p, mut f) = storage::create_unique(
                &backups_dir(store, id),
                &format!("{current}-level.dat"),
                "",
            )?;
            f.write_all(&old)
                .map_err(|e| Error::io("back up level.dat", &p, e))?;
            f.sync_all()
                .map_err(|e| Error::io("back up level.dat", &p, e))?;
            replace_file(&dir.join("level.dat"), &bytes)?;
        }
        info(&current, &dir, &Cancellation::default())
    })
}

fn replace_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or(Error::Unsupported("path without parent"))?;
    let mut t = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| Error::io("create temporary file", path, e))?;
    t.write_all(bytes)
        .map_err(|e| Error::io("write temporary file", path, e))?;
    t.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync temporary file", path, e))?;
    t.persist(path)
        .map_err(|e| Error::io("replace file", path, e.error))?;
    storage::sync_directory(parent)
}

/// Write a world as a ZIP (top-level folder = world folder). Links and
/// special files are refused; `session.lock` is skipped.
fn zip_world(dir: &Path, folder: &str, dest: &Path, cancel: &Cancellation) -> Result<u64> {
    // An archive inside the world it archives would include itself. The
    // destination's nearest existing ancestor is checked, so a folder that
    // does not exist yet (and would be created inside the world) is caught
    // before anything is created.
    let world = dir
        .canonicalize()
        .map_err(|e| Error::io("resolve world", dir, e))?;
    let mut probe = dest.parent();
    while let Some(p) = probe {
        if let Ok(c) = p.canonicalize() {
            if c.starts_with(&world) {
                return Err(Error::Invalid(
                    "the archive cannot be written inside the world it archives".into(),
                ));
            }
            break;
        }
        probe = p.parent();
    }
    let parent = dest
        .parent()
        .ok_or(Error::Unsupported("archive path without parent"))?;
    storage::ensure_directory(parent)?;
    if fs::symlink_metadata(dest).is_ok() {
        return Err(Error::Invalid(format!(
            "{} already exists; nothing was overwritten",
            dest.display()
        )));
    }
    let tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| Error::io("create archive", dest, e))?;
    let mut zip = zip::ZipWriter::new(tmp);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let mut stack = vec![(dir.to_owned(), folder.to_owned())];
    let mut count = 0usize;
    while let Some((d, rel)) = stack.pop() {
        zip.add_directory(format!("{rel}/"), options)
            .map_err(|_| Error::Unsupported("archive write failed"))?;
        let mut entries: Vec<_> = fs::read_dir(&d)
            .map_err(|e| Error::io("read world", &d, e))?
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| Error::io("read world", &d, e))?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            cancel.check()?;
            count += 1;
            if count > WORLD_LIMITS.max_entries {
                return Err(Error::Unsupported("world has too many files to archive"));
            }
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| Error::Invalid(format!("non-UTF-8 file name in {}", d.display())))?;
            let t = e
                .file_type()
                .map_err(|err| Error::io("inspect", e.path(), err))?;
            let path = format!("{rel}/{name}");
            if t.is_dir() {
                stack.push((e.path(), path));
            } else if t.is_file() {
                if name == "session.lock" && rel == folder {
                    continue;
                }
                zip.start_file(path, options)
                    .map_err(|_| Error::Unsupported("archive write failed"))?;
                let mut input = storage::open_regular(&e.path(), false)?;
                std::io::copy(&mut input, &mut zip)
                    .map_err(|err| Error::io("archive file", e.path(), err))?;
            } else {
                return Err(Error::Invalid(format!(
                    "{} is a link or special file; archive refused",
                    e.path().display()
                )));
            }
        }
    }
    let tmp = zip
        .finish()
        .map_err(|_| Error::Unsupported("archive finalize failed"))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync archive", dest, e))?;
    tmp.persist_noclobber(dest)
        .map_err(|e| Error::io("publish archive", dest, e.error))?;
    storage::sync_directory(parent)?;
    Ok(fs::metadata(dest).map_or(0, |m| m.len()))
}

/// Manual backup into `<instance>/world-backups/`.
pub fn backup(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    cancel: &Cancellation,
) -> Result<Backup> {
    locked(store, id, || backup_unlocked(store, id, folder, cancel))
}
fn backup_unlocked(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    cancel: &Cancellation,
) -> Result<Backup> {
    backup_into(store, id, folder, &backups_dir(store, id), cancel)
}
/// Archive a world into `target` (manual or automatic backup folder).
pub(crate) fn backup_into(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    target: &Path,
    cancel: &Cancellation,
) -> Result<Backup> {
    let dir = free_world_dir(store, id, folder)?;
    let created = console::now_ms()? / 1000;
    // Reserve a unique name, then write the archive over the reservation's
    // temporary sibling (zip_world never replaces an existing file).
    let (reserved, _) = storage::create_unique(target, folder, ".zip")?;
    fs::remove_file(&reserved).map_err(|e| Error::io("prepare backup", &reserved, e))?;
    let path = reserved;
    let size_bytes = zip_world(&dir, folder, &path, cancel)?;
    Ok(Backup {
        world: folder.to_owned(),
        path,
        size_bytes,
        created_unix_s: created,
    })
}

pub fn backups(store: &InstanceStore, id: &str, folder: Option<&str>) -> Result<Vec<Backup>> {
    store.get(id)?;
    backups_in(&backups_dir(store, id), folder)
}
/// Backups in one folder, newest first.
pub(crate) fn backups_in(dir: &Path, folder: Option<&str>) -> Result<Vec<Backup>> {
    let dir = dir.to_owned();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for e in entries.flatten().take(10_000) {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".zip") else {
            continue;
        };
        let Some((world, ts)) = stem.rsplit_once('-') else {
            continue;
        };
        let mut parts = ts.splitn(2, '_');
        let Ok(ms) = parts.next().unwrap_or("").parse::<u64>() else {
            continue;
        };
        let n: u32 = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
        if folder.is_some_and(|f| f != world) || !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        out.push((
            (ms, n),
            Backup {
                world: world.to_owned(),
                path: e.path(),
                size_bytes: e.metadata().map_or(0, |m| m.len()),
                created_unix_s: ms / 1000,
            },
        ));
    }
    // Newest first by (time, same-millisecond counter): numeric, not by
    // path text (where "_10" would sort before "_2").
    out.sort_by_key(|b| std::cmp::Reverse(b.0));
    Ok(out.into_iter().map(|(_, b)| b).collect())
}

/// Export to a chosen archive path (never overwritten).
pub fn export(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    dest: &Path,
    cancel: &Cancellation,
) -> Result<u64> {
    locked(store, id, || {
        let dir = free_world_dir(store, id, folder)?;
        zip_world(&dir, folder, dest, cancel)
    })
}

/// Extract an untrusted world archive into `saves/<folder>` (new only).
/// Accepted layouts: `level.dat` at the root, or one top-level folder
/// containing it.
fn extract_world(
    saves: &Path,
    archive_path: &Path,
    folder: &str,
    cancel: &Cancellation,
) -> Result<()> {
    valid_folder(folder)?;
    if fs::symlink_metadata(saves.join(folder)).is_ok() {
        return Err(Error::Invalid(format!(
            "{folder:?} already exists; nothing was overwritten"
        )));
    }
    let file = storage::open_regular(archive_path, false)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|_| Error::Invalid("not a readable ZIP archive".into()))?;
    let names = archives::validate_archive(&mut zip, WORLD_LIMITS, cancel)?;
    let prefix = if names.iter().any(|n| n == "level.dat") {
        String::new()
    } else {
        let tops: std::collections::BTreeSet<&str> =
            names.iter().filter_map(|n| n.split('/').next()).collect();
        match tops.into_iter().collect::<Vec<_>>().as_slice() {
            [one] if names.iter().any(|n| *n == format!("{one}/level.dat")) => format!("{one}/"),
            _ => {
                return Err(Error::Invalid(
                    "the archive has no level.dat at its root or in a single top-level folder"
                        .into(),
                ));
            }
        }
    };
    storage::ensure_directory(saves)?;
    let stage = saves.join(format!(".prism-stage-{folder}"));
    if fs::symlink_metadata(&stage).is_ok() {
        crate::files::remove_owned_tree(&stage)?;
    }
    storage::ensure_directory(&stage)?;
    let result = (|| {
        for n in &names {
            let Some(rel) = n.strip_prefix(&prefix) else {
                continue;
            };
            let rel = rel.trim_end_matches('/');
            if rel.is_empty() || n.ends_with('/') || rel == "session.lock" {
                continue;
            }
            archives::extract_entry(
                &mut zip,
                n,
                &stage.join(rel),
                WORLD_LIMITS.max_entry_bytes,
                cancel,
            )?;
        }
        // The result must be a parseable world.
        read_level(&stage)?;
        storage::publish_directory(&stage, &saves.join(folder))?;
        storage::sync_directory(saves)
    })();
    if result.is_err() && fs::symlink_metadata(&stage).is_ok() {
        let _ = crate::files::remove_owned_tree(&stage);
    }
    result
}

/// Restore a backup as a new world folder (the original is never replaced).
pub fn restore(
    store: &InstanceStore,
    id: &str,
    backup: &Path,
    folder: &str,
    cancel: &Cancellation,
) -> Result<WorldInfo> {
    locked(store, id, || {
        let saves = saves(store, id)?;
        extract_world(&saves, backup, folder, cancel)?;
        info(folder, &saves.join(folder), cancel)
    })
}

/// Import from a world folder or a ZIP archive.
pub fn import(
    store: &InstanceStore,
    id: &str,
    source: &Path,
    folder: &str,
    cancel: &Cancellation,
) -> Result<WorldInfo> {
    locked(store, id, || {
        let saves = saves(store, id)?;
        let meta = fs::symlink_metadata(source)
            .map_err(|e| Error::io("inspect import source", source, e))?;
        if meta.is_dir() {
            if !source.join("level.dat").is_file() {
                return Err(Error::Invalid(
                    "the folder has no level.dat; not a world".into(),
                ));
            }
            read_level(source)?;
            storage::ensure_directory(&saves)?;
            publish_copy(&saves, source, folder, cancel)?;
        } else if meta.is_file() {
            extract_world(&saves, source, folder, cancel)?;
        } else {
            return Err(Error::Invalid(
                "links are not imported; give the real path".into(),
            ));
        }
        info(folder, &saves.join(folder), cancel)
    })
}

/// Delete after an automatic backup (returned so it can be restored).
pub fn delete(
    store: &InstanceStore,
    id: &str,
    folder: &str,
    confirmed: bool,
    cancel: &Cancellation,
) -> Result<Backup> {
    if !confirmed {
        return Err(Error::Invalid(
            "world deletion requires confirmation".into(),
        ));
    }
    locked(store, id, || {
        let dir = free_world_dir(store, id, folder)?;
        let b = backup_unlocked(store, id, folder, cancel)?;
        // Detach atomically first, then remove (never half-deleted in saves).
        let saves = saves(store, id)?;
        let trash = saves.join(format!(".prism-delete-{folder}"));
        if fs::symlink_metadata(&trash).is_ok() {
            crate::files::remove_owned_tree(&trash)?;
        }
        storage::publish_directory(&dir, &trash)?;
        crate::files::remove_owned_tree(&trash)?;
        storage::sync_directory(&saves)?;
        Ok(b)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;
    fn level(name: &str) -> Result<Vec<u8>> {
        let mut data = nbt::Compound::default();
        data.insert("LevelName", nbt::Tag::String(name.into()));
        data.insert("GameType", nbt::Tag::Int(0));
        data.insert("hardcore", nbt::Tag::Byte(1));
        data.insert("LastPlayed", nbt::Tag::Long(1_700_000_000_000));
        data.insert(
            "Version",
            nbt::Tag::Compound(nbt::Compound(vec![(
                "Name".into(),
                nbt::Tag::String("1.21.1".into()),
            )])),
        );
        data.insert(
            "CustomModData",
            nbt::Tag::List(8, vec![nbt::Tag::String("keep me".into())]),
        );
        nbt::write(&nbt::Root {
            name: String::new(),
            value: nbt::Compound(vec![("Data".into(), nbt::Tag::Compound(data))]),
            compression: nbt::Compression::Gzip,
        })
    }
    fn setup()
    -> std::result::Result<(tempfile::TempDir, InstanceStore, PathBuf), Box<dyn std::error::Error>>
    {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("a", None, "1.21.1")?)?;
        let w = t.path().join("i/a/minecraft/saves/My World");
        fs::create_dir_all(w.join("region"))?;
        fs::write(w.join("level.dat"), level("Mon Monde 世界")?)?;
        fs::write(w.join("region/r.0.0.mca"), vec![7u8; 10_000])?;
        fs::write(w.join("session.lock"), "☃")?;
        Ok((t, store, w))
    }
    #[test]
    fn list_reads_metadata_and_operations_never_overwrite() -> R {
        let (t, store, w) = setup()?;
        let c = Cancellation::default();
        let l = list(&store, "a", &c)?;
        assert_eq!(l.len(), 1);
        let i = &l[0];
        assert_eq!(
            (
                i.name.as_deref(),
                i.game_mode.as_deref(),
                i.hardcore,
                i.version.as_deref()
            ),
            (
                Some("Mon Monde 世界"),
                Some("survival"),
                Some(true),
                Some("1.21.1")
            )
        );
        assert!(i.size_bytes > 10_000);
        // Duplicate, rename (folder + display name, unknown fields kept).
        duplicate(&store, "a", "My World", "Copy", &c)?;
        assert!(
            duplicate(&store, "a", "My World", "Copy", &c).is_err(),
            "never overwrites"
        );
        assert!(
            !t.path()
                .join("i/a/minecraft/saves/Copy/session.lock")
                .exists()
        );
        let r = rename(&store, "a", "Copy", Some("Renamed"), Some("Nouveau nom"))?;
        assert_eq!(r.name.as_deref(), Some("Nouveau nom"));
        let root = read_level(&t.path().join("i/a/minecraft/saves/Renamed"))?;
        assert!(
            root.value
                .compound("Data")
                .and_then(|d| d.get("CustomModData"))
                .is_some(),
            "unknown fields preserved"
        );
        assert!(
            rename(&store, "a", "Renamed", Some("My World"), None).is_err(),
            "rename never replaces"
        );
        for bad in ["../x", ".hidden", "a/b", "", "con:"] {
            assert!(
                duplicate(&store, "a", "My World", bad, &c).is_err(),
                "{bad}"
            );
        }
        // Backup, export, restore as a new world, import an archive.
        let b = backup(&store, "a", "My World", &c)?;
        assert!(b.path.is_file() && backups(&store, "a", Some("My World"))?.len() == 1);
        let restored = restore(&store, "a", &b.path, "Restored", &c)?;
        assert_eq!(restored.name.as_deref(), Some("Mon Monde 世界"));
        assert_eq!(
            fs::read(
                t.path()
                    .join("i/a/minecraft/saves/Restored/region/r.0.0.mca")
            )?,
            fs::read(w.join("region/r.0.0.mca"))?
        );
        let out = t.path().join("export.zip");
        export(&store, "a", "My World", &out, &c)?;
        assert!(
            export(&store, "a", "My World", &out, &c).is_err(),
            "export never overwrites"
        );
        import(&store, "a", &out, "Imported", &c)?;
        import(&store, "a", &w, "From folder", &c)?;
        // Delete: backup first, then gone.
        assert!(delete(&store, "a", "Imported", false, &c).is_err());
        let d = delete(&store, "a", "Imported", true, &c)?;
        assert!(d.path.is_file() && !t.path().join("i/a/minecraft/saves/Imported").exists());
        Ok(())
    }
    #[test]
    fn running_games_links_and_hostile_archives_are_refused() -> R {
        let (t, store, w) = setup()?;
        let c = Cancellation::default();
        let running = storage::FileLock::acquire(&t.path().join("i/a/.prism-process.lock"))?;
        assert!(
            backup(&store, "a", "My World", &c)
                .err()
                .is_some_and(|e| e.to_string().contains("running"))
        );
        assert!(delete(&store, "a", "My World", true, &c).is_err());
        running.finish(Ok(()))?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", w.join("link"))?;
            assert!(
                duplicate(&store, "a", "My World", "Copy", &c).is_err(),
                "links refused"
            );
            assert!(backup(&store, "a", "My World", &c).is_err());
            assert!(!t.path().join("i/a/minecraft/saves/Copy").exists());
            fs::remove_file(w.join("link"))?;
        }
        // Path traversal inside an archive.
        let evil = t.path().join("evil.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&evil)?);
        z.start_file("level.dat", zip::write::SimpleFileOptions::default())?;
        z.write_all(&level("x")?)?;
        z.start_file("../../escape.txt", zip::write::SimpleFileOptions::default())?;
        z.write_all(b"x")?;
        z.finish()?;
        assert!(import(&store, "a", &evil, "Evil", &c).is_err());
        assert!(
            !t.path().join("i/escape.txt").exists()
                && !t.path().join("i/a/minecraft/saves/Evil").exists()
        );
        // No level.dat; corrupt level.dat.
        let empty = t.path().join("empty.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&empty)?);
        z.start_file("readme.txt", zip::write::SimpleFileOptions::default())?;
        z.finish()?;
        assert!(import(&store, "a", &empty, "Empty", &c).is_err());
        let bad = t.path().join("bad.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&bad)?);
        z.start_file("level.dat", zip::write::SimpleFileOptions::default())?;
        z.write_all(b"\x1f\x8bgarbage")?;
        z.finish()?;
        assert!(import(&store, "a", &bad, "Bad", &c).is_err());
        assert!(
            fs::read_dir(t.path().join("i/a/minecraft/saves"))?
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(".prism")),
            "stages cleaned"
        );
        // Corrupt metadata is reported, not fatal, when listing.
        fs::create_dir_all(t.path().join("i/a/minecraft/saves/Broken"))?;
        fs::write(
            t.path().join("i/a/minecraft/saves/Broken/level.dat"),
            b"nope",
        )?;
        let l = list(&store, "a", &c)?;
        assert!(
            l.iter()
                .any(|w| w.folder == "Broken" && w.metadata_error.is_some())
        );
        Ok(())
    }

    /// A controlled stand-in for Minecraft: another process holds a POSIX
    /// record lock on session.lock (what Java's FileChannel.tryLock does on
    /// Linux) — the world is detected as in use and every change refused.
    #[cfg(unix)]
    #[test]
    fn worlds_locked_by_another_process_are_refused() -> R {
        let (t, store, w) = setup()?;
        let c = Cancellation::default();
        assert!(!session_locked(&w)?, "an unlocked session.lock is free");
        let lock = w.join("session.lock");
        let mut child = std::process::Command::new("python3")
            .args(["-I", "-c", "import fcntl,sys,time\nf=open(sys.argv[1],'r+')\nfcntl.lockf(f,fcntl.LOCK_EX|fcntl.LOCK_NB)\nprint('locked',flush=True)\ntime.sleep(30)", lock.to_str().ok_or("path")?])
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().ok_or("stdout")?),
            &mut line,
        )?;
        assert_eq!(line.trim(), "locked");
        let result = (|| -> R {
            assert!(session_locked(&w)?, "held by another process");
            // A read-only session.lock is probed with a shared lock.
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o400))?;
            let ro = session_locked(&w);
            std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600))?;
            assert!(ro?, "read-only lock file: still detected as held");
            for e in [
                backup(&store, "a", "My World", &c).err(),
                duplicate(&store, "a", "My World", "Copy", &c).err(),
                delete(&store, "a", "My World", true, &c).err(),
                rename(&store, "a", "My World", Some("X"), None).err(),
            ] {
                assert!(e.is_some_and(|e| e.to_string().contains("session.lock")));
            }
            assert!(list(&store, "a", &c)?.len() == 1, "listing stays possible");
            Ok(())
        })();
        let _ = child.kill();
        let _ = child.wait();
        result?;
        assert!(!session_locked(&w)?, "released when the holder exits");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o400))?;
            let free = session_locked(&w);
            std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600))?;
            assert!(!free?, "a read-only, unheld session.lock is not an error");
        }
        backup(&store, "a", "My World", &c)?;
        // A link named session.lock is never followed.
        std::fs::remove_file(&lock)?;
        std::os::unix::fs::symlink(t.path().join("elsewhere"), &lock)?;
        assert!(session_locked(&w).is_err());
        Ok(())
    }
    #[test]
    fn backups_sort_numerically_and_never_archive_into_themselves() -> R {
        let (t, store, w) = setup()?;
        let c = Cancellation::default();
        let dir = t.path().join("i/a/world-backups");
        fs::create_dir_all(&dir)?;
        for name in [
            "My World-1000_2.zip",
            "My World-1000_10.zip",
            "My World-999.zip",
        ] {
            fs::write(dir.join(name), b"x")?;
        }
        let names: Vec<String> = backups(&store, "a", Some("My World"))?
            .iter()
            .map(|b| {
                b.path
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(
            names,
            [
                "My World-1000_10.zip",
                "My World-1000_2.zip",
                "My World-999.zip"
            ]
        );
        assert!(export(&store, "a", "My World", &w.join("inside.zip"), &c).is_err());
        assert!(export(&store, "a", "My World", &w.join("region/inside.zip"), &c).is_err());
        // A folder that does not exist yet inside the world: refused, and
        // nothing is created in the world (dev.9 review).
        assert!(export(&store, "a", "My World", &w.join("newdir/sub/x.zip"), &c).is_err());
        assert!(!w.join("newdir").exists());
        Ok(())
    }
}
