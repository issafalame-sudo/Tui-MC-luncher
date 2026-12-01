//! Forge-family (Forge, NeoForge) support from official installers.
//!
//! Installer JARs and their processors are untrusted executable content:
//! - installers are obtained from the official Maven repository and verified
//!   against its SHA-1 sidecar and HTTPS size;
//! - archives pass the shared `archives::validate_archive` policy;
//! - every library is a Maven coordinate mapped through `maven_path` and
//!   downloaded only from an allowlisted official repository;
//! - processors run in `sandbox` (no network, no home/credentials, writes only
//!   to a private stage) and are never run outside it;
//! - `DOWNLOAD_MOJMAPS` is performed by the launcher itself from Mojang's
//!   verified `client_mappings` descriptor so processors never need network;
//! - declared processor `outputs` hashes are enforced; other generated files
//!   are recorded with launcher-computed SHA-1 (provenance `prism-local:`),
//!   which proves later integrity, not upstream authenticity;
//! - nothing is published until every processor succeeded; the instance
//!   pointer is only changed by `installation` after full verification.
use crate::{
    Error, Result, archives,
    downloads::{Artifact, Cancellation, DownloadManager},
    files,
    loaders::{JavaSource, LoaderKind, ResolvedLoader, maven_path},
    minecraft::{self, LibraryArtifact, VersionMetadata},
    sandbox::{self, Bind, Job, Sandbox},
    storage,
    versions::{self, Channel},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

struct Family {
    repository: &'static str,
    group: &'static str,
    artifact: &'static str,
    /// Hosts allowed for library downloads declared by installer metadata.
    library_hosts: &'static [&'static str],
}
fn family(kind: LoaderKind) -> Result<Family> {
    match kind {
        LoaderKind::Forge => Ok(Family {
            repository: "https://maven.minecraftforge.net/",
            group: "net/minecraftforge",
            artifact: "forge",
            library_hosts: &["maven.minecraftforge.net", "libraries.minecraft.net"],
        }),
        LoaderKind::NeoForge => Ok(Family {
            repository: "https://maven.neoforged.net/releases/",
            group: "net/neoforged",
            artifact: "neoforge",
            library_hosts: &["maven.neoforged.net", "libraries.minecraft.net"],
        }),
        _ => Err(Error::Unsupported("not an installer-based loader family")),
    }
}
pub const FORGE_PROMOTIONS: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallerVersion {
    /// Loader version as users select it (`47.4.29`, `21.1.268`).
    pub version: String,
    /// Maven artifact version (`1.20.1-47.4.29`, `21.1.268`).
    pub artifact_version: String,
    /// Minecraft version derived from the official naming scheme; always
    /// re-verified against the installer profile before installation.
    pub minecraft: Option<String>,
    pub channel: Channel,
    pub stable: bool,
    /// Forge `promotions_slim.json` recommended build.
    #[serde(default)]
    pub recommended: bool,
}

fn valid_component(text: &str) -> Result<()> {
    if text.is_empty()
        || text.len() > 128
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        || text == "."
        || text == ".."
    {
        return Err(Error::Unsupported("invalid installer version identifier"));
    }
    Ok(())
}

/// Extract simple `<version>` values. XML declarations other than the
/// leading `<?xml ...?>` prolog, DTDs and entities are refused, never expanded.
pub(crate) fn parse_versions(bytes: &[u8]) -> Result<Vec<String>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::Unsupported("invalid Maven metadata encoding"))?;
    if text.contains("<!") || text.contains('&') {
        return Err(Error::Unsupported(
            "Maven XML declarations/entities unsupported",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for part in text.split("<version>").skip(1) {
        let value = part
            .split_once("</version>")
            .ok_or(Error::Unsupported("malformed Maven version element"))?
            .0
            .trim();
        valid_component(value)?;
        if !seen.insert(value.to_owned()) {
            return Err(Error::Unsupported("duplicate installer version"));
        }
        result.push(value.to_owned());
        if result.len() > 20000 {
            return Err(Error::Unsupported("installer version list exceeds bound"));
        }
    }
    if result.is_empty() {
        return Err(Error::Unsupported("no installer versions in metadata"));
    }
    Ok(result)
}

/// NeoForge naming: `20.A.B` / `21.A.B` => Minecraft `1.20(.A)`/`1.21(.A)`
/// (A=minor, B=patch build). Year scheme `YY.D.H.B` (26+) => `YY.D(.H)`.
/// Snapshot-targeting builds have no derivable release id and map to None.
pub(crate) fn neoforge_minecraft(version: &str) -> Option<String> {
    if versions::channel(version) == Channel::Snapshot {
        return None;
    }
    let core = version.split(['-', '+']).next()?;
    let parts: Vec<u32> = core
        .split('.')
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .ok()?;
    match parts.as_slice() {
        [a, b, _] if (20..=25).contains(a) => Some(if *b == 0 {
            format!("1.{a}")
        } else {
            format!("1.{a}.{b}")
        }),
        [a, b, c, _] if *a >= 26 => Some(if *c == 0 {
            format!("{a}.{b}")
        } else {
            format!("{a}.{b}.{c}")
        }),
        _ => None,
    }
}

pub(crate) fn map_versions(
    kind: LoaderKind,
    artifacts: &[String],
    promotions: &BTreeMap<String, String>,
) -> Vec<InstallerVersion> {
    let mut list: Vec<InstallerVersion> = artifacts
        .iter()
        .filter_map(|artifact| {
            let (minecraft, version) = match kind {
                LoaderKind::Forge => {
                    let (mc, v) = artifact.split_once('-')?;
                    (Some(mc.to_owned()), v.to_owned())
                }
                _ => (neoforge_minecraft(artifact), artifact.clone()),
            };
            let channel = versions::channel(&version);
            let recommended = minecraft
                .as_ref()
                .is_some_and(|mc| promotions.get(&format!("{mc}-recommended")) == Some(&version));
            Some(InstallerVersion {
                version,
                artifact_version: artifact.clone(),
                minecraft,
                channel,
                stable: channel.is_stable(),
                recommended,
            })
        })
        .collect();
    list.sort_by(|a, b| {
        versions::compare(
            b.minecraft.as_deref().unwrap_or(""),
            a.minecraft.as_deref().unwrap_or(""),
        )
        .then_with(|| versions::compare(&b.version, &a.version))
    });
    list
}

/// Compatible versions, newest first. With `minecraft`, filters by the
/// naming-scheme-derived Minecraft version (re-verified at install time).
pub async fn versions(
    dm: &DownloadManager,
    kind: LoaderKind,
    minecraft: Option<&str>,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Vec<InstallerVersion>> {
    let f = family(kind)?;
    let cache = dm
        .root()
        .join(format!("metadata/{}/maven-versions.json", kind.id()));
    let promotions_cache = dm.root().join("metadata/forge/promotions.json");
    let (artifacts, promotions): (Vec<String>, BTreeMap<String, String>) = if offline {
        let promotions = if kind == LoaderKind::Forge {
            files::read_json(&promotions_cache)?
        } else {
            BTreeMap::new()
        };
        (files::read_json(&cache)?, promotions)
    } else {
        let xml = dm
            .json_bytes(
                &format!(
                    "{}{}/{}/maven-metadata.xml",
                    f.repository, f.group, f.artifact
                ),
                cancel,
            )
            .await?;
        let artifacts = parse_versions(&xml)?;
        files::json(&cache, &artifacts)?;
        let promotions = if kind == LoaderKind::Forge {
            let raw: serde_json::Value =
                serde_json::from_slice(&dm.json_bytes(FORGE_PROMOTIONS, cancel).await?)
                    .map_err(|_| Error::Unsupported("invalid Forge promotions JSON"))?;
            let map: BTreeMap<String, String> = raw["promos"]
                .as_object()
                .ok_or(Error::Unsupported("Forge promotions missing"))?
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect();
            files::json(&promotions_cache, &map)?;
            map
        } else {
            BTreeMap::new()
        };
        (artifacts, promotions)
    };
    let mut list = map_versions(kind, &artifacts, &promotions);
    if let Some(mc) = minecraft {
        list.retain(|v| v.minecraft.as_deref() == Some(mc));
    }
    Ok(list)
}

/// Explicit request: exact listed version. Implicit: Forge recommended, else
/// the newest stable release; never an experimental build.
pub fn select(
    list: &[InstallerVersion],
    kind: LoaderKind,
    requested: Option<&str>,
) -> Result<InstallerVersion> {
    let found = match requested {
        Some(v) => list
            .iter()
            .find(|e| e.version == v || e.artifact_version == v),
        None => list
            .iter()
            .find(|e| e.recommended)
            .or_else(|| list.iter().find(|e| e.stable)),
    };
    found.cloned().ok_or_else(|| match requested {
        Some(v) => Error::Invalid(format!(
            "{kind} {v} is not listed as compatible with this Minecraft version"
        )),
        None => Error::Invalid(format!(
            "no stable {kind} release is listed for this Minecraft version; experimental builds require explicit --loader-version"
        )),
    })
}

#[derive(Debug, Serialize)]
pub struct InstallerPlan {
    pub kind: LoaderKind,
    pub version: String,
    pub artifact_version: String,
    pub minecraft: String,
    pub channel: Channel,
    pub main_class: Option<String>,
    pub installer: Artifact,
    pub client_processors: usize,
    pub runtime_libraries: usize,
    pub install_libraries: usize,
    pub sandbox_available: bool,
    pub execution_performed: bool,
    pub notes: Vec<&'static str>,
}

struct Opened {
    installer_path: PathBuf,
    installer: Artifact,
    profile: serde_json::Value,
    version_json: Vec<u8>,
    version_id: String,
    names: BTreeSet<String>,
}

async fn open_installer(
    dm: &DownloadManager,
    kind: LoaderKind,
    selected: &InstallerVersion,
    mc: &str,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Opened> {
    let f = family(kind)?;
    valid_component(&selected.artifact_version)?;
    let url = format!(
        "{}{}/{}/{v}/{}-{v}-installer.jar",
        f.repository,
        f.group,
        f.artifact,
        f.artifact,
        v = selected.artifact_version
    );
    let descriptor = dm.root().join(format!(
        "metadata/{}/installer-{}.json",
        kind.id(),
        selected.artifact_version
    ));
    let artifact: Artifact = if offline {
        files::read_json(&descriptor)?
    } else {
        let a = dm.describe(&url, cancel).await?;
        files::json(&descriptor, &a)?;
        a
    };
    if artifact.url != url {
        return Err(Error::Unsupported("cached installer source mismatch"));
    }
    let jar = dm.obtain(&artifact, offline, cancel).await?;
    cancel.check()?;
    let jar_path = jar.clone();
    let token = cancel.clone();
    let (profile, version_json, names) = tokio::task::spawn_blocking(move || {
        let mut zip = zip::ZipArchive::new(storage::open_regular(&jar_path, false)?)
            .map_err(|_| Error::Unsupported("invalid installer ZIP"))?;
        let names = archives::validate_archive(&mut zip, archives::INSTALLER_LIMITS, &token)?;
        let profile: serde_json::Value = serde_json::from_slice(&archives::read_entry(
            &mut zip,
            "install_profile.json",
            crate::downloads::MAX_JSON_BYTES,
        )?)
        .map_err(|_| Error::Unsupported("invalid installer profile JSON"))?;
        let path = profile["json"]
            .as_str()
            .ok_or(Error::Unsupported(
                "legacy installer profile unsupported: version JSON path absent",
            ))?
            .trim_start_matches('/')
            .to_owned();
        minecraft::safe_relative_path(&path)?;
        let version_json = archives::read_entry(&mut zip, &path, crate::downloads::MAX_JSON_BYTES)?;
        Ok::<_, Error>((profile, version_json, names.into_iter().collect()))
    })
    .await
    .map_err(|_| Error::Unsupported("installer inspection task failed"))??;
    if !matches!(profile["spec"].as_u64(), Some(0 | 1)) {
        return Err(Error::Unsupported("unsupported installer profile spec"));
    }
    let profile_mc = profile["minecraft"].as_str().ok_or(Error::Unsupported(
        "legacy installer profile unsupported: Minecraft identity absent",
    ))?;
    if profile_mc != mc {
        return Err(Error::Invalid(format!(
            "{kind} {} targets Minecraft {profile_mc}, not {mc}",
            selected.version
        )));
    }
    let raw: serde_json::Value = serde_json::from_slice(&version_json)
        .map_err(|_| Error::Unsupported("invalid installer version JSON"))?;
    if raw["inheritsFrom"].as_str() != Some(mc) {
        return Err(Error::Unsupported("installer inheritance mismatch"));
    }
    let version_id = raw["id"]
        .as_str()
        .ok_or(Error::Unsupported("installer version id missing"))?
        .to_owned();
    valid_component(&version_id)?;
    Ok(Opened {
        installer_path: jar,
        installer: artifact,
        profile,
        version_json,
        version_id,
        names,
    })
}

fn client_side(processor: &serde_json::Value) -> bool {
    processor.get("sides").is_none_or(|s| {
        s.as_array()
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("client")))
    })
}

/// Read-only: download and verify the installer, parse its contracts, run nothing.
pub async fn inspect(
    dm: &DownloadManager,
    kind: LoaderKind,
    version: Option<&str>,
    mc: &str,
    offline: bool,
    cancel: &Cancellation,
) -> Result<InstallerPlan> {
    let list = versions(dm, kind, Some(mc), offline, cancel).await?;
    let selected = select(&list, kind, version)?;
    let opened = open_installer(dm, kind, &selected, mc, offline, cancel).await?;
    let metadata = VersionMetadata::parse(&opened.version_json, &opened.version_id)?;
    let processors = opened.profile["processors"]
        .as_array()
        .ok_or(Error::Unsupported("installer processor contract missing"))?;
    Ok(InstallerPlan {
        kind,
        version: selected.version,
        artifact_version: selected.artifact_version,
        minecraft: mc.into(),
        channel: selected.channel,
        main_class: metadata.main_class,
        installer: opened.installer,
        client_processors: processors.iter().filter(|p| client_side(p)).count(),
        runtime_libraries: metadata.libraries.len(),
        install_libraries: opened.profile["libraries"].as_array().map_or(0, Vec::len),
        sandbox_available: Sandbox::detect().is_ok(),
        execution_performed: false,
        notes: vec![
            "Inspection downloads and verifies the official installer only; nothing is executed.",
            "Installation runs client processors inside a bubblewrap sandbox without network or home access.",
        ],
    })
}

/// Library descriptor from installer metadata, restricted to allowlisted hosts.
fn library(entry: &serde_json::Value, f: &Family) -> Result<(String, String, Option<Artifact>)> {
    let name = entry["name"]
        .as_str()
        .ok_or(Error::Unsupported("installer library coordinate missing"))?;
    let path = maven_path(name)?;
    let download = &entry["downloads"]["artifact"];
    if let Some(declared) = download["path"].as_str()
        && declared != path
    {
        return Err(Error::Unsupported(
            "installer library path differs from its coordinate",
        ));
    }
    let url = download["url"].as_str().unwrap_or("");
    let sha1 = download["sha1"].as_str().unwrap_or("");
    let size = download["size"].as_u64().unwrap_or(0);
    if url.is_empty() {
        return Ok((name.into(), path, None));
    }
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| Error::Unsupported("invalid installer library URL"))?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || !parsed
            .host_str()
            .is_some_and(|h| f.library_hosts.contains(&h))
        || !parsed.path().ends_with(&path)
    {
        return Err(Error::Unsupported(
            "installer library is not from an allowlisted official repository",
        ));
    }
    let artifact = Artifact {
        url: url.into(),
        sha1: sha1.into(),
        size,
    };
    artifact.validate()?;
    Ok((name.into(), path, Some(artifact)))
}

/// Persistent plan location for one resolved loader version.
fn plan_path(dm: &DownloadManager, kind: LoaderKind, mc: &str, version: &str) -> PathBuf {
    dm.root().join(format!(
        "metadata/{}/resolved-{mc}-{version}.json",
        kind.id()
    ))
}

async fn plan_intact(
    dm: &DownloadManager,
    plan: &ResolvedLoader,
    cancel: &Cancellation,
) -> Result<bool> {
    for artifact in plan
        .files
        .iter()
        .map(|f| &f.artifact)
        .chain(
            plan.overlay
                .libraries
                .iter()
                .filter_map(|l| l.downloads.artifact.as_ref().map(|a| &a.artifact)),
        )
        .filter(|a| a.is_local())
    {
        if !crate::downloads::verify_file(&dm.object_path(&artifact.sha1)?, artifact, cancel)
            .await?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Install-time resolution: run client processors in the sandbox and return a
/// verified plan. A previously generated plan whose local files are intact in
/// the cache is reused without re-running processors (offline repair path).
pub async fn resolve(
    dm: &DownloadManager,
    kind: LoaderKind,
    base: &VersionMetadata,
    version: Option<&str>,
    java: &Path,
    offline: bool,
    cancel: &Cancellation,
) -> Result<ResolvedLoader> {
    let mc = base.id.as_str();
    let list = versions(dm, kind, Some(mc), offline, cancel).await?;
    let selected = select(&list, kind, version)?;
    let path = plan_path(dm, kind, mc, &selected.version);
    if let Ok(plan) = files::read_json::<ResolvedLoader>(&path)
        && plan.kind == kind
        && plan.version == selected.version
        && plan.validate(mc).is_ok()
        && plan_intact(dm, &plan, cancel).await?
    {
        return Ok(plan);
    }
    let opened = open_installer(dm, kind, &selected, mc, offline, cancel).await?;
    let plan = Installer {
        dm,
        kind,
        family: family(kind)?,
        base,
        selected: &selected,
        opened: &opened,
        java,
        offline,
        cancel,
    }
    .run()
    .await?;
    plan.validate(mc)?;
    files::json(&path, &plan)?;
    Ok(plan)
}

struct Installer<'a> {
    dm: &'a DownloadManager,
    kind: LoaderKind,
    family: Family,
    base: &'a VersionMetadata,
    selected: &'a InstallerVersion,
    opened: &'a Opened,
    java: &'a Path,
    offline: bool,
    cancel: &'a Cancellation,
}

const SANDBOX_LIBRARIES: &str = "/prism/libraries";
const SANDBOX_DATA: &str = "/prism/data";
const SANDBOX_ROOT: &str = "/prism/root";
const SANDBOX_JAVA: &str = "/prism/java";
/// Processor JVM heap cap: a resource bound, not a tuning claim.
const PROCESSOR_HEAP: &str = "-Xmx2048m";

impl Installer<'_> {
    fn origin(&self, what: &str) -> String {
        format!("{}/{}/{what}", self.kind.id(), self.selected.version)
    }
    async fn obtain(&self, artifact: &Artifact) -> Result<PathBuf> {
        self.dm.obtain(artifact, self.offline, self.cancel).await
    }

    async fn run(&self) -> Result<ResolvedLoader> {
        let sandbox = Sandbox::detect()?;
        sandbox.probe(self.cancel).await?;
        let stages = self.dm.root().join("loader-stages");
        storage::ensure_directory(&stages)?;
        // Exclusive: leftover stages from interrupted runs are owned by nobody.
        let lock = storage::FileLock::acquire(&stages.join(".lock"))?;
        let result = async {
            recover_stages(&stages)?;
            let stage = tempfile::Builder::new()
                .prefix("stage-")
                .tempdir_in(&stages)
                .map_err(|e| Error::io("create loader stage", &stages, e))?;
            files::json(
                &stage.path().join(".prism-stage.json"),
                &serde_json::json!({"purpose":"prism-loader-processors","schema":1}),
            )?;
            self.run_in(&sandbox, stage.path()).await
        }
        .await;
        lock.finish(result)
    }

    async fn run_in(&self, sandbox: &Sandbox, stage: &Path) -> Result<ResolvedLoader> {
        let profile = &self.opened.profile;
        let libraries_dir = stage.join("libraries");
        let data_dir = stage.join("data");
        let root_dir = stage.join("root");
        for dir in [&libraries_dir, &data_dir, &root_dir] {
            storage::ensure_directory(dir)?;
        }
        // 1. Every library the installer and runtime declare.
        let mut downloadable: BTreeMap<String, Artifact> = BTreeMap::new();
        let mut embedded: BTreeSet<String> = BTreeSet::new();
        let version_raw: serde_json::Value = serde_json::from_slice(&self.opened.version_json)
            .map_err(|_| Error::Unsupported("invalid installer version JSON"))?;
        let entries = profile["libraries"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(version_raw["libraries"].as_array().into_iter().flatten());
        let mut count = 0;
        for entry in entries {
            count += 1;
            if count > 4096 {
                return Err(Error::Unsupported("too many installer libraries"));
            }
            let (_, path, artifact) = library(entry, &self.family)?;
            match artifact {
                Some(a) => {
                    if downloadable
                        .insert(path.clone(), a.clone())
                        .is_some_and(|old| old.sha1 != a.sha1)
                    {
                        return Err(Error::Unsupported(
                            "conflicting installer library descriptors",
                        ));
                    }
                }
                None => {
                    embedded.insert(path);
                }
            }
        }
        if self.offline {
            for a in downloadable.values() {
                self.obtain(a).await?;
            }
        } else {
            self.dm
                .fetch_many(downloadable.values().cloned().collect(), self.cancel)
                .await?;
        }
        // 2. Installer-embedded Maven files (`maven/<path>`), verified when declared.
        let mut local: BTreeMap<String, Artifact> = BTreeMap::new();
        for path in &embedded {
            let entry = format!("maven/{path}");
            if !self.opened.names.contains(&entry) {
                continue; // must then be produced by a processor
            }
            let target = stage.join("embedded").join(path);
            self.extract(&entry, &target).await?;
            let artifact = self
                .dm
                .import_local(&target, &self.origin("installer"), self.cancel)
                .await?;
            local.insert(path.clone(), artifact);
        }
        // 3. Data values for the client side.
        let mut values: BTreeMap<String, String> = BTreeMap::from([
            ("SIDE".into(), "client".into()),
            ("MINECRAFT_JAR".into(), "/prism/client.jar".into()),
            ("MINECRAFT_VERSION".into(), self.base.id.clone()),
            ("ROOT".into(), SANDBOX_ROOT.into()),
            ("INSTALLER".into(), "/prism/installer.jar".into()),
            ("LIBRARY_DIR".into(), SANDBOX_LIBRARIES.into()),
        ]);
        if let Some(data) = profile["data"].as_object() {
            if data.len() > 256 {
                return Err(Error::Unsupported("too many installer data entries"));
            }
            for (key, value) in data {
                if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    || values.contains_key(key)
                {
                    return Err(Error::Unsupported("invalid or reserved installer data key"));
                }
                let raw = value["client"]
                    .as_str()
                    .ok_or(Error::Unsupported("installer data lacks a client value"))?;
                let resolved =
                    if let Some(coord) = raw.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                        format!("{SANDBOX_LIBRARIES}/{}", maven_path(coord)?)
                    } else if let Some(literal) =
                        raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\''))
                    {
                        literal.to_owned()
                    } else if let Some(inner) = raw.strip_prefix('/') {
                        let relative = minecraft::safe_relative_path(inner)?;
                        // Several data keys may name the same entry.
                        if std::fs::symlink_metadata(data_dir.join(&relative)).is_err() {
                            self.extract(inner, &data_dir.join(&relative)).await?;
                        }
                        format!("{SANDBOX_DATA}/{inner}")
                    } else {
                        raw.to_owned()
                    };
                values.insert(key.clone(), resolved);
            }
        }
        // 4. Minecraft client jar and Java runtime binds.
        let client = self.base.downloads.get("client").ok_or(Error::Unsupported(
            "Minecraft version lacks a verified client",
        ))?;
        let client_jar = self.obtain(client).await?;
        let (java_program, java_bind) = java_binding(self.java)?;
        // Input files bound read-only over the writable library stage, so a
        // processor can never modify the shared content-addressed cache.
        let mut inputs: BTreeMap<String, PathBuf> = BTreeMap::new();
        for (path, artifact) in &downloadable {
            inputs.insert(path.clone(), self.dm.object_path(&artifact.sha1)?);
        }
        for (path, artifact) in &local {
            inputs.insert(path.clone(), self.dm.object_path(&artifact.sha1)?);
        }
        // Logs outlive the stage so failures remain diagnosable; each run of a
        // version replaces its previous logs (bounded per processor by Limits).
        let logs = self.dm.root().join("loader-logs").join(format!(
            "{}-{}",
            self.kind.id(),
            self.selected.version
        ));
        if logs.is_dir() {
            files::remove_owned_tree(&logs)?;
        }
        storage::ensure_directory(&logs)?;
        let processors = profile["processors"]
            .as_array()
            .ok_or(Error::Unsupported("installer processor contract missing"))?;
        if processors.len() > 64 {
            return Err(Error::Unsupported("too many installer processors"));
        }
        let mut ran = 0usize;
        for (index, processor) in processors.iter().enumerate() {
            self.cancel.check()?;
            if !client_side(processor) {
                continue;
            }
            let args = processor["args"]
                .as_array()
                .ok_or(Error::Unsupported("processor arguments missing"))?
                .iter()
                .map(|a| {
                    a.as_str()
                        .map(str::to_owned)
                        .ok_or(Error::Unsupported("processor argument is not text"))
                })
                .collect::<Result<Vec<_>>>()?;
            let args = args
                .iter()
                .map(|a| expand(a, &values))
                .collect::<Result<Vec<_>>>()?;
            if args
                .windows(2)
                .any(|w| w[0] == "--task" && w[1] == "DOWNLOAD_MOJMAPS")
            {
                self.mojmaps(&args, &libraries_dir).await?;
                continue;
            }
            let jar_coord = processor["jar"]
                .as_str()
                .ok_or(Error::Unsupported("processor jar missing"))?;
            let mut classpath = vec![maven_path(jar_coord)?];
            for c in processor["classpath"].as_array().into_iter().flatten() {
                classpath
                    .push(maven_path(c.as_str().ok_or(Error::Unsupported(
                        "processor classpath entry invalid",
                    ))?)?);
            }
            for entry in &classpath {
                if !inputs.contains_key(entry) {
                    return Err(Error::Unsupported(
                        "processor classpath entry is not a verified library",
                    ));
                }
            }
            let main = sandbox::main_class(&inputs[&classpath[0]], self.cancel)?;
            let mut jvm = vec![
                PROCESSOR_HEAP.to_owned(),
                "-Djava.io.tmpdir=/tmp".to_owned(),
                "-Duser.home=/tmp/home".to_owned(),
                "-cp".to_owned(),
                classpath
                    .iter()
                    .map(|p| format!("{SANDBOX_LIBRARIES}/{p}"))
                    .collect::<Vec<_>>()
                    .join(":"),
                main,
            ];
            jvm.extend(args);
            let mut binds = vec![Bind {
                host: libraries_dir.clone(),
                sandbox: SANDBOX_LIBRARIES.into(),
                writable: true,
            }];
            for (path, host) in &inputs {
                binds.push(Bind {
                    host: host.clone(),
                    sandbox: Path::new(SANDBOX_LIBRARIES).join(path),
                    writable: false,
                });
            }
            binds.extend([
                Bind {
                    host: client_jar.clone(),
                    sandbox: "/prism/client.jar".into(),
                    writable: false,
                },
                Bind {
                    host: self.opened.installer_path.clone(),
                    sandbox: "/prism/installer.jar".into(),
                    writable: false,
                },
                Bind {
                    host: data_dir.clone(),
                    sandbox: SANDBOX_DATA.into(),
                    writable: false,
                },
                Bind {
                    host: root_dir.clone(),
                    sandbox: SANDBOX_ROOT.into(),
                    writable: true,
                },
            ]);
            binds.extend(java_bind.clone());
            if let Some(p) = self.dm.reporter() {
                p.begin(
                    &format!("{} processor {}/{}", self.kind, index + 1, processors.len()),
                    1,
                    None,
                );
            }
            sandbox
                .run(
                    &Job {
                        program: java_program.clone(),
                        args: jvm,
                        binds,
                        workdir: SANDBOX_ROOT.into(),
                        log: logs.join(format!("processor-{index}.log")),
                        limits: sandbox::Limits::default(),
                    },
                    self.cancel,
                )
                .await?;
            if let Some(p) = self.dm.reporter() {
                p.verified(0, false);
                p.finish();
            }
            self.verify_outputs(processor, &values, &libraries_dir)
                .await?;
            ran += 1;
        }
        tracing::info!(
            processors = ran,
            "installer processors completed in sandbox"
        );
        // 5. Collect generated files and build the plan.
        let generated = self.collect(&libraries_dir, &inputs).await?;
        let mut overlay =
            VersionMetadata::parse(&self.opened.version_json, &self.opened.version_id)?;
        let mut on_classpath = BTreeSet::new();
        for lib in &mut overlay.libraries {
            let path = maven_path(&lib.name)?;
            let declared = lib.downloads.artifact.as_ref().map(|a| a.artifact.clone());
            match declared {
                Some(a) if !a.url.is_empty() => {
                    // Downloaded library: must match the installer's verified descriptor.
                    if downloadable.get(&path).is_none_or(|d| d.sha1 != a.sha1) {
                        return Err(Error::Unsupported("runtime library descriptor mismatch"));
                    }
                }
                _ => {
                    let artifact = local
                        .get(&path)
                        .or_else(|| generated.get(&path))
                        .cloned()
                        .ok_or(Error::Unsupported(
                            "installer neither embeds nor generates a required runtime library",
                        ))?;
                    if let Some(d) = declared.filter(|d| !d.sha1.is_empty())
                        && d.sha1 != artifact.sha1
                    {
                        return Err(Error::Integrity {
                            path: path.clone().into(),
                            reason: "generated runtime library differs from declared hash",
                        });
                    }
                    lib.downloads.artifact = Some(LibraryArtifact {
                        path: path.clone(),
                        artifact,
                    });
                    on_classpath.insert(path);
                }
            }
        }
        let files = generated
            .into_iter()
            .chain(local)
            .filter(|(path, _)| !on_classpath.contains(path))
            .map(|(path, artifact)| LibraryArtifact { path, artifact })
            .collect();
        let minimum_java = self
            .base
            .java_version
            .as_ref()
            .map(|j| j.major_version)
            .ok_or(Error::Unsupported(
                "Minecraft metadata lacks a Java requirement; not guessed",
            ))?;
        Ok(ResolvedLoader {
            kind: self.kind,
            version: self.selected.version.clone(),
            stable: self.selected.stable,
            minecraft: self.base.id.clone(),
            minimum_java,
            minimum_java_source: JavaSource::MinecraftMetadata,
            overlay,
            files,
        })
    }

    async fn extract(&self, entry: &str, target: &Path) -> Result<()> {
        let source = self.opened.installer_path.clone();
        let entry = entry.to_owned();
        let target = target.to_owned();
        let token = self.cancel.clone();
        tokio::task::spawn_blocking(move || {
            let mut zip = zip::ZipArchive::new(storage::open_regular(&source, false)?)
                .map_err(|_| Error::Unsupported("invalid installer ZIP"))?;
            archives::extract_entry(
                &mut zip,
                &entry,
                &target,
                archives::INSTALLER_LIMITS.max_entry_bytes,
                &token,
            )
        })
        .await
        .map_err(|_| Error::Unsupported("installer extraction task failed"))?
    }

    /// Launcher-performed `DOWNLOAD_MOJMAPS` from Mojang's verified descriptor.
    async fn mojmaps(&self, args: &[String], libraries_dir: &Path) -> Result<()> {
        let value = |flag: &str| {
            args.windows(2)
                .find(|w| w[0] == flag)
                .map(|w| w[1].as_str())
        };
        if value("--side") != Some("client") || value("--version") != Some(self.base.id.as_str()) {
            return Err(Error::Unsupported("unexpected DOWNLOAD_MOJMAPS request"));
        }
        let output =
            value("--output").ok_or(Error::Unsupported("DOWNLOAD_MOJMAPS output missing"))?;
        let relative = output
            .strip_prefix(&format!("{SANDBOX_LIBRARIES}/"))
            .ok_or(Error::Unsupported(
                "DOWNLOAD_MOJMAPS output outside library directory",
            ))?;
        let mappings = self
            .base
            .downloads
            .get("client_mappings")
            .ok_or(Error::Unsupported(
                "Minecraft version publishes no client mappings",
            ))?;
        let source = self.obtain(mappings).await?;
        let target = libraries_dir.join(minecraft::safe_relative_path(relative)?);
        files::materialize(&source, &target, mappings, self.cancel).await
    }

    async fn verify_outputs(
        &self,
        processor: &serde_json::Value,
        values: &BTreeMap<String, String>,
        libraries_dir: &Path,
    ) -> Result<()> {
        let Some(outputs) = processor["outputs"].as_object() else {
            return Ok(());
        };
        for (key, value) in outputs {
            let path = expand(key, values)?;
            let sha1 = expand(
                value
                    .as_str()
                    .ok_or(Error::Unsupported("processor output hash invalid"))?,
                values,
            )?;
            crate::downloads::validate_sha1(&sha1)?;
            let relative =
                path.strip_prefix(&format!("{SANDBOX_LIBRARIES}/"))
                    .ok_or(Error::Unsupported(
                        "processor output outside library directory",
                    ))?;
            let host = libraries_dir.join(minecraft::safe_relative_path(relative)?);
            // A processor could make a parent a symlink to host files; never
            // hash through one (O_NOFOLLOW only covers the last component).
            files::reject_symlink_components(libraries_dir, relative)?;
            let actual = files::fingerprint(&host, self.cancel)?;
            if actual.sha1 != sha1 {
                return Err(Error::Integrity {
                    path: host,
                    reason: "processor output hash differs from installer declaration; nothing was published. On zlib-ng systems (e.g. Fedora 40+) Java runtimes that use the system zlib produce different bytes: retry with --java pointing to a JDK with bundled zlib (see docs/KNOWN_ISSUES.md)",
                });
            }
        }
        Ok(())
    }

    /// Regular files the processors created. Links/special files are refused.
    async fn collect(
        &self,
        root: &Path,
        inputs: &BTreeMap<String, PathBuf>,
    ) -> Result<BTreeMap<String, Artifact>> {
        let mut found = Vec::new();
        walk(root, root, &mut found)?;
        if found.len() > 4096 {
            return Err(Error::Unsupported("processors generated too many files"));
        }
        let mut result = BTreeMap::new();
        let mut total = 0u64;
        for relative in found {
            if inputs.contains_key(&relative) {
                continue; // read-only input bind placeholder
            }
            let host = root.join(minecraft::safe_relative_path(&relative)?);
            let artifact = self
                .dm
                .import_local(&host, &self.origin("generated"), self.cancel)
                .await?;
            total += artifact.size;
            if total > 4 * 1024 * 1024 * 1024 {
                return Err(Error::Unsupported("processors generated too much data"));
            }
            result.insert(relative, artifact);
        }
        Ok(result)
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).map_err(|e| Error::io("read processor output", dir, e))? {
        let entry = entry.map_err(|e| Error::io("read processor output", dir, e))?;
        let kind = entry
            .file_type()
            .map_err(|e| Error::io("inspect processor output", entry.path(), e))?;
        let path = entry.path();
        if kind.is_dir() {
            walk(root, &path, out)?;
        } else if kind.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|_| Error::Unsupported("processor output escaped stage"))?
                .to_str()
                .ok_or(Error::Unsupported("processor output name is not Unicode"))?
                .to_owned();
            out.push(relative);
        } else {
            return Err(Error::Unsupported(
                "processor created a link or special file; installation refused",
            ));
        }
        if out.len() > 8192 {
            return Err(Error::Unsupported("processors generated too many files"));
        }
    }
    Ok(())
}

/// Replace `[coordinate]` (whole argument) and `{KEY}` tokens. Unknown keys refuse.
pub(crate) fn expand(arg: &str, values: &BTreeMap<String, String>) -> Result<String> {
    if let Some(coord) = arg.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        return Ok(format!("{SANDBOX_LIBRARIES}/{}", maven_path(coord)?));
    }
    let mut out = String::new();
    let mut rest = arg;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let (key, after) = rest[start + 1..]
            .split_once('}')
            .ok_or(Error::Unsupported("unterminated processor token"))?;
        out.push_str(values.get(key).ok_or(Error::Unsupported(
            "unknown processor token; installation refused",
        ))?);
        rest = after;
    }
    out.push_str(rest);
    if out.len() > 32768 || out.contains('\0') {
        return Err(Error::Unsupported("processor argument exceeds limit"));
    }
    Ok(out)
}

/// Java program path inside the sandbox plus any bind it needs. System JDKs
/// under `/usr` are already visible read-only; others bind their home.
fn java_binding(java: &Path) -> Result<(PathBuf, Vec<Bind>)> {
    let canonical = java
        .canonicalize()
        .map_err(|e| Error::io("resolve Java executable", java, e))?;
    if canonical.starts_with("/usr/") {
        return Ok((canonical, Vec::new()));
    }
    let home = canonical
        .parent()
        .and_then(Path::parent)
        .filter(|_| canonical.parent().is_some_and(|b| b.ends_with("bin")))
        .ok_or(Error::Unsupported(
            "Java executable is not inside a bin directory",
        ))?;
    // The whole runtime home is bound read-only: require a real Java home
    // so a wrapper in ~/bin cannot expose the user's home directory.
    let home_dir = std::env::var_os("HOME").map(PathBuf::from);
    if home.components().count() < 3
        || home_dir
            .as_deref()
            .is_some_and(|h| home == h || h.starts_with(home))
        || !home.join("release").is_file()
        || !home.join("lib/modules").is_file()
    {
        return Err(Error::Invalid(format!(
            "{} is not a Java runtime home (needs release and lib/modules); refusing to expose it to installer processors",
            home.display()
        )));
    }
    Ok((
        Path::new(SANDBOX_JAVA).join("bin").join(
            canonical
                .file_name()
                .ok_or(Error::Unsupported("Java executable name missing"))?,
        ),
        vec![Bind {
            host: home.to_owned(),
            sandbox: SANDBOX_JAVA.into(),
            writable: false,
        }],
    ))
}

/// Remove stages left by interrupted runs; caller holds the stage lock.
fn recover_stages(stages: &Path) -> Result<()> {
    for entry in
        std::fs::read_dir(stages).map_err(|e| Error::io("read loader stages", stages, e))?
    {
        let entry = entry.map_err(|e| Error::io("read loader stage", stages, e))?;
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("stage-")
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && path.join(".prism-stage.json").is_file()
        {
            // Processors may leave unwritable directories or FIFOs. If the
            // stage still cannot be removed, quarantine it rather than block
            // every later installation.
            if let Err(e) = files::remove_stage_tree(&path) {
                let quarantine = stages.join(format!("quarantine-{}", name.to_string_lossy()));
                std::fs::rename(&path, &quarantine).map_err(|_| e)?;
                tracing::warn!(stage = %quarantine.display(), "unremovable loader stage quarantined");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
