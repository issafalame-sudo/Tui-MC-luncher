//! Modrinth modpacks (`.mrpack`, format version 1).
//!
//! Spec: https://support.modrinth.com/en/articles/8802351 (read 2026-11-29).
//! `modrinth.index.json` lists downloads (path relative to the instance's
//! game directory, required `sha1` + `sha512`, `fileSize`, optional
//! client/server `env`), and `dependencies` (`minecraft`, `forge`,
//! `neoforge`, `fabric-loader`, `quilt-loader`). `overrides/` is applied
//! first and `client-overrides/` on top. Download hosts are limited to the
//! spec's allow-list. Every path is validated; links, special entries,
//! bombs, duplicate or conflicting paths and unknown dependencies are
//! refused before anything is written. Nothing in a pack is executed.
//! Allow-listed URLs that redirect (GitHub release assets) are followed by
//! the download manager's bounded, validated redirect policy (HTTPS only,
//! allow-listed storage hosts, public addresses); hashes are verified as
//! for any other download.
use crate::{
    Error, Result,
    archives::{self, ArchiveLimits},
    content::{self, ContentKind, InstalledContent},
    downloads::{Artifact, Cancellation, DownloadManager},
    files,
    instances::InstanceStore,
    loaders::LoaderKind,
    modrinth, storage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub const MRPACK_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 100_000,
    max_entry_bytes: 512 * 1024 * 1024,
    max_total_bytes: 2048 * 1024 * 1024,
    max_ratio: 500,
};
const MAX_INDEX: u64 = 8 * 1024 * 1024;
const MAX_FILES: usize = 4096;
pub const ALLOWED_HOSTS: &[&str] = &[
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];
const RESERVED: &[&str] = &["instance.toml"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    pub format_version: u32,
    pub game: String,
    pub version_id: String,
    pub name: String,
    #[serde(default)]
    pub summary: Option<String>,
    pub files: Vec<IndexFile>,
    pub dependencies: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexFile {
    pub path: String,
    pub hashes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<Env>,
    pub downloads: Vec<String>,
    pub file_size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Env {
    pub client: String,
    pub server: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedFile {
    pub path: String,
    pub url: String,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
    pub optional: bool,
    pub selected: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct PackPlan {
    pub archive: PathBuf,
    pub name: String,
    pub version_id: String,
    pub summary: Option<String>,
    pub minecraft: String,
    pub loader: Option<(LoaderKind, String)>,
    pub files: Vec<PlannedFile>,
    /// Final override paths (client-overrides already applied on top).
    pub overrides: Vec<String>,
    pub download_bytes: u64,
    pub skipped: Vec<String>,
    pub notes: Vec<String>,
}

fn loader_key(key: &str) -> Option<LoaderKind> {
    match key {
        "fabric-loader" => Some(LoaderKind::Fabric),
        "quilt-loader" => Some(LoaderKind::Quilt),
        "forge" => Some(LoaderKind::Forge),
        "neoforge" => Some(LoaderKind::NeoForge),
        _ => None,
    }
}
pub fn dependency_key(kind: LoaderKind) -> &'static str {
    match kind {
        LoaderKind::Fabric => "fabric-loader",
        LoaderKind::Quilt => "quilt-loader",
        LoaderKind::Forge => "forge",
        LoaderKind::NeoForge => "neoforge",
    }
}

/// A path inside the game directory: portable, relative, no traversal,
/// no drive prefix, not launcher-owned.
pub fn safe_pack_path(path: &str) -> Result<String> {
    let bad = path.is_empty()
        || path.len() > 512
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.contains('\\')
        || path.as_bytes().get(1) == Some(&b':')
        || path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == ".." || p.starts_with(".prism"))
        || path.chars().any(char::is_control)
        || RESERVED.contains(&path);
    if bad {
        return Err(Error::Invalid(format!(
            "unsafe modpack path {path:?}; pack refused"
        )));
    }
    crate::minecraft::safe_relative_path(path)?;
    Ok(path.to_owned())
}
fn check_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| Error::Invalid("invalid modpack download URL".into()))?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !parsed
            .host_str()
            .is_some_and(|h| ALLOWED_HOSTS.contains(&h))
    {
        return Err(Error::Invalid(format!(
            "modpack download URL is not an HTTPS URL on the allowed hosts ({}): {url}",
            ALLOWED_HOSTS.join(", ")
        )));
    }
    Ok(())
}

/// Validate a pack archive and build an installation plan. `optional`
/// selects optional client files by path (`all` selects every one).
pub fn plan(archive_path: &Path, optional: &[String], cancel: &Cancellation) -> Result<PackPlan> {
    let file = storage::open_regular(archive_path, false)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("not a ZIP modpack"))?;
    let names = archives::validate_archive(&mut archive, MRPACK_LIMITS, cancel)?;
    if !names.iter().any(|n| n == "modrinth.index.json") {
        return Err(Error::Invalid(
            "archive has no modrinth.index.json; not an .mrpack".into(),
        ));
    }
    let bytes = archives::read_entry(&mut archive, "modrinth.index.json", MAX_INDEX)?;
    let index: Index = serde_json::from_slice(&bytes).map_err(|_| {
        Error::Invalid("modrinth.index.json is invalid or misses required fields".into())
    })?;
    if index.format_version != 1 {
        return Err(Error::Unsupported(
            "unsupported .mrpack formatVersion (only 1 is defined)",
        ));
    }
    if index.game != "minecraft" {
        return Err(Error::Invalid("modpack game is not minecraft".into()));
    }
    let minecraft = index
        .dependencies
        .get("minecraft")
        .cloned()
        .ok_or_else(|| Error::Invalid("modpack declares no minecraft dependency".into()))?;
    let mut loader = None;
    for (k, v) in &index.dependencies {
        if k == "minecraft" {
            continue;
        }
        let kind = loader_key(k).ok_or_else(|| {
            Error::Invalid(format!(
                "modpack requires unknown component {k:?}; it cannot be satisfied safely"
            ))
        })?;
        if loader.replace((kind, v.clone())).is_some() {
            return Err(Error::Invalid(
                "modpack declares more than one mod loader".into(),
            ));
        }
    }
    if index.files.len() > MAX_FILES {
        return Err(Error::Unsupported("modpack lists more than 4096 files"));
    }
    let mut seen = BTreeSet::new();
    let mut planned = Vec::new();
    let mut skipped = Vec::new();
    let mut notes = Vec::new();
    for f in &index.files {
        let path = safe_pack_path(&f.path)?;
        if !seen.insert(path.to_ascii_lowercase()) {
            return Err(Error::Invalid(format!(
                "modpack lists {path} twice; pack refused"
            )));
        }
        let sha1 = f
            .hashes
            .get("sha1")
            .map(|h| h.to_ascii_lowercase())
            .unwrap_or_default();
        let sha512 = f
            .hashes
            .get("sha512")
            .map(|h| h.to_ascii_lowercase())
            .unwrap_or_default();
        crate::downloads::validate_sha1(&sha1)
            .map_err(|_| Error::Invalid(format!("{path}: sha1 missing or malformed")))?;
        modrinth::validate_sha512(&sha512)?;
        let client = f.env.as_ref().map_or("required", |e| e.client.as_str());
        match client {
            "unsupported" => {
                skipped.push(format!("{path} (server-only)"));
                continue;
            }
            "required" | "optional" => {}
            other => {
                return Err(Error::Invalid(format!(
                    "{path}: unknown env value {other:?}"
                )));
            }
        }
        if f.downloads.is_empty() {
            return Err(Error::Invalid(format!("{path}: no download URL")));
        }
        for u in &f.downloads {
            check_url(u)?;
        }
        let is_optional = client == "optional";
        let selected = !is_optional || optional.iter().any(|o| o == "all" || *o == path);
        if is_optional && !selected {
            skipped.push(format!("{path} (optional, not selected)"));
        }
        planned.push(PlannedFile {
            url: f.downloads[0].clone(),
            path,
            sha1,
            sha512,
            size: f.file_size,
            optional: is_optional,
            selected,
        });
    }
    for o in optional {
        if o != "all" && !planned.iter().any(|p| &p.path == o && p.optional) {
            return Err(Error::Invalid(format!(
                "{o} is not an optional file of this pack"
            )));
        }
    }
    // Overrides: overrides/ then client-overrides/ on top.
    let mut overrides: BTreeMap<String, String> = BTreeMap::new();
    for prefix in ["overrides/", "client-overrides/"] {
        for n in &names {
            if let Some(rel) = n.strip_prefix(prefix)
                && !rel.is_empty()
                && !n.ends_with('/')
            {
                overrides.insert(safe_pack_path(rel)?, n.clone());
            }
        }
    }
    for rel in overrides.keys() {
        if seen.contains(&rel.to_ascii_lowercase()) {
            return Err(Error::Invalid(format!(
                "{rel} is both downloaded and overridden; conflicting pack refused"
            )));
        }
        // A file cannot also be a directory prefix of another entry.
        if overrides.keys().any(|o| o.starts_with(&format!("{rel}/"))) {
            return Err(Error::Invalid(format!(
                "{rel} is both a file and a directory"
            )));
        }
    }
    if planned
        .iter()
        .any(|p| !p.url.starts_with("https://cdn.modrinth.com/"))
    {
        notes.push(
            "some files are hosted outside the Modrinth CDN (GitHub/GitLab); redirects are followed only to allow-listed storage hosts, and every file is hash-verified"
                .into(),
        );
    }
    let download_bytes = planned.iter().filter(|p| p.selected).map(|p| p.size).sum();
    Ok(PackPlan {
        archive: archive_path.to_owned(),
        name: index
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect(),
        version_id: index
            .version_id
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect(),
        summary: index.summary,
        minecraft,
        loader,
        files: planned,
        overrides: overrides.into_keys().collect(),
        download_bytes,
        skipped,
        notes,
    })
}

/// Fetch every selected file into the verified cache and check SHA-512.
/// Runs before the instance exists, so a failure creates nothing.
pub async fn fetch(
    downloads: &DownloadManager,
    plan: &PackPlan,
    offline: bool,
    cancel: &Cancellation,
) -> Result<()> {
    let artifacts: Vec<Artifact> = plan
        .files
        .iter()
        .filter(|f| f.selected)
        .map(|f| Artifact {
            url: f.url.clone(),
            sha1: f.sha1.clone(),
            size: f.size,
        })
        .collect();
    if !offline {
        downloads.fetch_many(artifacts.clone(), cancel).await?;
    }
    for (a, f) in artifacts
        .iter()
        .zip(plan.files.iter().filter(|f| f.selected))
    {
        let path = downloads.obtain(a, true, cancel).await?;
        if content::sha512_file(&path, cancel)? != f.sha512 {
            return Err(Error::Integrity {
                path,
                reason: "modpack file SHA-512 mismatch",
            });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverrideFile {
    pub path: String,
    pub sha1: String,
    pub size: u64,
}
/// `.prism/modpack.json`: what the pack installed, for verify/repair/update.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModpackRecord {
    pub schema: u32,
    pub name: String,
    pub version_id: String,
    pub minecraft: String,
    pub loader: Option<(LoaderKind, String)>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub modrinth_version: Option<String>,
    /// Verified-cache copy of the archive (for offline override repair).
    pub archive: Artifact,
    pub files: Vec<PlannedFile>,
    pub overrides: Vec<OverrideFile>,
    /// Archive of the version installed before the last pack update.
    #[serde(default)]
    pub previous_archive: Option<Artifact>,
}
fn record_path(store: &InstanceStore, id: &str) -> PathBuf {
    store.root().join(id).join(".prism/modpack.json")
}
fn pending_path(store: &InstanceStore, id: &str) -> PathBuf {
    store.root().join(id).join(".prism/modpack-pending")
}
pub fn record(store: &InstanceStore, id: &str) -> Result<Option<ModpackRecord>> {
    store.get(id)?;
    match files::read_json::<ModpackRecord>(&record_path(store, id)) {
        Ok(r) if r.schema == 1 => Ok(Some(r)),
        Ok(_) => Err(Error::Unsupported(
            "modpack record from a newer TUI MC Launcher",
        )),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Mark a freshly created instance as an incomplete modpack installation.
/// Only instances carrying this marker may be abandoned automatically.
pub fn mark_pending(store: &InstanceStore, id: &str) -> Result<()> {
    let p = pending_path(store, id);
    storage::ensure_directory(p.parent().ok_or(Error::Unsupported("path"))?)?;
    storage::create_document(&p, "modpack installation in progress\n")
}
pub fn clear_pending(store: &InstanceStore, id: &str) -> Result<()> {
    let p = pending_path(store, id);
    std::fs::remove_file(&p).map_err(|e| Error::io("complete modpack installation", &p, e))?;
    storage::sync_directory(p.parent().ok_or(Error::Unsupported("path"))?)
}
pub fn is_pending(store: &InstanceStore, id: &str) -> bool {
    std::fs::symlink_metadata(pending_path(store, id)).is_ok()
}
/// Remove an instance whose modpack installation never completed. Refuses
/// any instance without the pending marker (user data is never deleted).
pub fn abandon(store: &InstanceStore, id: &str) -> Result<()> {
    store.get(id)?;
    if !is_pending(store, id) {
        return Err(Error::Invalid(format!(
            "instance '{id}' is not an incomplete modpack installation; nothing removed"
        )));
    }
    // Same path as a confirmed delete: locked, detached atomically, then
    // removed, so no concurrent operation sees a half-deleted tree.
    store.delete(id, true)
}
pub fn pending(store: &InstanceStore) -> Result<Vec<String>> {
    Ok(store
        .list()?
        .into_iter()
        .map(|i| i.id)
        .filter(|id| is_pending(store, id))
        .collect())
}

/// Write the pack's files and overrides into a new, pending instance and
/// record what was installed. Files under `mods/`, `shaderpacks/` and
/// `resourcepacks/` with Modrinth CDN URLs become managed content.
pub async fn install(
    store: &InstanceStore,
    downloads: &DownloadManager,
    id: &str,
    plan: &PackPlan,
    source: Option<(String, String)>,
    cancel: &Cancellation,
) -> Result<ModpackRecord> {
    let _cache = downloads.cache_lease()?;
    if !is_pending(store, id) {
        return Err(Error::Invalid(
            "modpack content goes only into a new pending instance".into(),
        ));
    }
    let root = store.root().join(id);
    let game = root.join("minecraft");
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = async {
        let archive = downloads
            .import_local(&plan.archive, "modpack/archive", cancel)
            .await?;
        for f in plan.files.iter().filter(|f| f.selected) {
            let a = Artifact {
                url: f.url.clone(),
                sha1: f.sha1.clone(),
                size: f.size,
            };
            let cached = downloads.obtain(&a, true, cancel).await?;
            let to = game.join(&f.path);
            if std::fs::symlink_metadata(&to).is_ok() {
                return Err(Error::Invalid(format!("{} already exists", f.path)));
            }
            files::materialize(&cached, &to, &a, cancel).await?;
        }
        // Overrides stream straight from the verified archive copy.
        let cached_archive = downloads.object_path(&archive.sha1)?;
        let file = storage::open_regular(&cached_archive, false)?;
        let mut zip = zip::ZipArchive::new(file)
            .map_err(|_| Error::Unsupported("modpack archive unreadable"))?;
        archives::validate_archive(&mut zip, MRPACK_LIMITS, cancel)?;
        let mut overrides = Vec::new();
        for rel in &plan.overrides {
            let entry = if zip.by_name(&format!("client-overrides/{rel}")).is_ok() {
                format!("client-overrides/{rel}")
            } else {
                format!("overrides/{rel}")
            };
            let to = game.join(rel);
            archives::extract_entry(&mut zip, &entry, &to, MRPACK_LIMITS.max_entry_bytes, cancel)?;
            let print = files::fingerprint(&to, cancel)?;
            overrides.push(OverrideFile {
                path: rel.clone(),
                sha1: print.sha1,
                size: print.size,
            });
        }
        // Managed content records.
        for kind in [
            ContentKind::Mod,
            ContentKind::Shader,
            ContentKind::ResourcePack,
        ] {
            let mut record = content::read_record(store, id, kind)?;
            for f in plan.files.iter().filter(|f| f.selected) {
                let Some(name) = f.path.strip_prefix(&format!("{}/", kind.dir())) else {
                    continue;
                };
                if name.contains('/') {
                    continue;
                }
                let Some((project, version)) = modrinth::cdn_ids(&f.url) else {
                    continue;
                };
                record.entries.push(InstalledContent {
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
            if !record.entries.is_empty() {
                record
                    .entries
                    .sort_by(|a, b| a.project_id.cmp(&b.project_id));
                record.entries.dedup_by(|a, b| a.project_id == b.project_id);
                record.schema = content::RECORD_SCHEMA;
                files::json(
                    &content::content_dir(store, id, kind).join(if kind == ContentKind::Mod {
                        ".prism-mods.json"
                    } else {
                        ".prism-content.json"
                    }),
                    &record,
                )?;
            }
        }
        let record = ModpackRecord {
            schema: 1,
            name: plan.name.clone(),
            version_id: plan.version_id.clone(),
            minecraft: plan.minecraft.clone(),
            loader: plan.loader.clone(),
            project_id: source.as_ref().map(|s| s.0.clone()),
            modrinth_version: source.map(|s| s.1),
            archive,
            files: plan.files.iter().filter(|f| f.selected).cloned().collect(),
            overrides,
            previous_archive: None,
        };
        files::json(&record_path(store, id), &record)?;
        Ok(record)
    }
    .await;
    lock.finish(result)
}

#[derive(Debug, Clone, Serialize)]
pub struct Verification {
    pub ok: usize,
    /// Pack files deliberately replaced or removed through content management.
    pub superseded: Vec<String>,
    pub repaired: Vec<String>,
    pub damaged: Vec<String>,
    pub modified_overrides: Vec<String>,
}
/// Verify pack files; with `repair`, restore damaged downloads from the
/// cache (or network unless `offline`) and, with `overrides`, restore
/// modified override files from the cached archive. User edits to
/// overrides are reported, never reverted without `overrides`.
pub async fn verify(
    store: &InstanceStore,
    downloads: &DownloadManager,
    id: &str,
    repair: bool,
    overrides: bool,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Verification> {
    let record = record(store, id)?.ok_or_else(|| {
        Error::Invalid(format!("instance '{id}' was not installed from a modpack"))
    })?;
    let root = store.root().join(id);
    let game = root.join("minecraft");
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = async {
        // Finish rolling back interrupted transactions first.
        content::recover_instance(&root)?;
        let mut v = Verification {
            ok: 0,
            superseded: Vec::new(),
            repaired: Vec::new(),
            damaged: Vec::new(),
            modified_overrides: Vec::new(),
        };
        // Current managed state, to tell updates/removals from damage.
        let mut managed: BTreeMap<String, Option<String>> = BTreeMap::new();
        for kind in [
            ContentKind::Mod,
            ContentKind::Shader,
            ContentKind::ResourcePack,
        ] {
            let entries = content::read_record(store, id, kind)?.entries;
            for f in record
                .files
                .iter()
                .filter(|f| f.path.starts_with(&format!("{}/", kind.dir())))
            {
                if let Some((project, _)) = modrinth::cdn_ids(&f.url) {
                    let current = entries
                        .iter()
                        .find(|e| e.project_id == project)
                        .map(|e| e.version_id.clone());
                    managed.insert(f.path.clone(), current);
                }
            }
        }
        for f in &record.files {
            let a = Artifact {
                url: f.url.clone(),
                sha1: f.sha1.clone(),
                size: f.size,
            };
            let path = game.join(safe_pack_path(&f.path)?);
            // Managed content may have been updated or disabled since.
            if crate::downloads::verify_file(&path, &a, cancel).await? {
                v.ok += 1;
                continue;
            }
            if std::fs::symlink_metadata(&path).is_err()
                && std::fs::symlink_metadata(format!("{}.disabled", path.display())).is_ok()
            {
                v.ok += 1;
                continue;
            }
            if let (Some(current), Some((_, version))) =
                (managed.get(&f.path), modrinth::cdn_ids(&f.url))
                && current.as_deref() != Some(version.as_str())
            {
                v.superseded.push(f.path.clone());
                continue;
            }
            if repair {
                let cached = downloads.obtain(&a, offline, cancel).await?;
                if content::sha512_file(&cached, cancel)? != f.sha512 {
                    return Err(Error::Integrity {
                        path: cached,
                        reason: "modpack file SHA-512 mismatch; not restored",
                    });
                }
                files::materialize(&cached, &path, &a, cancel).await?;
                v.repaired.push(f.path.clone());
            } else {
                v.damaged.push(f.path.clone());
            }
        }
        let mut zip = None;
        for o in &record.overrides {
            let path = game.join(safe_pack_path(&o.path)?);
            let intact = files::fingerprint(&path, cancel)
                .is_ok_and(|p| p.sha1 == o.sha1 && p.size == o.size);
            if intact {
                v.ok += 1;
                continue;
            }
            if !(repair && overrides) {
                v.modified_overrides.push(o.path.clone());
                continue;
            }
            if zip.is_none() {
                let cached = downloads.obtain(&record.archive, true, cancel).await?;
                let mut z = zip::ZipArchive::new(storage::open_regular(&cached, false)?)
                    .map_err(|_| Error::Unsupported("cached modpack archive unreadable"))?;
                archives::validate_archive(&mut z, MRPACK_LIMITS, cancel)?;
                zip = Some(z);
            }
            let z = zip.as_mut().ok_or(Error::Unsupported("archive"))?;
            let entry = if z.by_name(&format!("client-overrides/{}", o.path)).is_ok() {
                format!("client-overrides/{}", o.path)
            } else {
                format!("overrides/{}", o.path)
            };
            if std::fs::symlink_metadata(&path).is_ok() {
                std::fs::remove_file(&path).map_err(|e| Error::io("replace override", &path, e))?;
            }
            archives::extract_entry(z, &entry, &path, MRPACK_LIMITS.max_entry_bytes, cancel)?;
            v.repaired.push(o.path.clone());
        }
        Ok(v)
    }
    .await;
    lock.finish(result)
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub output: PathBuf,
    pub files: usize,
    pub overrides: usize,
    /// Content not exported: unmanaged/local files may not be redistributable.
    pub excluded: Vec<String>,
}
/// Export an instance as `.mrpack`: managed Modrinth content is referenced
/// by URL and hashes (never embedded); `include` paths (relative to the game
/// directory, e.g. `config`, `options.txt`) become `overrides/`.
pub fn export(
    store: &InstanceStore,
    id: &str,
    output: &Path,
    name: &str,
    version_id: &str,
    include: &[String],
    cancel: &Cancellation,
) -> Result<ExportReport> {
    let instance = store.get(id)?;
    let loader = crate::installation::loader(&store.root().join(id))?;
    let mut dependencies =
        BTreeMap::from([("minecraft".to_owned(), instance.minecraft_version.clone())]);
    if let Some(l) = &loader {
        dependencies.insert(dependency_key(l.kind).into(), l.version.clone());
    }
    let mut index_files = Vec::new();
    let mut excluded = Vec::new();
    let game = store.root().join(id).join("minecraft");
    for kind in [
        ContentKind::Mod,
        ContentKind::Shader,
        ContentKind::ResourcePack,
    ] {
        for e in content::read_record(store, id, kind)?.entries {
            if e.provider != "modrinth" || check_url(&e.url).is_err() {
                excluded.push(format!(
                    "{}/{} (not from Modrinth; may not be redistributable)",
                    kind.dir(),
                    e.filename
                ));
                continue;
            }
            if !e.enabled {
                excluded.push(format!("{}/{} (disabled)", kind.dir(), e.filename));
                continue;
            }
            index_files.push(IndexFile {
                path: format!("{}/{}", kind.dir(), e.filename),
                hashes: BTreeMap::from([
                    ("sha1".into(), e.sha1.clone()),
                    ("sha512".into(), e.sha512.clone()),
                ]),
                env: None,
                downloads: vec![e.url.clone()],
                file_size: e.size,
            });
        }
    }
    let index = Index {
        format_version: 1,
        game: "minecraft".into(),
        version_id: version_id.into(),
        name: name.into(),
        summary: None,
        files: index_files,
        dependencies,
    };
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !output.to_string_lossy().ends_with(".mrpack") {
        return Err(Error::Invalid("output must end with .mrpack".into()));
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".prism-export-")
        .tempfile_in(parent)
        .map_err(|e| Error::io("create export", parent, e))?;
    let mut overrides = 0;
    {
        let mut w = zip::ZipWriter::new(temp.as_file_mut());
        let options = zip::write::SimpleFileOptions::default();
        w.start_file("modrinth.index.json", options)
            .map_err(|_| Error::Unsupported("cannot write export archive"))?;
        serde_json::to_writer_pretty(&mut w, &index)
            .map_err(|_| Error::Unsupported("cannot write index"))?;
        let mut budget = (20_000usize, 1024u64 * 1024 * 1024);
        for inc in include {
            let rel = safe_pack_path(inc.trim_end_matches('/'))?;
            let top = rel.split('/').next().unwrap_or("");
            if ["mods", "shaderpacks", "resourcepacks", "saves"].contains(&top) {
                return Err(Error::Invalid(format!(
                    "{top}/ cannot be exported as overrides (content is referenced, worlds are private); nothing written"
                )));
            }
            overrides += add_tree(&mut w, &game, &rel, &mut budget, cancel)?;
        }
        w.finish()
            .map_err(|_| Error::Unsupported("cannot finish export archive"))?;
    }
    temp.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync export", output, e))?;
    temp.persist_noclobber(output)
        .map_err(|e| Error::io("publish export without replacing", output, e.error))?;
    Ok(ExportReport {
        output: output.to_owned(),
        files: index.files.len(),
        overrides,
        excluded,
    })
}
fn add_tree<W: std::io::Write + std::io::Seek>(
    w: &mut zip::ZipWriter<W>,
    game: &Path,
    rel: &str,
    budget: &mut (usize, u64),
    cancel: &Cancellation,
) -> Result<usize> {
    cancel.check()?;
    let path = game.join(rel);
    let meta =
        std::fs::symlink_metadata(&path).map_err(|e| Error::io("inspect export path", &path, e))?;
    if meta.file_type().is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(&path)
            .map_err(|e| Error::io("read export directory", &path, e))?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        names.sort();
        let mut n = 0;
        for name in names {
            n += add_tree(w, game, &format!("{rel}/{name}"), budget, cancel)?;
        }
        return Ok(n);
    }
    if !meta.file_type().is_file() {
        return Err(Error::Invalid(format!(
            "{rel} is a link or special file; export refused"
        )));
    }
    safe_pack_path(rel)?;
    if budget.0 == 0 || meta.len() > budget.1 {
        return Err(Error::Unsupported(
            "export overrides exceed 20000 files or 1 GiB",
        ));
    }
    budget.0 -= 1;
    budget.1 -= meta.len();
    let mut f = storage::open_regular(&path, false)?;
    w.start_file(
        format!("overrides/{rel}"),
        zip::write::SimpleFileOptions::default(),
    )
    .map_err(|_| Error::Unsupported("cannot write export entry"))?;
    std::io::copy(&mut f, w).map_err(|e| Error::io("export file", &path, e))?;
    Ok(1)
}

mod update;
pub use update::{
    PackUpdate, apply_update, plan_update, previous_archive, recover as recover_update,
    recover_root as update_recover_root,
};

#[cfg(test)]
mod tests;
