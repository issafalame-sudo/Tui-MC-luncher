//! One authoritative atomic pointer, retaining exactly one verified rollback target.
use crate::{
    Error, Result,
    downloads::{Cancellation, verify_file},
    files,
    instances::{Instance, InstanceStore},
    loaders::{Fabric, LoaderAdapter, LoaderKind, Quilt, ResolvedLoader},
    minecraft::VersionService,
    storage,
    vanilla::{Prepared, VanillaInstaller},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
#[derive(Clone, Serialize, Deserialize)]
pub struct Installation {
    pub schema: u32,
    pub loader: Option<ResolvedLoader>,
    pub prepared: Prepared,
    pub previous: Option<Box<Installation>>,
}
mod record;
pub use record::SCHEMA as RECORD_SCHEMA;

/// Current generation only (the rollback generation is skipped while parsing).
pub fn current(root: &Path) -> Result<Option<Installation>> {
    record::read_current(&root.join(".prism-installation.json"))
}
pub fn loader(root: &Path) -> Result<Option<ResolvedLoader>> {
    record::read_loader(&root.join(".prism-installation.json"))
}
/// Full record including the previous generation; only rollback needs it.
pub fn load(root: &Path) -> Result<Option<Installation>> {
    record::read_full(&root.join(".prism-installation.json"))
}
pub fn legacy(root: &Path) -> Result<Option<Installation>> {
    if let Some(i) = current(root)? {
        return Ok(Some(i));
    }
    match files::read_json::<Prepared>(&root.join(".prism-prepared.json")) {
        Ok(prepared) => Ok(Some(Installation {
            schema: 1,
            loader: None,
            prepared,
            previous: None,
        })),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
/// Publish `prepared` as the current generation. Writing the pointer is the
/// single commit point: once it succeeds the installation is committed.
/// Verification metadata and stale-native cleanup run afterwards as
/// best-effort housekeeping; their failure is logged, never reported as an
/// installation failure, and can never make an old record describe the new
/// generation (records are keyed by native generation path).
pub fn commit(
    root: &Path,
    prepared: Prepared,
    loader: Option<ResolvedLoader>,
) -> Result<Installation> {
    let path = root.join(".prism-installation.json");
    // Schema-2 records: carry the current generation forward verbatim as the
    // rollback target instead of decoding thousands of file entries.
    if let Ok(record::RawRead::Raw(raw)) = record::read_raw_current(&path) {
        let i = Installation {
            schema: record::SCHEMA,
            loader,
            prepared,
            previous: None,
        };
        record::write_with_raw_previous(&path, &i, &raw)?;
        housekeeping(root, &i, Some(&raw.natives_directory));
        return Ok(i);
    }
    // An unreadable record must not block the reinstall that repairs it:
    // keep a copy aside and commit without a rollback generation.
    let mut previous = match legacy(root) {
        Ok(p) => p,
        Err(e @ (Error::Unsupported(_) | Error::Document { .. } | Error::Invalid(_))) => {
            let path = root.join(".prism-installation.json");
            let aside = root.join(".prism-installation.json.unreadable");
            if path.exists() {
                std::fs::rename(&path, &aside)
                    .map_err(|io| Error::io("set aside unreadable record", &path, io))?;
            }
            tracing::warn!(error = %e, "unreadable installation record kept as .prism-installation.json.unreadable; committing without rollback generation");
            None
        }
        Err(e) => return Err(e),
    };
    if let Some(p) = &mut previous {
        p.previous = None;
    }
    let i = Installation {
        schema: record::SCHEMA,
        loader,
        prepared,
        previous: previous.map(Box::new),
    };
    record::write(&root.join(".prism-installation.json"), &i)?;
    let previous_natives = i
        .previous
        .as_ref()
        .map(|p| p.prepared.natives_directory.clone());
    housekeeping(root, &i, previous_natives.as_deref());
    Ok(i)
}

fn housekeeping(root: &Path, i: &Installation, previous_natives: Option<&Path>) {
    if let Err(e) = verification_record(root, &i.prepared, content_bytes(&i.prepared), 0) {
        tracing::warn!(error = %e, "installation committed; verification metadata not recorded");
    }
    if let Err(e) = prune_natives(root, i, previous_natives) {
        tracing::warn!(error = %e, "installation committed; stale native generations kept for a later cleanup");
    }
}
fn content_bytes(prepared: &Prepared) -> u64 {
    prepared
        .files
        .iter()
        .chain(&prepared.native_files)
        .map(|f| (&f.path, f.artifact.size))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .sum()
}
fn prune_natives(root: &Path, i: &Installation, previous_natives: Option<&Path>) -> Result<()> {
    let natives = root.join(".prism/natives");
    for entry in std::fs::read_dir(&natives)
        .map_err(|e| Error::io("read native generations", &natives, e))?
    {
        let entry = entry.map_err(|e| Error::io("read native generation", &natives, e))?;
        let path = entry.path();
        if path != i.prepared.natives_directory
            && previous_natives.is_none_or(|p| p != path)
            && entry
                .file_name()
                .to_string_lossy()
                .starts_with("native-stage-")
            && crate::vanilla::owned_stage(&path)?
        {
            files::remove_owned_tree(&path)?;
        }
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct VerificationRecord {
    pub checked_at_unix_ms: u64,
    pub generation: PathBuf,
    pub files: usize,
    pub verified_bytes: u64,
    pub damaged_entries: usize,
}
fn verification_record(
    root: &Path,
    prepared: &Prepared,
    bytes: u64,
    damaged: usize,
) -> Result<VerificationRecord> {
    let record = VerificationRecord {
        checked_at_unix_ms: crate::console::now_ms()?,
        generation: prepared.natives_directory.clone(),
        files: prepared.counts().total_files,
        verified_bytes: bytes,
        damaged_entries: damaged,
    };
    files::json(&root.join(".prism/verification.json"), &record)?;
    Ok(record)
}
/// A loader to install; `None` in `change_loader` means Vanilla.
#[derive(Debug, Clone, Copy)]
pub struct LoaderRequest<'a> {
    pub kind: LoaderKind,
    pub version: Option<&'a str>,
    /// Java used to run Forge-family installer processors (sandboxed).
    pub processor_java: Option<&'a Path>,
}
pub async fn change_loader(
    installer: &VanillaInstaller,
    store: &InstanceStore,
    id: &str,
    loader: Option<LoaderRequest<'_>>,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Installation> {
    change_loader_checked(installer, store, id, loader, None, offline, cancel).await
}
async fn change_loader_checked(
    installer: &VanillaInstaller,
    store: &InstanceStore,
    id: &str,
    loader: Option<LoaderRequest<'_>>,
    expected_current: Option<LoaderKind>,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Installation> {
    // Game-file restriction: loader changes resolve installers and prepare the game; refused
    // before any lookup, lock, installer download or preparation.
    crate::game_files::check("installing or changing a mod loader")?;
    let instance = store.get(id)?;
    // After the lookup: a missing instance fails without creating the cache.
    let _cache = installer.downloads.cache_lease()?;
    let root = store.root().join(id);
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = async {
        if let Some(expected) = expected_current
            && self::loader(&root)?.is_none_or(|l| l.kind != expected)
        {
            return Err(Error::Invalid(format!(
                "instance no longer uses {expected}; nothing was changed"
            )));
        }
        let base = VersionService::new(installer.downloads.clone())
            .resolve(&instance.minecraft_version, offline, cancel)
            .await?;
        let resolved = match loader {
            None => None,
            Some(request) => {
                Some(resolve_loader(installer, &base, request, offline, cancel).await?)
            }
        };
        let metadata = resolved
            .as_ref()
            .map(|l| l.merge(&base))
            .transpose()?
            .unwrap_or(base);
        let prepared = installer
            .prepare_metadata(id, &root, metadata, resolved.as_ref(), offline, cancel)
            .await?;
        cancel.check()?;
        if let Some(p) = installer.downloads.reporter() {
            p.begin("Install state", 1, None);
        }
        #[cfg(test)]
        checkpoint(&root, "candidate")?;
        let installed = commit(&root, prepared, resolved)?;
        if let Some(p) = installer.downloads.reporter() {
            p.verified(0, false);
            p.finish();
        }
        #[cfg(test)]
        checkpoint(&root, "committed")?;
        Ok(installed)
    }
    .await;
    lock.finish(result)
}

/// Return to Vanilla only if `expected` is the installed loader, so a command
/// for one loader can never silently remove another.
pub async fn remove_loader(
    installer: &VanillaInstaller,
    store: &InstanceStore,
    id: &str,
    expected: LoaderKind,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Installation> {
    // Game-file restriction: returning to Vanilla prepares the game again.
    crate::game_files::check("removing a mod loader (prepares the game again)")?;
    store.get(id)?;
    match loader(&store.root().join(id))? {
        Some(l) if l.kind == expected => {}
        Some(l) => {
            return Err(Error::Invalid(format!(
                "instance uses {} {}, not {expected}; nothing was changed",
                l.kind, l.version
            )));
        }
        None => {
            return Err(Error::Invalid(format!(
                "instance has no {expected} installation; nothing was changed"
            )));
        }
    }
    // The lock in change_loader serializes with concurrent changes; the check
    // above is advisory and repeated under the lock below.
    change_loader_checked(installer, store, id, None, Some(expected), offline, cancel).await
}

pub(crate) async fn resolve_loader(
    installer: &VanillaInstaller,
    base: &crate::minecraft::VersionMetadata,
    request: LoaderRequest<'_>,
    offline: bool,
    cancel: &Cancellation,
) -> Result<ResolvedLoader> {
    let downloads = installer.downloads.clone();
    match request.kind {
        LoaderKind::Fabric => {
            Fabric { downloads }
                .resolve(&base.id, request.version, offline, cancel)
                .await
        }
        LoaderKind::Quilt => {
            Quilt { downloads }
                .resolve(&base.id, request.version, offline, cancel)
                .await
        }
        LoaderKind::Forge | LoaderKind::NeoForge => {
            let java = request.processor_java.ok_or_else(|| {
                Error::Invalid(format!(
                    "{} installation requires a Java runtime for sandboxed installer processors",
                    request.kind
                ))
            })?;
            crate::installer_plan::resolve(
                &downloads,
                request.kind,
                base,
                request.version,
                java,
                offline,
                cancel,
            )
            .await
        }
    }
}

#[cfg(test)]
fn checkpoint(root: &Path, step: &str) -> Result<()> {
    if std::env::var("PRISM_INSTALL_TEST_STEP").ok().as_deref() == Some(step) {
        let path = root.join("ready");
        std::fs::write(&path, step).map_err(|e| Error::io("write test checkpoint", path, e))?;
        loop {
            std::thread::park();
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests;
pub async fn rollback(
    store: &InstanceStore,
    id: &str,
    cancel: &Cancellation,
) -> Result<Installation> {
    store.get(id)?;
    let root = store.root().join(id);
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = async {
        let i = load(&root)?.ok_or(Error::Unsupported("no installation record"))?;
        let old = i.previous.ok_or(Error::Unsupported("no rollback target"))?;
        old.prepared.verify(cancel).await?;
        // Pointer write is the commit point; housekeeping cannot fail it.
        record::write(&root.join(".prism-installation.json"), &old)?;
        housekeeping(&root, &old, None);
        Ok(*old)
    }
    .await;
    lock.finish(result)
}
#[derive(Serialize)]
pub struct Inspection {
    #[serde(flatten)]
    pub instance: Instance,
    pub loader: Option<String>,
    pub installation_status: String,
    pub verified: bool,
    pub files: usize,
    pub verified_bytes: u64,
    pub damaged: Vec<PathBuf>,
    pub main_class: Option<String>,
    pub java_major: Option<u16>,
    pub playtime_ms: u64,
    pub last_launch_unix_ms: Option<u64>,
    pub counts: Option<crate::vanilla::FileCounts>,
    pub last_verification: Option<VerificationRecord>,
    pub integrity_checked_now: bool,
}
pub async fn inspect(
    store: &InstanceStore,
    id: &str,
    verify: bool,
    cancel: &Cancellation,
    progress: Option<&crate::progress::Progress>,
) -> Result<Inspection> {
    let instance = store.get(id)?;
    let root = store.root().join(id);
    let _verification_lock = if verify {
        Some(storage::FileLock::acquire(
            &root.join(".prism-operation.lock"),
        )?)
    } else {
        None
    };
    let i = legacy(&root)?;
    let history = crate::process::history(&root)?;
    let mut report = Inspection {
        instance,
        loader: None,
        installation_status: "not_prepared".into(),
        verified: false,
        files: 0,
        verified_bytes: 0,
        damaged: vec![],
        main_class: None,
        java_major: None,
        playtime_ms: history
            .iter()
            .fold(0u64, |n, r| n.saturating_add(r.playtime_ms)),
        last_launch_unix_ms: history.last().map(|r| r.started_at_unix_ms),
        counts: None,
        last_verification: None,
        integrity_checked_now: false,
    };
    if let Some(i) = i {
        report.integrity_checked_now = verify;
        if i.prepared.instance_id != id {
            return Err(Error::Unsupported("installation identity mismatch"));
        }
        report.loader = i
            .loader
            .as_ref()
            .map(|l| format!("{} {}", l.kind.id(), l.version));
        report.main_class = i.prepared.metadata.main_class.clone();
        report.java_major = i
            .prepared
            .metadata
            .java_version
            .as_ref()
            .map(|j| j.major_version);
        report.installation_status = "prepared_unverified".into();
        report.counts = Some(i.prepared.counts());
        match files::read_json::<VerificationRecord>(&root.join(".prism/verification.json")) {
            Ok(r) if r.generation == i.prepared.natives_directory => {
                report.last_verification = Some(r)
            }
            Ok(_) => {}
            Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {}
            // Historical metadata is advisory; an unreadable record means "no
            // history", never a failed inspection of current content.
            Err(e) => tracing::warn!(error = %e, "ignoring unreadable verification record"),
        }
        if i.prepared.schema != 1 || i.prepared.files.is_empty() || i.prepared.classpath.is_empty()
        {
            return Err(Error::Unsupported("incomplete installation record"));
        }
        if let Some(p) = progress {
            p.begin(
                "Verify installation",
                i.prepared
                    .files
                    .iter()
                    .chain(&i.prepared.native_files)
                    .map(|f| &f.path)
                    .collect::<BTreeSet<_>>()
                    .len() as u64,
                None,
            );
        }
        let mut seen = BTreeSet::new();
        for file in i.prepared.files.iter().chain(&i.prepared.native_files) {
            if !seen.insert(&file.path) {
                continue;
            }
            report.files += 1;
            if verify {
                if verify_file(&file.path, &file.artifact, cancel).await? {
                    report.verified_bytes += file.artifact.size;
                } else {
                    report.damaged.push(file.path.clone());
                }
                if let Some(p) = progress {
                    p.verified(file.artifact.size, false);
                }
            }
        }
        if verify {
            for path in [&i.prepared.game_directory, &i.prepared.natives_directory] {
                match std::fs::symlink_metadata(path) {
                    Ok(m) if m.file_type().is_dir() => {}
                    Ok(_) => report.damaged.push(path.clone()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        report.damaged.push(path.clone())
                    }
                    Err(e) => return Err(Error::io("inspect installation directory", path, e)),
                }
            }
            for path in &i.prepared.classpath {
                if !i.prepared.files.iter().any(|f| &f.path == path)
                    && !report.damaged.contains(path)
                {
                    report.damaged.push(path.clone());
                }
            }
            report.verified = true;
            // The verification result is reported regardless; persisting it is
            // best-effort historical metadata, not part of the integrity check.
            match verification_record(
                &root,
                &i.prepared,
                report.verified_bytes,
                report.damaged.len(),
            ) {
                Ok(record) => report.last_verification = Some(record),
                Err(e) => {
                    tracing::warn!(error = %e, "verification succeeded but its record was not saved")
                }
            }
            report.installation_status = if report.damaged.is_empty() {
                "verified_content"
            } else {
                "repair_required"
            }
            .into();
        }
        if report.instance.minecraft_version != i.prepared.metadata.id
            && !matches!(
                report.instance.minecraft_version.as_str(),
                "latest-release" | "latest-snapshot"
            )
        {
            report.installation_status = "version_changed_reprepare_required".into();
        }
        if let Some(p) = progress {
            p.finish();
        }
    }
    Ok(report)
}
