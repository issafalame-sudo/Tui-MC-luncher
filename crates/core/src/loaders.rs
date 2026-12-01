//! Official loader adapters. Fabric/Quilt use official profile metadata; no
//! installer or script runs for them and no API mod is installed implicitly.
//! Forge-family loaders are resolved by `installer_plan`.
use crate::{
    Error, Result,
    downloads::{Artifact, Cancellation, DownloadManager},
    files,
    minecraft::{self, Library, LibraryArtifact, LibraryDownloads, VersionMetadata},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const FABRIC_META: &str = "https://meta.fabricmc.net/v2/versions";
pub const QUILT_META: &str = "https://meta.quiltmc.org/v3/versions";
/// Supported loader families. Serialized names match installation records
/// written by dev.4 (`"fabric"`), so existing records remain readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    Fabric,
    Quilt,
    Forge,
    #[serde(rename = "neoforge")]
    NeoForge,
}
impl LoaderKind {
    pub const ALL: [Self; 4] = [Self::Fabric, Self::Quilt, Self::Forge, Self::NeoForge];
    pub fn id(self) -> &'static str {
        match self {
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::Forge => "forge",
            Self::NeoForge => "neoforge",
        }
    }
    pub fn display(self) -> &'static str {
        match self {
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
        }
    }
    pub fn parse(text: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.id() == text)
            .ok_or_else(|| Error::Invalid(format!("unknown loader '{text}'")))
    }
    /// Forge-family loaders require the official installer and its processors.
    pub fn uses_installer(self) -> bool {
        matches!(self, Self::Forge | Self::NeoForge)
    }
    fn main_class_allowed(self, class: &str) -> bool {
        let prefixes: &[&str] = match self {
            Self::Fabric => &["net.fabricmc.loader."],
            Self::Quilt => &["org.quiltmc.loader."],
            Self::Forge => &[
                "cpw.mods.bootstraplauncher.",
                "cpw.mods.modlauncher.",
                "net.minecraftforge.",
            ],
            Self::NeoForge => &["cpw.mods.bootstraplauncher.", "net.neoforged."],
        };
        prefixes.iter().any(|p| class.starts_with(p))
    }
}
impl std::fmt::Display for LoaderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.display())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoaderVersion {
    pub version: String,
    pub stable: bool,
    /// Syntax-derived channel; absent for Fabric where meta supplies `stable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<crate::versions::Channel>,
}

/// Where `minimum_java` came from; never a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum JavaSource {
    /// Loader metadata `launcherMeta.min_java_version` (Fabric).
    #[default]
    LauncherMeta,
    /// Highest class-file version inside the verified loader JAR (Quilt).
    ClassFileScan,
    /// Loader declares none; the Minecraft version's official requirement applies.
    MinecraftMetadata,
}
#[derive(Deserialize)]
struct Compatible {
    loader: LoaderVersion,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedLoader {
    pub kind: LoaderKind,
    pub version: String,
    pub stable: bool,
    pub minecraft: String,
    pub minimum_java: u16,
    #[serde(default)]
    pub minimum_java_source: JavaSource,
    pub overlay: VersionMetadata,
    /// Non-classpath files under the shared library directory (installer-
    /// embedded or sandbox-generated). Materialized and verified with the
    /// installation, but never added to the classpath.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<LibraryArtifact>,
}
pub trait LoaderAdapter {
    fn kind(&self) -> LoaderKind;
    fn versions(
        &self,
        minecraft: &str,
        offline: bool,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Vec<LoaderVersion>>> + Send;
    fn resolve(
        &self,
        minecraft: &str,
        version: Option<&str>,
        offline: bool,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<ResolvedLoader>> + Send;
}
pub struct Fabric {
    pub downloads: DownloadManager,
}
pub struct Quilt {
    pub downloads: DownloadManager,
}
fn label(text: &str) -> Result<()> {
    if text.is_empty()
        || text.len() > 128
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
    {
        return Err(Error::Invalid(
            "invalid loader/game version identifier".into(),
        ));
    }
    Ok(())
}
impl Fabric {
    async fn snapshot(
        &self,
        key: &str,
        url: &str,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>> {
        let path = self
            .downloads
            .root()
            .join("metadata/fabric")
            .join(format!("{key}.json"));
        if offline {
            return minecraft::read_json_file(&path);
        }
        let bytes = self.downloads.json_bytes(url, cancel).await?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::Unsupported("invalid Fabric metadata JSON"))?;
        files::json(&path, &value)?;
        Ok(bytes)
    }
}

pub const QUILT_REPOSITORIES: [&str; 2] = [
    "https://maven.quiltmc.org/repository/release/",
    "https://maven.fabricmc.net/",
];
pub const FABRIC_REPOSITORIES: [&str; 1] = ["https://maven.fabricmc.net/"];

impl LoaderAdapter for Quilt {
    fn kind(&self) -> LoaderKind {
        LoaderKind::Quilt
    }
    async fn versions(
        &self,
        mc: &str,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<Vec<LoaderVersion>> {
        label(mc)?;
        let path = self
            .downloads
            .root()
            .join("metadata/quilt")
            .join(format!("versions-{mc}.json"));
        let values: Vec<serde_json::Value> = if offline {
            files::read_json(&path)?
        } else {
            let data = self
                .downloads
                .json_bytes(&format!("{QUILT_META}/loader/{mc}"), cancel)
                .await?;
            let value: Vec<serde_json::Value> = serde_json::from_slice(&data)
                .map_err(|_| Error::Unsupported("invalid Quilt compatible versions"))?;
            files::json(&path, &value)?;
            value
        };
        quilt_versions(&values)
    }
    async fn resolve(
        &self,
        mc: &str,
        version: Option<&str>,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<ResolvedLoader> {
        let versions = self.versions(mc, offline, cancel).await?;
        let selected = select(&versions, version, LoaderKind::Quilt)?;
        let path = self
            .downloads
            .root()
            .join("metadata/quilt")
            .join(format!("resolved-{mc}-{}.json", selected.version));
        if offline {
            let plan: ResolvedLoader = files::read_json(&path)?;
            plan.validate(mc)?;
            if plan.kind != LoaderKind::Quilt || plan.version != selected.version {
                return Err(Error::Unsupported("cached Quilt identity mismatch"));
            }
            return Ok(plan);
        }
        let base = format!("{QUILT_META}/loader/{mc}/{}", selected.version);
        let bytes = self
            .downloads
            .json_bytes(&format!("{base}/profile/json"), cancel)
            .await?;
        let overlay = resolve_profile(&self.downloads, &bytes, &QUILT_REPOSITORIES, cancel).await?;
        // Quilt meta publishes launcherMeta version 1 without a Java minimum
        // (verified live 2026-11-29). Derive it from the verified loader JAR's
        // class files instead of guessing.
        let loader_jar = overlay
            .libraries
            .iter()
            .find(|l| l.name.starts_with("org.quiltmc:quilt-loader:"))
            .and_then(|l| l.downloads.artifact.as_ref())
            .ok_or(Error::Unsupported("Quilt profile lacks the loader library"))?;
        let jar = self
            .downloads
            .obtain(&loader_jar.artifact, false, cancel)
            .await?;
        let token = cancel.clone();
        let minimum_java = tokio::task::spawn_blocking(move || {
            crate::archives::class_file_java_floor(&jar, &token)
        })
        .await
        .map_err(|_| Error::Unsupported("class scan task failed"))??;
        let plan = ResolvedLoader {
            kind: LoaderKind::Quilt,
            version: selected.version.clone(),
            stable: selected.stable,
            minecraft: mc.into(),
            minimum_java,
            minimum_java_source: JavaSource::ClassFileScan,
            overlay,
            files: Vec::new(),
        };
        plan.validate(mc)?;
        files::json(&path, &plan)?;
        Ok(plan)
    }
}

/// Parse, validate, de-duplicate and order a Quilt listing newest-first.
/// The per-game endpoint is not ordered; its first element is never "latest".
pub(crate) fn quilt_versions(values: &[serde_json::Value]) -> Result<Vec<LoaderVersion>> {
    if values.len() > 4096 {
        return Err(Error::Unsupported("too many Quilt versions"));
    }
    let mut seen = BTreeSet::new();
    let mut versions = Vec::new();
    for value in values {
        let version = value["loader"]["version"]
            .as_str()
            .ok_or(Error::Unsupported("Quilt loader version missing"))?;
        label(version)?;
        if !seen.insert(version.to_owned()) {
            return Err(Error::Unsupported("duplicate Quilt version"));
        }
        let channel = crate::versions::channel(version);
        versions.push(LoaderVersion {
            version: version.into(),
            stable: channel.is_stable(),
            channel: Some(channel),
        });
    }
    crate::versions::sort_newest_first(&mut versions, |v| &v.version);
    Ok(versions)
}

/// Explicit selection may choose any listed version; implicit selection only
/// the newest stable one.
pub(crate) fn select<'a>(
    versions: &'a [LoaderVersion],
    requested: Option<&str>,
    kind: LoaderKind,
) -> Result<&'a LoaderVersion> {
    match requested {
        Some(v) => versions.iter().find(|e| e.version == v).ok_or_else(|| {
            Error::Invalid(format!(
                "{kind} {v} is not listed as compatible with this Minecraft version"
            ))
        }),
        None => versions.iter().find(|e| e.stable).ok_or_else(|| {
            Error::Invalid(format!(
                "no stable {kind} release is compatible with this Minecraft version; experimental versions require explicit --loader-version"
            ))
        }),
    }
}

async fn resolve_profile(
    dm: &DownloadManager,
    profile: &[u8],
    repositories: &[&str],
    cancel: &Cancellation,
) -> Result<VersionMetadata> {
    let raw: serde_json::Value = serde_json::from_slice(profile)
        .map_err(|_| Error::Unsupported("invalid loader profile"))?;
    let id = raw["id"]
        .as_str()
        .ok_or(Error::Unsupported("loader profile id missing"))?;
    let mut overlay = VersionMetadata::parse(profile, id)?;
    overlay.libraries.clear();
    let entries = raw["libraries"]
        .as_array()
        .ok_or(Error::Unsupported("loader libraries missing"))?;
    if entries.len() > 1024 {
        return Err(Error::Unsupported("too many loader libraries"));
    }
    for entry in entries {
        let name = entry["name"]
            .as_str()
            .ok_or(Error::Unsupported("loader library coordinate missing"))?;
        let relative = maven_path(name)?;
        let repository = entry["url"]
            .as_str()
            .filter(|r| repositories.contains(r))
            .ok_or(Error::Unsupported("unapproved loader library repository"))?;
        let url = format!("{repository}{relative}");
        let artifact = match (entry["sha1"].as_str(), entry["size"].as_u64()) {
            (Some(h), Some(n)) => Artifact {
                url,
                sha1: h.into(),
                size: n,
            },
            // Official Maven SHA-1 sidecar + HTTPS HEAD size; never the JAR's own digest.
            _ => dm.describe(&url, cancel).await?,
        };
        artifact.validate()?;
        overlay.libraries.push(Library {
            name: name.into(),
            downloads: LibraryDownloads {
                artifact: Some(LibraryArtifact {
                    path: relative,
                    artifact,
                }),
                ..LibraryDownloads::default()
            },
            rules: vec![],
            natives: BTreeMap::new(),
            extract: None,
        });
    }
    Ok(overlay)
}
impl LoaderAdapter for Fabric {
    fn kind(&self) -> LoaderKind {
        LoaderKind::Fabric
    }
    async fn versions(
        &self,
        mc: &str,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<Vec<LoaderVersion>> {
        label(mc)?;
        let bytes = self
            .snapshot(
                &format!("versions-{mc}"),
                &format!("{FABRIC_META}/loader/{mc}"),
                offline,
                cancel,
            )
            .await?;
        let entries: Vec<Compatible> = serde_json::from_slice(&bytes)
            .map_err(|_| Error::Unsupported("invalid compatible Fabric loader list"))?;
        if entries.len() > 4096 {
            return Err(Error::Unsupported("too many Fabric versions"));
        }
        let mut seen = BTreeSet::new();
        let mut result = Vec::new();
        for e in entries {
            label(&e.loader.version)?;
            if !seen.insert(e.loader.version.clone()) {
                return Err(Error::Unsupported("duplicate Fabric version"));
            }
            result.push(e.loader);
        }
        // Fabric meta is ordered newest-first and supplies an explicit stable flag.
        Ok(result)
    }
    async fn resolve(
        &self,
        mc: &str,
        version: Option<&str>,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<ResolvedLoader> {
        let versions = self.versions(mc, offline, cancel).await?;
        let selected = select(&versions, version, LoaderKind::Fabric)?;
        let path = self
            .downloads
            .root()
            .join("metadata/fabric")
            .join(format!("resolved-{mc}-{}.json", selected.version));
        if offline {
            let plan: ResolvedLoader = files::read_json(&path)?;
            plan.validate(mc)?;
            if plan.kind != LoaderKind::Fabric || plan.version != selected.version {
                return Err(Error::Unsupported("cached Fabric identity mismatch"));
            }
            return Ok(plan);
        }
        let profile = self
            .downloads
            .json_bytes(
                &format!(
                    "{FABRIC_META}/loader/{mc}/{}/profile/json",
                    selected.version
                ),
                cancel,
            )
            .await?;
        let overlay =
            resolve_profile(&self.downloads, &profile, &FABRIC_REPOSITORIES, cancel).await?;
        let details = self
            .downloads
            .json_bytes(
                &format!("{FABRIC_META}/loader/{mc}/{}", selected.version),
                cancel,
            )
            .await?;
        let details: serde_json::Value = serde_json::from_slice(&details)
            .map_err(|_| Error::Unsupported("invalid Fabric launcher metadata"))?;
        // Older Fabric loaders (e.g. 0.14.22, used by real modpacks) publish
        // no min_java_version. Fall back to the verified loader JAR's class
        // files, as for Quilt, instead of refusing or guessing.
        let (minimum_java, source) = match details["launcherMeta"]["min_java_version"].as_u64() {
            Some(m) => (
                u16::try_from(m).map_err(|_| Error::Unsupported("invalid Fabric Java minimum"))?,
                JavaSource::LauncherMeta,
            ),
            None => {
                let loader_jar = overlay
                    .libraries
                    .iter()
                    .find(|l| l.name.starts_with("net.fabricmc:fabric-loader:"))
                    .and_then(|l| l.downloads.artifact.as_ref())
                    .ok_or(Error::Unsupported(
                        "Fabric profile lacks the loader library",
                    ))?;
                let jar = self
                    .downloads
                    .obtain(&loader_jar.artifact, false, cancel)
                    .await?;
                let token = cancel.clone();
                let floor = tokio::task::spawn_blocking(move || {
                    crate::archives::class_file_java_floor(&jar, &token)
                })
                .await
                .map_err(|_| Error::Unsupported("class scan task failed"))??;
                (floor, JavaSource::ClassFileScan)
            }
        };
        let plan = ResolvedLoader {
            kind: LoaderKind::Fabric,
            version: selected.version.clone(),
            stable: selected.stable,
            minecraft: mc.into(),
            minimum_java,
            minimum_java_source: source,
            overlay,
            files: Vec::new(),
        };
        plan.validate(mc)?;
        files::json(&path, &plan)?;
        Ok(plan)
    }
}
impl ResolvedLoader {
    pub fn validate(&self, mc: &str) -> Result<()> {
        label(&self.version)?;
        label(mc)?;
        if self.minecraft != mc
            || self.overlay.inherits_from.as_deref() != Some(mc)
            || self.minimum_java == 0
            || self.minimum_java > 100
        {
            return Err(Error::Invalid(format!(
                "invalid {} identity/inheritance/Java constraint",
                self.kind
            )));
        }
        let parsed = VersionMetadata::parse(
            &serde_json::to_vec(&self.overlay)
                .map_err(|_| Error::Unsupported("loader serialization failed"))?,
            &self.overlay.id,
        )?;
        if parsed
            .main_class
            .as_deref()
            .is_none_or(|s| !self.kind.main_class_allowed(s))
        {
            return Err(Error::Invalid(format!(
                "unsupported {} main class",
                self.kind
            )));
        }
        if parsed.libraries.is_empty() {
            return Err(Error::Invalid(format!("{} libraries absent", self.kind)));
        }
        for file in &self.files {
            minecraft::safe_relative_path(&file.path)?;
            file.artifact.validate()?;
        }
        Ok(())
    }
    pub fn merge(&self, base: &VersionMetadata) -> Result<VersionMetadata> {
        self.validate(&base.id)?;
        if base
            .java_version
            .as_ref()
            .is_none_or(|j| j.major_version < self.minimum_java)
        {
            return Err(Error::Invalid(format!(
                "{} {} requires Java {} but Minecraft {} declares an older or no Java requirement; select a compatible loader version",
                self.kind, self.version, self.minimum_java, base.id
            )));
        }
        let mut merged = base.clone();
        merged.main_class = self.overlay.main_class.clone();
        let mut keys = BTreeSet::new();
        let mut libs = Vec::new();
        for lib in self.overlay.libraries.iter().chain(&base.libraries) {
            let key = library_key(&lib.name)?;
            if keys.insert(key) {
                libs.push(lib.clone());
            }
        }
        merged.libraries = libs;
        let mut args=base.arguments.clone().unwrap_or_else(||serde_json::json!({"jvm":["-Djava.library.path=${natives_directory}","-cp","${classpath}"]}));
        if let Some(child) = &self.overlay.arguments {
            for kind in ["jvm", "game"] {
                if let Some(add) = child.get(kind) {
                    let add = add
                        .as_array()
                        .ok_or(Error::Unsupported("invalid inherited argument array"))?;
                    if args.get(kind).is_none() {
                        args[kind] = serde_json::json!([]);
                    }
                    args[kind]
                        .as_array_mut()
                        .ok_or(Error::Unsupported("invalid parent argument array"))?
                        .extend(add.iter().cloned());
                }
            }
        }
        merged.arguments = Some(args);
        Ok(merged)
    }
}
fn library_key(name: &str) -> Result<String> {
    let p: Vec<_> = name.split(':').collect();
    if !(3..=4).contains(&p.len()) {
        return Err(Error::Unsupported("invalid Maven coordinate"));
    }
    Ok(format!("{}:{}:{}", p[0], p[1], p.get(3).unwrap_or(&"")))
}
/// Maven coordinate `group:artifact:version[:classifier][@extension]` to a
/// safe relative repository path. Every component is restricted to a small
/// character set so no coordinate can traverse or alias paths.
pub fn maven_path(name: &str) -> Result<String> {
    let (coordinate, extension) = match name.split_once('@') {
        Some((c, e)) => (c, e),
        None => (name, "jar"),
    };
    let p: Vec<_> = coordinate.split(':').collect();
    let ok = |v: &str, max: usize| {
        !v.is_empty()
            && v.len() <= max
            && v != "."
            && v != ".."
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
    };
    if !(3..=4).contains(&p.len())
        || p.iter().any(|v| !ok(v, 256))
        || !ok(extension, 16)
        || extension.contains('.')
    {
        return Err(Error::Unsupported("unsafe Maven coordinate"));
    }
    let classifier = p.get(3).map(|s| format!("-{s}")).unwrap_or_default();
    let path = format!(
        "{}/{}/{}/{}-{}{}.{}",
        p[0].replace('.', "/"),
        p[1],
        p[2],
        p[1],
        p[2],
        classifier,
        extension
    );
    minecraft::safe_relative_path(&path)?;
    Ok(path)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dev4_loader_records_remain_readable() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        // Shape written by 0.1.0-dev.4: string kind, no Java source or files.
        let old = serde_json::json!({"kind":"fabric","version":"0.16.0","stable":true,
            "minecraft":"1.20.1","minimum_java":8,"overlay":{"id":"fabric-loader-0.16.0-1.20.1",
            "type":"release","inheritsFrom":"1.20.1","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.0","downloads":{"artifact":{"path":"net/fabricmc/fabric-loader/0.16.0/fabric-loader-0.16.0.jar","url":"https://maven.fabricmc.net/x.jar","sha1":"0123456789abcdef0123456789abcdef01234567","size":1}}}]}});
        let plan: ResolvedLoader = serde_json::from_value(old)?;
        assert_eq!(plan.kind, LoaderKind::Fabric);
        assert_eq!(plan.minimum_java_source, JavaSource::LauncherMeta);
        assert!(plan.files.is_empty());
        plan.validate("1.20.1")?;
        assert!(
            serde_json::from_value::<ResolvedLoader>(serde_json::json!({"kind":"optifine"}))
                .is_err()
        );
        // Loader-specific messages: a Quilt main class under the Fabric kind is rejected by name.
        let mut wrong = plan.clone();
        wrong.overlay.main_class = Some("org.quiltmc.loader.impl.launch.knot.KnotClient".into());
        let message = wrong
            .validate("1.20.1")
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(message.contains("Fabric main class"), "{message}");
        Ok(())
    }
    #[test]
    fn quilt_listing_is_ordered_and_defaults_to_newest_stable()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let values: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../fixtures/loaders/quilt-1.20.1-loader-list.json"
        ))?;
        let list = quilt_versions(&values)?;
        for pair in list.windows(2) {
            assert!(crate::versions::compare(&pair[0].version, &pair[1].version).is_gt());
        }
        let chosen = select(&list, None, LoaderKind::Quilt)?;
        assert!(chosen.stable);
        assert!(
            list.iter()
                .filter(|v| v.stable)
                .all(|v| crate::versions::compare(&chosen.version, &v.version).is_ge())
        );
        // The upstream first element is a beta and must not be chosen implicitly.
        assert!(
            values[0]["loader"]["version"]
                .as_str()
                .is_some_and(|v| v.contains("beta"))
        );
        assert!(select(&list, Some("0.20.0-beta.9"), LoaderKind::Quilt).is_ok());
        Ok(())
    }
    #[test]
    fn maven_paths_reject_traversal() -> Result<()> {
        assert_eq!(
            maven_path("net.fabricmc:fabric-loader:1.0")?,
            "net/fabricmc/fabric-loader/1.0/fabric-loader-1.0.jar"
        );
        assert_eq!(
            maven_path("net.minecraft:client:1.21.1-20240808.144430:mappings@txt")?,
            "net/minecraft/client/1.21.1-20240808.144430/client-1.21.1-20240808.144430-mappings.txt"
        );
        assert_eq!(
            maven_path("de.oceanlabs.mcp:mcp_config:1.20.1-20230612.114412@zip")?,
            "de/oceanlabs/mcp/mcp_config/1.20.1-20230612.114412/mcp_config-1.20.1-20230612.114412.zip"
        );
        for n in [
            "../x:a:1",
            "a:b:..",
            "a:b:1/evil",
            "a:b:1:bad:extra",
            "a:b:1@../x",
            "a:b:1@tar.gz",
            "a:b:1@",
            "a..:b:1",
        ] {
            assert!(maven_path(n).is_err(), "{n}");
        }
        Ok(())
    }
}
