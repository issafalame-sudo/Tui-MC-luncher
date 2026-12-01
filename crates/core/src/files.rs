//! Confined, bounded publication helpers. Stores must be controlled by the user;
//! this is not a sandbox against malicious same-user ancestor replacement.
use crate::{
    Error, Result,
    downloads::{self, Artifact, Cancellation},
    storage,
};
use serde::Serialize;
use std::{fs, io::Write, path::Path};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub fn json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path
        .parent()
        .ok_or(Error::Unsupported("state lacks parent"))?;
    storage::ensure_directory(parent)?;
    downloads::reject_nonregular_destination(path)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".prism-copy-")
        .tempfile_in(parent)
        .map_err(|e| Error::io("create state temporary", parent, e))?;
    {
        let mut writer = LimitedWriter {
            inner: std::io::BufWriter::new(temp.as_file_mut()),
            remaining: downloads::MAX_JSON_BYTES,
        };
        serde_json::to_writer(&mut writer, value).map_err(|_| {
            Error::Unsupported(
                "cannot serialize state or state exceeds size limit; previous state preserved",
            )
        })?;
        writer
            .flush()
            .map_err(|e| Error::io("flush state", path, e))?;
    }
    temp.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync state", path, e))?;
    temp.persist(path)
        .map_err(|e| Error::io("publish state", path, e.error))?;
    // The rename is the commit point; reporting a failure now would make
    // callers undo a change that has already been published.
    if let Err(e) = storage::sync_directory(parent) {
        tracing::warn!(error = %e, "state published; directory sync failed");
    }
    Ok(())
}

struct LimitedWriter<W> {
    inner: W,
    remaining: u64,
}
impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(std::io::Error::other("state exceeds limit"));
        }
        let n = self.inner.write(bytes)?;
        self.remaining -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
/// Stream bounded metadata without retaining its JSON byte buffer alongside models.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    use std::io::Read;
    let file = storage::open_regular(path, false)?;
    if file
        .metadata()
        .map_err(|e| Error::io("inspect JSON", path, e))?
        .len()
        > downloads::MAX_JSON_BYTES
    {
        return Err(Error::Unsupported("JSON exceeds size limit"));
    }
    let mut reader = std::io::BufReader::new(file).take(downloads::MAX_JSON_BYTES + 1);
    let value = serde_json::from_reader(&mut reader)
        .map_err(|_| Error::Unsupported("invalid or oversized JSON state; contents omitted"))?;
    if reader.limit() == 0 {
        return Err(Error::Unsupported("JSON grew beyond size limit"));
    }
    Ok(value)
}

pub async fn materialize(
    source: &Path,
    destination: &Path,
    artifact: &Artifact,
    cancel: &Cancellation,
) -> Result<()> {
    cancel.check()?;
    if downloads::verify_file(destination, artifact, cancel).await? {
        return Ok(());
    }
    let parent = destination
        .parent()
        .ok_or(Error::Unsupported("file lacks parent"))?;
    storage::ensure_directory(parent)?;
    let temp = tempfile::Builder::new()
        .prefix(".prism-copy-")
        .tempfile_in(parent)
        .map_err(|e| Error::io("create file temporary", parent, e))?;
    let mut input = tokio::fs::File::from_std(storage::open_regular(source, false)?);
    let mut output = tokio::fs::File::from_std(
        temp.reopen()
            .map_err(|e| Error::io("open temporary file", destination, e))?,
    );
    let mut buffer = vec![0; 65536].into_boxed_slice();
    let mut count = 0;
    loop {
        cancel.check()?;
        let read = input
            .read(&mut buffer)
            .await
            .map_err(|e| Error::io("read source", source, e))?;
        if read == 0 {
            break;
        }
        count += read as u64;
        if count > artifact.size {
            return Err(Error::Integrity {
                path: source.into(),
                reason: "source grew beyond expected size",
            });
        }
        output
            .write_all(&buffer[..read])
            .await
            .map_err(|e| Error::io("copy verified file", destination, e))?;
    }
    output
        .flush()
        .await
        .map_err(|e| Error::io("flush copy", destination, e))?;
    output
        .sync_all()
        .await
        .map_err(|e| Error::io("sync copy", destination, e))?;
    drop(output);
    if !downloads::verify_file(temp.path(), artifact, cancel).await? {
        return Err(Error::Integrity {
            path: destination.into(),
            reason: "materialized file hash mismatch",
        });
    }
    temp.persist(destination)
        .map_err(|e| Error::io("publish copy", destination, e.error))?;
    storage::sync_directory(parent)
}

/// Only for an explicitly authorized, launcher-owned tree. Never follow links.
pub fn remove_owned_tree(root: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(root).map_err(|e| Error::io("inspect owned tree", root, e))?;
    if !meta.file_type().is_dir() {
        return Err(Error::Invalid("owned tree must be a real directory".into()));
    }
    for entry in fs::read_dir(root).map_err(|e| Error::io("read owned tree", root, e))? {
        let entry = entry.map_err(|e| Error::io("read owned entry", root, e))?;
        let kind = entry
            .file_type()
            .map_err(|e| Error::io("inspect owned entry", entry.path(), e))?;
        if kind.is_dir() {
            remove_owned_tree(&entry.path())?;
        } else if kind.is_file() || kind.is_symlink() {
            fs::remove_file(entry.path())
                .map_err(|e| Error::io("remove owned file", entry.path(), e))?;
        } else {
            return Err(Error::Invalid(
                "unexpected special file in owned tree; preserved".into(),
            ));
        }
    }
    fs::remove_dir(root).map_err(|e| Error::io("remove owned directory", root, e))
}

/// Remove a launcher-marked stage that untrusted processors wrote into:
/// owner permissions are restored on directories and special files (FIFOs,
/// sockets, links) are unlinked, never followed.
pub fn remove_stage_tree(root: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(root).map_err(|e| Error::io("inspect stage", root, e))?;
    if !meta.file_type().is_dir() {
        return Err(Error::Invalid("stage must be a real directory".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))
            .map_err(|e| Error::io("restore stage permissions", root, e))?;
    }
    for entry in fs::read_dir(root).map_err(|e| Error::io("read stage", root, e))? {
        let entry = entry.map_err(|e| Error::io("read stage entry", root, e))?;
        let kind = entry
            .file_type()
            .map_err(|e| Error::io("inspect stage entry", entry.path(), e))?;
        if kind.is_dir() {
            remove_stage_tree(&entry.path())?;
        } else {
            fs::remove_file(entry.path())
                .map_err(|e| Error::io("remove stage entry", entry.path(), e))?;
        }
    }
    fs::remove_dir(root).map_err(|e| Error::io("remove stage directory", root, e))
}

/// Refuse `base/relative` if any existing component below `base` is a link.
pub fn reject_symlink_components(base: &Path, relative: &str) -> Result<()> {
    let mut path = base.to_owned();
    for part in relative.split('/') {
        path.push(part);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Error::Integrity {
                path,
                reason: "processor output path contains a symbolic link",
            });
        }
    }
    Ok(())
}

/// Local extraction verification descriptor, not a downloadable URL.
pub fn fingerprint(path: &Path, cancel: &Cancellation) -> Result<Artifact> {
    use sha1::{Digest, Sha1};
    use std::io::Read;
    let mut file = storage::open_regular(path, false)?;
    let mut hasher = Sha1::new();
    let mut buffer = [0; 65536];
    let mut size = 0;
    loop {
        cancel.check()?;
        let n = file
            .read(&mut buffer)
            .map_err(|e| Error::io("hash local file", path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        size += n as u64;
    }
    let sha1 = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Ok(Artifact {
        url: String::new(),
        sha1,
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn hostile_stage_contents_are_removable_and_links_never_followed()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir()?;
        let stage = t.path().join("stage-x");
        std::fs::create_dir_all(stage.join("locked/inner"))?;
        std::fs::write(stage.join("locked/inner/f"), "x")?;
        rustix::fs::mknodat(
            rustix::fs::CWD,
            stage.join("fifo"),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR,
            0,
        )?;
        std::fs::write(t.path().join("outside"), "keep")?;
        std::os::unix::fs::symlink(t.path().join("outside"), stage.join("link"))?;
        std::fs::set_permissions(stage.join("locked"), std::fs::Permissions::from_mode(0o000))?;
        // dev.5's remove_owned_tree failed here and blocked every later install.
        assert!(remove_owned_tree(&stage).is_err());
        std::fs::set_permissions(stage.join("locked"), std::fs::Permissions::from_mode(0o000))?;
        remove_stage_tree(&stage)?;
        assert!(!stage.exists());
        assert_eq!(std::fs::read_to_string(t.path().join("outside"))?, "keep");
        let base = t.path().join("libs");
        std::fs::create_dir_all(&base)?;
        std::os::unix::fs::symlink(t.path(), base.join("net"))?;
        assert!(reject_symlink_components(&base, "net/outside").is_err());
        assert!(reject_symlink_components(&base, "org/x.jar").is_ok());
        Ok(())
    }
    #[test]
    fn streaming_state_bounds_preserve_previous_file()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let path = t.path().join("state.json");
        json(&path, &serde_json::json!({"old":true}))?;
        let before = std::fs::read(&path)?;
        assert!(json(&path, &"x".repeat(downloads::MAX_JSON_BYTES as usize + 1)).is_err());
        assert_eq!(before, std::fs::read(&path)?);
        let v: serde_json::Value = read_json(&path)?;
        assert_eq!(v["old"], true);
        std::fs::write(&path, b"{} trailing")?;
        assert!(read_json::<serde_json::Value>(&path).is_err());
        Ok(())
    }
}
