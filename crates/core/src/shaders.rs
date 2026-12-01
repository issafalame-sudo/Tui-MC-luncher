//! Shader pack management and shader-loader adapters.
//!
//! Iris conventions (read from Iris source, branches 26.1/26.3, 2026-11-29):
//! packs live in `<game>/shaderpacks` as `.zip` files or directories that
//! contain `shaders/`; the active pack is `shaderPack=<entry name>` and the
//! master switch `enableShaders` in `config/iris.properties` (Java
//! Properties); per-pack options are `shaderpacks/<entry name>.txt`.
//! Oculus (Forge) uses the same keys in `config/oculus.properties`
//! (verified from source, dev.8). OptiFine is detected only: where it
//! stores its selection is undocumented, so nothing is written for it.
use crate::{
    Error, Result,
    archives::{self, ArchiveLimits},
    content::{self, ContentKind},
    downloads::Cancellation,
    instances::InstanceStore,
    loaders::LoaderKind,
    properties, storage,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const SHADER_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 20_000,
    max_entry_bytes: 64 * 1024 * 1024,
    max_total_bytes: 512 * 1024 * 1024,
    max_ratio: 200,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ShaderLoader {
    Iris,
    Oculus,
    OptiFine,
}
#[derive(Debug, Clone, Serialize)]
pub struct DetectedMod {
    pub id: String,
    pub filename: String,
    pub managed: bool,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct Infrastructure {
    pub loader: Option<LoaderKind>,
    pub shader_loader: Option<ShaderLoader>,
    pub mods: Vec<DetectedMod>,
    /// Confirmed problems (missing loader, wrong platform, disabled mod).
    pub issues: Vec<String>,
}

/// Find shader-related mods from the managed record and from JAR metadata.
pub fn detect(store: &InstanceStore, id: &str) -> Result<Infrastructure> {
    store.get(id)?;
    let loader = crate::installation::loader(&store.root().join(id))?.map(|l| l.kind);
    let mut mods = Vec::new();
    let record = content::read_record(store, id, ContentKind::Mod)?;
    for e in &record.entries {
        if ["iris", "oculus", "sodium", "embeddium"].contains(&e.slug.as_str()) {
            mods.push(DetectedMod {
                id: e.slug.clone(),
                filename: e.filename.clone(),
                managed: true,
                enabled: e.enabled,
            });
        }
    }
    let dir = content::content_dir(store, id, ContentKind::Mod);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let cancel = Cancellation::default();
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| {
                !n.starts_with('.') && !record.entries.iter().any(|e| n.starts_with(&e.filename))
            })
            .collect();
        names.sort();
        for name in names {
            let lower = name.to_ascii_lowercase();
            let enabled = !lower.ends_with(".disabled");
            let base = lower.strip_suffix(".disabled").unwrap_or(&lower);
            if !base.ends_with(".jar") {
                continue;
            }
            let meta_id = crate::mod_metadata::read(&dir.join(&name), &cancel)
                .ok()
                .flatten()
                .map(|m| m.id);
            let id = match meta_id.as_deref() {
                Some(i @ ("iris" | "oculus" | "sodium" | "embeddium")) => i.to_owned(),
                // OptiFine ships no loader metadata; its file name is the only
                // signal, reported as such.
                _ if base.contains("optifine") => "optifine".into(),
                _ => continue,
            };
            mods.push(DetectedMod {
                id,
                filename: name,
                managed: false,
                enabled,
            });
        }
    }
    let has = |m: &str| mods.iter().any(|d| d.id == m && d.enabled);
    let mut issues = Vec::new();
    for d in mods.iter().filter(|d| !d.enabled) {
        issues.push(format!("{} ({}) is disabled", d.id, d.filename));
    }
    let shader_loader = if has("iris") {
        Some(ShaderLoader::Iris)
    } else if has("oculus") {
        Some(ShaderLoader::Oculus)
    } else if has("optifine") {
        Some(ShaderLoader::OptiFine)
    } else {
        None
    };
    match (shader_loader, loader) {
        (None, _) => issues.push(
            "no enabled shader loader mod found (Iris on Fabric/Quilt/NeoForge, Oculus on Forge); none is installed automatically — e.g. `tui-mc mod install iris`".into(),
        ),
        (Some(ShaderLoader::Iris), Some(LoaderKind::Forge)) => {
            issues.push("Iris does not publish Forge builds; on Forge use Oculus".into())
        }
        (Some(ShaderLoader::Oculus), Some(LoaderKind::Fabric | LoaderKind::Quilt)) => {
            issues.push("Oculus is a Forge mod; on Fabric/Quilt use Iris".into())
        }
        (Some(ShaderLoader::Iris), Some(LoaderKind::Fabric | LoaderKind::Quilt)) if !has("sodium") => {
            issues.push("Iris on Fabric/Quilt declares Sodium as a required dependency, and no enabled Sodium was found".into())
        }
        _ => {}
    }
    Ok(Infrastructure {
        loader,
        shader_loader,
        mods,
        issues,
    })
}

/// Modrinth loader facets for shader versions: Oculus uses Iris packs.
pub fn provider_loaders(store: &InstanceStore, id: &str) -> Result<Vec<String>> {
    Ok(match detect(store, id)?.shader_loader {
        Some(ShaderLoader::OptiFine) => vec!["optifine".into()],
        _ => vec!["iris".into()],
    })
}

/// The loader's global configuration file. Oculus (Forge port of Iris)
/// uses `config/oculus.properties` with Iris's keys (verified in the Oculus
/// source, branches 1.16.5–1.20.1: `MODID + ".properties"`).
fn loader_config(store: &InstanceStore, id: &str, loader: ShaderLoader) -> PathBuf {
    let name = match loader {
        ShaderLoader::Oculus => "oculus.properties",
        _ => "iris.properties",
    };
    store.root().join(id).join("minecraft/config").join(name)
}
fn iris_config(store: &InstanceStore, id: &str) -> PathBuf {
    let loader = detect(store, id)
        .ok()
        .and_then(|d| d.shader_loader)
        .unwrap_or(ShaderLoader::Iris);
    loader_config(store, id, loader)
}
/// Read a Java Properties file (ISO-8859-1, as `Properties.load` does):
/// bounded, regular file only (never through a symlink).
pub(crate) fn read_text(path: &Path) -> Result<Option<String>> {
    let f = match storage::open_regular(path, false) {
        Ok(f) => f,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(f, storage::MAX_DOCUMENT_BYTES + 1),
        &mut bytes,
    )
    .map_err(|e| Error::io("read properties", path, e))?;
    if bytes.len() as u64 > storage::MAX_DOCUMENT_BYTES {
        return Err(Error::Invalid("properties file exceeds 64 KiB".into()));
    }
    Ok(Some(properties::latin1(&bytes)))
}
/// Write a Java Properties file back as ISO-8859-1 (see [`read_text`]).
pub(crate) fn write_properties(path: &Path, text: &str) -> Result<()> {
    write_bytes(path, &properties::to_latin1(text))
}
pub(crate) fn write_text(path: &Path, text: &str) -> Result<()> {
    write_bytes(path, text.as_bytes())
}
pub(crate) fn write_bytes(path: &Path, text: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .ok_or(Error::Unsupported("path lacks parent"))?;
    storage::ensure_directory(parent)?;
    crate::downloads::reject_nonregular_destination(path)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".prism-edit-")
        .tempfile_in(parent)
        .map_err(|e| Error::io("create temporary file", parent, e))?;
    temp.write_all(text)
        .map_err(|e| Error::io("write temporary file", path, e))?;
    temp.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync temporary file", path, e))?;
    temp.persist(path)
        .map_err(|e| Error::io("publish edited file", path, e.error))?;
    storage::sync_directory(parent)
}

#[derive(Debug, Clone, Serialize)]
pub struct Selection {
    pub shader_pack: Option<String>,
    pub enabled: bool,
}
pub fn selection(store: &InstanceStore, id: &str) -> Result<Selection> {
    store.get(id)?;
    let text = read_text(&iris_config(store, id))?.unwrap_or_default();
    let doc = properties::Document::new(&text);
    let pack = doc
        .get("shaderPack")
        .filter(|p| !p.is_empty() && p != "(internal)");
    Ok(Selection {
        // Iris: anything other than "false" enables shaders.
        enabled: doc.get("enableShaders").is_none_or(|v| v != "false") && pack.is_some(),
        shader_pack: pack,
    })
}

fn require_iris(store: &InstanceStore, id: &str) -> Result<()> {
    match detect(store, id)?.shader_loader {
        Some(ShaderLoader::Iris | ShaderLoader::Oculus) => Ok(()),
        Some(other) => Err(Error::Invalid(format!(
            "{other:?} configuration is not supported (its storage format is undocumented and unverified); nothing changed"
        ))),
        None => Err(Error::Invalid(
            "no enabled Iris or Oculus mod found; install one explicitly (`tui-mc mod install iris`) first; nothing changed".into(),
        )),
    }
}

/// Make `name` the active pack and enable shaders (Iris). Other keys and
/// comments in `iris.properties` are preserved.
pub fn select(
    store: &InstanceStore,
    id: &str,
    name: Option<&str>,
    enabled: bool,
) -> Result<Selection> {
    require_iris(store, id)?;
    let root = store.root().join(id);
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = (|| {
        if let Some(name) = name {
            let pack = pack_path(store, id, name)?;
            validate_pack(&pack, &Cancellation::default())?;
        }
        let path = iris_config(store, id);
        let mut doc = properties::Document::new(&read_text(&path)?.unwrap_or_default());
        if let Some(name) = name {
            doc.set("shaderPack", name);
        } else if enabled && doc.get("shaderPack").is_none_or(|p| p.is_empty()) {
            return Err(Error::Invalid(
                "no shader pack is selected; name one".into(),
            ));
        }
        doc.set("enableShaders", if enabled { "true" } else { "false" });
        write_properties(&path, &doc.render())?;
        selection(store, id)
    })();
    lock.finish(result)
}

/// Keep the selection pointing at a pack whose file name changed on update.
pub(crate) fn follow_rename(store: &InstanceStore, id: &str, old: &str, new: &str) -> Result<()> {
    let path = iris_config(store, id);
    let Some(text) = read_text(&path)? else {
        return Ok(());
    };
    let mut doc = properties::Document::new(&text);
    if doc.get("shaderPack").as_deref() == Some(old) {
        doc.set("shaderPack", new);
        write_properties(&path, &doc.render())?;
    }
    Ok(())
}

pub fn pack_path(store: &InstanceStore, id: &str, name: &str) -> Result<PathBuf> {
    crate::minecraft::safe_relative_path(name)?;
    if name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return Err(Error::Invalid(
            "shader pack name must be a single entry".into(),
        ));
    }
    let path = content::content_dir(store, id, ContentKind::Shader).join(name);
    if std::fs::symlink_metadata(&path).is_err() {
        return Err(Error::Invalid(format!(
            "shader pack '{name}' is not installed"
        )));
    }
    Ok(path)
}

/// Where a pack's `shaders/` root is: `shaders/` at the top level, or the
/// first nested `*/shaders/` (Iris accepts both for zips).
pub fn shaders_root(names: &[String]) -> Option<String> {
    if names.iter().any(|n| n.starts_with("shaders/")) {
        return Some("shaders/".into());
    }
    let mut roots: Vec<&str> = names
        .iter()
        .filter_map(|n| {
            let i = n.find("/shaders/")?;
            Some(&n[..i + "/shaders/".len()])
        })
        .collect();
    roots.sort_by_key(|r| (r.matches('/').count(), *r));
    roots.first().map(|r| (*r).to_owned())
}

/// Validate a pack archive or directory without extracting anything.
pub fn validate_pack(path: &Path, cancel: &Cancellation) -> Result<()> {
    let meta =
        std::fs::symlink_metadata(path).map_err(|e| Error::io("inspect shader pack", path, e))?;
    if meta.file_type().is_dir() {
        let shaders = path.join("shaders");
        if !std::fs::symlink_metadata(&shaders).is_ok_and(|m| m.file_type().is_dir()) {
            return Err(Error::Invalid(
                "directory pack has no shaders/ folder".into(),
            ));
        }
        return Ok(());
    }
    let file = storage::open_regular(path, false)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("not a ZIP shader pack"))?;
    let names = archives::validate_archive(&mut archive, SHADER_LIMITS, cancel)?;
    shaders_root(&names).map(|_| ()).ok_or_else(|| {
        Error::Invalid("archive contains no shaders/ folder; not a shader pack".into())
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct PackInfo {
    pub name: String,
    pub directory: bool,
    pub managed: Option<String>,
    pub active: bool,
    pub has_settings: bool,
}
pub fn list(store: &InstanceStore, id: &str) -> Result<Vec<PackInfo>> {
    let record = content::read_record(store, id, ContentKind::Shader)?;
    let active = selection(store, id)?;
    let dir = content::content_dir(store, id, ContentKind::Shader);
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(Error::io("read shaderpacks", &dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io("read shaderpacks entry", &dir, e))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let kind = entry
            .file_type()
            .map_err(|e| Error::io("inspect entry", entry.path(), e))?;
        if name.starts_with('.')
            || !(kind.is_dir() || (kind.is_file() && name.to_ascii_lowercase().ends_with(".zip")))
        {
            continue;
        }
        out.push(PackInfo {
            managed: record
                .entries
                .iter()
                .find(|e| e.filename == name)
                .map(|e| e.display().to_owned()),
            active: active.enabled && active.shader_pack.as_deref() == Some(name.as_str()),
            has_settings: dir.join(format!("{name}.txt")).is_file(),
            directory: kind.is_dir(),
            name,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Copy a local pack directory (no links or special files; bounded) into
/// `shaderpacks/` atomically. Directory packs are not recorded as managed.
pub fn install_directory(
    store: &InstanceStore,
    id: &str,
    source: &Path,
    cancel: &Cancellation,
) -> Result<String> {
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::Invalid("invalid directory name".into()))?
        .to_owned();
    crate::modrinth::safe_filename(&name, "")?;
    validate_pack(source, cancel)?;
    store.get(id)?;
    let root = store.root().join(id);
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = (|| {
        let dir = content::content_dir(store, id, ContentKind::Shader);
        storage::ensure_directory(&dir)?;
        if std::fs::symlink_metadata(dir.join(&name)).is_ok() {
            return Err(Error::Invalid(format!(
                "{name} already exists; nothing replaced"
            )));
        }
        let stage = tempfile::Builder::new()
            .prefix(".prism-stage-")
            .tempdir_in(&dir)
            .map_err(|e| Error::io("create stage", &dir, e))?;
        let mut budget = (20_000usize, 512u64 * 1024 * 1024);
        copy_tree(source, &stage.path().join("pack"), &mut budget, cancel)?;
        storage::publish_directory(&stage.path().join("pack"), &dir.join(&name))?;
        storage::sync_directory(&dir)?;
        Ok(name.clone())
    })();
    lock.finish(result)
}
fn copy_tree(
    from: &Path,
    to: &Path,
    budget: &mut (usize, u64),
    cancel: &Cancellation,
) -> Result<()> {
    storage::ensure_directory(to)?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io("read pack directory", from, e))? {
        cancel.check()?;
        let entry = entry.map_err(|e| Error::io("read pack entry", from, e))?;
        let kind = entry
            .file_type()
            .map_err(|e| Error::io("inspect pack entry", entry.path(), e))?;
        let name = entry.file_name();
        if budget.0 == 0 {
            return Err(Error::Unsupported("pack directory has too many entries"));
        }
        budget.0 -= 1;
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(&name), budget, cancel)?;
        } else if kind.is_file() {
            let mut input = storage::open_regular(&entry.path(), false)?;
            let size = input
                .metadata()
                .map_err(|e| Error::io("inspect file", entry.path(), e))?
                .len();
            if size > budget.1 {
                return Err(Error::Unsupported("pack directory exceeds 512 MiB"));
            }
            budget.1 -= size;
            let mut output = std::fs::File::create_new(to.join(&name))
                .map_err(|e| Error::io("copy pack file", to.join(&name), e))?;
            let copied = std::io::copy(&mut std::io::Read::take(&mut input, size), &mut output)
                .map_err(|e| Error::io("copy pack file", entry.path(), e))?;
            if copied != size {
                return Err(Error::Unsupported("pack file changed while copying"));
            }
        } else {
            return Err(Error::Invalid(format!(
                "pack contains a symlink or special file ({}); refused",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn oculus_instances_write_oculus_properties()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("f", None, "1.20.1")?)?;
        std::fs::write(t.path().join("i/f/.prism-installation.json"), br#"{"schema":1,"loader":{"kind":"forge","version":"47.4.0","stable":true,"minecraft":"1.20.1","minimum_java":17,"overlay":{"id":"x","type":"release"}}}"#)?;
        let game = t.path().join("i/f/minecraft");
        std::fs::create_dir_all(game.join("mods"))?;
        let mut w = zip::ZipWriter::new(std::fs::File::create(game.join("mods/oculus-1.8.0.jar"))?);
        w.start_file(
            "META-INF/mods.toml",
            zip::write::SimpleFileOptions::default(),
        )?;
        w.write_all(b"modLoader=\"javafml\"\n[[mods]]\nmodId=\"oculus\"\nversion=\"1.8.0\"\n")?;
        w.finish()?;
        std::fs::create_dir_all(game.join("shaderpacks/Pack/shaders"))?;
        let info = detect(&store, "f")?;
        assert_eq!(info.shader_loader, Some(ShaderLoader::Oculus));
        select(&store, "f", Some("Pack"), true)?;
        let text = std::fs::read_to_string(game.join("config/oculus.properties"))?;
        assert!(text.contains("shaderPack=Pack") && text.contains("enableShaders=true"));
        assert!(!game.join("config/iris.properties").exists());
        assert_eq!(selection(&store, "f")?.shader_pack.as_deref(), Some("Pack"));
        Ok(())
    }
}
