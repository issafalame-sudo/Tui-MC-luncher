//! Export an instance in Prism Launcher's instance layout:
//! `instance.cfg` (INI `[General]`), `mmc-pack.json` (components) and the
//! game directory `minecraft/`, as a new directory or a ZIP archive.
//!
//! What is written:
//! - name, Minecraft version and the loader component (Fabric, Quilt,
//!   Forge, NeoForge) with its version; Fabric/Quilt also get Prism's
//!   `net.fabricmc.intermediary` dependency component. Other dependency
//!   components (LWJGL) are left for Prism to resolve.
//! - memory (`MinMemAlloc`/`MaxMemAlloc`, `OverrideMemory`) and JVM
//!   arguments (`JvmArgs`, `OverrideJavaArgs`) from the instance's
//!   `launch.toml`.
//! - the game directory: mods, configs, shader packs, resource packs,
//!   options; saves only on request.
//!
//! Never written: TUI MC Launcher credentials or tokens (accounts live in the
//! system keyring, outside instances), known personal/secret game-side
//! files (chat command history, user caches, the Essential mod's account
//! store) — other mods may keep secrets in their own folders, which the
//! report lists so they can be reviewed before sharing — launcher records and journals (`.prism*`,
//! `instance.toml`, `launch.toml`), logs and crash reports, caches, world
//! backups, the Java path (machine-specific), environment variables (may
//! hold secrets) and custom game arguments (no Prism equivalent). Minecraft
//! and loader libraries are not in the game directory and are not exported.
//! Nothing is executed. The destination must not exist.
//!
//! Compatibility is verified by round trip through this launcher's Prism
//! importer; it has not been tested by opening the result in Prism Launcher.
use crate::{
    Error, Result, downloads::Cancellation, instances::InstanceStore, loaders::LoaderKind, storage,
};
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub instance: String,
    pub destination: PathBuf,
    pub archive: bool,
    pub dry_run: bool,
    pub files: usize,
    pub bytes: u64,
    pub minecraft: String,
    pub loader: Option<(String, String)>,
    pub excluded: Vec<String>,
    pub notes: Vec<String>,
}

/// Top-level game-directory names never exported.
const SKIP: &[&str] = &[
    "logs",
    "crash-reports",
    "debug",
    ".mixin.out",
    ".fabric",
    ".quilt",
    ".cache",
    "downloads",
    "screenshots",
    "natives",
    // Personal or sensitive game-side data (dev.9 review): chat command
    // history can contain `/login <password>`; player name caches; mod
    // account stores (e.g. Essential keeps account data in `essential/`).
    "command_history.txt",
    "usercache.json",
    "usernamecache.json",
    "essential",
];

fn component(kind: LoaderKind) -> &'static str {
    match kind {
        LoaderKind::Fabric => "net.fabricmc.fabric-loader",
        LoaderKind::Quilt => "org.quiltmc.quilt-loader",
        LoaderKind::Forge => "net.minecraftforge",
        LoaderKind::NeoForge => "net.neoforged",
    }
}

/// INI value: one line, no control characters.
fn ini(v: &str) -> Result<String> {
    if v.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "a value contains control characters; not exported".into(),
        ));
    }
    Ok(v.to_owned())
}

struct Plan {
    cfg: String,
    pack: String,
    files: Vec<(PathBuf, String, u64)>,
    report: ExportReport,
}

fn plan(
    store: &InstanceStore,
    id: &str,
    dest: &Path,
    include_saves: bool,
    cancel: &Cancellation,
) -> Result<Plan> {
    let instance = store.get(id)?;
    let root = store.root().join(id);
    let archive = dest
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let mut notes = Vec::new();
    let loader = crate::installation::loader(&root)?.map(|l| (l.kind, l.version));
    let mut components = vec![
        serde_json::json!({"uid": "net.minecraft", "version": instance.minecraft_version, "important": true}),
    ];
    if let Some((kind, version)) = &loader {
        if matches!(kind, LoaderKind::Fabric | LoaderKind::Quilt) {
            components.push(serde_json::json!({"uid": "net.fabricmc.intermediary", "version": instance.minecraft_version, "dependencyOnly": true}));
        }
        components.push(serde_json::json!({"uid": component(*kind), "version": version}));
    } else {
        notes.push("no loader is installed: exported as Vanilla".into());
    }
    let pack = serde_json::to_string_pretty(
        &serde_json::json!({"components": components, "formatVersion": 1}),
    )
    .map_err(|_| Error::Unsupported("serialize mmc-pack.json"))?;
    let mut cfg = format!(
        "[General]\nConfigVersion=1.2\nInstanceType=OneSix\nname={}\niconKey=default\n",
        ini(&instance.name)?
    );
    if let Some(text) = storage::read_document(&root.join("launch.toml"))? {
        let t: toml::Table = toml::from_str(&text).map_err(|_| {
            Error::Invalid("launch.toml is invalid; fix it before exporting".into())
        })?;
        let min = t.get("min_ram_mib").and_then(toml::Value::as_integer);
        let max = t.get("max_ram_mib").and_then(toml::Value::as_integer);
        if min.is_some() || max.is_some() {
            cfg.push_str("OverrideMemory=true\n");
            if let Some(v) = min {
                cfg.push_str(&format!("MinMemAlloc={v}\n"));
            }
            if let Some(v) = max {
                cfg.push_str(&format!("MaxMemAlloc={v}\n"));
            }
        }
        if let Some(args) = t.get("jvm_args").and_then(toml::Value::as_array) {
            let args: Vec<&str> = args.iter().filter_map(toml::Value::as_str).collect();
            if args
                .iter()
                .any(|a| a.chars().any(char::is_whitespace) || a.chars().any(char::is_control))
            {
                notes.push("JVM arguments containing spaces cannot be represented in instance.cfg; not exported".into());
            } else if !args.is_empty() {
                cfg.push_str(&format!(
                    "OverrideJavaArgs=true\nJvmArgs={}\n",
                    args.join(" ")
                ));
            }
        }
        for (key, why) in [
            ("java_executable", "the Java path is machine-specific"),
            ("environment", "environment variables may hold secrets"),
            ("game_args", "Prism has no equivalent field"),
        ] {
            if t.contains_key(key) {
                notes.push(format!("{key} not exported: {why}"));
            }
        }
    }
    let game = root.join("minecraft");
    let mut files = Vec::new();
    let mut excluded = Vec::new();
    let mut bytes = 0u64;
    let mut stack = vec![(game.clone(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            cancel.check()?;
            let Ok(name) = e.file_name().into_string() else {
                excluded.push(format!("{rel}<non-UTF-8 name>"));
                continue;
            };
            let child = format!("{rel}{name}");
            if (rel.is_empty()
                && (SKIP.contains(&name.as_str()) || (!include_saves && name == "saves")))
                || name.starts_with(".prism")
            {
                excluded.push(child);
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push((e.path(), format!("{child}/")));
            } else if t.is_file() {
                if name == "session.lock" {
                    continue;
                }
                let n = e.metadata().map_or(0, |m| m.len());
                bytes += n;
                files.push((e.path(), child, n));
                if files.len() > 500_000 {
                    return Err(Error::Unsupported(
                        "the instance has too many files to export",
                    ));
                }
            } else {
                excluded.push(format!("{child} (link or special file)"));
            }
        }
    }
    if !include_saves && game.join("saves").is_dir() {
        notes.push("worlds (saves) not included; pass --include-saves to add them".into());
    }
    let report = ExportReport {
        instance: id.to_owned(),
        destination: dest.to_owned(),
        archive,
        dry_run: false,
        files: files.len() + 2,
        bytes,
        minecraft: instance.minecraft_version,
        loader: loader.map(|(k, v)| (component(k).to_owned(), v)),
        excluded,
        notes,
    };
    Ok(Plan {
        cfg,
        pack,
        files,
        report,
    })
}

/// Export (or, with `dry_run`, only report). The source is read under the
/// operation lock and refused while the game runs (worlds may be written).
pub fn export(
    store: &InstanceStore,
    id: &str,
    dest: &Path,
    include_saves: bool,
    dry_run: bool,
    cancel: &Cancellation,
) -> Result<ExportReport> {
    store.get(id)?;
    if fs::symlink_metadata(dest).is_ok() {
        return Err(Error::Invalid(format!(
            "{} already exists; nothing was overwritten",
            dest.display()
        )));
    }
    let root = store.root().join(id);
    let op = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = (|| {
        let process =
            storage::FileLock::acquire(&root.join(".prism-process.lock")).map_err(|_| {
                Error::Invalid(format!("{id} is running; stop the game before exporting"))
            })?;
        let r = (|| {
            let p = plan(store, id, dest, include_saves, cancel)?;
            if dry_run {
                return Ok(ExportReport {
                    dry_run: true,
                    ..p.report
                });
            }
            if p.report.archive {
                write_zip(&p, dest, cancel)?;
            } else {
                write_dir(&p, dest, cancel)?;
            }
            Ok(p.report)
        })();
        process.finish(r)
    })();
    op.finish(result)
}

fn write_dir(p: &Plan, dest: &Path, cancel: &Cancellation) -> Result<()> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    storage::ensure_directory(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".prism-export-")
        .tempdir_in(parent)
        .map_err(|e| Error::io("create export stage", parent, e))?;
    let s = stage.path();
    storage::create_document(&s.join("instance.cfg"), &p.cfg)?;
    storage::create_document(&s.join("mmc-pack.json"), &p.pack)?;
    for (from, rel, _) in &p.files {
        cancel.check()?;
        let to = s.join("minecraft").join(rel);
        if let Some(d) = to.parent() {
            fs::create_dir_all(d).map_err(|e| Error::io("create export directory", d, e))?;
        }
        let mut input = storage::open_regular(from, false)?;
        let mut out =
            fs::File::create_new(&to).map_err(|e| Error::io("create exported file", &to, e))?;
        std::io::copy(&mut input, &mut out).map_err(|e| Error::io("copy file", from, e))?;
    }
    let s = stage.keep();
    storage::publish_directory(&s, dest).inspect_err(|_| {
        let _ = crate::files::remove_owned_tree(&s);
    })?;
    storage::sync_directory(parent)
}

fn write_zip(p: &Plan, dest: &Path, cancel: &Cancellation) -> Result<()> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    storage::ensure_directory(parent)?;
    let tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| Error::io("create archive", dest, e))?;
    let mut zip = zip::ZipWriter::new(tmp);
    let opt = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let fail = |_| Error::Unsupported("archive write failed");
    zip.start_file("instance.cfg", opt).map_err(fail)?;
    zip.write_all(p.cfg.as_bytes())
        .map_err(|e| Error::io("write archive", dest, e))?;
    zip.start_file("mmc-pack.json", opt).map_err(fail)?;
    zip.write_all(p.pack.as_bytes())
        .map_err(|e| Error::io("write archive", dest, e))?;
    for (from, rel, _) in &p.files {
        cancel.check()?;
        zip.start_file(format!("minecraft/{rel}"), opt)
            .map_err(fail)?;
        let mut input = storage::open_regular(from, false)?;
        std::io::copy(&mut input, &mut zip).map_err(|e| Error::io("archive file", from, e))?;
    }
    let tmp = zip
        .finish()
        .map_err(|_| Error::Unsupported("archive finalize failed"))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync archive", dest, e))?;
    tmp.persist_noclobber(dest)
        .map_err(|e| Error::io("publish archive", dest, e.error))?;
    storage::sync_directory(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;
    #[test]
    fn export_round_trips_through_the_prism_importer_without_secrets() -> R {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("src", Some("Mon instance 世界"), "1.20.1")?)?;
        let root = t.path().join("i/src");
        fs::write(root.join(".prism-installation.json"), br#"{"schema":1,"loader":{"kind":"fabric","version":"0.16.10","stable":true,"minecraft":"1.20.1","minimum_java":17,"overlay":{"id":"x","type":"release"}}}"#)?;
        fs::write(
            root.join("launch.toml"),
            "max_ram_mib = 6144\nmin_ram_mib = 1024\njvm_args = [\"-XX:+UseG1GC\"]\nenvironment = { TOKEN = \"secret-value\" }\njava_executable = \"/opt/java/bin/java\"\n",
        )?;
        let game = root.join("minecraft");
        for d in ["mods", "config", "shaderpacks", "saves/W", "logs"] {
            fs::create_dir_all(game.join(d))?;
        }
        fs::write(game.join("mods/a.jar"), b"jar")?;
        fs::write(game.join("mods/.prism-mods.json"), b"{}")?;
        fs::write(game.join("config/a.toml"), b"x = 1")?;
        fs::write(game.join("options.txt"), b"resourcePacks:[]")?;
        fs::write(game.join("command_history.txt"), b"/login hunter2")?;
        fs::write(game.join("usercache.json"), b"[]")?;
        fs::write(game.join("saves/W/level.dat"), b"w")?;
        fs::write(game.join("logs/latest.log"), b"accessToken=abc")?;
        let c = Cancellation::default();
        let out = t.path().join("export");
        let dry = export(&store, "src", &out, false, true, &c)?;
        assert!(dry.dry_run && !out.exists(), "dry run writes nothing");
        let r = export(&store, "src", &out, false, false, &c)?;
        assert_eq!(r.loader.as_ref().map(|l| l.1.as_str()), Some("0.16.10"));
        assert!(
            export(&store, "src", &out, false, false, &c).is_err(),
            "never overwrites"
        );
        let cfg = fs::read_to_string(out.join("instance.cfg"))?;
        assert!(cfg.contains("MaxMemAlloc=6144") && cfg.contains("JvmArgs=-XX:+UseG1GC"));
        let everything = format!("{cfg}{}", fs::read_to_string(out.join("mmc-pack.json"))?);
        assert!(
            !everything.contains("secret-value") && !everything.contains("/opt/java"),
            "no secrets or machine paths"
        );
        assert!(
            !out.join("minecraft/logs").exists()
                && !out.join("minecraft/saves").exists()
                && !out.join("minecraft/mods/.prism-mods.json").exists()
        );
        assert!(r.notes.iter().any(|n| n.contains("environment")));
        // Round trip through the importer.
        let seen = crate::prism_import::inspect(&out)?;
        assert_eq!(
            (seen.name.as_str(), seen.minecraft.as_deref()),
            ("Mon instance 世界", Some("1.20.1"))
        );
        assert_eq!(
            seen.loader.as_ref().map(|l| (l.0, l.1.as_str())),
            Some((LoaderKind::Fabric, "0.16.10"))
        );
        assert!(
            seen.unsupported_components.is_empty(),
            "{:?}",
            seen.unsupported_components
        );
        assert_eq!(
            (seen.settings.max_ram_mib, seen.settings.min_ram_mib),
            (Some(6144), Some(1024))
        );
        assert_eq!(seen.settings.jvm_args, ["-XX:+UseG1GC"]);
        // ZIP form, with saves.
        let z = t.path().join("export.zip");
        let r = export(&store, "src", &z, true, false, &c)?;
        assert!(r.archive);
        let mut a = zip::ZipArchive::new(fs::File::open(&z)?)?;
        assert!(
            a.by_name("minecraft/saves/W/level.dat").is_ok() && a.by_name("instance.cfg").is_ok()
        );
        assert!(a.by_name("minecraft/logs/latest.log").is_err());
        assert!(
            a.by_name("minecraft/command_history.txt").is_err()
                && a.by_name("minecraft/usercache.json").is_err(),
            "sensitive game-side files excluded"
        );
        Ok(())
    }
}
