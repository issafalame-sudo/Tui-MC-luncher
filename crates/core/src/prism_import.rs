//! Read-only discovery and isolated import of Prism Launcher instances.
//!
//! Format (verified on a real Prism Launcher 9.x Flatpak instance and the
//! Prism source conventions, 2026-11-29): `<instance>/instance.cfg` (INI,
//! `[General]`: `name`, `InstanceType=OneSix`, memory/JVM overrides,
//! command overrides), `mmc-pack.json` (`formatVersion` 1, `components[]`
//! with `uid`/`version`: `net.minecraft`, `net.fabricmc.fabric-loader`,
//! `org.quiltmc.quilt-loader`, `net.minecraftforge`, `net.neoforged`, and
//! dependency components such as `org.lwjgl3`/`net.fabricmc.intermediary`),
//! the game directory `minecraft/` (older: `.minecraft/`), and packwiz-style
//! metadata `mods/.index/*.pw.toml` for Prism-managed mods.
//!
//! The source is never modified. Commands (`PreLaunchCommand`,
//! `WrapperCommand`, `PostExitCommand`), Java paths and accounts are not
//! imported; Prism keeps accounts globally, and they are never read. Links
//! and special files are skipped and reported. Caches and logs are excluded.
use crate::{
    Error, Result,
    content::{self, ContentKind, DependencyRef, InstalledContent},
    downloads::Cancellation,
    files,
    instances::InstanceStore,
    loaders::LoaderKind,
    modrinth, storage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const MAX_CFG: u64 = 256 * 1024;
const MAX_INDEX: u64 = 64 * 1024;
/// Top-level game-directory entries never imported (caches, logs, Prism state).
pub const EXCLUDED: &[&str] = &[
    "logs",
    "crash-reports",
    "debug",
    ".mixin.out",
    ".fabric",
    ".quilt",
    ".cache",
    "downloads",
    "command_history.txt",
    "usercache.json",
    "realms_persistence.json",
];

#[derive(Debug, Clone, Serialize)]
pub struct PrismInstance {
    pub folder: String,
    pub path: PathBuf,
    pub name: String,
    pub minecraft: Option<String>,
    pub loader: Option<(LoaderKind, String)>,
    pub unsupported_components: Vec<String>,
    pub game_dir: Option<PathBuf>,
    pub settings: ImportedSettings,
    /// Things that will not be imported, with reasons.
    pub notes: Vec<String>,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportedSettings {
    pub min_ram_mib: Option<u32>,
    pub max_ram_mib: Option<u32>,
    pub jvm_args: Vec<String>,
    pub total_time_played_seconds: Option<u64>,
}

/// Default Prism Launcher instance roots (native and Flatpak), if present.
pub fn default_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    if let Some(d) = data {
        out.push(d.join("PrismLauncher/instances"));
    }
    if let Some(h) = home {
        out.push(h.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher/instances"));
    }
    out.retain(|p| p.is_dir());
    out
}

fn read_small(path: &Path, max: u64) -> Result<Option<String>> {
    let f = match storage::open_regular(path, false) {
        Ok(f) => f,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(f, max + 1), &mut bytes)
        .map_err(|e| Error::io("read Prism file", path, e))?;
    if bytes.len() as u64 > max {
        return Err(Error::Invalid(format!(
            "{} exceeds its size limit",
            path.display()
        )));
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// `[General]` keys of a Qt-style INI file (quotes and `\"` unescaped).
pub fn parse_cfg(text: &str) -> BTreeMap<String, String> {
    let mut section = String::new();
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') && l.ends_with(']') {
            section = l[1..l.len() - 1].to_owned();
            continue;
        }
        if section != "General" || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .map(|x| x.replace("\\\"", "\"").replace("\\\\", "\\"))
                .unwrap_or_else(|| v.to_owned());
            out.insert(k.trim().to_owned(), v);
        }
    }
    out
}

fn loader_uid(uid: &str) -> Option<LoaderKind> {
    match uid {
        "net.fabricmc.fabric-loader" => Some(LoaderKind::Fabric),
        "org.quiltmc.quilt-loader" => Some(LoaderKind::Quilt),
        "net.minecraftforge" => Some(LoaderKind::Forge),
        "net.neoforged" => Some(LoaderKind::NeoForge),
        _ => None,
    }
}
/// Dependency components Prism adds automatically; TUI MC Launcher resolves them itself.
const IMPLIED: &[&str] = &[
    "org.lwjgl",
    "org.lwjgl3",
    "net.fabricmc.intermediary",
    "org.quiltmc.hashed",
];

pub fn inspect(path: &Path) -> Result<PrismInstance> {
    let folder = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::Invalid("invalid Prism instance folder".into()))?
        .to_owned();
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Error::Invalid(
            "Prism instance folder is a symlink; refused".into(),
        ));
    }
    let cfg = read_small(&path.join("instance.cfg"), MAX_CFG)?.ok_or_else(|| {
        Error::Invalid(format!(
            "{folder} has no instance.cfg; not a Prism instance"
        ))
    })?;
    let cfg = parse_cfg(&cfg);
    let mut notes = Vec::new();
    if cfg.get("InstanceType").is_some_and(|t| t != "OneSix") {
        notes.push(format!(
            "InstanceType {} is not the modern OneSix format",
            cfg["InstanceType"]
        ));
    }
    let mut minecraft = None;
    let mut loader = None;
    let mut unsupported = Vec::new();
    match read_small(&path.join("mmc-pack.json"), MAX_CFG)? {
        Some(text) => {
            #[derive(Deserialize)]
            struct Pack {
                #[serde(rename = "formatVersion")]
                format_version: u32,
                components: Vec<Component>,
            }
            #[derive(Deserialize)]
            struct Component {
                uid: String,
                #[serde(default)]
                version: Option<String>,
            }
            let pack: Pack = serde_json::from_str(&text)
                .map_err(|_| Error::Invalid("mmc-pack.json is invalid".into()))?;
            if pack.format_version != 1 {
                notes.push(format!(
                    "mmc-pack.json formatVersion {} is not 1",
                    pack.format_version
                ));
            }
            for c in pack.components {
                let version = c.version.unwrap_or_default();
                if c.uid == "net.minecraft" {
                    minecraft = Some(version);
                } else if let Some(k) = loader_uid(&c.uid) {
                    loader = Some((k, version));
                } else if !IMPLIED.contains(&c.uid.as_str()) {
                    unsupported.push(format!("{} {version}", c.uid));
                }
            }
        }
        None => notes.push("no mmc-pack.json; Minecraft version unknown".into()),
    }
    for (dir, what) in [
        ("patches", "custom component patches"),
        ("jarmods", "jar mods"),
    ] {
        if std::fs::read_dir(path.join(dir)).is_ok_and(|mut d| d.next().is_some()) {
            unsupported.push(format!("{what} ({dir}/)"));
        }
    }
    for key in ["PreLaunchCommand", "WrapperCommand", "PostExitCommand"] {
        if cfg.get(key).is_some_and(|v| !v.is_empty()) {
            notes.push(format!(
                "{key} is not imported (commands are never executed)"
            ));
        }
    }
    if cfg.get("JavaPath").is_some_and(|v| !v.is_empty()) {
        notes.push(
            "JavaPath is not imported; TUI MC Launcher selects Java from Minecraft metadata".into(),
        );
    }
    let game_dir = ["minecraft", ".minecraft"]
        .iter()
        .map(|d| path.join(d))
        .find(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir()));
    let num = |k: &str| cfg.get(k).and_then(|v| v.trim().parse::<u64>().ok());
    let mut settings = ImportedSettings {
        total_time_played_seconds: num("totalTimePlayed"),
        ..ImportedSettings::default()
    };
    if cfg.get("OverrideMemory").is_some_and(|v| v == "true") {
        settings.min_ram_mib = num("MinMemAlloc").and_then(|n| u32::try_from(n).ok());
        settings.max_ram_mib = num("MaxMemAlloc").and_then(|n| u32::try_from(n).ok());
    }
    if cfg.get("OverrideJavaArgs").is_some_and(|v| v == "true")
        && let Some(args) = cfg.get("JvmArgs")
    {
        settings.jvm_args = args.split_whitespace().map(str::to_owned).collect();
    }
    Ok(PrismInstance {
        name: cfg.get("name").cloned().unwrap_or_else(|| folder.clone()),
        folder,
        path: path.to_owned(),
        minecraft,
        loader,
        unsupported_components: unsupported,
        game_dir,
        settings,
        notes,
    })
}

/// List instances under the given roots (default roots when empty).
pub fn discover(roots: &[PathBuf]) -> Result<Vec<PrismInstance>> {
    let roots = if roots.is_empty() {
        default_roots()
    } else {
        roots.to_vec()
    };
    let mut out = Vec::new();
    for root in roots {
        let entries =
            std::fs::read_dir(&root).map_err(|e| Error::io("read Prism instances", &root, e))?;
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join("instance.cfg").is_file() {
                match inspect(&e.path()) {
                    Ok(i) => out.push(i),
                    Err(err) => tracing::warn!(error = %err, "skipped unreadable Prism instance"),
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Preview {
    pub files: u64,
    pub bytes: u64,
    pub mods: u64,
    pub saves: u64,
    pub excluded: Vec<String>,
    pub skipped_links: Vec<String>,
    pub managed_mods: usize,
}
fn walk(
    dir: &Path,
    rel: &str,
    top: bool,
    exclude_saves: bool,
    p: &mut Preview,
    visit: &mut dyn FnMut(&Path, &str) -> Result<()>,
    cancel: &Cancellation,
) -> Result<()> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| Error::io("read Prism directory", dir, e))?
        .flatten()
        .collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        cancel.check()?;
        let Ok(name) = e.file_name().into_string() else {
            p.skipped_links.push(format!("{rel}<non-UTF-8 name>"));
            continue;
        };
        let child = format!("{rel}{name}");
        // `.prism*` names are launcher-owned in TUI MC Launcher (records, locks,
        // journals): a source copy must never inject them.
        if (top && (EXCLUDED.contains(&name.as_str()) || (exclude_saves && name == "saves")))
            || child == "mods/.index"
            || name.starts_with(".prism")
        {
            p.excluded.push(child);
            continue;
        }
        let kind = e
            .file_type()
            .map_err(|err| Error::io("inspect entry", e.path(), err))?;
        if kind.is_dir() {
            if top && name == "saves" {
                p.saves = std::fs::read_dir(e.path())
                    .map(|d| d.count() as u64)
                    .unwrap_or(0);
            }
            visit(&e.path(), &format!("{child}/"))?;
            walk(
                &e.path(),
                &format!("{child}/"),
                false,
                exclude_saves,
                p,
                visit,
                cancel,
            )?;
        } else if kind.is_file() {
            let len = e
                .metadata()
                .map_err(|err| Error::io("inspect file", e.path(), err))?
                .len();
            p.files += 1;
            p.bytes += len;
            if rel == "mods/" && name.ends_with(".jar") {
                p.mods += 1;
            }
            visit(&e.path(), &child)?;
        } else {
            p.skipped_links.push(child);
        }
    }
    Ok(())
}

/// Read-only summary of what an import would copy.
pub fn preview(
    instance: &PrismInstance,
    exclude_saves: bool,
    cancel: &Cancellation,
) -> Result<Preview> {
    let game = instance
        .game_dir
        .as_ref()
        .ok_or_else(|| Error::Invalid("Prism instance has no game directory".into()))?;
    let mut p = Preview::default();
    walk(
        game,
        "",
        true,
        exclude_saves,
        &mut p,
        &mut |_, _| Ok(()),
        cancel,
    )?;
    p.managed_mods = index_entries(game).len();
    Ok(p)
}

#[derive(Debug, Clone, Deserialize)]
struct PwToml {
    filename: String,
    #[serde(default)]
    name: String,
    download: PwDownload,
    #[serde(default)]
    update: Option<PwUpdate>,
    #[serde(rename = "x-prismlauncher-version-number", default)]
    version_number: Option<String>,
    #[serde(rename = "x-prismlauncher-release-type", default)]
    release_type: Option<String>,
    /// `None` when Prism recorded no dependency information.
    #[serde(rename = "x-prismlauncher-dependencies", default)]
    dependencies: Option<Vec<PwDependency>>,
}
#[derive(Debug, Clone, Deserialize)]
struct PwDownload {
    #[serde(default)]
    url: Option<String>,
    hash: String,
    #[serde(rename = "hash-format")]
    hash_format: String,
}
#[derive(Debug, Clone, Deserialize)]
struct PwUpdate {
    #[serde(default)]
    modrinth: Option<PwModrinth>,
}
#[derive(Debug, Clone, Deserialize)]
struct PwModrinth {
    #[serde(rename = "mod-id")]
    mod_id: String,
    version: String,
}
#[derive(Debug, Clone, Deserialize)]
struct PwDependency {
    #[serde(rename = "addonId")]
    addon_id: String,
    #[serde(rename = "type")]
    kind: String,
}
fn index_entries(game: &Path) -> Vec<PwToml> {
    let dir = game.join("mods/.index");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        if e.file_type().is_ok_and(|t| t.is_file())
            && e.file_name().to_string_lossy().ends_with(".pw.toml")
            && let Ok(Some(text)) = read_small(&e.path(), MAX_INDEX)
            && let Ok(entry) = toml::from_str::<PwToml>(&text)
        {
            out.push(entry);
        }
    }
    out.sort_by(|a, b| a.filename.cmp(&b.filename));
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportReport {
    pub id: String,
    pub preview: Preview,
    pub registered_mods: usize,
    pub launch_settings: bool,
    pub notes: Vec<String>,
}

/// Copy a Prism instance into a new pending instance `id` (created by the
/// caller with [`crate::mrpack::mark_pending`]). The caller installs the
/// loader and clears the marker; on failure it abandons the instance.
pub fn import(
    store: &InstanceStore,
    id: &str,
    instance: &PrismInstance,
    exclude_saves: bool,
    cancel: &Cancellation,
) -> Result<ImportReport> {
    if !crate::mrpack::is_pending(store, id) {
        return Err(Error::Invalid(
            "imports go only into a new pending instance".into(),
        ));
    }
    let game = instance
        .game_dir
        .clone()
        .ok_or_else(|| Error::Invalid("Prism instance has no game directory".into()))?;
    let root = store.root().join(id);
    let target = root.join("minecraft");
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = (|| {
        // Disk space check against the read-only preview.
        let mut preview = preview(instance, exclude_saves, cancel)?;
        if let Ok(s) = rustix_free(&root)
            && preview.bytes > s / 10 * 9
        {
            return Err(Error::Invalid(format!(
                "import needs {} bytes but only {s} are free; nothing copied",
                preview.bytes
            )));
        }
        let mut counted = Preview::default();
        walk(
            &game,
            "",
            true,
            exclude_saves,
            &mut counted,
            &mut |src, rel| {
                let to = target.join(rel.trim_end_matches('/'));
                if rel.ends_with('/') {
                    return storage::ensure_directory(&to);
                }
                let mut input = storage::open_regular(src, false)?;
                let mut output = std::fs::File::create_new(&to)
                    .map_err(|e| Error::io("create imported file", &to, e))?;
                std::io::copy(&mut input, &mut output)
                    .map_err(|e| Error::io("copy imported file", src, e))?;
                output
                    .sync_all()
                    .map_err(|e| Error::io("sync imported file", &to, e))
            },
            cancel,
        )?;
        preview.skipped_links = counted.skipped_links;
        // Prism-managed Modrinth mods become managed entries after the
        // copied file's SHA-512 matches the index.
        let mut record = content::read_record(store, id, ContentKind::Mod)?;
        let mods = target.join("mods");
        let mut registered = 0;
        for e in index_entries(&game) {
            let Some(m) = e.update.as_ref().and_then(|u| u.modrinth.as_ref()) else {
                continue;
            };
            let Some(url) = e.download.url.clone() else {
                continue;
            };
            if e.download.hash_format != "sha512"
                || modrinth::cdn_ids(&url).is_none()
                || modrinth::identifier(&m.mod_id).is_err()
                || modrinth::safe_filename(&e.filename, ".jar").is_err()
            {
                continue;
            }
            let (path, enabled) = if mods.join(&e.filename).is_file() {
                (mods.join(&e.filename), true)
            } else if mods.join(format!("{}.disabled", e.filename)).is_file() {
                (mods.join(format!("{}.disabled", e.filename)), false)
            } else {
                continue;
            };
            if content::sha512_file(&path, cancel)? != e.download.hash.to_ascii_lowercase() {
                continue;
            }
            let print = files::fingerprint(&path, cancel)?;
            if record.entries.iter().any(|x| x.project_id == m.mod_id) {
                continue;
            }
            record.entries.push(InstalledContent {
                provider: "modrinth".into(),
                project_id: m.mod_id.clone(),
                slug: String::new(),
                title: e
                    .name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(128)
                    .collect(),
                version_id: m.version.clone(),
                version_number: e
                    .version_number
                    .clone()
                    .unwrap_or_else(|| m.version.clone()),
                version_type: e.release_type.clone().unwrap_or_default(),
                date_published: String::new(),
                filename: e.filename.clone(),
                sha1: print.sha1,
                sha512: e.download.hash.to_ascii_lowercase(),
                size: print.size,
                url,
                enabled,
                dependency: false,
                pinned: false,
                // Prism records required/optional/embedded/incompatible ids;
                // without the field, dependencies are unknown (conservative).
                dependencies_known: e.dependencies.is_some(),
                dependencies: e
                    .dependencies
                    .iter()
                    .flatten()
                    .filter(|d| modrinth::identifier(&d.addon_id).is_ok())
                    .map(|d| DependencyRef {
                        project_id: Some(d.addon_id.clone()),
                        version_id: None,
                        kind: d.kind.to_ascii_lowercase(),
                    })
                    .collect(),
                history: Vec::new(),
            });
            registered += 1;
        }
        if registered > 0 {
            record
                .entries
                .sort_by(|a, b| a.project_id.cmp(&b.project_id));
            files::json(&mods.join(".prism-mods.json"), &{
                let mut r = record;
                r.schema = content::RECORD_SCHEMA;
                r
            })?;
        }
        // Memory/JVM overrides, validated by the launch-settings parser.
        let mut notes = instance.notes.clone();
        let mut text = String::new();
        if let Some(n) = instance.settings.min_ram_mib {
            text.push_str(&format!("min_ram_mib = {n}\n"));
        }
        if let Some(n) = instance.settings.max_ram_mib {
            text.push_str(&format!("max_ram_mib = {n}\n"));
        }
        let mut with_args = text.clone();
        if !instance.settings.jvm_args.is_empty() {
            let args = toml::Value::Array(
                instance
                    .settings
                    .jvm_args
                    .iter()
                    .cloned()
                    .map(toml::Value::String)
                    .collect(),
            );
            with_args.push_str(&format!("jvm_args = {args}\n"));
        }
        let mut launch_settings = false;
        for (candidate, label) in [(with_args, "memory and JVM arguments"), (text, "memory")] {
            if candidate.is_empty() {
                break;
            }
            if crate::launch::LaunchSettings::default()
                .overlay(&candidate)
                .is_ok()
            {
                storage::create_document(&root.join("launch.toml"), &candidate)?;
                launch_settings = true;
                if label == "memory" && !instance.settings.jvm_args.is_empty() {
                    notes.push(
                        "JVM arguments were not imported: they failed launch-setting validation"
                            .into(),
                    );
                }
                break;
            }
        }
        Ok(ImportReport {
            id: id.into(),
            preview,
            registered_mods: registered,
            launch_settings,
            notes,
        })
    })();
    lock.finish(result)
}

fn rustix_free(path: &Path) -> std::result::Result<u64, ()> {
    #[cfg(unix)]
    {
        rustix::fs::statvfs(path)
            .map(|s| s.f_bavail.saturating_mul(s.f_frsize))
            .map_err(|_| ())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(())
    }
}

#[cfg(test)]
mod tests;
