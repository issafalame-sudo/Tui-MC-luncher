//! Mojang runtime catalog -> verified raw files -> isolated atomic installation.
//! Links are resolved against the manifest only and copied, never followed on disk.
use crate::{
    Error, Result,
    downloads::{Artifact, Cancellation, DownloadManager, verify_file},
    files,
    java::{self, JavaRuntime},
    minecraft::{JavaRequirement, read_json_file, safe_relative_path},
    storage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub const CATALOG_URL: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeRecord {
    pub id: String,
    pub requirement: JavaRequirement,
    pub executable_relative: String,
    pub manifest: Artifact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeManifest {
    pub files: BTreeMap<String, RuntimeEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum RuntimeEntry {
    File {
        downloads: BTreeMap<String, Artifact>,
        #[serde(default)]
        executable: bool,
    },
    Directory,
    Link {
        target: String,
    },
}

#[derive(Deserialize)]
struct CatalogEntry {
    manifest: Artifact,
    availability: Availability,
}
#[derive(Deserialize)]
struct Availability {
    progress: u8,
}
type Catalog = BTreeMap<String, BTreeMap<String, Vec<CatalogEntry>>>;

pub struct RuntimeStore {
    pub root: PathBuf,
    pub downloads: DownloadManager,
}

impl RuntimeManifest {
    pub fn plan(&self) -> Result<BTreeMap<String, (Artifact, bool)>> {
        if self.files.is_empty() || self.files.len() > 10_000 {
            return Err(Error::Unsupported("invalid runtime entry count"));
        }
        let mut names = BTreeSet::new();
        let mut result = BTreeMap::new();
        for (name, entry) in &self.files {
            safe_relative_path(name)?;
            if name.starts_with(".prism-") || !names.insert(name.to_ascii_lowercase()) {
                return Err(Error::Unsupported("runtime path alias or reserved name"));
            }
            let mut prefix = name.as_str();
            while let Some((parent, _)) = prefix.rsplit_once('/') {
                if self
                    .files
                    .get(parent)
                    .is_some_and(|e| !matches!(e, RuntimeEntry::Directory))
                {
                    return Err(Error::Unsupported("runtime file/directory prefix conflict"));
                }
                prefix = parent;
            }
            if !matches!(entry, RuntimeEntry::Directory) {
                let (artifact, executable) = self.resolve(name, &mut BTreeSet::new())?;
                artifact.validate()?;
                official_runtime_url(&artifact.url)?;
                result.insert(name.clone(), (artifact, executable));
            }
        }
        if result.values().map(|(a, _)| a.size).sum::<u64>() > 2 * 1024 * 1024 * 1024 {
            return Err(Error::Unsupported("runtime exceeds 2 GiB expanded limit"));
        }
        Ok(result)
    }

    fn resolve(&self, name: &str, seen: &mut BTreeSet<String>) -> Result<(Artifact, bool)> {
        if seen.len() > 64 || !seen.insert(name.into()) {
            return Err(Error::Unsupported("cyclic runtime link"));
        }
        match self
            .files
            .get(name)
            .ok_or(Error::Unsupported("runtime link target is absent"))?
        {
            RuntimeEntry::File {
                downloads,
                executable,
            } => Ok((
                downloads
                    .get("raw")
                    .ok_or(Error::Unsupported("runtime lacks verified raw download"))?
                    .clone(),
                *executable,
            )),
            RuntimeEntry::Directory => Err(Error::Unsupported(
                "runtime directory links are not supported",
            )),
            RuntimeEntry::Link { target } => {
                if target.starts_with('/')
                    || target.contains(['\\', ':'])
                    || target.chars().any(char::is_control)
                {
                    return Err(Error::Unsupported("unsafe runtime link target"));
                }
                let mut parts: Vec<_> = name.split('/').collect();
                parts.pop();
                for part in target.split('/') {
                    match part {
                        ".." => {
                            if parts.pop().is_none() {
                                return Err(Error::Unsupported("runtime link escapes root"));
                            }
                        }
                        "." => {}
                        "" => return Err(Error::Unsupported("empty runtime link component")),
                        other => parts.push(other),
                    }
                }
                let resolved = parts.join("/");
                safe_relative_path(&resolved)?;
                self.resolve(&resolved, seen)
            }
        }
    }
}

impl RuntimeStore {
    pub fn new(root: PathBuf, downloads: DownloadManager) -> Self {
        Self { root, downloads }
    }

    pub async fn install(
        &self,
        requirement: &JavaRequirement,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<JavaRuntime> {
        cancel.check()?;
        let _cache = self.downloads.cache_lease()?;
        let catalog_path = self.downloads.root().join("metadata/java-runtimes.json");
        let bytes = if offline {
            read_json_file(&catalog_path)?
        } else {
            let bytes = self.downloads.json_bytes(CATALOG_URL, cancel).await?;
            let value: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|_| Error::Unsupported("invalid runtime catalog"))?;
            files::json(&catalog_path, &value)?;
            bytes
        };
        let catalog: Catalog = serde_json::from_slice(&bytes)
            .map_err(|_| Error::Unsupported("invalid runtime catalog schema"))?;
        let platform = platform(std::env::consts::OS, std::env::consts::ARCH)?;
        let entry = catalog.get(platform).and_then(|c| c.get(&requirement.component)).and_then(|entries| entries.iter().find(|e| e.availability.progress == 100)).ok_or(Error::Unsupported("official runtime unavailable for this component/OS/architecture; choose a manual compatible Java"))?;
        entry.manifest.validate()?;
        official_runtime_url(&entry.manifest.url)?;
        let path = self
            .downloads
            .obtain(&entry.manifest, offline, cancel)
            .await?;
        let manifest: RuntimeManifest = serde_json::from_slice(&read_json_file(&path)?)
            .map_err(|_| Error::Unsupported("invalid runtime manifest"))?;
        self.install_manifest(requirement, &entry.manifest, &manifest, offline, cancel)
            .await
    }

    async fn install_manifest(
        &self,
        requirement: &JavaRequirement,
        descriptor: &Artifact,
        manifest: &RuntimeManifest,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<JavaRuntime> {
        let plan = manifest.plan()?;
        let suffix = if cfg!(windows) {
            "bin/java.exe"
        } else {
            "bin/java"
        };
        let java: Vec<_> = plan
            .keys()
            .filter(|p| p.as_str() == suffix || p.ends_with(&format!("/{suffix}")))
            .collect();
        if java.len() != 1 {
            return Err(Error::Unsupported(
                "runtime must contain one Java executable",
            ));
        }
        let id = format!("rt-{}", descriptor.sha1);
        storage::ensure_directory(&self.root.join(".locks"))?;
        let lock =
            storage::FileLock::acquire(&self.root.join(".locks").join(format!("{id}.lock")))?;
        let result = async {
            let destination = self.root.join(&id);
            let stage = self.root.join(format!(".stage-{id}"));
            let target = if destination
                .try_exists()
                .map_err(|e| Error::io("inspect runtime", &destination, e))?
            {
                &destination
            } else {
                &stage
            };
            storage::ensure_directory(target)?;
            // Restart interrupted installations by re-verifying each known file.
            // Unknown entries are preserved and rejected, never silently removed.
            validate_tree(target, &plan)?;
            #[cfg(test)]
            test_checkpoint(&self.root, "staged")?;
            if !offline {
                self.downloads
                    .fetch_many(
                        plan.values()
                            .map(|(artifact, _)| artifact.clone())
                            .collect(),
                        cancel,
                    )
                    .await?;
            }
            for (name, (artifact, executable)) in &plan {
                cancel.check()?;
                let path = target.join(name);
                if !verify_file(&path, artifact, cancel).await? {
                    let source = self.downloads.obtain(artifact, offline, cancel).await?;
                    files::materialize(&source, &path, artifact, cancel).await?;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(
                        &path,
                        std::fs::Permissions::from_mode(if *executable { 0o700 } else { 0o600 }),
                    )
                    .map_err(|e| Error::io("set runtime permissions", &path, e))?;
                }
                #[cfg(not(unix))]
                let _ = executable;
                #[cfg(test)]
                test_checkpoint(&self.root, "copied")?;
            }
            let mut runtime = java::probe(&target.join(java[0]), cancel).await?;
            if runtime.major_version != requirement.major_version
                || runtime.architecture != std::env::consts::ARCH
            {
                return Err(Error::Unsupported(
                    "installed runtime does not match required Java/architecture",
                ));
            }
            let record = RuntimeRecord {
                id: id.clone(),
                requirement: requirement.clone(),
                executable_relative: java[0].clone(),
                manifest: descriptor.clone(),
            };
            files::json(&target.join(".prism-runtime.json"), &record)?;
            #[cfg(test)]
            test_checkpoint(&self.root, "validated")?;
            if target == &stage {
                storage::publish_directory(&stage, &destination)?;
                storage::sync_directory(&self.root)?;
            }
            #[cfg(test)]
            test_checkpoint(&self.root, "published")?;
            runtime.executable = destination.join(&record.executable_relative);
            Ok(runtime)
        }
        .await;
        lock.finish(result)
    }

    pub fn list(&self) -> Result<Vec<RuntimeRecord>> {
        let mut result = Vec::new();
        let entries = match std::fs::read_dir(&self.root) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(result),
            Err(e) => return Err(Error::io("list runtimes", &self.root, e)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| Error::io("read runtime entry", &self.root, e))?;
            if entry.file_name().to_string_lossy().starts_with("rt-") {
                result.push(self.info(&entry.file_name().to_string_lossy())?);
            }
        }
        result.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(result)
    }

    pub fn info(&self, id: &str) -> Result<RuntimeRecord> {
        validate_runtime_id(id)?;
        let path = self.root.join(id);
        if !std::fs::symlink_metadata(&path)
            .map_err(|e| Error::io("inspect managed runtime", &path, e))?
            .file_type()
            .is_dir()
        {
            return Err(Error::Unsupported("managed runtime must not be a symlink"));
        }
        let record: RuntimeRecord = serde_json::from_slice(&read_json_file(
            &self.root.join(id).join(".prism-runtime.json"),
        )?)
        .map_err(|_| Error::Unsupported("invalid installed runtime record"))?;
        if record.id != id || format!("rt-{}", record.manifest.sha1) != id {
            return Err(Error::Unsupported("runtime identity mismatch"));
        }
        safe_relative_path(&record.executable_relative)?;
        Ok(record)
    }

    pub fn remove(&self, id: &str, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err(Error::Invalid(
                "runtime removal requires --yes; only launcher-managed runtimes can be removed"
                    .into(),
            ));
        }
        self.info(id)?;
        let lock =
            storage::FileLock::acquire(&self.root.join(".locks").join(format!("{id}.lock")))?;
        lock.finish((|| {
            files::remove_owned_tree(&self.root.join(id))?;
            storage::sync_directory(&self.root)
        })())
    }
}

#[cfg(test)]
fn test_checkpoint(root: &Path, step: &str) -> Result<()> {
    if std::env::var("PRISM_RUNTIME_TEST_STEP").ok().as_deref() == Some(step) {
        let marker = root
            .parent()
            .ok_or(Error::Unsupported("test runtime root lacks parent"))?
            .join("ready");
        std::fs::write(&marker, step).map_err(|e| Error::io("write test checkpoint", marker, e))?;
        loop {
            std::thread::park();
        }
    }
    Ok(())
}

pub fn lease(root: &Path, executable: &Path) -> Result<Option<storage::FileLock>> {
    let root = match std::fs::canonicalize(root) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io("resolve runtime root", root, e)),
    };
    let executable = std::fs::canonicalize(executable)
        .map_err(|e| Error::io("resolve leased executable", executable, e))?;
    if let Ok(relative) = executable.strip_prefix(&root) {
        let id = relative
            .components()
            .next()
            .and_then(|p| p.as_os_str().to_str())
            .ok_or(Error::Unsupported("invalid runtime executable"))?;
        validate_runtime_id(id)?;
        storage::ensure_directory(&root.join(".locks"))?;
        return storage::FileLock::shared(&root.join(".locks").join(format!("{id}.lock")))
            .map(Some);
    }
    Ok(None)
}

fn validate_runtime_id(id: &str) -> Result<()> {
    crate::downloads::validate_sha1(
        id.strip_prefix("rt-")
            .ok_or(Error::Unsupported("not a managed runtime id"))?,
    )
}

pub fn platform(os: &str, arch: &str) -> Result<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("linux"),
        ("linux", "x86") => Ok("linux-i386"),
        ("macos", "x86_64") => Ok("mac-os"),
        ("macos", "aarch64") => Ok("mac-os-arm64"),
        ("windows", "x86_64") => Ok("windows-x64"),
        ("windows", "x86") => Ok("windows-x86"),
        ("windows", "aarch64") => Ok("windows-arm64"),
        _ => Err(Error::Unsupported(
            "no official Mojang runtime catalog platform for this host",
        )),
    }
}

fn official_runtime_url(text: &str) -> Result<()> {
    let u = reqwest::Url::parse(text).map_err(|_| Error::Unsupported("invalid runtime URL"))?;
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
        || !matches!(
            u.host_str(),
            Some("piston-meta.mojang.com" | "piston-data.mojang.com" | "launcher.mojang.com")
        )
    {
        return Err(Error::Unsupported(
            "runtime URL is not an official HTTPS source",
        ));
    }
    Ok(())
}

fn validate_tree(root: &Path, plan: &BTreeMap<String, (Artifact, bool)>) -> Result<()> {
    fn visit(
        root: &Path,
        dir: &Path,
        plan: &BTreeMap<String, (Artifact, bool)>,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 {
            return Err(Error::Unsupported("runtime tree too deep"));
        }
        for entry in
            std::fs::read_dir(dir).map_err(|e| Error::io("inspect runtime tree", dir, e))?
        {
            let entry = entry.map_err(|e| Error::io("read runtime tree", dir, e))?;
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .map_err(|_| Error::Unsupported("runtime path escaped root"))?
                .to_str()
                .ok_or(Error::Unsupported("runtime path is not UTF-8"))?
                .replace('\\', "/");
            let kind = entry
                .file_type()
                .map_err(|e| Error::io("inspect runtime file", &path, e))?;
            if kind.is_file()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".prism-copy-")
            {
                std::fs::remove_file(&path)
                    .map_err(|e| Error::io("clean interrupted runtime copy", &path, e))?;
                continue;
            }
            if kind.is_dir() && plan.keys().any(|key| key.starts_with(&format!("{name}/"))) {
                visit(root, &path, plan, depth + 1)?;
            } else if !(kind.is_file()
                && (plan.contains_key(&name) || name == ".prism-runtime.json"))
            {
                return Err(Error::Unsupported(
                    "unexpected runtime content; preserved for manual recovery",
                ));
            }
        }
        Ok(())
    }
    visit(root, root, plan, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_links_confined_and_cycles_rejected() -> Result<()> {
        let a = Artifact {
            url: "https://piston-data.mojang.com/test".into(),
            sha1: "a".repeat(40),
            size: 1,
        };
        let mut m = RuntimeManifest {
            files: BTreeMap::from([
                (
                    "lib/a".into(),
                    RuntimeEntry::File {
                        downloads: BTreeMap::from([("raw".into(), a)]),
                        executable: false,
                    },
                ),
                (
                    "legal/link".into(),
                    RuntimeEntry::Link {
                        target: "../lib/a".into(),
                    },
                ),
            ]),
        };
        assert_eq!(m.plan()?.len(), 2);
        m.files.insert(
            "legal/link".into(),
            RuntimeEntry::Link {
                target: "../../escape".into(),
            },
        );
        assert!(m.plan().is_err());
        m.files.insert(
            "legal/link".into(),
            RuntimeEntry::Link {
                target: "link".into(),
            },
        );
        assert!(m.plan().is_err());
        assert!(platform("linux", "aarch64").is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn isolated_install_recovers_repairs_and_refuses_removal_while_leased()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let downloads = DownloadManager::new(root.path().join("cache"), 2)?;
        let script = format!(
            "#!/bin/sh\nprintf 'java.specification.version = 25\\njava.version = fixture-25\\njava.vendor = Fixture\\nos.arch = {}\\n' >&2\n",
            std::env::consts::ARCH
        );
        let hash = crate::downloads::sha1_hex(script.as_bytes());
        downloads.store_bytes(&hash, script.as_bytes())?;
        let artifact = Artifact {
            url: "https://piston-data.mojang.com/fixture".into(),
            sha1: hash,
            size: script.len() as u64,
        };
        let manifest = RuntimeManifest {
            files: BTreeMap::from([(
                "bin/java".into(),
                RuntimeEntry::File {
                    downloads: BTreeMap::from([("raw".into(), artifact)]),
                    executable: true,
                },
            )]),
        };
        let bytes = serde_json::to_vec(&manifest)?;
        let descriptor = Artifact {
            url: "https://piston-meta.mojang.com/fixture".into(),
            sha1: crate::downloads::sha1_hex(&bytes),
            size: bytes.len() as u64,
        };
        let store = RuntimeStore::new(root.path().join("runtimes with spaces 世界"), downloads);
        let id = format!("rt-{}", descriptor.sha1);
        let stage = store.root.join(format!(".stage-{id}"));
        storage::ensure_directory(&stage.join("bin"))?;
        std::fs::write(stage.join("bin/java"), "interrupted partial copy")?;
        std::fs::write(stage.join("bin/.prism-copy-interrupted"), "partial")?;
        let requirement = JavaRequirement {
            component: "fixture".into(),
            major_version: 25,
        };
        let runtime = store
            .install_manifest(
                &requirement,
                &descriptor,
                &manifest,
                true,
                &Cancellation::default(),
            )
            .await?;
        assert!(!stage.exists());
        assert_eq!(store.list()?.len(), 1);
        assert_eq!(runtime.major_version, 25);
        let active = lease(&store.root, &runtime.executable)?.ok_or("lease missing")?;
        let alias = root.path().join("manual-java-alias");
        std::os::unix::fs::symlink(&runtime.executable, &alias)?;
        let aliased =
            lease(&store.root, &alias)?.ok_or("canonical runtime alias did not take lease")?;
        aliased.finish(Ok(()))?;
        assert!(matches!(store.remove(&id, true), Err(Error::Busy { .. })));
        active.finish(Ok(()))?;
        std::fs::write(&runtime.executable, "corrupt executable")?;
        store
            .install_manifest(
                &requirement,
                &descriptor,
                &manifest,
                true,
                &Cancellation::default(),
            )
            .await?;
        assert_eq!(std::fs::read_to_string(&runtime.executable)?, script);
        assert!(store.remove(&id, false).is_err());
        store.remove(&id, true)?;
        assert!(store.list()?.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    fn fixture(
        root: &Path,
    ) -> std::result::Result<
        (RuntimeStore, JavaRequirement, Artifact, RuntimeManifest),
        Box<dyn std::error::Error>,
    > {
        let dm = DownloadManager::new(root.join("cache"), 1)?;
        let bytes=format!("#!/bin/sh\nprintf 'java.specification.version = 25\\njava.version = fixture\\njava.vendor = Fixture\\nos.arch = {}\\n' >&2\n",std::env::consts::ARCH).into_bytes();
        let sha1 = crate::downloads::sha1_hex(&bytes);
        dm.store_bytes(&sha1, &bytes)?;
        let artifact = Artifact {
            url: "https://piston-data.mojang.com/fixture".into(),
            sha1,
            size: bytes.len() as u64,
        };
        let m = RuntimeManifest {
            files: BTreeMap::from([(
                "bin/java".into(),
                RuntimeEntry::File {
                    downloads: BTreeMap::from([("raw".into(), artifact)]),
                    executable: true,
                },
            )]),
        };
        let bytes = serde_json::to_vec(&m)?;
        let descriptor = Artifact {
            url: "https://piston-meta.mojang.com/fixture".into(),
            sha1: crate::downloads::sha1_hex(&bytes),
            size: bytes.len() as u64,
        };
        Ok((
            RuntimeStore::new(root.join("runtimes"), dm),
            JavaRequirement {
                component: "fixture".into(),
                major_version: 25,
            },
            descriptor,
            m,
        ))
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn runtime_install_worker() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let Some(root) = std::env::var_os("PRISM_RUNTIME_TEST_ROOT") else {
            return Ok(());
        };
        let (store, requirement, descriptor, manifest) = fixture(Path::new(&root))?;
        store
            .install_manifest(
                &requirement,
                &descriptor,
                &manifest,
                true,
                &Cancellation::default(),
            )
            .await?;
        Err("checkpoint was not reached".into())
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn killed_runtime_installer_recovers_at_four_checkpoints()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::time::{Duration, Instant};
        for step in ["staged", "copied", "validated", "published"] {
            let root = tempfile::tempdir()?;
            let mut child = std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "runtimes::tests::runtime_install_worker",
                    "--nocapture",
                ])
                .env("PRISM_RUNTIME_TEST_ROOT", root.path())
                .env("PRISM_RUNTIME_TEST_STEP", step)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()?;
            let start = Instant::now();
            while !root.path().join("ready").exists() && start.elapsed() < Duration::from_secs(5) {
                if child.try_wait()?.is_some() {
                    return Err("runtime worker exited early".into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let ready = root.path().join("ready").exists();
            child.kill()?;
            child.wait()?;
            assert!(ready, "checkpoint timed out: {step}");
            let (store, requirement, descriptor, manifest) = fixture(root.path())?;
            let runtime = store
                .install_manifest(
                    &requirement,
                    &descriptor,
                    &manifest,
                    true,
                    &Cancellation::default(),
                )
                .await?;
            assert_eq!(runtime.major_version, 25);
            assert_eq!(store.list()?.len(), 1);
        }
        Ok(())
    }
}
