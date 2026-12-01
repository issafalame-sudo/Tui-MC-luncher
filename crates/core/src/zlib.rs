//! zlib provenance diagnostics for Forge-family installer processors.
//!
//! Forge declares SHA-1s of processor outputs that were produced with the
//! classic zlib. A Java runtime whose `lib/libzip.so` dynamically links the
//! system `libz.so.1` produces different bytes when that library is zlib-ng
//! (Fedora 40+ ships only `zlib-ng-compat`), so verification fails. This
//! module reads `DT_NEEDED` from the ELF dynamic section (bounded, no code
//! is loaded) and resolves the system `libz.so.1` link target. Hash checks
//! are never relaxed; this only explains failures and suggests runtimes.
use std::path::{Path, PathBuf};

const MAX_ELF: u64 = 32 * 1024 * 1024;

fn u16le(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn u32le(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn u64le(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// `DT_NEEDED` entries of a 64-bit little-endian ELF object.
pub fn needed(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.get(..4)? != b"\x7fELF" || *bytes.get(4)? != 2 || *bytes.get(5)? != 1 {
        return None;
    }
    let phoff = usize::try_from(u64le(bytes, 0x20)?).ok()?;
    let phentsize = usize::from(u16le(bytes, 0x36)?);
    let phnum = usize::from(u16le(bytes, 0x38)?);
    if phentsize < 56 || phnum > 256 {
        return None;
    }
    let mut loads = Vec::new();
    let mut dynamic = None;
    for i in 0..phnum {
        let h = phoff.checked_add(i.checked_mul(phentsize)?)?;
        let kind = u32le(bytes, h)?;
        let offset = u64le(bytes, h + 8)?;
        let vaddr = u64le(bytes, h + 16)?;
        let filesz = u64le(bytes, h + 32)?;
        match kind {
            1 => loads.push((vaddr, offset, filesz)),
            2 => dynamic = Some((offset, filesz)),
            _ => {}
        }
    }
    let (doff, dsize) = dynamic?;
    let (mut strtab, mut names) = (None, Vec::new());
    let mut i = 0u64;
    while i + 16 <= dsize.min(64 * 1024) {
        let o = usize::try_from(doff + i).ok()?;
        let tag = u64le(bytes, o)?;
        let val = u64le(bytes, o + 8)?;
        match tag {
            0 => break,
            1 => names.push(val),
            5 => strtab = Some(val),
            _ => {}
        }
        i += 16;
    }
    let strtab = strtab?;
    let (vaddr, offset, _) = loads
        .iter()
        .find(|(v, _, size)| strtab >= *v && strtab < v + size)?;
    let base = usize::try_from(strtab - vaddr + offset).ok()?;
    names
        .into_iter()
        .map(|n| {
            let start = base.checked_add(usize::try_from(n).ok()?)?;
            let rest = bytes.get(start..)?;
            let end = rest.iter().take(256).position(|&c| c == 0)?;
            String::from_utf8(rest[..end].to_vec()).ok()
        })
        .collect()
}

/// Whether `<java home>/lib/libzip.so` links the system zlib (`None` when
/// not determinable, e.g. non-ELF platforms or a missing file).
pub fn runtime_links_system_zlib(java_home: &Path) -> Option<bool> {
    let path = java_home.join("lib/libzip.so");
    let file = crate::storage::open_regular(&path, false).ok()?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_ELF), &mut bytes).ok()?;
    Some(needed(&bytes)?.iter().any(|n| n.starts_with("libz.so")))
}

/// The resolved system `libz.so.1` when it is zlib-ng's compatibility build.
pub fn system_zlib_ng() -> Option<PathBuf> {
    for dir in [
        "/usr/lib64",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib",
        "/lib64",
    ] {
        let link = Path::new(dir).join("libz.so.1");
        if let Ok(target) = std::fs::read_link(&link) {
            return target
                .to_string_lossy()
                .contains("zlib-ng")
                .then(|| Path::new(dir).join(target));
        }
        if link.is_file() {
            return None;
        }
    }
    None
}

/// Java home of an executable `<home>/bin/java`.
pub fn java_home(executable: &Path) -> Option<PathBuf> {
    let real = executable.canonicalize().ok()?;
    let bin = real.parent()?;
    bin.ends_with("bin")
        .then(|| bin.parent().map(Path::to_owned))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_needed_libraries_from_real_elf_objects() {
        // Host binaries are used when present; synthetic garbage must not panic.
        for garbage in [
            &b""[..],
            b"\x7fELF\x02\x01",
            &[
                0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff,
                0xff, 0xff,
            ][..],
        ] {
            assert!(needed(garbage).is_none());
        }
        if let Ok(bytes) = std::fs::read("/usr/bin/bwrap")
            && let Some(names) = needed(&bytes)
        {
            assert!(names.iter().any(|n| n.starts_with("libc.so")), "{names:?}");
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProcessorAdvice {
    pub system_zlib: PathBuf,
    pub selected: PathBuf,
    /// Detected runtimes (≥ the required major, host architecture) whose
    /// `libzip.so` does not link the system zlib.
    pub alternatives: Vec<PathBuf>,
}
impl ProcessorAdvice {
    pub fn message(&self) -> String {
        let alt = if self.alternatives.is_empty() {
            "no installed runtime with bundled zlib was found".to_owned()
        } else {
            format!(
                "runtimes with bundled zlib: {} (retry with --java {})",
                self.alternatives
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                self.alternatives[0].display()
            )
        };
        format!(
            "{} links the system zlib, which is zlib-ng ({}); Forge processor outputs may not match the installer's declared hashes. Hashes are still enforced; {alt}",
            self.selected.display(),
            self.system_zlib.display()
        )
    }
}

/// Explain a likely zlib-ng mismatch before running processors, listing
/// compatible alternatives. `None` when the risk is not present.
pub async fn processor_advice(
    selected: &Path,
    required_major: u16,
    managed_runtimes: &Path,
    cancel: &crate::downloads::Cancellation,
) -> crate::Result<Option<ProcessorAdvice>> {
    let Some(system_zlib) = system_zlib_ng() else {
        return Ok(None);
    };
    let links = java_home(selected).and_then(|h| runtime_links_system_zlib(&h));
    if links != Some(true) {
        return Ok(None);
    }
    let inventory = crate::java::discover(managed_runtimes, cancel).await?;
    let mut alternatives: Vec<PathBuf> = inventory
        .runtimes
        .into_iter()
        .filter(|r| r.major_version >= required_major && r.architecture == std::env::consts::ARCH)
        .filter(|r| {
            java_home(&r.executable).and_then(|h| runtime_links_system_zlib(&h)) == Some(false)
        })
        .map(|r| r.executable)
        .collect();
    alternatives.sort();
    alternatives.dedup();
    Ok(Some(ProcessorAdvice {
        system_zlib,
        selected: selected.to_owned(),
        alternatives,
    }))
}
