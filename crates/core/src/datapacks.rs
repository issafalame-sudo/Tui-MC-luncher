//! Datapacks of one world (`<world>/datapacks/`), shared by CLI and TUI.
//!
//! - Packs are ZIP files or folders with a `pack.mcmeta`; metadata and
//!   format ranges are read with the resource-pack reader (same format,
//!   `pack_format` / `supported_formats` / `min_format`…), compared with
//!   the game's **data** pack version from the client's `version.json`.
//! - Activation lives in `level.dat` → `Data.DataPacks.{Enabled,Disabled}`
//!   (lists of ids like `file/name.zip`, worlds from 1.13 on). TUI MC Launcher
//!   moves ids between the lists, keeping every other field, only while the
//!   world is not open in Minecraft, after backing up `level.dat`. The game
//!   applies the lists when the world loads (it also enables new packs it
//!   finds unless they are listed as disabled); TUI MC Launcher does not validate
//!   pack behaviour in-game and never runs datapack functions.
//! - Imports are untrusted: archives pass the shared archive policy, folders
//!   may not contain links; nothing is overwritten. Removal moves the pack
//!   to `<instance>/world-backups/datapacks-removed/` (recoverable).
use crate::{
    Error, Result, archives, downloads::Cancellation, instances::InstanceStore, nbt, resourcepacks,
    storage, worlds,
};
use serde::Serialize;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const LIMITS: archives::ArchiveLimits = archives::ArchiveLimits {
    max_entries: 50_000,
    max_entry_bytes: 64 * 1024 * 1024,
    max_total_bytes: 512 * 1024 * 1024,
    max_ratio: 1000,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Enabled,
    Disabled,
    /// Present but in neither list (the game enables it on next load).
    New,
    /// The world has no DataPacks record (pre-1.13 or never opened).
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatapackInfo {
    pub name: String,
    pub id: String,
    pub directory: bool,
    pub description: String,
    pub compatibility: resourcepacks::Compatibility,
    pub state: State,
    pub problem: Option<String>,
}

/// The validated folder of world `world` of instance `id`.
pub fn world_dir(store: &InstanceStore, id: &str, world: &str) -> Result<PathBuf> {
    worlds::valid_folder(world)?;
    store.get(id)?;
    let dir = store.root().join(id).join("minecraft/saves").join(world);
    if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) || !dir.join("level.dat").is_file() {
        return Err(Error::Invalid(format!("world {world:?} not found in {id}")));
    }
    Ok(dir)
}
fn pack_name(name: &str) -> Result<()> {
    crate::minecraft::safe_relative_path(name)?;
    if name.contains('/') || name.contains('\\') || name.starts_with('.') || name.is_empty() {
        return Err(Error::Invalid(format!("{name:?} is not a datapack name")));
    }
    Ok(())
}
/// The game's data pack format (from the client JAR), if prepared.
pub fn data_format(store: &InstanceStore, id: &str) -> Result<Option<resourcepacks::Format>> {
    let Some(bytes) = resourcepacks::client_version_json(store, id)? else {
        return Ok(None);
    };
    let v: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Unsupported("client version.json is not JSON"))?;
    let p = v.get("pack_version");
    let num = |k: &str| {
        p.and_then(|p| p.get(k))
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    };
    Ok(num("data_major")
        .map(|m| resourcepacks::Format(m, num("data_minor").unwrap_or(0)))
        .or_else(|| num("data").map(|d| resourcepacks::Format(d, 0))))
}
fn lists(root: &nbt::Root) -> Option<(Vec<String>, Vec<String>)> {
    let dp = root.value.compound("Data")?.compound("DataPacks")?;
    let get = |k: &str| match dp.get(k) {
        Some(nbt::Tag::List(_, v)) => v
            .iter()
            .filter_map(|t| {
                if let nbt::Tag::String(s) = t {
                    Some(s.clone())
                } else {
                    None
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    Some((get("Enabled"), get("Disabled")))
}

pub fn list(
    store: &InstanceStore,
    id: &str,
    world: &str,
    cancel: &Cancellation,
) -> Result<Vec<DatapackInfo>> {
    let dir = world_dir(store, id, world)?;
    let game = data_format(store, id).unwrap_or(None);
    let state_lists = worlds::read_level(&dir).ok().as_ref().and_then(lists);
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir.join("datapacks")) else {
        return Ok(out);
    };
    for e in entries.flatten().take(5000) {
        cancel.check()?;
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let Ok(t) = e.file_type() else { continue };
        if name.starts_with('.')
            || !(t.is_dir() || (t.is_file() && name.to_ascii_lowercase().ends_with(".zip")))
        {
            continue;
        }
        let pid = format!("file/{name}");
        let (description, compatibility, problem) =
            match resourcepacks::read_pack(&e.path(), cancel) {
                Ok(m) => (
                    crate::shader_settings::sanitize(&m.description),
                    resourcepacks::compatibility(&m, game),
                    None,
                ),
                Err(err) => (
                    String::new(),
                    resourcepacks::Compatibility::Unknown,
                    Some(err.to_string()),
                ),
            };
        let state = match &state_lists {
            None => State::Unknown,
            Some((en, dis)) if en.contains(&pid) => {
                let _ = dis;
                State::Enabled
            }
            Some((_, dis)) if dis.contains(&pid) => State::Disabled,
            Some(_) => State::New,
        };
        out.push(DatapackInfo {
            name,
            id: pid,
            directory: t.is_dir(),
            description,
            compatibility,
            state,
            problem,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Import a local ZIP or folder into the world's `datapacks/`.
pub fn import(
    store: &InstanceStore,
    id: &str,
    world: &str,
    source: &Path,
    cancel: &Cancellation,
) -> Result<DatapackInfo> {
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::Invalid("the datapack needs a UTF-8 file name".into()))?
        .to_owned();
    import_as(store, id, world, source, &name, cancel)
}
/// [`import`] under an explicit pack name (e.g. a verified download whose
/// cache file is named by its hash).
pub fn import_as(
    store: &InstanceStore,
    id: &str,
    world: &str,
    source: &Path,
    name: &str,
    cancel: &Cancellation,
) -> Result<DatapackInfo> {
    let name = name.to_owned();
    worlds::locked(store, id, || {
        let dir = world_dir(store, id, world)?;
        if worlds::session_locked(&dir)? {
            return Err(Error::Invalid(format!(
                "{world:?} is open in Minecraft; close it first"
            )));
        }
        let meta =
            fs::symlink_metadata(source).map_err(|e| Error::io("inspect datapack", source, e))?;
        pack_name(&name)?;
        let packs = dir.join("datapacks");
        storage::ensure_directory(&packs)?;
        let dest = packs.join(&name);
        if fs::symlink_metadata(&dest).is_ok() {
            return Err(Error::Invalid(format!(
                "{name} is already installed in {world}; remove it first (nothing is overwritten)"
            )));
        }
        if meta.is_file() {
            if !name.to_ascii_lowercase().ends_with(".zip") {
                return Err(Error::Invalid(
                    "datapack files must be .zip archives".into(),
                ));
            }
            // Copy first (streamed, length-checked), then validate the copy:
            // what is published is exactly what was validated, and nothing
            // is buffered in memory or silently truncated.
            let mut input = storage::open_regular(source, false)?;
            let len = input
                .metadata()
                .map_err(|e| Error::io("inspect datapack", source, e))?
                .len();
            if len > LIMITS.max_total_bytes {
                return Err(Error::Invalid(format!(
                    "the archive is larger than {} MiB; not imported",
                    LIMITS.max_total_bytes / 1_048_576
                )));
            }
            let mut t = tempfile::NamedTempFile::new_in(&packs)
                .map_err(|e| Error::io("import datapack", &dest, e))?;
            let copied = std::io::copy(&mut (&mut input).take(len + 1), t.as_file_mut())
                .map_err(|e| Error::io("copy datapack", source, e))?;
            if copied != len {
                return Err(Error::Invalid(
                    "the archive changed while it was being imported; nothing was imported".into(),
                ));
            }
            t.as_file()
                .sync_all()
                .map_err(|e| Error::io("import datapack", &dest, e))?;
            let copy = storage::open_regular(t.path(), false)?;
            let mut zip = zip::ZipArchive::new(copy)
                .map_err(|_| Error::Invalid("not a readable ZIP archive".into()))?;
            let names = archives::validate_archive(&mut zip, LIMITS, cancel)?;
            if !names.iter().any(|n| n == "pack.mcmeta") {
                return Err(Error::Invalid("the archive has no pack.mcmeta at its root; not a datapack (a folder inside the ZIP is not supported by the game)".into()));
            }
            if !names.iter().any(|n| n.starts_with("data/")) {
                return Err(Error::Invalid("the archive has no data/ folder; it looks like a resource pack, not a datapack".into()));
            }
            resourcepacks::read_pack(t.path(), cancel)?;
            t.persist_noclobber(&dest)
                .map_err(|e| Error::io("publish datapack", &dest, e.error))?;
        } else if meta.is_dir() {
            if !source.join("pack.mcmeta").is_file() {
                return Err(Error::Invalid(
                    "the folder has no pack.mcmeta; not a datapack".into(),
                ));
            }
            resourcepacks::read_pack(source, cancel)?;
            let stage = packs.join(format!(".prism-stage-{name}"));
            if fs::symlink_metadata(&stage).is_ok() {
                crate::files::remove_owned_tree(&stage)?;
            }
            let r = crate::instances::copy_tree(source, &stage, false, cancel)
                .and_then(|()| storage::publish_directory(&stage, &dest));
            if r.is_err() && fs::symlink_metadata(&stage).is_ok() {
                let _ = crate::files::remove_owned_tree(&stage);
            }
            r?;
        } else {
            return Err(Error::Invalid(
                "links are not imported; give the real path".into(),
            ));
        }
        storage::sync_directory(&packs)?;
        list(store, id, world, cancel)?
            .into_iter()
            .find(|p| p.name == name)
            .ok_or(Error::Unsupported("imported datapack not listed"))
    })
}

/// Move a datapack out of the world into a recoverable location.
pub fn remove(store: &InstanceStore, id: &str, world: &str, name: &str) -> Result<PathBuf> {
    pack_name(name)?;
    worlds::locked(store, id, || {
        let dir = world_dir(store, id, world)?;
        if worlds::session_locked(&dir)? {
            return Err(Error::Invalid(format!(
                "{world:?} is open in Minecraft; close it first"
            )));
        }
        let src = dir.join("datapacks").join(name);
        fs::symlink_metadata(&src)
            .map_err(|_| Error::Invalid(format!("{name} is not installed in {world}")))?;
        let keep = worlds::backups_dir(store, id)
            .join("datapacks-removed")
            .join(world);
        storage::ensure_directory(&keep)?;
        let (slot, _) = storage::create_unique(&keep, name, "")?;
        fs::remove_file(&slot).map_err(|e| Error::io("prepare removal", &slot, e))?;
        storage::publish_directory(&src, &slot)?;
        Ok(slot)
    })
}

/// Enable or disable a datapack in `level.dat` (backed up first).
pub fn set_enabled(
    store: &InstanceStore,
    id: &str,
    world: &str,
    name: &str,
    enabled: bool,
) -> Result<State> {
    pack_name(name)?;
    worlds::locked(store, id, || {
        let dir = world_dir(store, id, world)?;
        if worlds::session_locked(&dir)? {
            return Err(Error::Invalid(format!(
                "{world:?} is open in Minecraft; level.dat is never edited while in use"
            )));
        }
        if fs::symlink_metadata(dir.join("datapacks").join(name)).is_err() {
            return Err(Error::Invalid(format!(
                "{name} is not installed in {world}"
            )));
        }
        let mut root = worlds::read_level(&dir)?;
        let pid = format!("file/{name}");
        {
            let Some(nbt::Tag::Compound(data)) = root.value.get_mut("Data") else {
                return Err(Error::Invalid("level.dat has no Data compound".into()));
            };
            let Some(nbt::Tag::Compound(dp)) = data.get_mut("DataPacks") else {
                return Err(Error::Unsupported(
                    "this world has no DataPacks record (Minecraft 1.13+ writes it when the world is opened); activation is not supported for it — the files are installed and the game picks them up on load",
                ));
            };
            for (key, add) in [("Enabled", enabled), ("Disabled", !enabled)] {
                let list = match dp.get_mut(key) {
                    Some(nbt::Tag::List(t, v)) => {
                        if v.is_empty() {
                            *t = 8;
                        }
                        v
                    }
                    _ => {
                        dp.insert(key, nbt::Tag::List(8, Vec::new()));
                        match dp.get_mut(key) {
                            Some(nbt::Tag::List(_, v)) => v,
                            _ => return Err(Error::Unsupported("DataPacks list")),
                        }
                    }
                };
                list.retain(|t| !matches!(t, nbt::Tag::String(s) if *s == pid));
                if add {
                    list.push(nbt::Tag::String(pid.clone()));
                }
            }
        }
        let bytes = nbt::write(&root)?;
        // Back up the previous level.dat first.
        let old = {
            let mut f = storage::open_regular(&dir.join("level.dat"), false)?;
            let mut b = Vec::new();
            (&mut f)
                .take(nbt::MAX_BYTES + 1)
                .read_to_end(&mut b)
                .map_err(|e| Error::io("read level.dat", &dir, e))?;
            b
        };
        let (p, mut f) = storage::create_unique(
            &worlds::backups_dir(store, id),
            &format!("{world}-level.dat"),
            "",
        )?;
        f.write_all(&old)
            .map_err(|e| Error::io("back up level.dat", &p, e))?;
        f.sync_all()
            .map_err(|e| Error::io("back up level.dat", &p, e))?;
        let path = dir.join("level.dat");
        let mut t = tempfile::NamedTempFile::new_in(&dir)
            .map_err(|e| Error::io("write level.dat", &path, e))?;
        t.write_all(&bytes)
            .map_err(|e| Error::io("write level.dat", &path, e))?;
        t.as_file()
            .sync_all()
            .map_err(|e| Error::io("write level.dat", &path, e))?;
        t.persist(&path)
            .map_err(|e| Error::io("replace level.dat", &path, e.error))?;
        storage::sync_directory(&dir)?;
        Ok(if enabled {
            State::Enabled
        } else {
            State::Disabled
        })
    })
}

/// Install a datapack from Modrinth (`loaders: datapack`) into a world:
/// newest compatible release (or an exact version), verified download
/// (size, SHA-1, SHA-512) from the Modrinth CDN, then the same validation
/// as a local import. Nothing is executed.
pub struct Source<'a, P> {
    pub provider: &'a P,
    pub downloads: &'a crate::downloads::DownloadManager,
}
pub async fn install_from_modrinth<P: crate::modrinth::ContentProvider>(
    store: &InstanceStore,
    source: Source<'_, P>,
    (id, world): (&str, &str),
    project: &str,
    version: Option<&str>,
    cancel: &Cancellation,
) -> Result<DatapackInfo> {
    let Source {
        provider,
        downloads,
    } = source;
    world_dir(store, id, world)?;
    let mc = store.get(id)?.minecraft_version;
    let v = match version {
        Some(v) => provider.version(v, cancel).await?,
        None => {
            let p = provider.project(project, cancel).await?;
            let mut vs = provider
                .versions(&p.id, Some(&mc), &["datapack".to_owned()], cancel)
                .await?;
            crate::content::sort_newest_first(&mut vs);
            vs.into_iter()
                .find(|v| v.version_type == "release")
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "{project} has no release datapack version for Minecraft {mc}"
                    ))
                })?
        }
    };
    if !v.loaders.iter().any(|l| l == "datapack") {
        return Err(Error::Invalid(format!(
            "{} is not published as a datapack",
            v.name
        )));
    }
    let file = v
        .files
        .iter()
        .find(|f| f.primary)
        .or_else(|| v.files.first())
        .ok_or(Error::Unsupported("version has no file"))?;
    let artifact = provider.artifact(file, "zip")?;
    let cached = downloads.obtain(&artifact, false, cancel).await?;
    if crate::content::sha512_file(&cached, cancel)? != file.hashes.sha512 {
        return Err(Error::Integrity {
            path: cached,
            reason: "SHA-512 differs from provider metadata",
        });
    }
    import_as(store, id, world, &cached, &file.filename, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;
    fn level(with_datapacks: bool) -> Result<Vec<u8>> {
        let mut data = nbt::Compound::default();
        data.insert("LevelName", nbt::Tag::String("W".into()));
        data.insert("ModField", nbt::Tag::Long(7));
        if with_datapacks {
            data.insert(
                "DataPacks",
                nbt::Tag::Compound(nbt::Compound(vec![
                    (
                        "Enabled".into(),
                        nbt::Tag::List(8, vec![nbt::Tag::String("vanilla".into())]),
                    ),
                    ("Disabled".into(), nbt::Tag::List(0, vec![])),
                ])),
            );
        }
        nbt::write(&nbt::Root {
            name: String::new(),
            value: nbt::Compound(vec![("Data".into(), nbt::Tag::Compound(data))]),
            compression: nbt::Compression::Gzip,
        })
    }
    fn zip_pack(path: &Path, files: &[(&str, &[u8])]) -> R {
        let mut z = zip::ZipWriter::new(fs::File::create(path)?);
        for (n, b) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default())?;
            z.write_all(b)?;
        }
        z.finish()?;
        Ok(())
    }
    #[test]
    fn import_list_toggle_and_remove_safely() -> R {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("a", None, "1.21.1")?)?;
        let w = t.path().join("i/a/minecraft/saves/W");
        fs::create_dir_all(&w)?;
        fs::write(w.join("level.dat"), level(true)?)?;
        let c = Cancellation::default();
        let good = t.path().join("Better Raids 世界.zip");
        zip_pack(
            &good,
            &[
                (
                    "pack.mcmeta",
                    br#"{"pack":{"pack_format":48,"description":"\u00a7aRaids"}}"#,
                ),
                ("data/x/function/f.mcfunction", b"say hi"),
            ],
        )?;
        let info = import(&store, "a", "W", &good, &c)?;
        assert_eq!(
            (info.state, info.description.as_str()),
            (State::New, "Raids")
        );
        assert!(
            import(&store, "a", "W", &good, &c).is_err(),
            "never overwrites"
        );
        assert_eq!(
            set_enabled(&store, "a", "W", "Better Raids 世界.zip", false)?,
            State::Disabled
        );
        assert_eq!(list(&store, "a", "W", &c)?[0].state, State::Disabled);
        set_enabled(&store, "a", "W", "Better Raids 世界.zip", true)?;
        let root = worlds::read_level(&w)?;
        let (en, dis) = lists(&root).ok_or("lists")?;
        assert!(
            en.contains(&"file/Better Raids 世界.zip".to_owned())
                && dis.is_empty()
                && en.contains(&"vanilla".to_owned())
        );
        assert_eq!(
            root.value.compound("Data").and_then(|d| d.int("ModField")),
            Some(7),
            "unknown fields preserved"
        );
        assert!(
            fs::read_dir(t.path().join("i/a/world-backups"))?.count() >= 2,
            "level.dat backed up before each edit"
        );
        // Hostile or wrong inputs.
        let evil = t.path().join("evil.zip");
        zip_pack(
            &evil,
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":48}}"#),
                ("data/../../../x", b"x"),
            ],
        )?;
        assert!(import(&store, "a", "W", &evil, &c).is_err());
        let rp = t.path().join("rp.zip");
        zip_pack(
            &rp,
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":34}}"#),
                ("assets/x.png", b"x"),
            ],
        )?;
        assert!(
            import(&store, "a", "W", &rp, &c)
                .err()
                .is_some_and(|e| e.to_string().contains("resource pack"))
        );
        let nested = t.path().join("nested.zip");
        zip_pack(
            &nested,
            &[("Pack/pack.mcmeta", b"{}"), ("Pack/data/x", b"x")],
        )?;
        assert!(import(&store, "a", "W", &nested, &c).is_err());
        let folder = t.path().join("FolderPack");
        fs::create_dir_all(folder.join("data"))?;
        fs::write(
            folder.join("pack.mcmeta"),
            br#"{"pack":{"pack_format":48,"description":"f"}}"#,
        )?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", folder.join("data/link"))?;
            assert!(
                import(&store, "a", "W", &folder, &c).is_err(),
                "links refused"
            );
            fs::remove_file(folder.join("data/link"))?;
        }
        import(&store, "a", "W", &folder, &c)?;
        // Removal is recoverable.
        let kept = remove(&store, "a", "W", "FolderPack")?;
        assert!(kept.join("pack.mcmeta").is_file() && !w.join("datapacks/FolderPack").exists());
        assert!(remove(&store, "a", "W", "../x").is_err());
        // Worlds without a DataPacks record: files only, activation refused.
        fs::write(w.join("level.dat"), level(false)?)?;
        assert_eq!(list(&store, "a", "W", &c)?[0].state, State::Unknown);
        assert!(set_enabled(&store, "a", "W", "Better Raids 世界.zip", false).is_err());
        Ok(())
    }
}
