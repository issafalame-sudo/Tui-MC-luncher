//! Official version index and hash-verified metadata. Unknown launch formats
//! are retained as data, never guessed or executed.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    downloads::{self, Artifact, Cancellation, DownloadManager, MAX_JSON_BYTES},
    storage,
};

pub const VERSION_INDEX_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionIndex {
    pub latest: LatestVersions,
    pub versions: Vec<VersionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    pub sha1: String,
    pub release_time: String,
}

impl VersionIndex {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() as u64 > MAX_JSON_BYTES {
            return Err(Error::Unsupported("version index exceeds safety limit"));
        }
        let index: Self = serde_json::from_slice(bytes)
            .map_err(|_| Error::Unsupported("invalid version index JSON"))?;
        if index.versions.is_empty() || index.versions.len() > 10_000 {
            return Err(Error::Unsupported("unexpected version index entry count"));
        }
        let mut ids = BTreeSet::new();
        for version in &index.versions {
            safe_label(&version.id)?;
            safe_label(&version.kind)?;
            safe_label(&version.release_time)?;
            downloads::validate_sha1(&version.sha1)?;
            official_metadata_url(&version.url)?;
            if !ids.insert(&version.id) {
                return Err(Error::Unsupported("duplicate version identifiers in index"));
            }
        }
        for latest in [&index.latest.release, &index.latest.snapshot] {
            if !ids.contains(latest) {
                return Err(Error::Unsupported("latest version is absent from index"));
            }
        }
        Ok(index)
    }

    pub fn find(&self, id: &str) -> Result<&VersionEntry> {
        let id = match id {
            "latest-release" => &self.latest.release,
            "latest-snapshot" => &self.latest.snapshot,
            _ => id,
        };
        self.versions
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| {
                Error::Invalid("Minecraft version is not present in the official index".into())
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaRequirement {
    pub component: String,
    pub major_version: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndexReference {
    pub id: String,
    #[serde(flatten)]
    pub artifact: Artifact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryArtifact {
    pub path: String,
    #[serde(flatten)]
    pub artifact: Artifact,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryDownloads {
    pub artifact: Option<LibraryArtifact>,
    #[serde(default)]
    pub classifiers: BTreeMap<String, LibraryArtifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub downloads: LibraryDownloads,
    #[serde(default)]
    pub rules: Vec<serde_json::Value>,
    #[serde(default)]
    pub natives: BTreeMap<String, String>,
    pub extract: Option<NativeExtract>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeExtract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionMetadata {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub main_class: Option<String>,
    pub java_version: Option<JavaRequirement>,
    pub asset_index: Option<AssetIndexReference>,
    #[serde(default)]
    pub downloads: BTreeMap<String, Artifact>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    pub arguments: Option<serde_json::Value>,
    pub minecraft_arguments: Option<String>,
    pub inherits_from: Option<String>,
    pub logging: Option<serde_json::Value>,
}

impl VersionMetadata {
    pub fn parse(bytes: &[u8], expected_id: &str) -> Result<Self> {
        if bytes.len() as u64 > MAX_JSON_BYTES {
            return Err(Error::Unsupported("version metadata exceeds safety limit"));
        }
        let version: Self = serde_json::from_slice(bytes)
            .map_err(|_| Error::Unsupported("invalid version metadata JSON"))?;
        if version.id != expected_id {
            return Err(Error::Unsupported("version metadata id differs from index"));
        }
        safe_label(&version.id)?;
        safe_label(&version.kind)?;
        if let Some(main) = &version.main_class
            && (main.is_empty()
                || main.len() > 512
                || !main
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._$".contains(&c)))
        {
            return Err(Error::Unsupported("invalid main class name"));
        }
        if version.libraries.len() > 4096 {
            return Err(Error::Unsupported("too many libraries"));
        }
        if let Some(java) = &version.java_version {
            safe_label(&java.component)?;
            if java.major_version == 0 || java.major_version > 100 {
                return Err(Error::Unsupported("invalid Java major version"));
            }
        }
        for artifact in version.downloads.values() {
            artifact.validate()?;
        }
        if let Some(index) = &version.asset_index {
            index.artifact.validate()?;
            safe_label(&index.id)?;
        }
        for library in &version.libraries {
            for artifact in library
                .downloads
                .artifact
                .iter()
                .chain(library.downloads.classifiers.values())
            {
                safe_relative_path(&artifact.path)?;
                artifact.artifact.validate()?;
            }
        }
        Ok(version)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AssetIndex {
    pub objects: BTreeMap<String, AssetObject>,
    #[serde(default, rename = "virtual")]
    pub virtual_: bool,
    #[serde(default)]
    pub map_to_resources: bool,
}

/// Modern library download descriptors only. Refuse unsupported rule syntax
/// rather than silently treating a dependency as compatible.
pub fn library_artifacts(version: &VersionMetadata) -> Result<Vec<Artifact>> {
    let mut artifacts = Vec::new();
    let context = crate::rules::RuleContext::host();
    let os = match std::env::consts::OS {
        "macos" => "osx",
        other => other,
    };
    for library in &version.libraries {
        if !context.allows(&library.rules)? {
            continue;
        }
        if let Some(artifact) = &library.downloads.artifact {
            artifacts.push(artifact.artifact.clone());
        } else if library.downloads.classifiers.is_empty() {
            return Err(Error::Unsupported(
                "legacy library without verified download descriptor",
            ));
        }
        if let Some(classifier) = library.natives.get(os) {
            let classifier = classifier.replace(
                "${arch}",
                if cfg!(target_pointer_width = "64") {
                    "64"
                } else {
                    "32"
                },
            );
            let artifact =
                library
                    .downloads
                    .classifiers
                    .get(&classifier)
                    .ok_or(Error::Unsupported(
                        "native classifier missing from library metadata",
                    ))?;
            artifacts.push(artifact.artifact.clone());
        }
    }
    Ok(artifacts)
}

#[cfg(test)]
fn rules_allow(rules: &[serde_json::Value], os: &str, arch: &str) -> Result<bool> {
    crate::rules::RuleContext {
        os: os.into(),
        arch: arch.into(),
        version: None,
        features: BTreeMap::new(),
    }
    .allows(rules)
}

impl AssetIndex {
    pub fn artifacts(&self) -> Result<Vec<Artifact>> {
        if self.objects.len() > 100_000 {
            return Err(Error::Unsupported("too many asset objects"));
        }
        self.objects
            .values()
            .map(|object| {
                downloads::validate_sha1(&object.hash)?;
                let artifact = Artifact {
                    url: format!(
                        "https://resources.download.minecraft.net/{}/{}",
                        &object.hash[..2],
                        object.hash
                    ),
                    sha1: object.hash.clone(),
                    size: object.size,
                };
                artifact.validate()?;
                Ok(artifact)
            })
            .collect()
    }
}

pub struct VersionService {
    downloads: DownloadManager,
}

impl VersionService {
    pub fn new(downloads: DownloadManager) -> Self {
        Self { downloads }
    }
    pub fn downloads(&self) -> &DownloadManager {
        &self.downloads
    }

    pub async fn index(&self, offline: bool, cancel: &Cancellation) -> Result<VersionIndex> {
        let path = self.downloads.root().join("metadata/version-index.json");
        if offline {
            return VersionIndex::parse(&read_json_file(&path)?);
        }
        let bytes = self.downloads.json_bytes(VERSION_INDEX_URL, cancel).await?;
        let index = VersionIndex::parse(&bytes)?;
        write_index_snapshot(&path, &bytes)?;
        Ok(index)
    }

    pub async fn resolve(
        &self,
        id: &str,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<VersionMetadata> {
        let index = self.index(offline, cancel).await?;
        let entry = index.find(id)?;
        let path = self.downloads.object_path(&entry.sha1)?;
        let bytes = match read_json_file(&path) {
            Ok(bytes) if downloads::sha1_hex(&bytes) == entry.sha1 => bytes,
            Ok(_) if offline => {
                return Err(Error::Integrity {
                    path,
                    reason: "cached metadata hash mismatch",
                });
            }
            Err(error) if offline => return Err(error),
            Err(Error::Io { source, .. }) if source.kind() != std::io::ErrorKind::NotFound => {
                return Err(Error::Io {
                    operation: "read cached metadata",
                    path,
                    source,
                });
            }
            Err(error @ Error::Invalid(_)) => return Err(error),
            _ => {
                let bytes = self.downloads.json_bytes(&entry.url, cancel).await?;
                if downloads::sha1_hex(&bytes) != entry.sha1 {
                    return Err(Error::Integrity {
                        path,
                        reason: "official metadata SHA-1 mismatch",
                    });
                }
                VersionMetadata::parse(&bytes, &entry.id)?;
                self.downloads.store_bytes(&entry.sha1, &bytes)?;
                bytes
            }
        };
        let metadata = VersionMetadata::parse(&bytes, &entry.id)?;
        if metadata.inherits_from.is_some() {
            return Err(Error::Unsupported(
                "inherited metadata resolution is not yet implemented; no guessed merge was performed",
            ));
        }
        Ok(metadata)
    }

    pub async fn asset_index(
        &self,
        reference: &AssetIndexReference,
        cancel: &Cancellation,
    ) -> Result<AssetIndex> {
        let path = self.downloads.fetch(&reference.artifact, cancel).await?;
        let index: AssetIndex = serde_json::from_slice(&read_json_file(&path)?)
            .map_err(|_| Error::Unsupported("invalid asset index JSON"))?;
        index.artifacts()?;
        Ok(index)
    }
}

pub fn read_json_file(path: &Path) -> Result<Vec<u8>> {
    let file = storage::open_regular(path, false)?;
    let mut bytes = Vec::new();
    file.take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io("read cached JSON", path, e))?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(Error::Unsupported("cached JSON exceeds 8 MiB limit"));
    }
    Ok(bytes)
}

fn write_index_snapshot(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Invalid("index snapshot lacks parent".into()))?;
    storage::ensure_directory(parent)?;
    let lock = storage::FileLock::acquire(&path.with_extension("lock"))?;
    lock.finish((|| {
        downloads::reject_nonregular_destination(path)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| Error::io("create index snapshot", parent, e))?;
        temp.write_all(bytes)
            .map_err(|e| Error::io("write index snapshot", path, e))?;
        temp.as_file()
            .sync_all()
            .map_err(|e| Error::io("sync index snapshot", path, e))?;
        temp.persist(path)
            .map_err(|e| Error::io("publish index snapshot", path, e.error))?;
        storage::sync_directory(parent)
    })())
}

fn official_metadata_url(text: &str) -> Result<()> {
    let url = reqwest::Url::parse(text)
        .map_err(|_| Error::Unsupported("invalid official metadata URL"))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
        || !matches!(
            url.host_str(),
            Some("piston-meta.mojang.com" | "launchermeta.mojang.com" | "launcher.mojang.com")
        )
    {
        return Err(Error::Unsupported(
            "version metadata URL is not an approved official HTTPS endpoint",
        ));
    }
    Ok(())
}

fn safe_label(text: &str) -> Result<()> {
    if text.is_empty() || text.len() > 256 || text.chars().any(char::is_control) {
        return Err(Error::Unsupported("invalid metadata label"));
    }
    Ok(())
}

pub fn safe_relative_path(text: &str) -> Result<PathBuf> {
    if text.is_empty()
        || text.len() > 1024
        || text.contains(['\\', ':'])
        || text.chars().any(char::is_control)
        || text
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(Error::Unsupported("unsafe relative metadata path"));
    }
    for part in text.split('/') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_lowercase();
        if part.ends_with(['.', ' '])
            || part.contains(['<', '>', '"', '|', '?', '*'])
            || matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            || (stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        {
            return Err(Error::Unsupported("nonportable or aliased metadata path"));
        }
    }
    let path = Path::new(text);
    if path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(Error::Unsupported("unsafe relative metadata path"));
    }
    Ok(path.into())
}

#[cfg(test)]
mod tests;
