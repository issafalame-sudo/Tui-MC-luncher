//! Copy or move a world between instances.
//!
//! - Copy is the default; a move needs explicit confirmation, verifies the
//!   destination copy file by file (size) and makes a recoverable backup of
//!   the source before deleting it.
//! - Nothing is overwritten; the destination is staged and published with
//!   a no-replace rename. Links are refused; worlds open in Minecraft (any
//!   launcher, via `session.lock`) or instances running are refused.
//! - The preview warns about game-version, loader, mod and datapack
//!   differences. A successful copy does **not** mean the world works in
//!   the destination: Minecraft upgrades older worlds (irreversibly), may
//!   refuse or damage newer ones, and missing mods drop their blocks.
use super::{WorldInfo, free_world_dir, info, locked, publish_copy, valid_folder};
use crate::{Error, Result, downloads::Cancellation, instances::InstanceStore};
use serde::Serialize;
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Copy,
    Move,
}

#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    pub source_instance: String,
    pub world: String,
    pub destination_instance: String,
    pub destination_folder: String,
    pub mode: Mode,
    pub size_bytes: u64,
    pub name_conflict: bool,
    pub warnings: Vec<String>,
}

fn world_data_version(dir: &Path) -> Option<i64> {
    let root = super::read_level(dir).ok()?;
    let data = root.value.compound("Data")?;
    data.compound("Version")
        .and_then(|v| v.int("Id"))
        .or_else(|| data.int("DataVersion"))
}
fn mod_ids(store: &InstanceStore, id: &str) -> BTreeSet<String> {
    let dir = store.root().join(id).join("minecraft/mods");
    let Ok(entries) = fs::read_dir(dir) else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".jar"))
        .map(|n| {
            n.trim_end_matches(".jar")
                .split(['-', '_', '+'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
        })
        .filter(|n| !n.is_empty())
        .collect()
}

pub fn preview(
    store: &InstanceStore,
    src: &str,
    world: &str,
    dst: &str,
    folder: &str,
    mode: Mode,
    cancel: &Cancellation,
) -> Result<Preview> {
    if src == dst {
        return Err(Error::Invalid(
            "source and destination are the same instance; use duplicate".into(),
        ));
    }
    valid_folder(folder)?;
    let src_dir = free_world_dir(store, src, world)?;
    let s_inst = store.get(src)?;
    let d_inst = store.get(dst)?;
    let w: WorldInfo = info(world, &src_dir, cancel)?;
    let name_conflict =
        fs::symlink_metadata(store.root().join(dst).join("minecraft/saves").join(folder)).is_ok();
    let mut warnings = Vec::new();
    let wv = world_data_version(&src_dir);
    let dv = crate::resourcepacks::instance_world_version(store, dst)
        .ok()
        .flatten();
    match (wv, dv) {
        (Some(w), Some(d)) if w > d => warnings.push(format!(
            "the world was saved by a newer game (data version {w}) than {dst} runs ({d}): Minecraft may refuse it or lose data; keep the backup"
        )),
        (Some(w), Some(d)) if w < d => warnings.push(format!(
            "{dst} runs a newer game (data version {d} > {w}): Minecraft will upgrade the world on open, which cannot be undone"
        )),
        (Some(_), Some(_)) => {}
        _ => warnings.push(format!(
            "world saved by {} ; {dst} runs Minecraft {} — the exact data versions could not be compared (prepare the destination for a precise check)",
            w.version.as_deref().unwrap_or("an unknown version"),
            d_inst.minecraft_version
        )),
    }
    let sl = crate::installation::loader(&store.root().join(src))
        .ok()
        .flatten()
        .map(|l| l.kind);
    let dl = crate::installation::loader(&store.root().join(dst))
        .ok()
        .flatten()
        .map(|l| l.kind);
    if sl != dl {
        warnings.push(format!(
            "loader differs ({sl:?} → {dl:?}): modded blocks, items and entities may be lost"
        ));
    }
    let missing: Vec<String> = mod_ids(store, src)
        .difference(&mod_ids(store, dst))
        .cloned()
        .collect();
    if !missing.is_empty() {
        warnings.push(format!(
            "mods in {src} that {dst} does not seem to have (by file name): {}{}",
            missing
                .iter()
                .take(12)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            if missing.len() > 12 { ", …" } else { "" }
        ));
    }
    if src_dir.join("datapacks").is_dir()
        && fs::read_dir(src_dir.join("datapacks")).is_ok_and(|mut d| d.next().is_some())
    {
        warnings.push("the world's datapacks travel with it, but their compatibility with the destination version is not checked".into());
    }
    let _ = s_inst;
    if mode == Mode::Move {
        warnings.push(format!("move: the source world is deleted from {src} after the copy is verified and a backup is made"));
    }
    Ok(Preview {
        source_instance: src.into(),
        world: world.into(),
        destination_instance: dst.into(),
        destination_folder: folder.into(),
        mode,
        size_bytes: w.size_bytes,
        name_conflict,
        warnings,
    })
}

/// Same files with the same sizes (the copy is verified before a move
/// deletes the source).
fn verify_copy(a: &Path, b: &Path, cancel: &Cancellation) -> Result<()> {
    let mut stack = vec![(a.to_owned(), b.to_owned())];
    while let Some((x, y)) = stack.pop() {
        for e in fs::read_dir(&x).map_err(|e| Error::io("verify copy", &x, e))? {
            cancel.check()?;
            let e = e.map_err(|e| Error::io("verify copy", &x, e))?;
            let name = e.file_name();
            if name == "session.lock" {
                continue;
            }
            let t = e
                .file_type()
                .map_err(|err| Error::io("verify copy", e.path(), err))?;
            let other = y.join(&name);
            if t.is_dir() {
                stack.push((e.path(), other));
            } else {
                let sa = e
                    .metadata()
                    .map_err(|err| Error::io("verify copy", e.path(), err))?
                    .len();
                let sb = fs::symlink_metadata(&other).map(|m| m.len()).map_err(|_| {
                    Error::Invalid(format!(
                        "verification failed: {} is missing in the copy",
                        other.display()
                    ))
                })?;
                if sa != sb {
                    return Err(Error::Invalid(format!(
                        "verification failed: {} differs in size",
                        other.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub destination: WorldInfo,
    /// Backup of the source taken before a move deleted it.
    pub source_backup: Option<super::Backup>,
}

/// Copy (default) or move. Both instances are locked (in a fixed order, so
/// two transfers can never deadlock) and must not be running.
/// What to transfer: (source instance, world folder) → (destination
/// instance, destination folder).
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub source: &'a str,
    pub world: &'a str,
    pub destination: &'a str,
    pub folder: &'a str,
    pub mode: Mode,
}
pub fn transfer(
    store: &InstanceStore,
    r: Request<'_>,
    confirmed: bool,
    cancel: &Cancellation,
) -> Result<Outcome> {
    let Request {
        source: src,
        world,
        destination: dst,
        folder,
        mode,
    } = r;
    if mode == Mode::Move && !confirmed {
        return Err(Error::Invalid(
            "moving a world deletes the source after copying; confirm explicitly (--yes)".into(),
        ));
    }
    let p = preview(store, src, world, dst, folder, mode, cancel)?;
    if p.name_conflict {
        return Err(Error::Invalid(format!(
            "{dst} already has a world folder {folder:?}; choose another name (nothing is overwritten)"
        )));
    }
    let (first, second) = if src < dst { (src, dst) } else { (dst, src) };
    locked(store, first, || {
        locked(store, second, || {
            let src_dir = free_world_dir(store, src, world)?;
            let saves = store.root().join(dst).join("minecraft/saves");
            crate::storage::ensure_directory(&saves)?;
            publish_copy(&saves, &src_dir, folder, cancel)?;
            let dest = saves.join(folder);
            let mut source_backup = None;
            if mode == Mode::Move {
                if let Err(e) = verify_copy(&src_dir, &dest, cancel) {
                    // Keep both: the source stays; the unverified copy is removed.
                    let _ = crate::files::remove_owned_tree(&dest);
                    return Err(e);
                }
                let b =
                    super::backup_into(store, src, world, &super::backups_dir(store, src), cancel)?;
                let trash = src_dir.with_file_name(format!(".prism-delete-{world}"));
                crate::storage::publish_directory(&src_dir, &trash)?;
                crate::files::remove_owned_tree(&trash)?;
                source_backup = Some(b);
            }
            Ok(Outcome {
                destination: info(folder, &dest, cancel)?,
                source_backup,
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;
    #[test]
    fn copy_by_default_move_verified_and_backed_up() -> R {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("a", None, "1.21.1")?)?;
        store.create(&store.plan("b", None, "1.20.1")?)?;
        let w = t.path().join("i/a/minecraft/saves/Survie 世界");
        fs::create_dir_all(w.join("region"))?;
        let mut data = crate::nbt::Compound::default();
        data.insert("LevelName", crate::nbt::Tag::String("S".into()));
        data.insert(
            "Version",
            crate::nbt::Tag::Compound(crate::nbt::Compound(vec![
                ("Id".into(), crate::nbt::Tag::Int(3955)),
                ("Name".into(), crate::nbt::Tag::String("1.21.1".into())),
            ])),
        );
        fs::write(
            w.join("level.dat"),
            crate::nbt::write(&crate::nbt::Root {
                name: String::new(),
                value: crate::nbt::Compound(vec![("Data".into(), crate::nbt::Tag::Compound(data))]),
                compression: crate::nbt::Compression::Gzip,
            })?,
        )?;
        fs::write(w.join("region/r.0.0.mca"), vec![1u8; 5000])?;
        fs::create_dir_all(t.path().join("i/a/minecraft/mods"))?;
        fs::write(
            t.path().join("i/a/minecraft/mods/sodium-fabric-0.6.jar"),
            b"x",
        )?;
        let c = Cancellation::default();
        let p = preview(
            &store,
            "a",
            "Survie 世界",
            "b",
            "Survie 世界",
            Mode::Copy,
            &c,
        )?;
        assert!(
            !p.name_conflict && p.warnings.iter().any(|w| w.contains("sodium")),
            "{:?}",
            p.warnings
        );
        assert!(
            p.warnings.iter().any(|w| w.contains("1.21.1")),
            "version difference is explained"
        );
        transfer(
            &store,
            Request {
                source: "a",
                world: "Survie 世界",
                destination: "b",
                folder: "Survie 世界",
                mode: Mode::Copy,
            },
            false,
            &c,
        )?;
        assert!(w.is_dir(), "copy keeps the source");
        assert!(
            transfer(
                &store,
                Request {
                    source: "a",
                    world: "Survie 世界",
                    destination: "b",
                    folder: "Survie 世界",
                    mode: Mode::Copy
                },
                false,
                &c
            )
            .is_err(),
            "never overwrites"
        );
        assert!(
            transfer(
                &store,
                Request {
                    source: "a",
                    world: "Survie 世界",
                    destination: "a",
                    folder: "X",
                    mode: Mode::Copy
                },
                false,
                &c
            )
            .is_err()
        );
        assert!(
            transfer(
                &store,
                Request {
                    source: "a",
                    world: "Survie 世界",
                    destination: "b",
                    folder: "Moved",
                    mode: Mode::Move
                },
                false,
                &c
            )
            .is_err(),
            "move needs confirmation"
        );
        let o = transfer(
            &store,
            Request {
                source: "a",
                world: "Survie 世界",
                destination: "b",
                folder: "Moved",
                mode: Mode::Move,
            },
            true,
            &c,
        )?;
        assert!(
            !w.exists()
                && t.path()
                    .join("i/b/minecraft/saves/Moved/region/r.0.0.mca")
                    .is_file()
        );
        assert!(
            o.source_backup.as_ref().is_some_and(|b| b.path.is_file()),
            "recoverable backup of the source"
        );
        // A link inside the source is refused and nothing is published.
        #[cfg(unix)]
        {
            let w2 = t.path().join("i/b/minecraft/saves/Moved");
            std::os::unix::fs::symlink("/etc", w2.join("evil"))?;
            assert!(
                transfer(
                    &store,
                    Request {
                        source: "b",
                        world: "Moved",
                        destination: "a",
                        folder: "Back",
                        mode: Mode::Copy
                    },
                    false,
                    &c
                )
                .is_err()
            );
            assert!(!t.path().join("i/a/minecraft/saves/Back").exists());
        }
        Ok(())
    }
}
