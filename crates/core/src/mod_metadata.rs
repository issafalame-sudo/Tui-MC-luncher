//! Read a mod JAR's own loader metadata (never its code): `fabric.mod.json`,
//! `quilt.mod.json`, `META-INF/neoforge.mods.toml` or `META-INF/mods.toml`.
//! Archives are untrusted and pass the shared archive policy first.
use crate::{
    Error, Result,
    archives::{self, ArchiveLimits},
    downloads::Cancellation,
    storage,
};
use serde::Serialize;
use std::path::Path;

const MAX_METADATA_BYTES: u64 = 1024 * 1024;
pub const MOD_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 65536,
    max_entry_bytes: 512 * 1024 * 1024,
    max_total_bytes: 2048 * 1024 * 1024,
    max_ratio: 1000,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModMetadata {
    pub loader: &'static str,
    pub id: String,
    pub version: String,
    pub name: String,
}

fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(128).collect()
}

pub fn read(path: &Path, cancel: &Cancellation) -> Result<Option<ModMetadata>> {
    let file = storage::open_regular(path, false)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|_| Error::Unsupported("not a valid JAR/ZIP archive"))?;
    let names = archives::validate_archive(&mut archive, MOD_LIMITS, cancel)?;
    let has = |n: &str| names.iter().any(|x| x == n);
    if has("fabric.mod.json") {
        let bytes = archives::read_entry(&mut archive, "fabric.mod.json", MAX_METADATA_BYTES)?;
        return Ok(parse_fabric(&bytes));
    }
    if has("quilt.mod.json") {
        let bytes = archives::read_entry(&mut archive, "quilt.mod.json", MAX_METADATA_BYTES)?;
        return Ok(parse_quilt(&bytes));
    }
    for (name, loader) in [
        ("META-INF/neoforge.mods.toml", "neoforge"),
        ("META-INF/mods.toml", "forge"),
    ] {
        if has(name) {
            let bytes = archives::read_entry(&mut archive, name, MAX_METADATA_BYTES)?;
            return Ok(parse_toml(&bytes, loader));
        }
    }
    Ok(None)
}

fn parse_fabric(bytes: &[u8]) -> Option<ModMetadata> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    Some(ModMetadata {
        loader: "fabric",
        id: clean(v.get("id")?.as_str()?),
        version: clean(v.get("version").and_then(|x| x.as_str()).unwrap_or("")),
        name: clean(v.get("name").and_then(|x| x.as_str()).unwrap_or("")),
    })
}
fn parse_quilt(bytes: &[u8]) -> Option<ModMetadata> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let q = v.get("quilt_loader")?;
    Some(ModMetadata {
        loader: "quilt",
        id: clean(q.get("id")?.as_str()?),
        version: clean(q.get("version").and_then(|x| x.as_str()).unwrap_or("")),
        name: clean(
            q.get("metadata")
                .and_then(|m| m.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or(""),
        ),
    })
}
fn parse_toml(bytes: &[u8], loader: &'static str) -> Option<ModMetadata> {
    let text = std::str::from_utf8(bytes).ok()?;
    let v: toml::Value = toml::from_str(text).ok()?;
    let first = v.get("mods")?.as_array()?.first()?;
    Some(ModMetadata {
        loader,
        id: clean(first.get("modId")?.as_str()?),
        // `${file.jarVersion}` placeholders are reported verbatim.
        version: clean(first.get("version").and_then(|x| x.as_str()).unwrap_or("")),
        name: clean(
            first
                .get("displayName")
                .and_then(|x| x.as_str())
                .unwrap_or(""),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn jar(
        entries: &[(&str, &str)],
    ) -> std::result::Result<tempfile::NamedTempFile, Box<dyn std::error::Error>> {
        let mut f = tempfile::NamedTempFile::new()?;
        {
            let mut w = zip::ZipWriter::new(f.as_file_mut());
            for (n, c) in entries {
                w.start_file(*n, zip::write::SimpleFileOptions::default())?;
                w.write_all(c.as_bytes())?;
            }
            w.finish()?;
        }
        Ok(f)
    }
    #[test]
    fn reads_each_loader_format_and_ignores_others()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let c = Cancellation::default();
        let f = jar(&[(
            "fabric.mod.json",
            r#"{"schemaVersion":1,"id":"sodium","version":"0.5.13","name":"Sodium"}"#,
        )])?;
        assert_eq!(read(f.path(), &c)?.map(|m| m.id), Some("sodium".into()));
        let q = jar(&[(
            "quilt.mod.json",
            r#"{"quilt_loader":{"id":"qsl","version":"1"}}"#,
        )])?;
        assert_eq!(read(q.path(), &c)?.map(|m| m.loader), Some("quilt"));
        let n = jar(&[(
            "META-INF/neoforge.mods.toml",
            "modLoader=\"javafml\"\n[[mods]]\nmodId=\"jei\"\nversion=\"${file.jarVersion}\"\n",
        )])?;
        let m = read(n.path(), &c)?.ok_or("missing")?;
        assert_eq!((m.loader, m.id.as_str()), ("neoforge", "jei"));
        let none = jar(&[("assets/x.txt", "x")])?;
        assert_eq!(read(none.path(), &c)?, None);
        let bad = jar(&[("fabric.mod.json", "{ not json")])?;
        assert_eq!(read(bad.path(), &c)?, None);
        let evil = jar(&[("../fabric.mod.json", "{}")])?;
        assert!(
            read(evil.path(), &c).is_err(),
            "traversal entries refuse the archive"
        );
        Ok(())
    }
}
