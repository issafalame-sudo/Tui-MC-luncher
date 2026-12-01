//! Local metadata only. Creation does not download, install or launch Minecraft.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, storage};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub minecraft_version: String,
    pub created_at_unix: u64,
}

impl Instance {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(Error::Invalid(
                "unsupported instance schema; supported: 1".into(),
            ));
        }
        validate_id(&self.id)?;
        if self.name.trim().is_empty()
            || self.name.chars().count() > 128
            || self.name.chars().any(char::is_control)
        {
            return Err(Error::Invalid(
                "instance name must contain 1–128 characters and no control characters".into(),
            ));
        }
        let version = &self.minecraft_version;
        if version.is_empty()
            || version.len() > 128
            || !version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
            || !version.bytes().any(|c| c.is_ascii_alphanumeric())
        {
            return Err(Error::Invalid(
                "Minecraft version must be a nonempty version identifier, not a path".into(),
            ));
        }
        Ok(())
    }
}

pub fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_".contains(&c))
        || !id.as_bytes()[0].is_ascii_alphanumeric()
    {
        return Err(Error::Invalid("instance id must start with a lowercase letter or digit and contain only a-z, 0-9, - or _ (max 64 bytes)".into()));
    }
    // Reject Windows device names on every platform to keep instances portable.
    if matches!(id, "con" | "prn" | "aux" | "nul")
        || (id.len() == 4
            && (id.starts_with("com") || id.starts_with("lpt"))
            && matches!(id.as_bytes()[3], b'1'..=b'9'))
    {
        return Err(Error::Invalid(
            "instance id is a reserved platform device name".into(),
        ));
    }
    Ok(())
}

pub struct InstanceStore {
    root: PathBuf,
}

const LOCK: &str = ".prism-store.lock";
const TRANSACTIONS: &str = ".prism-transactions";
const COPY_MARKER: &str = ".prism-copy-stage";
/// Launcher state never copied by `duplicate` (paths and locks are per instance).
const NOT_COPIED: &[&str] = &[
    ".prism-installation.json",
    ".prism-installation.json.unreadable",
    ".prism-operation.lock",
    ".prism-process.lock",
    ".prism",
    COPY_MARKER,
    "instance.toml",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreateStep {
    Staged,
    GameDirectory,
    MetadataOpened,
    MetadataSynced,
    Published,
}

impl InstanceStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn plan(&self, id: &str, name: Option<&str>, version: &str) -> Result<Instance> {
        let instance = Instance {
            schema_version: 1,
            id: id.into(),
            name: name.unwrap_or(id).into(),
            minecraft_version: version.into(),
            created_at_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Invalid("system clock is before Unix epoch".into()))?
                .as_secs(),
        };
        instance.validate()?;
        match fs::symlink_metadata(self.root.join(id)) {
            Ok(_) => {
                return Err(Error::Invalid(
                    "instance path already exists; it was not modified".into(),
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("inspect instance path", self.root.join(id), e)),
        }
        Ok(instance)
    }

    pub fn create(&self, instance: &Instance) -> Result<()> {
        self.create_with(instance, |_| Ok(()))
    }

    fn create_with(
        &self,
        instance: &Instance,
        mut checkpoint: impl FnMut(CreateStep) -> Result<()>,
    ) -> Result<()> {
        instance.validate()?;
        let text = toml::to_string_pretty(instance)
            .map_err(|_| Error::Invalid("cannot serialize instance metadata".into()))?;
        if text.len() as u64 > storage::MAX_DOCUMENT_BYTES {
            return Err(Error::Invalid(
                "instance metadata exceeds size limit".into(),
            ));
        }
        storage::ensure_directory(&self.root)?;
        let lock = storage::FileLock::acquire(&self.root.join(LOCK))?;
        lock.finish((|| {
            self.recover_locked()?;
            // Recheck after locking: plan() is only a read-only preview.
            self.plan(
                &instance.id,
                Some(&instance.name),
                &instance.minecraft_version,
            )?;
            let transactions = self.root.join(TRANSACTIONS);
            storage::ensure_directory(&transactions)?;
            let stage = transactions.join(format!("create-{}", instance.id));
            let destination = self.root.join(&instance.id);
            let result: Result<()> = (|| {
                storage::ensure_directory(&stage)?;
                checkpoint(CreateStep::Staged)?;
                storage::ensure_directory(&stage.join("minecraft"))?;
                checkpoint(CreateStep::GameDirectory)?;
                let path = stage.join("instance.toml");
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut metadata = options
                    .open(&path)
                    .map_err(|e| Error::io("create staged metadata", &path, e))?;
                checkpoint(CreateStep::MetadataOpened)?;
                metadata
                    .write_all(text.as_bytes())
                    .map_err(|e| Error::io("write staged metadata", &path, e))?;
                metadata
                    .sync_all()
                    .map_err(|e| Error::io("sync staged metadata", &path, e))?;
                drop(metadata);
                storage::sync_directory(&stage)?;
                checkpoint(CreateStep::MetadataSynced)?;
                storage::publish_directory(&stage, &destination)?;
                storage::sync_directory(&transactions)?;
                storage::sync_directory(&self.root)?;
                checkpoint(CreateStep::Published)?;
                Ok(())
            })();
            match result {
                Ok(()) => Ok(()),
                Err(error) => match cleanup_stage(&stage) {
                    Ok(()) => Err(error),
                    Err(cleanup) => Err(Error::Cleanup {
                        operation: error.to_string(),
                        cleanup: cleanup.to_string(),
                    }),
                },
            }
        })())
    }

    /// Recover only uncommitted directories in the reserved scratch namespace.
    /// Unknown files, symlinks, nonempty game directories and legacy incomplete
    /// final instances are preserved, never recursively deleted.
    pub fn recover(&self) -> Result<Vec<String>> {
        match fs::symlink_metadata(&self.root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::io("inspect store", &self.root, e)),
            Ok(_) => {}
        }
        storage::ensure_directory(&self.root)?;
        let lock = storage::FileLock::acquire(&self.root.join(LOCK))?;
        lock.finish(self.recover_locked())
    }

    fn recover_locked(&self) -> Result<Vec<String>> {
        let root = self.root.join(TRANSACTIONS);
        let entries = match fs::symlink_metadata(&root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::io("inspect transaction namespace", &root, e)),
            Ok(meta) if !meta.file_type().is_dir() => {
                return Err(Error::Invalid(
                    "transaction namespace is not a real directory".into(),
                ));
            }
            Ok(_) => fs::read_dir(&root)
                .map_err(|e| Error::io("read transaction namespace", &root, e))?,
        };
        let mut recovered = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| Error::io("read transaction entry", &root, e))?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::Invalid("invalid transaction name; data preserved".into()))?;
            // `delete-*`: an instance the user confirmed for removal, already
            // detached by rename. `copy-*`: an unpublished duplicate (marked).
            if let Some(id) = name.strip_prefix("delete-") {
                validate_id(id)?;
                crate::files::remove_owned_tree(&entry.path())?;
                recovered.push(id.to_owned());
                continue;
            }
            if let Some(id) = name.strip_prefix("copy-") {
                validate_id(id)?;
                if entry.path().join(COPY_MARKER).is_file() {
                    crate::files::remove_owned_tree(&entry.path())?;
                    recovered.push(id.to_owned());
                    continue;
                }
                return Err(Error::Invalid("unmarked copy stage; data preserved".into()));
            }
            let id = name.strip_prefix("create-").ok_or_else(|| {
                Error::Invalid("unknown transaction entry; data preserved".into())
            })?;
            validate_id(id)?;
            cleanup_stage(&entry.path())?;
            recovered.push(id.to_owned());
        }
        storage::sync_directory(&root)?;
        storage::sync_directory(&self.root)?;
        recovered.sort();
        Ok(recovered)
    }

    pub fn get(&self, id: &str) -> Result<Instance> {
        validate_id(id)?;
        let dir = self.root.join(id);
        let meta = fs::symlink_metadata(&dir)
            .map_err(|e| Error::io("inspect instance directory", &dir, e))?;
        if !meta.file_type().is_dir() {
            return Err(Error::Invalid(
                "instance must be a directory, not a symlink".into(),
            ));
        }
        let path = dir.join("instance.toml");
        let text = storage::read_document(&path)?.ok_or_else(|| Error::Document { path: path.clone(), reason: "missing instance.toml; incomplete creation or unrelated directory; nothing was removed" })?;
        let instance: Instance = toml::from_str(&text).map_err(|_| Error::Document {
            path: path.clone(),
            reason: "malformed TOML, wrong types or unknown fields",
        })?;
        instance.validate().map_err(|_| Error::Document {
            path: path.clone(),
            reason: "invalid instance fields or unsupported schema",
        })?;
        if instance.id != id {
            return Err(Error::Document {
                path,
                reason: "instance id does not match its directory",
            });
        }
        Ok(instance)
    }

    /// Every readable instance, and the directories that could not be read
    /// as instances (id, reason): one damaged record never hides the others.
    pub fn list_lenient(&self) -> Result<(Vec<Instance>, Vec<Unreadable>)> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Vec::new(), Vec::new()));
            }
            Err(e) => return Err(Error::io("list instances", &self.root, e)),
        };
        let (mut instances, mut problems) = (Vec::new(), Vec::new());
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            if (name == LOCK && kind.is_file()) || (name == TRANSACTIONS && kind.is_dir()) {
                continue;
            }
            let shown = name
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_control() { '?' } else { c })
                .collect::<String>();
            if !kind.is_dir() {
                problems.push((shown, "not a directory".into()));
                continue;
            }
            match name.into_string() {
                Ok(id) => match self.get(&id) {
                    Ok(i) => instances.push(i),
                    Err(e) => problems.push((shown, e.to_string())),
                },
                Err(_) => problems.push((shown, "directory name is not UTF-8".into())),
            }
        }
        instances.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        problems.sort();
        Ok((instances, problems))
    }

    pub fn list(&self) -> Result<Vec<Instance>> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::io("list instances", &self.root, e)),
        };
        let mut instances = Vec::new();
        for entry in entries {
            let entry =
                entry.map_err(|e| Error::io("read instance directory entry", &self.root, e))?;
            let kind = entry
                .file_type()
                .map_err(|e| Error::io("inspect directory entry", entry.path(), e))?;
            if entry.file_name() == LOCK && kind.is_file() {
                continue;
            }
            if entry.file_name() == TRANSACTIONS && kind.is_dir() {
                continue;
            }
            if !kind.is_dir() {
                return Err(Error::Invalid(format!(
                    "unexpected non-directory in instance store: {}",
                    entry.path().display()
                )));
            }
            let id = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::Invalid("instance directory id is not UTF-8".into()))?;
            instances.push(self.get(&id)?);
        }
        instances.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        Ok(instances)
    }
}

/// An instance directory that could not be read: (directory name, reason).
pub type Unreadable = (String, String);

impl InstanceStore {
    fn write_metadata(&self, path: &Path, instance: &Instance) -> Result<()> {
        instance.validate()?;
        let text = toml::to_string_pretty(instance)
            .map_err(|_| Error::Invalid("cannot serialize instance metadata".into()))?;
        let parent = path
            .parent()
            .ok_or(Error::Unsupported("metadata lacks parent"))?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| Error::io("create metadata temporary", parent, e))?;
        temp.write_all(text.as_bytes())
            .map_err(|e| Error::io("write metadata", path, e))?;
        temp.as_file()
            .sync_all()
            .map_err(|e| Error::io("sync metadata", path, e))?;
        temp.persist(path)
            .map_err(|e| Error::io("publish metadata", path, e.error))?;
        storage::sync_directory(parent)
    }

    /// Change the display name (the identifier is the directory and stays).
    pub fn rename(&self, id: &str, name: &str) -> Result<Instance> {
        let mut instance = self.get(id)?;
        let root = self.root.join(id);
        let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
        let result = (|| {
            instance.name = name.into();
            self.write_metadata(&root.join("instance.toml"), &instance)?;
            Ok(instance)
        })();
        lock.finish(result)
    }

    /// Copy an instance's game directory and metadata to a new identifier.
    /// Launcher state (installation record, locks, process records) is not
    /// copied: the copy must be prepared again. Links and special files are
    /// refused. The copy is staged and published atomically.
    pub fn duplicate(
        &self,
        source: &str,
        id: &str,
        name: Option<&str>,
        cancel: &crate::downloads::Cancellation,
    ) -> Result<Instance> {
        let original = self.get(source)?;
        let instance = self.plan(
            id,
            Some(name.unwrap_or(&original.name)),
            &original.minecraft_version,
        )?;
        let source_root = self.root.join(source);
        let op = storage::FileLock::acquire(&source_root.join(".prism-operation.lock"))?;
        let result = (|| {
            // A running game writes its worlds: never copy them mid-write.
            let process = storage::FileLock::acquire(&source_root.join(".prism-process.lock"))
                .map_err(|_| {
                    Error::Invalid(format!(
                        "{source} is running; stop the game before duplicating it"
                    ))
                })?;
            drop(process);
            if source_root.join(".prism/modpack-pending").exists() {
                return Err(Error::Invalid(format!(
                    "{source} is a half-installed modpack instance; finish or delete it first; nothing changed"
                )));
            }
            // Never copy a half-applied transaction.
            crate::content::recover_instance(&source_root)?;
            let lock = storage::FileLock::acquire(&self.root.join(LOCK))?;
            lock.finish((|| {
                self.recover_locked()?;
                self.plan(id, Some(&instance.name), &instance.minecraft_version)?;
                let transactions = self.root.join(TRANSACTIONS);
                storage::ensure_directory(&transactions)?;
                let stage = transactions.join(format!("copy-{id}"));
                storage::ensure_directory(&stage)?;
                storage::create_document(&stage.join(COPY_MARKER), "duplicate in progress\n")?;
                let result = (|| {
                    copy_tree(&source_root, &stage, true, cancel)?;
                    // Keep the modpack record so the copy can update/roll back
                    // (it references shared-cache archives, not paths).
                    let pack = source_root.join(".prism/modpack.json");
                    if let Some(text) = storage::read_document(&pack)? {
                        storage::ensure_directory(&stage.join(".prism"))?;
                        storage::create_document(&stage.join(".prism/modpack.json"), &text)?;
                    }
                    self.write_metadata(&stage.join("instance.toml"), &instance)?;
                    fs::remove_file(stage.join(COPY_MARKER))
                        .map_err(|e| Error::io("finish copy stage", &stage, e))?;
                    storage::publish_directory(&stage, &self.root.join(id))?;
                    storage::sync_directory(&transactions)?;
                    storage::sync_directory(&self.root)
                })();
                if result.is_err() && stage.exists() {
                    let _ = storage::create_document(&stage.join(COPY_MARKER), "failed\n");
                    let _ = crate::files::remove_owned_tree(&stage);
                }
                result
            })())
        })();
        op.finish(result)?;
        Ok(instance)
    }

    /// Permanently remove an instance. Refused while another operation or a
    /// supervised game holds the instance lock. The directory is first
    /// detached atomically into the transaction namespace, so it never
    /// remains half-deleted under its identifier; recovery finishes removal.
    pub fn delete(&self, id: &str, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err(Error::Invalid(
                "instance deletion requires confirmation".into(),
            ));
        }
        self.get(id)?;
        let root = self.root.join(id);
        let op = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
        let process = storage::FileLock::acquire(&root.join(".prism-process.lock"))?;
        let lock = storage::FileLock::acquire(&self.root.join(LOCK))?;
        let transactions = self.root.join(TRANSACTIONS);
        let detached = transactions.join(format!("delete-{id}"));
        let result = (|| {
            storage::ensure_directory(&transactions)?;
            fs::rename(&root, &detached).map_err(|e| Error::io("detach instance", &root, e))?;
            storage::sync_directory(&self.root)?;
            Ok(())
        })();
        drop(process);
        drop(op);
        lock.finish(result.and_then(|()| {
            crate::files::remove_owned_tree(&detached)?;
            storage::sync_directory(&transactions)
        }))
    }
}

/// Copy a directory tree without following or creating links. With
/// `top_level_filter`, launcher state files at the top are skipped.
pub(crate) fn copy_tree(
    from: &Path,
    to: &Path,
    top_level_filter: bool,
    cancel: &crate::downloads::Cancellation,
) -> Result<()> {
    storage::ensure_directory(to)?;
    for entry in fs::read_dir(from).map_err(|e| Error::io("read directory", from, e))? {
        cancel.check()?;
        let entry = entry.map_err(|e| Error::io("read entry", from, e))?;
        let name = entry.file_name();
        if top_level_filter && NOT_COPIED.iter().any(|n| name == *n) {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|e| Error::io("inspect entry", entry.path(), e))?;
        let target = to.join(&name);
        if kind.is_dir() {
            copy_tree(&entry.path(), &target, false, cancel)?;
        } else if kind.is_file() {
            let mut input = storage::open_regular(&entry.path(), false)?;
            let mut output = fs::File::create_new(&target)
                .map_err(|e| Error::io("create copied file", &target, e))?;
            std::io::copy(&mut input, &mut output)
                .map_err(|e| Error::io("copy file", entry.path(), e))?;
            output
                .sync_all()
                .map_err(|e| Error::io("sync copied file", &target, e))?;
        } else {
            return Err(Error::Invalid(format!(
                "{} is a link or special file; copy refused",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

fn cleanup_stage(stage: &Path) -> Result<()> {
    match fs::symlink_metadata(stage) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::io("inspect staging directory", stage, e)),
        Ok(meta) if !meta.file_type().is_dir() => {
            return Err(Error::Invalid(
                "staging entry is not a real directory; data preserved".into(),
            ));
        }
        Ok(_) => {}
    }
    // Preflight before deleting anything. Never follow symlinks or recurse.
    let mut files = Vec::new();
    let mut directories = Vec::new();
    for entry in fs::read_dir(stage).map_err(|e| Error::io("read staging directory", stage, e))? {
        let entry = entry.map_err(|e| Error::io("read staged entry", stage, e))?;
        let kind = entry
            .file_type()
            .map_err(|e| Error::io("inspect staged entry", entry.path(), e))?;
        if entry.file_name() == "instance.toml" && kind.is_file() {
            files.push(entry.path());
        } else if entry.file_name() == "minecraft" && kind.is_dir() {
            let first = fs::read_dir(entry.path())
                .map_err(|e| Error::io("inspect staged game directory", entry.path(), e))?
                .next()
                .transpose()
                .map_err(|e| Error::io("read staged game entry", entry.path(), e))?;
            if first.is_some() {
                return Err(Error::Invalid(
                    "nonempty staged game directory; data preserved for manual recovery".into(),
                ));
            }
            directories.push(entry.path());
        } else {
            return Err(Error::Invalid(
                "unexpected staged content; data preserved for manual recovery".into(),
            ));
        }
    }
    for path in files {
        fs::remove_file(&path).map_err(|e| Error::io("remove uncommitted metadata", path, e))?;
    }
    for path in directories {
        fs::remove_dir(&path).map_err(|e| Error::io("remove empty staged directory", path, e))?;
    }
    fs::remove_dir(stage).map_err(|e| Error::io("remove empty transaction", stage, e))?;
    if let Some(parent) = stage.parent() {
        storage::sync_directory(parent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_duplicate_and_delete_are_safe_and_recoverable() -> Result<()> {
        let t = tempfile::tempdir().map_err(|e| Error::io("tempdir", "t", e))?;
        let store = InstanceStore::new(t.path().join("instances"));
        store.create(&store.plan("a", Some("Alpha"), "1.20.1")?)?;
        let game = t.path().join("instances/a/minecraft");
        fs::create_dir_all(game.join("saves/World")).map_err(|e| Error::io("mk", "t", e))?;
        fs::write(game.join("saves/World/level.dat"), "w").map_err(|e| Error::io("w", "t", e))?;
        fs::write(t.path().join("instances/a/.prism-installation.json"), "{}")
            .map_err(|e| Error::io("w", "t", e))?;
        assert_eq!(store.rename("a", "Renamed 世界")?.name, "Renamed 世界");
        let c = crate::downloads::Cancellation::default();
        let copy = store.duplicate("a", "b", None, &c)?;
        assert_eq!(
            (copy.id.as_str(), copy.name.as_str()),
            ("b", "Renamed 世界")
        );
        assert!(
            t.path()
                .join("instances/b/minecraft/saves/World/level.dat")
                .is_file()
        );
        assert!(
            !t.path()
                .join("instances/b/.prism-installation.json")
                .exists(),
            "launcher state not copied"
        );
        assert!(
            store.duplicate("a", "b", None, &c).is_err(),
            "never overwrites"
        );
        // dev.8 review: the modpack record is kept, pending and running
        // sources are refused.
        let a = t.path().join("instances/a");
        fs::create_dir_all(a.join(".prism")).map_err(|e| Error::io("mk", "t", e))?;
        fs::write(a.join(".prism/modpack.json"), "{\"pack\":1}")
            .map_err(|e| Error::io("w", "t", e))?;
        store.duplicate("a", "d", None, &c)?;
        assert_eq!(
            fs::read_to_string(t.path().join("instances/d/.prism/modpack.json"))
                .map_err(|e| Error::io("r", "t", e))?,
            "{\"pack\":1}"
        );
        store.delete("d", true)?;
        fs::write(a.join(".prism/modpack-pending"), "").map_err(|e| Error::io("w", "t", e))?;
        assert!(
            store.duplicate("a", "e", None, &c).is_err(),
            "pending refused"
        );
        fs::remove_file(a.join(".prism/modpack-pending")).map_err(|e| Error::io("rm", "t", e))?;
        let running = storage::FileLock::acquire(&a.join(".prism-process.lock"))?;
        assert!(
            store.duplicate("a", "e", None, &c).is_err(),
            "running game refused"
        );
        running.finish(Ok(()))?;
        assert!(!t.path().join("instances/e").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", game.join("link"))
                .map_err(|e| Error::io("ln", "t", e))?;
            assert!(
                store.duplicate("a", "c", None, &c).is_err(),
                "links refused"
            );
            assert!(!t.path().join("instances/c").exists());
            assert!(
                fs::read_dir(t.path().join("instances/.prism-transactions"))
                    .map_err(|e| Error::io("r", "t", e))?
                    .next()
                    .is_none()
            );
            fs::remove_file(game.join("link")).map_err(|e| Error::io("rm", "t", e))?;
        }
        assert!(store.delete("b", false).is_err());
        store.delete("b", true)?;
        assert!(!t.path().join("instances/b").exists() && t.path().join("instances/a").exists());
        // A crash after detaching is finished by recovery.
        fs::create_dir_all(
            t.path()
                .join("instances/.prism-transactions/delete-zz/minecraft"),
        )
        .map_err(|e| Error::io("mk", "t", e))?;
        assert_eq!(store.recover()?, ["zz"]);
        let lock = storage::FileLock::acquire(&t.path().join("instances/a/.prism-operation.lock"))?;
        assert!(
            store.delete("a", true).is_err(),
            "busy instance is never deleted"
        );
        lock.finish(Ok(()))?;
        Ok(())
    }

    #[test]
    fn rejects_traversal_and_device_names() {
        for id in [
            "",
            "../escape",
            "/absolute",
            "a/b",
            "a\\b",
            ".",
            "..",
            "CON",
            "nul",
            "com1",
            "lpt9",
            "a:b",
            "-bad",
            "with space",
        ] {
            assert!(validate_id(id).is_err(), "accepted {id}");
        }
        assert!(validate_id("survival-2_test").is_ok());
    }

    #[test]
    fn create_list_info_and_duplicate_are_consistent() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let store = InstanceStore::new(dir.path().join("space Unicode 世界"));
        assert!(store.list()?.is_empty());
        let planned = store.plan("survival", Some("世界 Survival"), "1.21.1")?;
        assert!(!store.root().exists());
        store.create(&planned)?;
        assert_eq!(store.get("survival")?.name, "世界 Survival");
        assert_eq!(store.list()?.len(), 1);
        assert!(store.create(&planned).is_err());
        assert!(store.plan("survival", None, "1.21.1").is_err());
        Ok(())
    }

    #[test]
    fn incomplete_and_mismatched_metadata_are_errors() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let store = InstanceStore::new(dir.path().to_owned());
        let mut planned = store.plan("survival", None, "1.21.1")?;
        store.create(&planned)?;
        planned.id = "different".into();
        let path = dir.path().join("survival/instance.toml");
        std::fs::write(
            &path,
            toml::to_string(&planned).map_err(|_| Error::Invalid("serialize test".into()))?,
        )
        .map_err(|e| Error::io("write test", &path, e))?;
        assert!(store.list().is_err());
        std::fs::remove_file(&path).map_err(|e| Error::io("remove test metadata", &path, e))?;
        assert!(store.list().is_err());
        assert!(dir.path().join("survival").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_instances_and_metadata() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let store = InstanceStore::new(dir.path().join("instances"));
        std::fs::create_dir_all(store.root())
            .map_err(|e| Error::io("create test store", store.root(), e))?;
        std::os::unix::fs::symlink(dir.path(), store.root().join("linked"))
            .map_err(|e| Error::io("symlink test", dir.path(), e))?;
        assert!(store.get("linked").is_err());
        assert!(store.list().is_err());
        let linked_file = dir.path().join("linked-file");
        std::os::unix::fs::symlink(dir.path().join("absent"), &linked_file)
            .map_err(|e| Error::io("symlink test", &linked_file, e))?;
        assert!(storage::read_document(&linked_file).is_err());
        Ok(())
    }

    #[test]
    fn listing_is_alphabetical_with_deterministic_ties() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let store = InstanceStore::new(dir.path().join("instances"));
        for (id, name) in [("z", "Beta"), ("b", "Alpha"), ("a", "Alpha")] {
            store.create(&store.plan(id, Some(name), "1.21.1")?)?;
        }
        let ids: Vec<_> = store
            .list()?
            .into_iter()
            .map(|instance| instance.id)
            .collect();
        assert_eq!(ids, ["a", "b", "z"]);
        Ok(())
    }

    #[test]
    fn injected_failure_cleans_every_uncommitted_stage()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        for failure in [
            CreateStep::Staged,
            CreateStep::GameDirectory,
            CreateStep::MetadataOpened,
            CreateStep::MetadataSynced,
        ] {
            let dir = tempfile::tempdir()?;
            let store = InstanceStore::new(dir.path().join("instances"));
            let instance = store.plan("survival", None, "1.21.1")?;
            let result = store.create_with(&instance, |step| {
                if step == failure {
                    Err(Error::Invalid("injected operation failure".into()))
                } else {
                    Ok(())
                }
            });
            assert!(result.is_err());
            assert!(!store.root().join("survival").exists());
            assert!(store.list()?.is_empty());
            assert!(store.recover()?.is_empty());
            store.create(&instance)?;
            assert_eq!(store.get("survival")?.id, "survival");
        }
        Ok(())
    }

    #[test]
    fn recovery_preserves_unexpected_user_content_and_legacy_directories()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = InstanceStore::new(dir.path().join("instances"));
        let stage = store.root().join(TRANSACTIONS).join("create-survival");
        storage::ensure_directory(&stage.join("minecraft"))?;
        fs::write(stage.join("instance.toml"), "partial")?;
        fs::write(stage.join("minecraft/world-data"), "preserve me")?;
        assert!(store.recover().is_err());
        assert_eq!(fs::read_to_string(stage.join("instance.toml"))?, "partial");
        assert_eq!(
            fs::read_to_string(stage.join("minecraft/world-data"))?,
            "preserve me"
        );
        fs::remove_file(stage.join("minecraft/world-data"))?;
        assert_eq!(store.recover()?, ["survival"]);
        storage::ensure_directory(&store.root().join("legacy"))?;
        assert!(store.recover()?.is_empty());
        assert!(store.root().join("legacy").exists());
        assert!(store.list().is_err());
        Ok(())
    }

    #[test]
    fn invalid_metadata_fields_and_encoding_are_rejected()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = InstanceStore::new(dir.path().join("instances"));
        let instance = store.plan("survival", None, "1.21.1")?;
        store.create(&instance)?;
        let path = store.root().join("survival/instance.toml");
        for bytes in [
            b"".as_slice(),
            b"broken = [",
            &[0xff],
            b"schema_version = 999",
            b"token = 'never-print-this-value'",
        ] {
            fs::write(&path, bytes)?;
            let error = store
                .get("survival")
                .err()
                .ok_or("accepted invalid metadata")?;
            assert!(!error.to_string().contains("never-print-this-value"));
            assert_eq!(fs::read(&path)?, bytes);
        }
        for mutate in [0, 1, 2, 3] {
            let mut bad = instance.clone();
            match mutate {
                0 => bad.schema_version = 2,
                1 => bad.name = "\x1b[31munsafe".into(),
                2 => bad.minecraft_version = "../escape".into(),
                _ => bad.id = "other".into(),
            }
            fs::write(&path, toml::to_string(&bad)?)?;
            assert!(store.get("survival").is_err());
        }
        Ok(())
    }

    // Test-only subprocess entry point. Production has no failpoint environment variables.
    #[test]
    fn interruption_worker() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let Some(root) = std::env::var_os("PRISM_TEST_CREATION_ROOT") else {
            return Ok(());
        };
        let target = std::env::var("PRISM_TEST_CREATION_STEP")?;
        let store = InstanceStore::new(PathBuf::from(&root).join("instances"));
        let instance = store.plan("survival", None, "1.21.1")?;
        store.create_with(&instance, |step| {
            if format!("{step:?}") == target {
                if step == CreateStep::MetadataOpened {
                    let path = store
                        .root()
                        .join(TRANSACTIONS)
                        .join("create-survival/instance.toml");
                    fs::write(&path, "schema_version =")
                        .map_err(|e| Error::io("inject partial metadata", path, e))?;
                }
                let ready = PathBuf::from(&root).join("ready");
                fs::write(&ready, "ready")
                    .map_err(|e| Error::io("write test synchronization", ready, e))?;
                loop {
                    std::thread::park();
                }
            }
            Ok(())
        })?;
        Err("worker did not reach interruption point".into())
    }

    #[test]
    fn killed_creator_is_recovered_before_retry()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::{
            process::{Command, Stdio},
            time::{Duration, Instant},
        };
        for step in [
            "Staged",
            "GameDirectory",
            "MetadataOpened",
            "MetadataSynced",
            "Published",
        ] {
            let root = tempfile::tempdir()?;
            let mut child = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "instances::tests::interruption_worker",
                    "--nocapture",
                ])
                .env("PRISM_TEST_CREATION_ROOT", root.path())
                .env("PRISM_TEST_CREATION_STEP", step)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let start = Instant::now();
            while !root.path().join("ready").exists() && start.elapsed() < Duration::from_secs(5) {
                if child.try_wait()?.is_some() {
                    return Err(format!("interruption worker exited early at {step}").into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let ready = root.path().join("ready").exists();
            child.kill()?;
            child.wait()?;
            assert!(ready, "worker timed out at {step}");
            let store = InstanceStore::new(root.path().join("instances"));
            if step == "Published" {
                assert_eq!(store.list()?.len(), 1);
                assert!(store.recover()?.is_empty());
            } else {
                assert!(store.list()?.is_empty());
                assert_eq!(store.recover()?, ["survival"]);
                store.create(&store.plan("survival", None, "1.21.1")?)?;
            }
            assert_eq!(store.get("survival")?.id, "survival");
            assert!(store.recover()?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn readers_only_see_complete_commits() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("instances");
        let writer_path = path.clone();
        let writer = std::thread::spawn(move || -> Result<()> {
            let store = InstanceStore::new(writer_path);
            for i in 0..20 {
                store.create(&store.plan(&format!("instance-{i}"), None, "1.21.1")?)?;
            }
            Ok(())
        });
        let store = InstanceStore::new(path);
        while !writer.is_finished() {
            for record in store.list()? {
                record.validate()?;
            }
        }
        writer.join().map_err(|_| "writer panicked")??;
        assert_eq!(store.list()?.len(), 20);
        Ok(())
    }

    #[test]
    fn live_writer_lock_prevents_recovery_and_duplicate_creation()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let store = InstanceStore::new(root.path().join("instances"));
        storage::ensure_directory(store.root())?;
        let lock = storage::FileLock::acquire(&store.root().join(LOCK))?;
        let instance = store.plan("survival", None, "1.21.1")?;
        assert!(matches!(store.create(&instance), Err(Error::Busy { .. })));
        assert!(matches!(store.recover(), Err(Error::Busy { .. })));
        assert!(store.list()?.is_empty());
        lock.finish(Ok(()))?;
        store.create(&instance)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn late_destination_is_never_replaced() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let store = InstanceStore::new(root.path().join("instances"));
        let instance = store.plan("survival", None, "1.21.1")?;
        let destination = store.root().join("survival");
        let result = store.create_with(&instance, |step| {
            if step == CreateStep::MetadataSynced {
                fs::create_dir(&destination)
                    .map_err(|e| Error::io("inject racing destination", &destination, e))?;
            }
            Ok(())
        });
        assert!(result.is_err());
        assert!(destination.is_dir());
        assert_eq!(fs::read_dir(destination)?.count(), 0);
        assert!(store.recover()?.is_empty());
        Ok(())
    }
}
