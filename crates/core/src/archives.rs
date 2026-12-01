//! Native ZIP extraction into owned scratch only; no mangling, links or bombs.
use crate::{Error, Result, downloads::Cancellation, minecraft::safe_relative_path, storage};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    path::Path,
};

/// Bounds applied before any byte of an untrusted ZIP/JAR is used.
#[derive(Debug, Clone, Copy)]
pub struct ArchiveLimits {
    pub max_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    /// Maximum expansion ratio for entries above 1 MiB (zip-bomb guard).
    pub max_ratio: u64,
}
pub const NATIVE_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 4096,
    max_entry_bytes: 256 * 1024 * 1024,
    max_total_bytes: 512 * 1024 * 1024,
    max_ratio: 1000,
};
pub const INSTALLER_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 65536,
    max_entry_bytes: 512 * 1024 * 1024,
    max_total_bytes: 2048 * 1024 * 1024,
    max_ratio: 1000,
};

/// Single archive policy shared by native extraction, installer inspection and
/// class-file scanning: portable safe relative names, case-insensitive
/// duplicate/alias rejection, no links/special/encrypted entries, bounded
/// sizes and expansion ratio. Returns the validated entry names.
pub fn validate_archive<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    limits: ArchiveLimits,
    cancel: &Cancellation,
) -> Result<Vec<String>> {
    if archive.len() > limits.max_entries {
        return Err(Error::Unsupported("archive has too many entries"));
    }
    let mut names = BTreeSet::new();
    let mut ordered = Vec::with_capacity(archive.len());
    let mut expanded = 0u64;
    for i in 0..archive.len() {
        cancel.check()?;
        let entry = archive
            .by_index(i)
            .map_err(|_| Error::Unsupported("invalid archive entry"))?;
        let name = entry
            .name()
            .map_err(|_| Error::Unsupported("invalid archive filename encoding"))?
            .into_owned();
        let trimmed = name.trim_end_matches('/');
        safe_relative_path(trimmed)?;
        if !names.insert(trimmed.to_ascii_lowercase()) {
            return Err(Error::Unsupported("duplicate/aliased archive path"));
        }
        if entry.is_symlink()
            || entry.encrypted()
            || entry
                .unix_mode()
                .is_some_and(|m| ![0, 0o100000, 0o040000].contains(&(m & 0o170000)))
        {
            return Err(Error::Unsupported(
                "archive links/special/encrypted entries refused",
            ));
        }
        expanded = expanded
            .checked_add(entry.size())
            .ok_or(Error::Unsupported("archive size overflow"))?;
        if entry.size() > limits.max_entry_bytes
            || expanded > limits.max_total_bytes
            || (entry.size() > 1024 * 1024
                && entry.size() / entry.compressed_size().max(1) > limits.max_ratio)
        {
            return Err(Error::Unsupported("archive exceeds extraction limits"));
        }
        ordered.push(name);
    }
    Ok(ordered)
}

/// Read one bounded entry fully into memory (metadata/manifests only).
pub fn read_entry<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    max: u64,
) -> Result<Vec<u8>> {
    let entry = archive
        .by_name(name)
        .map_err(|_| Error::Unsupported("archive entry missing"))?;
    if entry.size() > max {
        return Err(Error::Unsupported("archive entry exceeds size bound"));
    }
    let mut bytes = Vec::new();
    entry
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unsupported("archive entry decompression/CRC failed"))?;
    if bytes.len() as u64 > max {
        return Err(Error::Unsupported("archive entry exceeds size bound"));
    }
    Ok(bytes)
}

/// Stream one validated entry to a new file, enforcing its declared size.
pub fn extract_entry<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    destination: &Path,
    max: u64,
    cancel: &Cancellation,
) -> Result<()> {
    let mut entry = archive
        .by_name(name)
        .map_err(|_| Error::Unsupported("archive entry missing"))?;
    if entry.size() > max || entry.is_dir() {
        return Err(Error::Unsupported("archive entry not extractable"));
    }
    let parent = destination
        .parent()
        .ok_or(Error::Unsupported("extraction path lacks parent"))?;
    storage::ensure_directory(parent)?;
    let mut output = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| Error::io("create extracted file", destination, e))?;
    copy_bounded(&mut entry, output.as_file_mut(), destination, cancel)?;
    output
        .as_file()
        .sync_all()
        .map_err(|e| Error::io("sync extracted file", destination, e))?;
    output
        .persist_noclobber(destination)
        .map_err(|e| Error::io("publish extracted file", destination, e.error))?;
    Ok(())
}

fn copy_bounded(
    entry: &mut zip::read::ZipFile<'_, impl Read>,
    output: &mut std::fs::File,
    path: &Path,
    cancel: &Cancellation,
) -> Result<()> {
    let mut buffer = [0; 65536];
    let mut written = 0u64;
    loop {
        cancel.check()?;
        let n = entry
            .read(&mut buffer)
            .map_err(|e| Error::io("decompress/CRC-check entry", path, e))?;
        if n == 0 {
            break;
        }
        written += n as u64;
        if written > entry.size() {
            return Err(Error::Unsupported("entry exceeded declared size"));
        }
        output
            .write_all(&buffer[..n])
            .map_err(|e| Error::io("write extracted entry", path, e))?;
    }
    if written != entry.size() {
        return Err(Error::Unsupported("entry truncated"));
    }
    Ok(())
}

/// Lowest Java major able to load every non-versioned class in a JAR, derived
/// from class-file major versions (major - 44). Multi-release overlays under
/// `META-INF/versions/` are excluded because the base classes must load first.
pub fn class_file_java_floor(source: &Path, cancel: &Cancellation) -> Result<u16> {
    let file = storage::open_regular(source, false)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("invalid JAR archive"))?;
    let names = validate_archive(&mut archive, INSTALLER_LIMITS, cancel)?;
    let mut highest = 0u16;
    for name in names
        .iter()
        .filter(|n| n.ends_with(".class") && !n.starts_with("META-INF/"))
    {
        cancel.check()?;
        let mut entry = archive
            .by_name(name)
            .map_err(|_| Error::Unsupported("invalid class entry"))?;
        let mut header = [0u8; 8];
        entry
            .read_exact(&mut header)
            .map_err(|_| Error::Unsupported("truncated class file"))?;
        if header[..4] != [0xCA, 0xFE, 0xBA, 0xBE] {
            return Err(Error::Unsupported("invalid class file magic"));
        }
        let major = u16::from_be_bytes([header[6], header[7]]);
        if !(45..=200).contains(&major) {
            return Err(Error::Unsupported("unsupported class file version"));
        }
        highest = highest.max(major);
    }
    if highest == 0 {
        return Err(Error::Unsupported("JAR contains no class files"));
    }
    // Class version 52 = Java 8; earlier class versions still require Java 8
    // or newer in practice for modern launchers, but report the exact floor.
    Ok(highest.saturating_sub(44).max(1))
}

pub fn extract_natives(
    source: &Path,
    destination: &Path,
    excludes: &[String],
    cancel: &Cancellation,
) -> Result<()> {
    let file = storage::open_regular(source, false)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("invalid native ZIP"))?;
    // Inspect all entries before creating anything, including excluded names.
    validate_archive(&mut archive, NATIVE_LIMITS, cancel)?;
    storage::ensure_directory(destination)?;
    for i in 0..archive.len() {
        cancel.check()?;
        let mut entry = archive
            .by_index(i)
            .map_err(|_| Error::Unsupported("invalid ZIP entry"))?;
        let name = entry
            .name()
            .map_err(|_| Error::Unsupported("invalid ZIP filename"))?
            .into_owned();
        if excludes.iter().any(|prefix| name.starts_with(prefix)) || name.starts_with("META-INF/") {
            continue;
        }
        let path = destination.join(safe_relative_path(name.trim_end_matches('/'))?);
        if entry.is_dir() {
            storage::ensure_directory(&path)?;
            continue;
        }
        let parent = path
            .parent()
            .ok_or(Error::Unsupported("native path lacks parent"))?;
        storage::ensure_directory(parent)?;
        let mut output = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| Error::io("create extracted file", &path, e))?;
        copy_bounded(&mut entry, output.as_file_mut(), &path, cancel)?;
        output
            .as_file()
            .sync_all()
            .map_err(|e| Error::io("sync native", &path, e))?;
        output
            .persist_noclobber(&path)
            .map_err(|e| Error::io("publish native without overwriting", &path, e.error))?;
        storage::sync_directory(parent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(root: &Path, name: &str, data: &[u8]) -> Result<std::path::PathBuf> {
        let path = root.join("archive.zip");
        let file =
            std::fs::File::create(&path).map_err(|e| Error::io("create fixture", &path, e))?;
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .map_err(|_| Error::Unsupported("fixture ZIP"))?;
        writer
            .write_all(data)
            .map_err(|e| Error::io("write fixture", &path, e))?;
        writer
            .finish()
            .map_err(|_| Error::Unsupported("finish ZIP"))?;
        Ok(path)
    }
    #[test]
    fn extraction_paths_and_valid_native() -> std::result::Result<(), Box<dyn std::error::Error>> {
        for name in ["../escape", "/absolute", "C:/bad", "con.dll", "folder./x"] {
            let root = tempfile::tempdir()?;
            let p = fixture(root.path(), name, b"unsafe")?;
            assert!(
                extract_natives(
                    &p,
                    &root.path().join("natives"),
                    &[],
                    &Cancellation::default()
                )
                .is_err()
            );
            assert!(!root.path().join("natives").exists());
        }
        let root = tempfile::tempdir()?;
        let p = fixture(root.path(), "libtest.so", b"native data")?;
        extract_natives(
            &p,
            &root.path().join("natives"),
            &[],
            &Cancellation::default(),
        )?;
        assert_eq!(
            std::fs::read(root.path().join("natives/libtest.so"))?,
            b"native data"
        );
        Ok(())
    }

    #[test]
    fn rejects_symlink_alias_and_compression_bomb()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        for kind in ["symlink", "alias", "bomb"] {
            let root = tempfile::tempdir()?;
            let path = root.path().join("bad.zip");
            let mut writer = zip::ZipWriter::new(std::fs::File::create(&path)?);
            match kind {
                "symlink" => {
                    writer.add_symlink(
                        "link",
                        "../escape",
                        zip::write::SimpleFileOptions::default(),
                    )?;
                }
                "alias" => {
                    for name in ["native.dll", "NATIVE.dll"] {
                        writer.start_file(name, zip::write::SimpleFileOptions::default())?;
                        writer.write_all(b"data")?;
                    }
                }
                _ => {
                    writer.start_file(
                        "bomb",
                        zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Deflated),
                    )?;
                    writer.write_all(&vec![0; 2 * 1024 * 1024])?;
                }
            }
            writer.finish()?;
            assert!(
                extract_natives(
                    &path,
                    &root.path().join("output"),
                    &[],
                    &Cancellation::default()
                )
                .is_err(),
                "accepted {kind}"
            );
            assert!(!root.path().join("output").exists());
        }
        Ok(())
    }
}
