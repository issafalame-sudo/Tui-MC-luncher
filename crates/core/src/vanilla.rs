//! Vanilla preparation, separate from authentication and process ownership.
use crate::{
    Error, Result, archives,
    downloads::{Artifact, Cancellation, DownloadManager, verify_file},
    files,
    instances::InstanceStore,
    minecraft::{self, AssetIndex, VersionMetadata, VersionService, safe_relative_path},
    rules::RuleContext,
    storage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalFile {
    pub path: PathBuf,
    pub artifact: Artifact,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prepared {
    #[serde(default)]
    pub native_files: Vec<LocalFile>,
    pub schema: u32,
    pub instance_id: String,
    pub game_directory: PathBuf,
    pub metadata: VersionMetadata,
    pub classpath: Vec<PathBuf>,
    pub natives_directory: PathBuf,
    pub assets_root: PathBuf,
    pub legacy_assets: PathBuf,
    pub logging_file: Option<PathBuf>,
    pub files: Vec<LocalFile>,
}

pub struct VanillaInstaller {
    pub downloads: DownloadManager,
    pub shared: PathBuf,
}

impl VanillaInstaller {
    pub async fn prepare(
        &self,
        store: &InstanceStore,
        id: &str,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<Prepared> {
        // Game-file restriction: before any lookup, lock, cache lease or download.
        crate::game_files::check("preparing the game (client, libraries, assets)")?;
        let instance = store.get(id)?;
        // After the lookup: a missing instance fails without creating the cache.
        let _cache = self.downloads.cache_lease()?;
        let instance_root = store.root().join(id);
        let lock = storage::FileLock::acquire(&instance_root.join(".prism-operation.lock"))?;
        let result = async {
            let service = VersionService::new(self.downloads.clone());
            let metadata = service
                .resolve(&instance.minecraft_version, offline, cancel)
                .await?;
            let loader = crate::installation::loader(&instance_root)?;
            let metadata = loader
                .as_ref()
                .map(|l| l.merge(&metadata))
                .transpose()?
                .unwrap_or(metadata);
            let prepared = self
                .prepare_metadata(
                    id,
                    &instance_root,
                    metadata,
                    loader.as_ref(),
                    offline,
                    cancel,
                )
                .await?;
            if let Some(p) = self.downloads.reporter() {
                p.begin("Install state", 1, None);
            }
            let installed = crate::installation::commit(&instance_root, prepared, loader)?;
            if let Some(p) = self.downloads.reporter() {
                p.verified(0, false);
                p.finish();
            }
            Ok(installed.prepared)
        }
        .await;
        lock.finish(result)
    }

    pub(crate) async fn prepare_metadata(
        &self,
        id: &str,
        instance_root: &Path,
        metadata: VersionMetadata,
        loader: Option<&crate::loaders::ResolvedLoader>,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<Prepared> {
        crate::game_files::check("preparing the game (client, libraries, assets)")?;
        let game = instance_root.join("minecraft");
        storage::ensure_directory(&game)?;
        let mut files = Vec::new();
        let mut classpath = Vec::new();
        let mut natives = Vec::new();
        let context = RuleContext::host();
        let client = metadata
            .downloads
            .get("client")
            .ok_or(Error::Unsupported("version lacks a verified client"))?;
        // Forge-family bootstrap excludes the vanilla client from the module
        // layer by file name (`-DignoreList=...,${version_name}.jar`), as the
        // official launcher layout does. Other loaders keep the dev.4 layout.
        let client_path = if loader.is_some_and(|l| l.kind.uses_installer()) {
            safe_relative_path(&metadata.id)?;
            self.shared
                .join("clients")
                .join(&client.sha1)
                .join(format!("{}.jar", metadata.id))
        } else {
            self.shared
                .join("clients")
                .join(format!("{}.jar", client.sha1))
        };
        files.push(LocalFile {
            path: client_path.clone(),
            artifact: client.clone(),
        });
        let mut paths = BTreeMap::new();
        for library in &metadata.libraries {
            if !context.allows(&library.rules)? {
                continue;
            }
            if let Some(artifact) = &library.downloads.artifact {
                let path = self
                    .shared
                    .join("libraries")
                    .join(safe_relative_path(&artifact.path)?);
                if paths
                    .insert(path.clone(), artifact.artifact.sha1.clone())
                    .is_some_and(|hash| hash != artifact.artifact.sha1)
                {
                    return Err(Error::Unsupported("conflicting library path descriptors"));
                }
                classpath.push(path.clone());
                files.push(LocalFile {
                    path,
                    artifact: artifact.artifact.clone(),
                });
            } else if library.downloads.classifiers.is_empty() {
                return Err(Error::Unsupported(
                    "library has no hash-verified download descriptor",
                ));
            }
            if let Some(classifier) = library.natives.get(&context.os) {
                let classifier = classifier.replace(
                    "${arch}",
                    if cfg!(target_pointer_width = "64") {
                        "64"
                    } else {
                        "32"
                    },
                );
                let artifact = library
                    .downloads
                    .classifiers
                    .get(&classifier)
                    .ok_or(Error::Unsupported("missing native classifier"))?;
                natives.push((
                    artifact.artifact.clone(),
                    library
                        .extract
                        .as_ref()
                        .map(|e| e.exclude.clone())
                        .unwrap_or_default(),
                ));
            }
        }
        classpath.push(client_path);
        // Installer-embedded / sandbox-generated files: materialized and
        // verified under the shared library directory, never on the classpath.
        for file in loader.map(|l| l.files.as_slice()).unwrap_or_default() {
            let path = self
                .shared
                .join("libraries")
                .join(safe_relative_path(&file.path)?);
            if paths
                .insert(path.clone(), file.artifact.sha1.clone())
                .is_some_and(|hash| hash != file.artifact.sha1)
            {
                return Err(Error::Unsupported("conflicting library path descriptors"));
            }
            // The shared library directory is path-keyed (Forge's single
            // libraryDirectory contract). If the path holds different bytes
            // that are themselves a launcher-generated cache object, another
            // installation owns them: refuse instead of breaking it. Bytes
            // that match no cache object are damage and are repaired.
            if file.artifact.is_local()
                && let Ok(found) = crate::files::fingerprint(&path, cancel)
                && found.sha1 != file.artifact.sha1
                && self.downloads.object_path(&found.sha1)?.is_file()
            {
                return Err(Error::Invalid(format!(
                    "shared library {} holds different generated content from another Forge/NeoForge installation (often a different Java/zlib); nothing was replaced. Reinstall both loaders with the same --java runtime",
                    path.display()
                )));
            }
            files.push(LocalFile {
                path,
                artifact: file.artifact.clone(),
            });
        }
        let assets = self.shared.join("assets");
        let mut legacy_assets = assets.clone();
        if let Some(reference) = &metadata.asset_index {
            let path = self
                .downloads
                .obtain(&reference.artifact, offline, cancel)
                .await?;
            let index: AssetIndex = serde_json::from_slice(&minecraft::read_json_file(&path)?)
                .map_err(|_| Error::Unsupported("invalid asset index"))?;
            index.artifacts()?;
            safe_relative_path(&reference.id)?;
            let index_path = assets
                .join("indexes")
                .join(format!("{}.json", reference.id));
            files.push(LocalFile {
                path: index_path,
                artifact: reference.artifact.clone(),
            });
            if index.virtual_ {
                legacy_assets = assets.join("virtual").join(&reference.id);
            }
            if index.map_to_resources {
                legacy_assets = game.join("resources");
            }
            for (name, object) in &index.objects {
                let artifact = Artifact {
                    url: format!(
                        "https://resources.download.minecraft.net/{}/{}",
                        &object.hash[..2],
                        object.hash
                    ),
                    sha1: object.hash.clone(),
                    size: object.size,
                };
                files.push(LocalFile {
                    path: assets
                        .join("objects")
                        .join(&object.hash[..2])
                        .join(&object.hash),
                    artifact: artifact.clone(),
                });
                if index.virtual_ || index.map_to_resources {
                    let relative = safe_relative_path(name)?;
                    if index.map_to_resources {
                        files.push(LocalFile {
                            path: game.join("resources").join(&relative),
                            artifact: artifact.clone(),
                        });
                    }
                    if index.virtual_ {
                        files.push(LocalFile {
                            path: assets.join("virtual").join(&reference.id).join(relative),
                            artifact,
                        });
                    }
                }
            }
        }
        let mut logging_file = None;
        if let Some(client) = metadata.logging.as_ref().and_then(|v| v.get("client")) {
            let artifact: Artifact = serde_json::from_value(
                client
                    .get("file")
                    .cloned()
                    .ok_or(Error::Unsupported("logging file descriptor missing"))?,
            )
            .map_err(|_| Error::Unsupported("invalid logging descriptor"))?;
            artifact.validate()?;
            let path = self
                .shared
                .join("logging")
                .join(format!("{}.xml", artifact.sha1));
            files.push(LocalFile {
                path: path.clone(),
                artifact,
            });
            logging_file = Some(path);
        }
        if !offline {
            self.downloads
                .fetch_many(
                    files
                        .iter()
                        .map(|f| f.artifact.clone())
                        .chain(natives.iter().map(|(a, _)| a.clone()))
                        .collect(),
                    cancel,
                )
                .await?;
        }
        // Asset indexes can bind many logical names to the same content path.
        // Persist/materialize each destination once, rejecting conflicting descriptors.
        files.sort_by(|a, b| a.path.cmp(&b.path));
        for pair in files.windows(2) {
            if pair[0].path == pair[1].path
                && (pair[0].artifact.sha1 != pair[1].artifact.sha1
                    || pair[0].artifact.size != pair[1].artifact.size)
            {
                return Err(Error::Unsupported(
                    "conflicting installation file descriptors",
                ));
            }
        }
        files.dedup_by(|a, b| a.path == b.path);
        let mut written = BTreeSet::new();
        if let Some(p) = self.downloads.reporter() {
            p.begin(
                "Materialize verified files",
                files.iter().map(|f| &f.path).collect::<BTreeSet<_>>().len() as u64,
                None,
            );
        }
        for file in &files {
            if !written.insert(&file.path) {
                continue;
            }
            let source = self
                .downloads
                .obtain(&file.artifact, offline, cancel)
                .await?;
            // User resources are not disposable launcher cache: preserve conflicting custom content.
            if file.path.starts_with(game.join("resources"))
                && file.path.exists()
                && !verify_file(&file.path, &file.artifact, cancel).await?
            {
                return Err(Error::Invalid(
                    "custom legacy resource conflicts with official asset; preserved".into(),
                ));
            }
            files::materialize(&source, &file.path, &file.artifact, cancel).await?;
            if let Some(p) = self.downloads.reporter() {
                p.verified(file.artifact.size, true);
            }
        }
        if let Some(p) = self.downloads.reporter() {
            p.finish();
            p.begin("Extract natives", natives.len() as u64, None);
        }
        let native_parent = instance_root.join(".prism/natives");
        storage::ensure_directory(&native_parent)?;
        recover_native_stages(&native_parent)?;
        let stage = tempfile::Builder::new()
            .prefix(".stage-")
            .tempdir_in(&native_parent)
            .map_err(|e| Error::io("create native stage", &native_parent, e))?;
        files::json(
            &stage.path().join(".prism-stage.json"),
            &serde_json::json!({"purpose":"prism-native-extraction","schema":1}),
        )?;
        for (artifact, exclude) in natives {
            let path = self.downloads.obtain(&artifact, offline, cancel).await?;
            let target = stage.path().to_owned();
            let token = cancel.clone();
            tokio::task::spawn_blocking(move || {
                archives::extract_natives(&path, &target, &exclude, &token)
            })
            .await
            .map_err(|_| Error::Unsupported("native extractor task failed"))??;
            if let Some(p) = self.downloads.reporter() {
                p.verified(artifact.size, true);
            }
        }
        // Java/LWJGL may create engine-specific subdirectories here at launch.
        let final_name = format!(
            "native-{}",
            stage
                .path()
                .file_name()
                .ok_or(Error::Unsupported("stage name missing"))?
                .to_string_lossy()
                .trim_start_matches('.')
        );
        let final_path = native_parent.join(final_name);
        let native_files = scan_natives(stage.path(), &final_path, cancel)?;
        storage::publish_directory(stage.path(), &final_path)?;
        storage::sync_directory(&native_parent)?;
        let prepared = Prepared {
            native_files,
            schema: 1,
            instance_id: id.into(),
            game_directory: game,
            metadata,
            classpath,
            natives_directory: final_path,
            assets_root: assets,
            legacy_assets,
            logging_file,
            files,
        };
        prepared
            .verify_reporting(cancel, self.downloads.reporter())
            .await?;
        // Publication is owned by installation's single atomic pointer. Old
        // generations remain available to rollback, never removed mid-transaction.
        Ok(prepared)
    }
}

impl Prepared {
    pub fn counts(&self) -> FileCounts {
        let content = self.files.iter().map(|f| &f.path).collect::<BTreeSet<_>>();
        let native = self
            .native_files
            .iter()
            .map(|f| &f.path)
            .filter(|p| !content.contains(p))
            .collect::<BTreeSet<_>>();
        let internal = native
            .iter()
            .filter(|p| p.file_name().is_some_and(|n| n == ".prism-stage.json"))
            .count();
        FileCounts {
            descriptor_entries: self.files.len() + self.native_files.len(),
            materialized_files: content.len(),
            extracted_native_files: native.len() - internal,
            internal_files: internal,
            total_files: content.len() + native.len(),
        }
    }
    pub async fn verify(&self, cancel: &Cancellation) -> Result<()> {
        self.verify_reporting(cancel, None).await
    }
    pub async fn verify_reporting(
        &self,
        cancel: &Cancellation,
        progress: Option<&crate::progress::Progress>,
    ) -> Result<()> {
        if self.schema != 1 || self.files.is_empty() || self.classpath.is_empty() {
            return Err(Error::Unsupported("incomplete prepared record"));
        }
        for path in [&self.game_directory, &self.natives_directory] {
            if !std::fs::symlink_metadata(path)
                .map_err(|e| Error::io("inspect prepared directory", path, e))?
                .file_type()
                .is_dir()
            {
                return Err(Error::Unsupported(
                    "prepared directory is not a real directory",
                ));
            }
        }
        if self
            .classpath
            .iter()
            .any(|p| !self.files.iter().any(|f| &f.path == p))
        {
            return Err(Error::Unsupported(
                "classpath entry lacks integrity descriptor",
            ));
        }
        let files: Vec<_> = self
            .files
            .iter()
            .chain(&self.native_files)
            .map(|f| (&f.path, f))
            .collect::<BTreeMap<_, _>>()
            .into_values()
            .collect();
        if let Some(p) = progress {
            p.begin(
                "Verify installation",
                files.len() as u64,
                Some(files.iter().map(|f| f.artifact.size).sum()),
            );
        }
        for file in files {
            if !verify_file(&file.path, &file.artifact, cancel).await? {
                return Err(Error::Integrity {
                    path: file.path.clone(),
                    reason: "prepared file missing or corrupt",
                });
            }
            if let Some(p) = progress {
                p.verified(file.artifact.size, false);
            }
        }
        for path in &self.classpath {
            storage::open_regular(path, false)?;
        }
        if let Some(p) = progress {
            p.finish();
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct FileCounts {
    pub descriptor_entries: usize,
    pub materialized_files: usize,
    pub extracted_native_files: usize,
    pub internal_files: usize,
    pub total_files: usize,
}

pub(crate) fn owned_stage(path: &Path) -> Result<bool> {
    if !std::fs::symlink_metadata(path)
        .map_err(|e| Error::io("inspect native stage", path, e))?
        .file_type()
        .is_dir()
    {
        return Ok(false);
    }
    let marker = path.join(".prism-stage.json");
    match minecraft::read_json_file(&marker) {
        Ok(bytes) => {
            let value: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|_| Error::Unsupported("invalid native stage marker; preserved"))?;
            Ok(value == serde_json::json!({"purpose":"prism-native-extraction","schema":1}))
        }
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
fn recover_native_stages(root: &Path) -> Result<()> {
    for entry in std::fs::read_dir(root).map_err(|e| Error::io("read native stages", root, e))? {
        let entry = entry.map_err(|e| Error::io("read native stage", root, e))?;
        if entry.file_name().to_string_lossy().starts_with(".stage-") && owned_stage(&entry.path())?
        {
            files::remove_owned_tree(&entry.path())?;
        }
    }
    Ok(())
}
fn scan_natives(stage: &Path, destination: &Path, cancel: &Cancellation) -> Result<Vec<LocalFile>> {
    let mut result = Vec::new();
    let mut pending = vec![stage.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in
            std::fs::read_dir(&dir).map_err(|e| Error::io("read extracted natives", &dir, e))?
        {
            let entry = entry.map_err(|e| Error::io("read extracted native", &dir, e))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| Error::io("inspect extracted native", &path, e))?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let relative = path
                    .strip_prefix(stage)
                    .map_err(|_| Error::Unsupported("native escaped stage"))?;
                result.push(LocalFile {
                    path: destination.join(relative),
                    artifact: files::fingerprint(&path, cancel)?,
                });
            } else {
                return Err(Error::Unsupported("nonregular extracted native"));
            }
            if result.len() + pending.len() > 10000 {
                return Err(Error::Unsupported("too many extracted natives"));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
