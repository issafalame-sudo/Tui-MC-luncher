//! Whole-modpack updates (and rollback to the previous pack version).
//!
//! The plan compares the installed pack record with a new verified archive:
//! downloads and overrides are classified as added / removed / changed.
//! Files the user modified (edited overrides, replaced or removed downloads,
//! mods updated through content management) and user-added files are kept
//! and reported. Worlds, screenshots and anything the pack never installed
//! are never touched. Removals and replacements require explicit consent.
//! The change is applied through a journal (`.prism/modpack-transaction.json`)
//! whose removal is the commit point; interrupted updates are rolled back.
use super::*;

/// A pack's loader requirement (`None` = Vanilla).
pub type Loader = Option<(LoaderKind, String)>;

#[derive(Debug, Clone, Serialize)]
pub struct PackUpdate {
    pub from_version: String,
    pub to_version: String,
    pub name: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
    pub unchanged: usize,
    pub overrides_added: Vec<String>,
    pub overrides_changed: Vec<String>,
    pub overrides_removed: Vec<String>,
    /// Kept because the user changed them since installation.
    pub kept_user_changes: Vec<String>,
    /// Files in mods/ that the pack never installed (kept).
    pub user_added_mods: Vec<String>,
    pub minecraft_change: Option<(String, String)>,
    pub loader_change: Option<(Loader, Loader)>,
    /// True when files would be removed or replaced (consent required).
    pub destructive: bool,
    /// SHA-1 of the archive the plan was made from.
    pub archive_sha1: String,
    #[serde(skip)]
    pub plan: PackPlan,
}

fn file_intact(path: &Path, sha1: &str, size: u64, cancel: &Cancellation) -> bool {
    files::fingerprint(path, cancel).is_ok_and(|p| p.sha1 == sha1 && p.size == size)
}

/// Compare the installed pack with `archive` (a verified `.mrpack`).
pub fn plan_update(
    store: &InstanceStore,
    id: &str,
    archive: &Path,
    optional: &[String],
    cancel: &Cancellation,
) -> Result<PackUpdate> {
    let old = record(store, id)?.ok_or_else(|| {
        Error::Invalid(format!("instance '{id}' was not installed from a modpack"))
    })?;
    let new = plan(archive, optional, cancel)?;
    let game = store.root().join(id).join("minecraft");
    let old_files: BTreeMap<&str, &PlannedFile> =
        old.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let new_files: BTreeMap<&str, &PlannedFile> = new
        .files
        .iter()
        .filter(|f| f.selected)
        .map(|f| (f.path.as_str(), f))
        .collect();
    // Files managed through content management (e.g. updated with
    // `mod update`) are the user's choice: never "user added", and pack
    // files they replaced are reported as updated by the user.
    let mut managed_files = BTreeSet::new();
    let mut managed_projects = BTreeMap::new();
    for kind in [
        ContentKind::Mod,
        ContentKind::Shader,
        ContentKind::ResourcePack,
    ] {
        for e in content::read_record(store, id, kind)?.entries {
            managed_files.insert(format!("{}/{}", kind.dir(), e.filename));
            managed_projects.insert(e.project_id.clone(), e.version_number.clone());
        }
    }
    let user_updated = |f: &PlannedFile| {
        modrinth::cdn_ids(&f.url).and_then(|(p, v)| {
            managed_projects
                .get(&p)
                .filter(|current| **current != v)
                .cloned()
        })
    };
    let mut u = PackUpdate {
        from_version: old.version_id.clone(),
        to_version: new.version_id.clone(),
        name: new.name.clone(),
        added: Vec::new(),
        removed: Vec::new(),
        changed: Vec::new(),
        unchanged: 0,
        overrides_added: Vec::new(),
        overrides_changed: Vec::new(),
        overrides_removed: Vec::new(),
        kept_user_changes: Vec::new(),
        user_added_mods: Vec::new(),
        minecraft_change: (old.minecraft != new.minecraft)
            .then(|| (old.minecraft.clone(), new.minecraft.clone())),
        loader_change: (old.loader != new.loader).then(|| (old.loader.clone(), new.loader.clone())),
        destructive: false,
        archive_sha1: files::fingerprint(archive, cancel)?.sha1,
        plan: new.clone(),
    };
    for (path, f) in &new_files {
        match old_files.get(path) {
            None => {
                if std::fs::symlink_metadata(game.join(path)).is_ok() {
                    u.kept_user_changes
                        .push(format!("{path} (exists, not from the pack)"));
                } else {
                    u.added.push((*path).to_owned());
                }
            }
            Some(o) if o.sha1 == f.sha1 => u.unchanged += 1,
            Some(o) => {
                if file_intact(&game.join(path), &o.sha1, o.size, cancel) {
                    u.changed.push((*path).to_owned());
                } else if let Some(v) = user_updated(o) {
                    u.kept_user_changes
                        .push(format!("{path} (you updated it to {v}; kept)"));
                } else {
                    u.kept_user_changes
                        .push(format!("{path} (changed since installation)"));
                }
            }
        }
    }
    for (path, o) in &old_files {
        if !new_files.contains_key(path) {
            if file_intact(&game.join(path), &o.sha1, o.size, cancel) {
                u.removed.push((*path).to_owned());
            } else if let Some(v) = user_updated(o) {
                u.kept_user_changes.push(format!(
                    "{path} (dropped by the pack; you updated it to {v}; kept)"
                ));
            } else {
                u.kept_user_changes.push(format!(
                    "{path} (dropped by the pack, changed locally: kept)"
                ));
            }
        }
    }
    // Overrides: compare against the new archive's entries.
    let file = storage::open_regular(archive, false)?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("not a ZIP modpack"))?;
    archives::validate_archive(&mut zip, MRPACK_LIMITS, cancel)?;
    let old_overrides: BTreeMap<&str, &OverrideFile> =
        old.overrides.iter().map(|o| (o.path.as_str(), o)).collect();
    for rel in &new.overrides {
        let entry = override_entry(&mut zip, rel);
        let bytes = archives::read_entry(&mut zip, &entry, MRPACK_LIMITS.max_entry_bytes)?;
        let new_sha = crate::downloads::sha1_hex(&bytes);
        match old_overrides.get(rel.as_str()) {
            Some(o) if o.sha1 == new_sha => u.unchanged += 1,
            Some(o) => {
                if file_intact(&game.join(rel), &o.sha1, o.size, cancel) {
                    u.overrides_changed.push(rel.clone());
                } else {
                    u.kept_user_changes
                        .push(format!("{rel} (edited configuration kept)"));
                }
            }
            None => {
                if std::fs::symlink_metadata(game.join(rel)).is_ok() {
                    u.kept_user_changes
                        .push(format!("{rel} (exists, not from the pack)"));
                } else {
                    u.overrides_added.push(rel.clone());
                }
            }
        }
    }
    for (rel, o) in &old_overrides {
        if !new.overrides.iter().any(|n| n == rel) {
            if file_intact(&game.join(rel), &o.sha1, o.size, cancel) {
                u.overrides_removed.push((*rel).to_owned());
            } else {
                u.kept_user_changes
                    .push(format!("{rel} (edited configuration kept)"));
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(game.join("mods")) {
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                !n.starts_with('.') && (n.ends_with(".jar") || n.ends_with(".jar.disabled"))
            })
            .filter(|n| {
                let base = n.trim_end_matches(".disabled");
                !old_files.contains_key(format!("mods/{base}").as_str())
                    && !new_files.contains_key(format!("mods/{base}").as_str())
                    && !managed_files.contains(&format!("mods/{base}"))
            })
            .collect();
        names.sort();
        u.user_added_mods = names;
    }
    u.destructive = !(u.removed.is_empty()
        && u.changed.is_empty()
        && u.overrides_changed.is_empty()
        && u.overrides_removed.is_empty());
    Ok(u)
}

fn override_entry(zip: &mut zip::ZipArchive<std::fs::File>, rel: &str) -> String {
    let client = format!("client-overrides/{rel}");
    if zip.by_name(&client).is_ok() {
        client
    } else {
        format!("overrides/{rel}")
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    schema: u32,
    previous_record: ModpackRecord,
    content_records: Vec<(ContentKind, Option<content::ContentRecord>)>,
    moved: Vec<String>,
    added: Vec<(String, String, u64)>,
}
fn journal_path(root: &Path) -> PathBuf {
    root.join(".prism/modpack-transaction.json")
}
fn backup(root: &Path) -> PathBuf {
    root.join(".prism/modpack-backup")
}

/// Roll back an interrupted pack update (run under the instance lock).
pub fn recover(store: &InstanceStore, id: &str) -> Result<bool> {
    recover_root(&store.root().join(id))
}
/// Root-based form used by [`content::recover_instance`].
pub fn recover_root(root: &Path) -> Result<bool> {
    let root = root.to_path_buf();
    let j: Journal = match files::read_json(&journal_path(&root)) {
        Ok(j) => j,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    let game = root.join("minecraft");
    let cancel = Cancellation::default();
    for (rel, sha1, size) in j.added.iter().rev() {
        let p = game.join(safe_pack_path(rel)?);
        if file_intact(&p, sha1, *size, &cancel) {
            std::fs::remove_file(&p).map_err(|e| Error::io("roll back added file", &p, e))?;
        }
    }
    let mut unrestored = false;
    for rel in j.moved.iter().rev() {
        let (from, to) = (backup(&root).join(safe_pack_path(rel)?), game.join(rel));
        if from.exists() {
            if to.exists() {
                unrestored = true;
                continue;
            }
            if let Some(parent) = to.parent() {
                storage::ensure_directory(parent)?;
            }
            std::fs::rename(&from, &to).map_err(|e| Error::io("restore pack file", &to, e))?;
        }
    }
    for (kind, rec) in &j.content_records {
        let path = game.join(kind.dir()).join(if *kind == ContentKind::Mod {
            ".prism-mods.json"
        } else {
            ".prism-content.json"
        });
        match rec {
            Some(r) => files::json(&path, r)?,
            None => match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::io("remove uncommitted record", &path, e)),
            },
        }
    }
    files::json(&root.join(".prism/modpack.json"), &j.previous_record)?;
    std::fs::remove_file(journal_path(&root))
        .map_err(|e| Error::io("remove pack journal", journal_path(&root), e))?;
    content::preserve_or_remove_backup(&backup(&root), unrestored)?;
    tracing::warn!(root = %root.display(), "rolled back an interrupted modpack update");
    Ok(true)
}

/// Apply a planned update. Files are fetched and verified first; nothing
/// in the instance changes before every new file is in the cache. Minecraft
/// version changes are refused (an instance's Minecraft version is fixed);
/// loader changes are applied by the caller before calling this.
pub async fn apply_update(
    store: &InstanceStore,
    downloads: &DownloadManager,
    id: &str,
    update: &PackUpdate,
    consent: bool,
    cancel: &Cancellation,
) -> Result<ModpackRecord> {
    let _cache = downloads.cache_lease()?;
    if let Some((from, to)) = &update.minecraft_change {
        return Err(Error::Invalid(format!(
            "the new pack version needs Minecraft {to} (installed {from}); create a new instance with `modpack install` instead; nothing changed"
        )));
    }
    if update.destructive && !consent {
        return Err(Error::Invalid(
            "this update removes or replaces pack files; confirm with --yes after reviewing the plan".into(),
        ));
    }
    fetch(downloads, &update.plan, false, cancel).await?;
    let root = store.root().join(id);
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = async {
        // Both journals (pack and content) are recovered first.
        content::recover_instance(&root)?;
        let old = record(store, id)?.ok_or(Error::Unsupported("modpack record vanished"))?;
        if old.version_id != update.from_version {
            return Err(Error::Invalid(
                "the pack changed since this plan was made; plan again".into(),
            ));
        }
        let archive = downloads
            .import_local(&update.plan.archive, "modpack/archive", cancel)
            .await?;
        // The archive must be the one that was planned.
        if archive.sha1 != update.archive_sha1 {
            return Err(Error::Invalid(
                "the pack archive changed since this plan was made; plan again".into(),
            ));
        }
        // Re-check the plan under the lock: files may have changed while it
        // waited for confirmation (e.g. a game wrote its config on exit, or
        // a loader install ran in between).
        let game_dir = root.join("minecraft");
        for rel in update.removed.iter().chain(&update.changed) {
            let o = old
                .files
                .iter()
                .find(|f| &f.path == rel)
                .ok_or(Error::Unsupported("plan does not match the record"))?;
            if !file_intact(&game_dir.join(rel), &o.sha1, o.size, cancel) {
                return Err(Error::Invalid(format!(
                    "{rel} changed since the plan was made; nothing changed, plan again"
                )));
            }
        }
        for rel in update
            .overrides_changed
            .iter()
            .chain(&update.overrides_removed)
        {
            let o = old
                .overrides
                .iter()
                .find(|f| &f.path == rel)
                .ok_or(Error::Unsupported("plan does not match the record"))?;
            if !file_intact(&game_dir.join(rel), &o.sha1, o.size, cancel) {
                return Err(Error::Invalid(format!(
                    "{rel} was edited since the plan was made; nothing changed, plan again"
                )));
            }
        }
        for rel in update.added.iter().chain(&update.overrides_added) {
            if std::fs::symlink_metadata(game_dir.join(rel)).is_ok() {
                return Err(Error::Invalid(format!(
                    "{rel} appeared since the plan was made; nothing changed, plan again"
                )));
            }
        }
        // The same archive again is a no-op: in particular it must not
        // replace the rollback target with the current version.
        if archive.sha1 == old.archive.sha1 {
            return Ok(old);
        }
        let game = root.join("minecraft");
        let kinds = [
            ContentKind::Mod,
            ContentKind::Shader,
            ContentKind::ResourcePack,
        ];
        let mut content_records = Vec::new();
        for k in kinds {
            let exists = content::content_dir(store, id, k)
                .join(if k == ContentKind::Mod {
                    ".prism-mods.json"
                } else {
                    ".prism-content.json"
                })
                .exists();
            content_records.push((
                k,
                exists
                    .then(|| content::read_record(store, id, k))
                    .transpose()?,
            ));
        }
        let moved: Vec<String> = update
            .removed
            .iter()
            .chain(&update.changed)
            .chain(&update.overrides_changed)
            .chain(&update.overrides_removed)
            .cloned()
            .collect();
        let mut journal = Journal {
            schema: 1,
            previous_record: old.clone(),
            content_records,
            moved: moved.clone(),
            added: Vec::new(),
        };
        let new_by_path: BTreeMap<&str, &PlannedFile> = update
            .plan
            .files
            .iter()
            .map(|f| (f.path.as_str(), f))
            .collect();
        // Expected hashes of every file the update writes; a file enters the
        // journal only once it has actually been written.
        let mut expected: BTreeMap<String, (String, u64)> = BTreeMap::new();
        for rel in update.added.iter().chain(&update.changed) {
            let f = new_by_path[rel.as_str()];
            expected.insert(rel.clone(), (f.sha1.clone(), f.size));
        }
        // Override hashes are known only after extraction; record them by
        // reading the entries now (bounded) so rollback can verify them.
        let file = storage::open_regular(&downloads.object_path(&archive.sha1)?, false)?;
        let mut zip =
            zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("archive unreadable"))?;
        archives::validate_archive(&mut zip, MRPACK_LIMITS, cancel)?;
        for rel in update
            .overrides_added
            .iter()
            .chain(&update.overrides_changed)
        {
            let entry = override_entry(&mut zip, rel);
            let bytes = archives::read_entry(&mut zip, &entry, MRPACK_LIMITS.max_entry_bytes)?;
            expected.insert(
                rel.clone(),
                (crate::downloads::sha1_hex(&bytes), bytes.len() as u64),
            );
        }
        storage::ensure_directory(&root.join(".prism"))?;
        if backup(&root).exists() {
            files::remove_owned_tree(&backup(&root))?;
        }
        files::json(&journal_path(&root), &journal)?;
        let outcome: Result<ModpackRecord> = async {
            for rel in &moved {
                let to = backup(&root).join(rel);
                if let Some(parent) = to.parent() {
                    storage::ensure_directory(parent)?;
                }
                std::fs::rename(game.join(rel), &to)
                    .map_err(|e| Error::io("move pack file aside", game.join(rel), e))?;
            }
            for rel in update.added.iter().chain(&update.changed) {
                let f = new_by_path[rel.as_str()];
                let a = Artifact {
                    url: f.url.clone(),
                    sha1: f.sha1.clone(),
                    size: f.size,
                };
                let cached = downloads.obtain(&a, true, cancel).await?;
                // Journal first (rollback removes it only if its hash matches,
                // and its absence was verified under the lock), then write.
                let (h, n) = expected
                    .get(rel)
                    .cloned()
                    .ok_or(Error::Unsupported("planned file without an expected hash"))?;
                journal.added.push((rel.clone(), h, n));
                files::json(&journal_path(&root), &journal)?;
                files::materialize(&cached, &game.join(rel), &a, cancel).await?;
            }
            for rel in update
                .overrides_added
                .iter()
                .chain(&update.overrides_changed)
            {
                let entry = override_entry(&mut zip, rel);
                // Journal first (absence verified under the lock; rollback
                // removes the file only if its hash matches), then extract.
                let (h, n) = expected
                    .get(rel)
                    .cloned()
                    .ok_or(Error::Unsupported("planned file without an expected hash"))?;
                journal.added.push((rel.clone(), h, n));
                files::json(&journal_path(&root), &journal)?;
                archives::extract_entry(
                    &mut zip,
                    &entry,
                    &game.join(rel),
                    MRPACK_LIMITS.max_entry_bytes,
                    cancel,
                )?;
            }
            // Managed content: drop entries of removed/replaced pack files,
            // register the new ones (user-updated entries are untouched).
            let replaced: Vec<&PlannedFile> = update
                .removed
                .iter()
                .chain(&update.changed)
                .filter_map(|r| old.files.iter().find(|f| &f.path == r))
                .collect();
            for k in kinds {
                let mut rec = content::read_record(store, id, k)?;
                rec.entries
                    .retain(|e| !replaced.iter().any(|f| f.sha1 == e.sha1));
                for rel in update.added.iter().chain(&update.changed) {
                    let f = new_by_path[rel.as_str()];
                    let Some(name) = rel.strip_prefix(&format!("{}/", k.dir())) else {
                        continue;
                    };
                    let Some((project, version)) = modrinth::cdn_ids(&f.url) else {
                        continue;
                    };
                    if name.contains('/') || rec.entries.iter().any(|e| e.project_id == project) {
                        continue;
                    }
                    rec.entries.push(InstalledContent {
                        provider: "modrinth".into(),
                        project_id: project,
                        slug: String::new(),
                        title: String::new(),
                        version_id: version.clone(),
                        version_number: version,
                        version_type: String::new(),
                        date_published: String::new(),
                        filename: name.into(),
                        sha1: f.sha1.clone(),
                        sha512: f.sha512.clone(),
                        size: f.size,
                        url: f.url.clone(),
                        enabled: true,
                        dependency: false,
                        pinned: false,
                        dependencies_known: false,
                        dependencies: Vec::new(),
                        history: Vec::new(),
                    });
                }
                if !rec.entries.is_empty() || content::content_dir(store, id, k).exists() {
                    rec.entries.sort_by(|a, b| a.project_id.cmp(&b.project_id));
                    rec.schema = content::RECORD_SCHEMA;
                    files::json(
                        &content::content_dir(store, id, k).join(if k == ContentKind::Mod {
                            ".prism-mods.json"
                        } else {
                            ".prism-content.json"
                        }),
                        &rec,
                    )?;
                }
            }
            // Record what the pack ships (not the current, possibly edited
            // file), so user edits stay detectable by later updates.
            let mut overrides = Vec::new();
            for rel in &update.plan.overrides {
                let entry = override_entry(&mut zip, rel);
                let bytes = archives::read_entry(&mut zip, &entry, MRPACK_LIMITS.max_entry_bytes)?;
                overrides.push(OverrideFile {
                    path: rel.clone(),
                    sha1: crate::downloads::sha1_hex(&bytes),
                    size: bytes.len() as u64,
                });
            }
            let new_record = ModpackRecord {
                schema: 1,
                name: update.plan.name.clone(),
                version_id: update.plan.version_id.clone(),
                minecraft: update.plan.minecraft.clone(),
                loader: update.plan.loader.clone(),
                project_id: old.project_id.clone(),
                modrinth_version: old.modrinth_version.clone(),
                archive: archive.clone(),
                files: update
                    .plan
                    .files
                    .iter()
                    .filter(|f| f.selected)
                    .cloned()
                    .collect(),
                overrides,
                previous_archive: Some(old.archive.clone()),
            };
            files::json(&record_path(store, id), &new_record)?;
            Ok(new_record)
        }
        .await;
        match outcome {
            Ok(r) => {
                std::fs::remove_file(journal_path(&root))
                    .map_err(|e| Error::io("commit pack update", journal_path(&root), e))?;
                if let Err(e) = files::remove_owned_tree(&backup(&root)) {
                    tracing::warn!(error = %e, "pack updated; backup cleanup deferred");
                }
                Ok(r)
            }
            Err(e) => match recover(store, id) {
                Ok(_) => Err(e),
                Err(c) => Err(Error::Cleanup {
                    operation: e.to_string(),
                    cleanup: c.to_string(),
                }),
            },
        }
    }
    .await;
    lock.finish(result)
}

/// The previous pack archive (verified cache) for `modpack rollback`.
pub fn previous_archive(
    store: &InstanceStore,
    downloads: &DownloadManager,
    id: &str,
) -> Result<PathBuf> {
    let r = record(store, id)?.ok_or_else(|| {
        Error::Invalid(format!("instance '{id}' was not installed from a modpack"))
    })?;
    let a = r
        .previous_archive
        .ok_or_else(|| Error::Invalid("no previous pack version is recorded".into()))?;
    let p = downloads.object_path(&a.sha1)?;
    if !file_intact(&p, &a.sha1, a.size, &Cancellation::default()) {
        return Err(Error::Invalid(
            "the previous pack archive is no longer in the cache".into(),
        ));
    }
    Ok(p)
}
