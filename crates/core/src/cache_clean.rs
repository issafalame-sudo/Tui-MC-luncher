//! Storage report and safe cache cleanup.
//!
//! Only the download cache can be cleaned, and only files the cache itself
//! creates (strict name patterns under `objects/sha1/<2 hex>/` and
//! `metadata/*.json`). Instances, worlds, backups, shared game files, Java
//! runtimes, credentials and lock files are reported for information and
//! never deleted.
//!
//! A cleanup is planned first (`plan`): every candidate with its size and
//! modification time, grouped by what removing it means. `apply` then
//! re-checks each file under the cache cleanup lock: still a regular file
//! (never a symbolic link), unchanged since the preview, not modified in the
//! last minutes, not being downloaded (its object lock is free), and not
//! referenced by an instance (the references are read again). Anything that
//! fails a check is skipped and counted, never forced.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::{Error, Result, content, downloads::Cancellation, instances::InstanceStore, storage};

/// What a cleanup category is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CleanKind {
    /// Incomplete downloads (`.part`) and stray temporary files.
    Partial,
    /// Downloaded files no instance references (removed or replaced
    /// content, older versions, runtime and installer downloads already
    /// copied into place).
    Unreferenced,
    /// Cached copies of installed game files: the installed copies stay in
    /// the shared game storage; offline repair would need the network.
    InstalledCopies,
    /// Cached version lists and catalogs.
    Metadata,
}
impl CleanKind {
    pub const ALL: [CleanKind; 4] = [
        Self::Partial,
        Self::Unreferenced,
        Self::InstalledCopies,
        Self::Metadata,
    ];
    /// Can every file be obtained again from its source?
    pub fn redownloadable(self) -> bool {
        // Unreferenced files may include local imports that are no longer
        // installed: those cannot be downloaded again.
        !matches!(self, Self::Unreferenced)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub path: PathBuf,
    pub bytes: u64,
    #[serde(skip)]
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Category {
    pub kind: CleanKind,
    pub files: Vec<Candidate>,
    pub bytes: u64,
    /// Files left out because they are recent or in use.
    pub skipped_recent: usize,
}

/// Informational storage areas (never cleaned here).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AreaKind {
    DownloadCache,
    SharedAssets,
    SharedLibraries,
    SharedVersions,
    JavaRuntimes,
    Instances,
    WorldBackups,
}

#[derive(Debug, Clone, Serialize)]
pub struct Area {
    pub kind: AreaKind,
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub areas: Vec<Area>,
    pub categories: Vec<Category>,
    /// Instances whose records could not be read: everything they could
    /// reference is protected (nothing referenced-or-not is decided).
    pub unreadable: Vec<String>,
}
impl Report {
    pub fn category(&self, kind: CleanKind) -> Option<&Category> {
        self.categories.iter().find(|c| c.kind == kind)
    }
}

/// Where things live.
pub struct Roots<'a> {
    pub cache: &'a Path,
    /// `data/minecraft` (shared assets, libraries, versions).
    pub shared: &'a Path,
    pub runtimes: &'a Path,
    pub instances: &'a InstanceStore,
}

/// Files newer than this are left alone (a download or install in another
/// process may be about to use them).
pub const RECENT: Duration = Duration::from_secs(10 * 60);
/// Partial downloads younger than this may belong to a paused task.
pub const RECENT_PARTIAL: Duration = Duration::from_secs(60 * 60);

/// SHA-1 hashes the instances reference, split into content (mods, packs,
/// modpack archives and files) and installed game files.
#[derive(Debug, Default)]
pub struct References {
    pub content: BTreeSet<String>,
    pub installed: BTreeSet<String>,
    pub unreadable: Vec<String>,
}

pub fn references(store: &InstanceStore, cancel: &Cancellation) -> Result<References> {
    let mut r = References::default();
    for inst in store.list()? {
        cancel.check()?;
        let id = inst.id;
        let mut ok = true;
        for kind in [
            content::ContentKind::Mod,
            content::ContentKind::ResourcePack,
            content::ContentKind::Shader,
        ] {
            match content::read_record(store, &id, kind) {
                Ok(rec) => {
                    for e in &rec.entries {
                        r.content.insert(e.sha1.to_ascii_lowercase());
                        // Earlier versions kept for rollback (offline).
                        r.content
                            .extend(e.history.iter().map(|h| h.file.sha1.to_ascii_lowercase()));
                    }
                }
                Err(_) => ok = false,
            }
        }
        match crate::mrpack::record(store, &id) {
            Ok(Some(m)) => {
                r.content.insert(m.archive.sha1.to_ascii_lowercase());
                if let Some(p) = &m.previous_archive {
                    r.content.insert(p.sha1.to_ascii_lowercase());
                }
                r.content
                    .extend(m.files.iter().map(|f| f.sha1.to_ascii_lowercase()));
            }
            Ok(None) => {}
            Err(_) => ok = false,
        }
        let root = store.root().join(&id);
        match crate::installation::load(&root) {
            Ok(Some(i)) => {
                let mut generation = Some(Box::new(i));
                while let Some(g) = generation {
                    for f in g.prepared.files.iter().chain(&g.prepared.native_files) {
                        let h = f.artifact.sha1.to_ascii_lowercase();
                        // Files generated locally (Forge/NeoForge processor
                        // outputs) cannot be downloaded again: protected
                        // like content, never offered for cleaning.
                        if f.artifact.is_local() {
                            r.content.insert(h);
                        } else {
                            r.installed.insert(h);
                        }
                    }
                    generation = g.previous;
                }
            }
            Ok(None) => {}
            Err(_) => ok = false,
        }
        if !ok {
            r.unreadable.push(id);
        }
    }
    Ok(r)
}

/// Total files and bytes under `dir` (symbolic links are not followed).
pub fn measure(dir: &Path, cancel: &Cancellation) -> Result<(u64, u64)> {
    let (mut files, mut bytes) = (0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        cancel.check()?;
        let entries = match std::fs::read_dir(&d) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(Error::io("read directory", &d, e)),
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    Ok((files, bytes))
}

fn is_hex40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
/// Is `name` a file the cache creates for an object? Returns the object
/// hash and whether it is a partial or temporary file.
fn object_file(name: &str) -> Option<(Option<&str>, bool)> {
    if is_hex40(name) {
        return Some((Some(name), false));
    }
    if let Some(h) = name
        .strip_suffix(".part.validator")
        .or_else(|| name.strip_suffix(".part"))
        .filter(|h| is_hex40(h))
    {
        return Some((Some(h), true));
    }
    // Temporary files of interrupted writes (tempfile's `.tmp…`, copies).
    if (name.starts_with(".tmp") || name.starts_with(".prism-copy-")) && name.len() <= 64 {
        return Some((None, true));
    }
    None
}
/// A real directory (not a symbolic link) or nothing.
fn real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Plan a cleanup and measure the storage areas. Nothing is changed.
pub fn plan(roots: &Roots, now: SystemTime, cancel: &Cancellation) -> Result<Report> {
    let refs = references(roots.instances, cancel)?;
    let mut cats: Vec<Category> = CleanKind::ALL
        .iter()
        .map(|k| Category {
            kind: *k,
            files: Vec::new(),
            bytes: 0,
            skipped_recent: 0,
        })
        .collect();
    let objects = roots.cache.join("objects/sha1");
    if real_dir(roots.cache) && real_dir(&roots.cache.join("objects")) && real_dir(&objects) {
        for bucket in std::fs::read_dir(&objects)
            .map_err(|e| Error::io("read cache", &objects, e))?
            .flatten()
        {
            cancel.check()?;
            let name = bucket.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.len() != 2 || !real_dir(&bucket.path()) {
                continue;
            }
            for entry in std::fs::read_dir(bucket.path())
                .map_err(|e| Error::io("read cache", bucket.path(), e))?
                .flatten()
            {
                let file = entry.file_name();
                let Some(file) = file.to_str() else { continue };
                let Some((hash, partial)) = object_file(file) else {
                    continue;
                };
                let path = entry.path();
                let Ok(meta) = path.symlink_metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let modified = meta.modified().ok();
                let age = modified
                    .and_then(|m| now.duration_since(m).ok())
                    .unwrap_or(Duration::ZERO);
                let kind = if partial {
                    CleanKind::Partial
                } else {
                    // Unreadable instances protect everything.
                    let h = hash.unwrap_or_default();
                    if refs.content.contains(h)
                        || (!refs.unreadable.is_empty() && !refs.installed.contains(h))
                    {
                        continue;
                    }
                    if refs.installed.contains(h) {
                        CleanKind::InstalledCopies
                    } else {
                        CleanKind::Unreferenced
                    }
                };
                let min_age = if partial { RECENT_PARTIAL } else { RECENT };
                let cat = cats.iter_mut().find(|c| c.kind == kind);
                let Some(cat) = cat else { continue };
                if age < min_age {
                    cat.skipped_recent += 1;
                    continue;
                }
                cat.bytes += meta.len();
                cat.files.push(Candidate {
                    path,
                    bytes: meta.len(),
                    modified,
                });
            }
        }
    }
    let metadata = roots.cache.join("metadata");
    if real_dir(roots.cache) && real_dir(&metadata) {
        for entry in std::fs::read_dir(&metadata)
            .map_err(|e| Error::io("read cache", &metadata, e))?
            .flatten()
        {
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if !meta.is_file() || path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            if let Some(cat) = cats.iter_mut().find(|c| c.kind == CleanKind::Metadata) {
                cat.bytes += meta.len();
                cat.files.push(Candidate {
                    path,
                    bytes: meta.len(),
                    modified: meta.modified().ok(),
                });
            }
        }
    }
    let mut areas = Vec::new();
    for (kind, path) in [
        (AreaKind::DownloadCache, roots.cache.to_path_buf()),
        (AreaKind::SharedAssets, roots.shared.join("assets")),
        (AreaKind::SharedLibraries, roots.shared.join("libraries")),
        (AreaKind::SharedVersions, roots.shared.join("versions")),
        (AreaKind::JavaRuntimes, roots.runtimes.to_path_buf()),
        (AreaKind::Instances, roots.instances.root().to_path_buf()),
    ] {
        let (files, bytes) = measure(&path, cancel)?;
        areas.push(Area {
            kind,
            path,
            files,
            bytes,
        });
    }
    let (mut bfiles, mut bbytes) = (0, 0);
    for inst in roots.instances.list()? {
        let dir = crate::worlds::policy::auto_dir(roots.instances, &inst.id);
        let (f, b) = measure(&dir, cancel)?;
        bfiles += f;
        bbytes += b;
        let manual = roots
            .instances
            .root()
            .join(&inst.id)
            .join("launcher-backups");
        let (f, b) = measure(&manual, cancel)?;
        bfiles += f;
        bbytes += b;
    }
    areas.push(Area {
        kind: AreaKind::WorldBackups,
        path: roots.instances.root().to_path_buf(),
        files: bfiles,
        bytes: bbytes,
    });
    Ok(Report {
        areas,
        categories: cats,
        unreadable: refs.unreadable,
    })
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Outcome {
    pub removed: usize,
    pub bytes: u64,
    /// Changed since the preview, recent, in use or referenced now.
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// Remove the chosen categories of `report` (from `plan`), re-checking
/// every file. Returns what was removed and what was skipped.
pub fn apply(
    roots: &Roots,
    report: &Report,
    kinds: &[CleanKind],
    now: SystemTime,
    cancel: &Cancellation,
) -> Result<Outcome> {
    storage::ensure_directory(roots.cache)?;
    // Exclusive: no install, update or preparation holds a cache lease.
    let lock = match storage::FileLock::acquire(&roots.cache.join(crate::downloads::CLEAN_LOCK)) {
        Err(Error::Busy { .. }) => {
            return Err(Error::Invalid(
                "an installation, update or preparation is using the download cache; clean after it finishes (nothing was removed)".into(),
            ));
        }
        other => other?,
    };
    lock.finish((|| {
        let refs = references(roots.instances, cancel)?;
        let mut out = Outcome::default();
        let objects = roots.cache.join("objects/sha1");
        let metadata = roots.cache.join("metadata");
        for cat in report.categories.iter().filter(|c| kinds.contains(&c.kind)) {
            for c in &cat.files {
                cancel.check()?;
                match remove_one(roots, &refs, cat.kind, c, &objects, &metadata, now) {
                    Ok(true) => {
                        out.removed += 1;
                        out.bytes += c.bytes;
                    }
                    Ok(false) => out.skipped += 1,
                    Err(e) => out.errors.push(format!("{}: {e}", c.path.display())),
                }
            }
        }
        Ok(out)
    })())
}

fn remove_one(
    roots: &Roots,
    refs: &References,
    kind: CleanKind,
    c: &Candidate,
    objects: &Path,
    metadata: &Path,
    now: SystemTime,
) -> Result<bool> {
    // The path must be one this module plans: inside the expected
    // directory, with an expected name; never a symbolic link.
    let parent = c.path.parent().ok_or(Error::Unsupported("cache path"))?;
    let name = c
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Error::Unsupported("cache file name"))?;
    let hash = match kind {
        CleanKind::Metadata => {
            if parent != metadata || !name.ends_with(".json") || !real_dir(metadata) {
                return Err(Error::Invalid("unexpected cache path; not removed".into()));
            }
            None
        }
        _ => {
            let bucket_ok = parent.parent() == Some(objects)
                && parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|b| {
                        b.len() == 2 && (name.starts_with(b) || name.starts_with('.'))
                    });
            let Some((hash, partial)) = object_file(name) else {
                return Err(Error::Invalid("unexpected cache file; not removed".into()));
            };
            if !bucket_ok || !real_dir(parent) || partial != (kind == CleanKind::Partial) {
                return Err(Error::Invalid("unexpected cache path; not removed".into()));
            }
            hash
        }
    };
    // Unchanged since the preview, still a regular file, still old enough.
    let Ok(meta) = c.path.symlink_metadata() else {
        return Ok(false);
    };
    if !meta.is_file() || meta.len() != c.bytes || meta.modified().ok() != c.modified {
        return Ok(false);
    }
    let min_age = match kind {
        CleanKind::Partial => RECENT_PARTIAL,
        CleanKind::Metadata => Duration::ZERO,
        _ => RECENT,
    };
    if c.modified
        .and_then(|m| now.duration_since(m).ok())
        .is_none_or(|age| age < min_age)
        && min_age > Duration::ZERO
    {
        return Ok(false);
    }
    // Referenced now (installed since the preview), or protected because an
    // instance could not be read.
    if let Some(h) = hash
        && kind != CleanKind::Partial
    {
        if refs.content.contains(h) {
            return Ok(false);
        }
        if kind == CleanKind::Unreferenced
            && (refs.installed.contains(h) || !refs.unreadable.is_empty())
        {
            return Ok(false);
        }
    }
    // Not being downloaded or written: hold the object's own lock while
    // removing (a download holds it for its whole transfer).
    let _guard = match hash {
        Some(h) => {
            let lock_path = parent.join(format!("{h}.lock"));
            match storage::FileLock::acquire(&lock_path) {
                Ok(g) => Some(g),
                Err(Error::Busy { .. }) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        None => None,
    };
    let _ = roots;
    match std::fs::remove_file(&c.path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::io("remove cache file", &c.path, e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;

    fn set_old(path: &Path) -> std::io::Result<()> {
        let old = SystemTime::now() - Duration::from_secs(2 * 3600);
        std::fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(old)
    }

    #[test]
    fn plans_and_removes_only_safe_unreferenced_cache_files() -> R {
        let t = tempfile::tempdir()?;
        let cache = t.path().join("cache");
        let store = InstanceStore::new(t.path().join("instances"));
        store.create(&store.plan("i", None, "1.21.1")?)?;
        let bucket = cache.join("objects/sha1/aa");
        std::fs::create_dir_all(&bucket)?;
        let referenced = format!("aa{}", "1".repeat(38));
        let unreferenced = format!("aa{}", "2".repeat(38));
        let recent = format!("aa{}", "3".repeat(38));
        let partial = format!("aa{}.part", "4".repeat(38));
        for (name, size) in [
            (&referenced, 10usize),
            (&unreferenced, 20),
            (&recent, 30),
            (&partial, 40),
        ] {
            std::fs::write(bucket.join(name), vec![0u8; size])?;
        }
        std::fs::write(bucket.join("notes.txt"), "never touched")?;
        std::fs::write(bucket.join(format!("{unreferenced}.lock")), "")?;
        for n in [&referenced, &unreferenced, &partial] {
            set_old(&bucket.join(n))?;
        }
        // A symbolic link that looks like an object is never followed.
        let outside = t.path().join("outside-file");
        std::fs::write(&outside, "keep")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, bucket.join(format!("aa{}", "5".repeat(38))))?;
        // The instance references one object.
        let mut rec = content::read_record(&store, "i", content::ContentKind::Mod)?;
        rec.entries.push(serde_json::from_value(serde_json::json!({
            "provider": "modrinth", "project_id": "P", "version_id": "V",
            "version_number": "1", "filename": "p.jar", "sha1": referenced,
            "sha512": "x", "size": 10, "enabled": true
        }))?);
        content::write_record(&store, "i", content::ContentKind::Mod, &rec)?;
        let shared = t.path().join("shared");
        let runtimes = t.path().join("runtimes");
        let roots = Roots {
            cache: &cache,
            shared: &shared,
            runtimes: &runtimes,
            instances: &store,
        };
        let c = Cancellation::default();
        let report = plan(&roots, SystemTime::now(), &c)?;
        let names = |k: CleanKind| -> Vec<String> {
            report
                .category(k)
                .map(|c| {
                    c.files
                        .iter()
                        .filter_map(|f| f.path.file_name()?.to_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        assert_eq!(
            names(CleanKind::Unreferenced),
            std::slice::from_ref(&unreferenced)
        );
        assert_eq!(names(CleanKind::Partial), std::slice::from_ref(&partial));
        assert_eq!(
            report
                .category(CleanKind::Unreferenced)
                .map(|c| c.skipped_recent),
            Some(1),
            "recent object kept"
        );
        // Held object lock: skipped, not removed.
        let held = storage::FileLock::acquire(&bucket.join(format!("{unreferenced}.lock")))?;
        let out = apply(
            &roots,
            &report,
            &[CleanKind::Unreferenced],
            SystemTime::now(),
            &c,
        )?;
        assert_eq!((out.removed, out.skipped), (0, 1));
        drop(held);
        // A file changed since the preview: skipped.
        std::fs::write(bucket.join(&unreferenced), vec![0u8; 21])?;
        set_old(&bucket.join(&unreferenced))?;
        let out = apply(
            &roots,
            &report,
            &[CleanKind::Unreferenced],
            SystemTime::now(),
            &c,
        )?;
        assert_eq!(out.removed, 0);
        // Fresh plan: removed; the referenced and recent objects stay, as
        // do unrelated files, lock files and the symbolic link's target.
        let report = plan(&roots, SystemTime::now(), &c)?;
        let out = apply(
            &roots,
            &report,
            &[CleanKind::Unreferenced, CleanKind::Partial],
            SystemTime::now(),
            &c,
        )?;
        assert_eq!(out.removed, 2, "{out:?}");
        assert!(!bucket.join(&unreferenced).exists() && !bucket.join(&partial).exists());
        for keep in [&referenced, &recent, &"notes.txt".to_owned()] {
            assert!(bucket.join(keep).exists(), "{keep} kept");
        }
        assert!(
            bucket.join(format!("{unreferenced}.lock")).exists(),
            "lock files kept"
        );
        assert_eq!(std::fs::read_to_string(&outside)?, "keep");
        // A tampered report path outside the cache is refused.
        let mut evil = report.clone();
        if let Some(cat) = evil
            .categories
            .iter_mut()
            .find(|c| c.kind == CleanKind::Unreferenced)
        {
            cat.files = vec![Candidate {
                path: outside.clone(),
                bytes: 4,
                modified: outside.symlink_metadata()?.modified().ok(),
            }];
        }
        let out = apply(
            &roots,
            &evil,
            &[CleanKind::Unreferenced],
            SystemTime::now(),
            &c,
        )?;
        assert_eq!(out.removed, 0);
        assert_eq!(out.errors.len(), 1);
        assert!(outside.exists());
        Ok(())
    }

    /// dev.13 review F1, F2, F4: locally generated loader files and the
    /// previous versions kept for rollback are never cleaned; cleanup is
    /// refused while an operation holds a cache lease.
    #[test]
    fn generated_files_rollback_versions_and_running_operations_are_protected() -> R {
        let t = tempfile::tempdir()?;
        let cache = t.path().join("cache");
        let store = InstanceStore::new(t.path().join("instances"));
        store.create(&store.plan("i", None, "1.21.1")?)?;
        let bucket = cache.join("objects/sha1/cd");
        std::fs::create_dir_all(&bucket)?;
        let generated = format!("cd{}", "1".repeat(38));
        let downloaded = format!("cd{}", "2".repeat(38));
        let old_version = format!("cd{}", "3".repeat(38));
        for n in [&generated, &downloaded, &old_version] {
            std::fs::write(bucket.join(n), b"x")?;
            set_old(&bucket.join(n))?;
        }
        let artifact = |sha1: &str, url: &str| crate::downloads::Artifact {
            url: url.into(),
            sha1: sha1.into(),
            size: 1,
        };
        let metadata = crate::minecraft::VersionMetadata::parse(
            br#"{"id":"x","type":"release","mainClass":"M","arguments":{"jvm":[],"game":[]}}"#,
            "x",
        )?;
        let inst = crate::installation::Installation {
            schema: 1,
            loader: None,
            prepared: crate::vanilla::Prepared {
                native_files: vec![],
                schema: 1,
                instance_id: "i".into(),
                game_directory: t.path().join("g"),
                metadata,
                classpath: vec![],
                natives_directory: t.path().join("n"),
                assets_root: t.path().join("a"),
                legacy_assets: t.path().join("a"),
                logging_file: None,
                files: vec![
                    crate::vanilla::LocalFile {
                        path: t.path().join("lib-a.jar"),
                        artifact: artifact(&generated, "prism-local:forge/processor"),
                    },
                    crate::vanilla::LocalFile {
                        path: t.path().join("lib-b.jar"),
                        artifact: artifact(&downloaded, "https://libraries.minecraft.net/b.jar"),
                    },
                ],
            },
            previous: None,
        };
        std::fs::write(
            store.root().join("i/.prism-installation.json"),
            serde_json::to_vec(&inst)?,
        )?;
        let mut rec = content::read_record(&store, "i", content::ContentKind::Mod)?;
        rec.entries.push(serde_json::from_value(serde_json::json!({
            "provider": "modrinth", "project_id": "P", "version_id": "V2",
            "version_number": "2", "filename": "p.jar", "sha1": "cd".to_owned() + &"9".repeat(38),
            "sha512": "x", "size": 1, "enabled": true,
            "history": [{"version_id": "V1", "version_number": "1",
                "file": {"filename": "p-1.jar", "url": "https://cdn.modrinth.com/p1", "sha1": old_version, "sha512": "x", "size": 1}}]
        }))?);
        content::write_record(&store, "i", content::ContentKind::Mod, &rec)?;
        let (shared, runtimes) = (t.path().join("shared"), t.path().join("rt"));
        let roots = Roots {
            cache: &cache,
            shared: &shared,
            runtimes: &runtimes,
            instances: &store,
        };
        let c = Cancellation::default();
        let report = plan(&roots, SystemTime::now(), &c)?;
        let planned: Vec<String> = report
            .categories
            .iter()
            .flat_map(|c| c.files.iter())
            .filter_map(|f| f.path.file_name()?.to_str().map(str::to_owned))
            .collect();
        assert_eq!(
            planned,
            std::slice::from_ref(&downloaded),
            "only the re-downloadable copy"
        );
        // An operation holding a cache lease: cleanup refused, nothing removed.
        let downloads = crate::downloads::DownloadManager::new(cache.clone(), 1)?;
        let lease = downloads.cache_lease()?;
        let kinds = CleanKind::ALL;
        assert!(apply(&roots, &report, &kinds, SystemTime::now(), &c).is_err());
        assert!(bucket.join(&downloaded).exists());
        drop(lease);
        let out = apply(&roots, &report, &kinds, SystemTime::now(), &c)?;
        assert_eq!(out.removed, 1);
        assert!(bucket.join(&generated).exists() && bucket.join(&old_version).exists());
        Ok(())
    }
}
