//! Shared content management for mods, shader packs and resource packs.
//!
//! One engine serves every kind: provider lookup ([`ContentProvider`]),
//! deterministic version selection under a release-channel policy, required
//! dependency resolution, verified downloads through the shared cache, and a
//! journaled transaction for every multi-file change (install, update,
//! rollback, removal). The commit point is the removal of the journal; a
//! crash or error before it is rolled back on the next locked operation.
//!
//! Dependency pin policy (documented in FEATURES/KNOWN_ISSUES):
//! * An exact `version_id` declared by a dependency is honoured when the
//!   dependency is newly installed, even outside the channel policy. Such an
//!   item is flagged `channel_exception` with the reason; `strict` refuses it.
//! * If the dependency is already installed at a different version it is kept
//!   and the mismatch is reported (`strict` refuses). Installed content is
//!   never replaced or downgraded implicitly.
//! * Incompatible-dependency declarations in either direction abort the plan.
use crate::{
    Error, Result,
    downloads::{Artifact, Cancellation, DownloadManager},
    files,
    instances::InstanceStore,
    loaders::LoaderKind,
    modrinth::{self, ContentProvider, Version},
    storage,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
};

/// Bounds for one plan: selected projects plus dependencies, and queue steps.
pub const MAX_PLAN_ITEMS: usize = 256;
const MAX_RESOLUTION_STEPS: usize = 4096;
/// Provider requests in flight while prefetching a dependency layer.
const PREFETCH_CONCURRENCY: usize = 6;
const MAX_HISTORY: usize = 5;
pub const RECORD_SCHEMA: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentKind {
    Mod,
    Shader,
    ResourcePack,
}
impl ContentKind {
    pub fn dir(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::Shader => "shaderpacks",
            Self::ResourcePack => "resourcepacks",
        }
    }
    pub fn project_type(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::Shader => "shader",
            Self::ResourcePack => "resourcepack",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mod => ".jar",
            Self::Shader | Self::ResourcePack => ".zip",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::Shader => "shader pack",
            Self::ResourcePack => "resource pack",
        }
    }
    fn record_name(self) -> &'static str {
        match self {
            // dev.5 location, kept so existing records migrate in place.
            Self::Mod => ".prism-mods.json",
            Self::Shader | Self::ResourcePack => ".prism-content.json",
        }
    }
    /// Mods are disabled by renaming; packs are selected in game options.
    pub fn uses_disabled_suffix(self) -> bool {
        self == Self::Mod
    }
}

/// Installation policy: which `version_type`s automatic selection may
/// choose (see [`policy`] for the full rules). Serialized ids are unchanged
/// from earlier versions (`release`, `beta`, `alpha`), plus `prefer-release`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelPolicy {
    /// Strict Release.
    #[default]
    Release,
    /// Prefer Release: release builds; otherwise the least experimental
    /// compatible pre-release, proposed for explicit approval.
    #[serde(rename = "prefer-release", alias = "prefer")]
    PreferRelease,
    Beta,
    /// Allow All.
    #[serde(alias = "all")]
    Alpha,
}
impl ChannelPolicy {
    pub const ALL: [ChannelPolicy; 4] =
        [Self::PreferRelease, Self::Release, Self::Beta, Self::Alpha];
    /// Whether automatic selection may choose `version_type` without an
    /// exception.
    pub fn allows(self, version_type: &str) -> bool {
        match version_type {
            "release" => true,
            "beta" => matches!(self, Self::Beta | Self::Alpha),
            "alpha" => self == Self::Alpha,
            _ => false,
        }
    }
    /// What automatic selection picks, for messages ("release",
    /// "release or beta", "any channel").
    pub fn automatic(self) -> &'static str {
        match self {
            Self::Release | Self::PreferRelease => "release",
            Self::Beta => "release or beta",
            Self::Alpha => "release, beta or alpha",
        }
    }
    /// Prefer Release may propose pre-releases when no release fits.
    pub fn falls_back(self) -> bool {
        self == Self::PreferRelease
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::PreferRelease => "prefer-release",
            Self::Beta => "beta",
            Self::Alpha => "alpha",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Release => "Strict Release",
            Self::PreferRelease => "Prefer Release",
            Self::Beta => "Beta",
            Self::Alpha => "Allow All",
        }
    }
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "release" | "strict" | "strict-release" => Ok(Self::Release),
            "prefer-release" | "prefer" => Ok(Self::PreferRelease),
            "beta" => Ok(Self::Beta),
            "alpha" | "all" | "allow-all" => Ok(Self::Alpha),
            _ => Err(Error::Invalid(
                "policy must be release (strict), prefer-release, beta or alpha (all)".into(),
            )),
        }
    }
    /// The policy in effect: explicit > instance record > launcher default
    /// > [`DEFAULT_POLICY`].
    pub fn effective(explicit: Option<Self>, record: Option<Self>, launcher: Option<Self>) -> Self {
        explicit.or(record).or(launcher).unwrap_or(DEFAULT_POLICY)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// Explicit policy; `None` uses the instance record's, then `default`.
    pub channel: Option<ChannelPolicy>,
    /// Launcher-wide default (`content-policy.toml`); `None` means
    /// [`DEFAULT_POLICY`].
    pub default: Option<ChannelPolicy>,
    /// Refuse channel exceptions and pin mismatches instead of reporting them.
    pub strict: bool,
    /// One-time, plan-scoped pre-release exceptions.
    pub allow: Vec<Allowance>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileRef {
    pub filename: String,
    pub url: String,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DependencyRef {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
    pub kind: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryEntry {
    pub version_id: String,
    pub version_number: String,
    #[serde(default)]
    pub version_type: String,
    pub file: FileRef,
    #[serde(default)]
    pub dependencies: Vec<DependencyRef>,
}

/// One managed file. Field names are a superset of the dev.5 `InstalledMod`
/// record so schema-1 records deserialize unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledContent {
    pub provider: String,
    pub project_id: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    pub version_id: String,
    pub version_number: String,
    #[serde(default)]
    pub version_type: String,
    #[serde(default)]
    pub date_published: String,
    pub filename: String,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
    #[serde(default)]
    pub url: String,
    pub enabled: bool,
    /// Installed automatically to satisfy another project's requirement.
    #[serde(default)]
    pub dependency: bool,
    /// Excluded from automatic updates (set by explicit version selection
    /// and by rollback).
    #[serde(default)]
    pub pinned: bool,
    /// False for dev.5 records, whose dependency declarations were not kept.
    #[serde(default)]
    pub dependencies_known: bool,
    #[serde(default)]
    pub dependencies: Vec<DependencyRef>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
}
impl InstalledContent {
    pub fn matches(&self, key: &str) -> bool {
        self.project_id == key
            || (!self.slug.is_empty() && self.slug == key)
            || self.filename == key
    }
    pub fn display(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.slug.is_empty() {
            &self.slug
        } else {
            &self.project_id
        }
    }
    /// The on-disk name, honouring the disabled suffix for mods.
    pub fn disk_name(&self, kind: ContentKind) -> String {
        if kind.uses_disabled_suffix() && !self.enabled {
            format!("{}.disabled", self.filename)
        } else {
            self.filename.clone()
        }
    }
    fn file(&self) -> FileRef {
        FileRef {
            filename: self.filename.clone(),
            url: self.url.clone(),
            sha1: self.sha1.clone(),
            sha512: self.sha512.clone(),
            size: self.size,
        }
    }
    fn requires(&self, project: &str) -> bool {
        self.dependencies
            .iter()
            .any(|d| d.kind == "required" && d.project_id.as_deref() == Some(project))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentRecord {
    pub schema: u32,
    #[serde(default)]
    pub channel: Option<ChannelPolicy>,
    /// Persistent per-project pre-release rules (project id -> rule),
    /// created only on explicit request.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, Rule>,
    #[serde(alias = "mods")]
    pub entries: Vec<InstalledContent>,
}
impl Default for ContentRecord {
    fn default() -> Self {
        Self {
            schema: RECORD_SCHEMA,
            channel: None,
            rules: BTreeMap::new(),
            entries: Vec::new(),
        }
    }
}
impl ContentRecord {
    pub fn find(&self, key: &str) -> Result<&InstalledContent> {
        self.entries
            .iter()
            .find(|m| m.matches(key))
            .ok_or_else(|| Error::Invalid(format!("'{key}' is not managed in this instance")))
    }
    /// Managed entries that declare a required dependency on `project`.
    pub fn dependents(&self, project: &str) -> Vec<&InstalledContent> {
        self.entries
            .iter()
            .filter(|e| e.project_id != project && e.requires(project))
            .collect()
    }
}

pub fn content_dir(store: &InstanceStore, id: &str, kind: ContentKind) -> PathBuf {
    store.root().join(id).join("minecraft").join(kind.dir())
}
fn record_path(store: &InstanceStore, id: &str, kind: ContentKind) -> PathBuf {
    content_dir(store, id, kind).join(kind.record_name())
}

/// Read a record; schema 1 (dev.5 mods) is accepted and upgraded on the next write.
pub fn read_record(store: &InstanceStore, id: &str, kind: ContentKind) -> Result<ContentRecord> {
    store.get(id)?;
    match files::read_json::<ContentRecord>(&record_path(store, id, kind)) {
        Ok(r) if r.schema == 1 || r.schema == RECORD_SCHEMA => {
            // Records may come from imports or hand edits: every name is
            // used to build paths, so validate before trusting any entry.
            for e in &r.entries {
                if modrinth::safe_filename(&e.filename, kind.extension()).is_err()
                    || modrinth::identifier(&e.project_id).is_err()
                {
                    return Err(Error::Document {
                        path: record_path(store, id, kind),
                        reason: "content record contains an unsafe file name or identifier; nothing changed",
                    });
                }
            }
            Ok(r)
        }
        Ok(_) => Err(Error::Unsupported(
            "content record was written by a newer TUI MC Launcher; nothing changed",
        )),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Ok(ContentRecord::default())
        }
        Err(e) => Err(e),
    }
}
pub(crate) fn write_record(
    store: &InstanceStore,
    id: &str,
    kind: ContentKind,
    r: &ContentRecord,
) -> Result<()> {
    let mut r = r.clone();
    r.schema = RECORD_SCHEMA;
    files::json(&record_path(store, id, kind), &r)
}

/// Compatibility context, derived only from local launcher records.
#[derive(Debug, Clone, Serialize)]
pub struct Target {
    pub minecraft: String,
    pub loader: Option<LoaderKind>,
    /// Provider loader facets accepted for this kind, most specific first.
    pub loaders: Vec<String>,
}

/// Loader facets a mod may declare to run on `kind`. Quilt officially loads
/// Fabric mods; every other loader accepts only its own builds.
pub fn mod_loader_facets(kind: LoaderKind) -> Vec<String> {
    match kind {
        LoaderKind::Quilt => vec!["quilt".into(), "fabric".into()],
        other => vec![other.id().into()],
    }
}

pub fn target(store: &InstanceStore, id: &str, kind: ContentKind) -> Result<Target> {
    let instance = store.get(id)?;
    let loader = crate::installation::loader(&store.root().join(id))?.map(|l| l.kind);
    let loaders = match kind {
        ContentKind::Mod => mod_loader_facets(loader.ok_or_else(|| {
            Error::Invalid(format!(
                "instance '{id}' has no mod loader installed; mods are never installed into Vanilla"
            ))
        })?),
        ContentKind::Shader => crate::shaders::provider_loaders(store, id)?,
        ContentKind::ResourcePack => vec!["minecraft".into()],
    };
    Ok(Target {
        minecraft: instance.minecraft_version,
        loader,
        loaders,
    })
}

/// RFC 3339 timestamps compared numerically (fractional digits differ in
/// length across Modrinth records, so plain string order is wrong).
pub fn compare_dates(a: &str, b: &str) -> Ordering {
    fn key(s: &str) -> (&str, u64) {
        let (main, rest) = s.split_at(s.len().min(19));
        let fraction = rest
            .strip_prefix('.')
            .map(|f| {
                let digits: String = f.chars().take_while(char::is_ascii_digit).take(9).collect();
                format!("{digits:0<9}").parse().unwrap_or(0)
            })
            .unwrap_or(0);
        (main, fraction)
    }
    key(a).cmp(&key(b))
}
/// Newest first; ties broken by id so the order is total and deterministic.
pub fn sort_newest_first(versions: &mut [Version]) {
    versions.sort_by(|a, b| {
        compare_dates(&b.date_published, &a.date_published).then_with(|| a.id.cmp(&b.id))
    });
}
pub fn select(versions: &[Version], channel: ChannelPolicy) -> Option<&Version> {
    let mut order: Vec<&Version> = versions.iter().collect();
    order.sort_by(|a, b| {
        compare_dates(&b.date_published, &a.date_published).then_with(|| a.id.cmp(&b.id))
    });
    order.into_iter().find(|v| channel.allows(&v.version_type))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Update,
    Rollback,
}
#[derive(Debug, Clone, Serialize)]
pub struct Previous {
    pub version_id: String,
    pub version_number: String,
    pub filename: String,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct PlanItem {
    pub action: Action,
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub version_id: String,
    pub version_number: String,
    pub version_type: String,
    pub date_published: String,
    pub file: FileRef,
    pub dependencies: Vec<DependencyRef>,
    pub dependency: bool,
    pub required_by: Vec<String>,
    pub reason: String,
    pub channel_exception: bool,
    pub pin: bool,
    pub previous: Option<Previous>,
    /// Whether this version is allowed by the policy, by the user, by an
    /// exception, or still needs approval.
    #[serde(default)]
    pub approval: Approval,
}
#[derive(Debug, Clone, Serialize)]
pub struct OptionalDependency {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub wanted_by: String,
    pub installed: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub kind: ContentKind,
    pub instance: String,
    pub target: Target,
    pub channel: ChannelPolicy,
    pub items: Vec<PlanItem>,
    pub optional: Vec<OptionalDependency>,
    /// Human-readable warnings: pin mismatches, external files, embedded deps.
    pub notes: Vec<String>,
    pub up_to_date: Vec<String>,
    pub skipped_pinned: Vec<String>,
    /// Requested projects that are already installed (batch installs skip
    /// them instead of failing).
    #[serde(default)]
    pub already_installed: Vec<String>,
    /// Files and bytes to download for the planned items (cache hits included).
    #[serde(default)]
    pub download_files: usize,
    #[serde(default)]
    pub download_bytes: u64,
    /// Approval of this exact plan's pre-release exceptions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<Approved>,
    /// Requests answered from the per-plan cache instead of the provider.
    #[serde(default)]
    pub cache_hits: usize,
}

#[derive(Debug, Clone)]
enum Role {
    Requested,
    Dependency { parent: String },
    Update,
}
#[derive(Debug, Clone)]
struct Request {
    project: String,
    /// User-supplied version id or number.
    user_version: Option<String>,
    /// Exact version id pinned by a dependency declaration.
    pinned_version: Option<String>,
    role: Role,
    /// `project` is already a canonical provider id (no lookup needed).
    known_id: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoveReport {
    pub removed: Vec<InstalledContent>,
    pub kept_dependencies: Vec<String>,
    pub unknown_dependents: Vec<String>,
}

pub struct ContentManager<'a, P: ContentProvider> {
    pub provider: &'a P,
    pub downloads: &'a DownloadManager,
    pub store: &'a InstanceStore,
    pub kind: ContentKind,
}

fn file_ref(v: &Version, extension: &str) -> Result<FileRef> {
    let f = v
        .primary_file()
        .ok_or(Error::Unsupported("version has no files"))?;
    modrinth::safe_filename(&f.filename, extension)?;
    Ok(FileRef {
        filename: f.filename.clone(),
        url: f.url.clone(),
        sha1: f.hashes.sha1.to_ascii_lowercase(),
        sha512: f.hashes.sha512.to_ascii_lowercase(),
        size: f.size,
    })
}
fn dependency_refs(v: &Version) -> Vec<DependencyRef> {
    v.dependencies
        .iter()
        .map(|d| DependencyRef {
            project_id: d.project_id.clone(),
            version_id: d.version_id.clone(),
            kind: d.dependency_type.clone(),
        })
        .collect()
}
/// Re-resolutions allowed when exact dependency builds must be seeded.
const MAX_SEED_PASSES: usize = 8;

/// Provider answers reused within one plan (and across its seeded passes).
#[derive(Default)]
struct Cache {
    versions: BTreeMap<String, Result<Vec<Version>>>,
    by_id: BTreeMap<String, Version>,
    hits: usize,
}

enum Pass {
    Done(Box<Plan>),
    /// Resolve again with `project` fixed at exact `version` (required by `by`).
    Seed {
        project: String,
        version: String,
        by: String,
        note: String,
    },
}

/// The dependent that brought a request in, if any.
fn dependent(role: &Role) -> Option<String> {
    match role {
        Role::Dependency { parent } => Some(parent.clone()),
        Role::Requested | Role::Update => None,
    }
}

fn channel_restricted(
    who: &str,
    project_id: &str,
    role: &Role,
    candidates: &[Version],
    target: &Target,
    channel: ChannelPolicy,
) -> Diagnostic {
    let mut kinds: Vec<String> = candidates.iter().map(|c| c.version_type.clone()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let mut d = Diagnostic::new(
        ConflictKind::ChannelRestricted,
        who,
        format!(
            "{who}{} has only {} builds for Minecraft {}; the {} policy excludes them",
            wanted_by(role),
            kinds.join("/"),
            target.minecraft,
            channel.label()
        ),
    )
    .id(project_id)
    .required_by(dependent(role));
    d.available_channels = kinds;
    d
}

/// What a resolution already knows: versions fetched by a bulk update
/// check, and display names for error messages.
#[derive(Clone, Copy)]
struct Known<'a> {
    prefetched: &'a BTreeMap<String, Version>,
    names: &'a BTreeMap<String, String>,
}
static NO_VERSIONS: BTreeMap<String, Version> = BTreeMap::new();
static NO_NAMES: BTreeMap<String, String> = BTreeMap::new();
impl Default for Known<'_> {
    fn default() -> Self {
        Self {
            prefetched: &NO_VERSIONS,
            names: &NO_NAMES,
        }
    }
}

fn describe(v: &Version) -> String {
    format!("{} {} ({})", v.name, v.version_number, v.version_type)
}
/// `describe`, led by the project's name when it is known (a version's own
/// name is often only "1.2.3 for Fabric 26.3").
fn described(v: &Version, names: &BTreeMap<String, String>) -> String {
    match names.get(&v.project_id) {
        Some(n) => format!("{n} {} ({})", v.version_number, v.version_type),
        None => describe(v),
    }
}

impl<P: ContentProvider> ContentManager<'_, P> {
    pub fn dir(&self, id: &str) -> PathBuf {
        content_dir(self.store, id, self.kind)
    }
    pub fn list(&self, id: &str) -> Result<ContentRecord> {
        read_record(self.store, id, self.kind)
    }
    pub fn target(&self, id: &str) -> Result<Target> {
        target(self.store, id, self.kind)
    }

    /// Plan installing `project` (id or slug) and its required dependencies.
    /// An explicit `version` (id or number) is honoured exactly and pins it.
    pub async fn plan_install(
        &self,
        id: &str,
        project: &str,
        version: Option<&str>,
        policy: Policy,
        cancel: &Cancellation,
    ) -> Result<Plan> {
        let record = self.list(id)?;
        if let Ok(existing) = record.find(project)
            && version.is_none_or(|v| v == existing.version_id || v == existing.version_number)
        {
            return Err(Error::Invalid(format!(
                "{} is already installed ({}); use update, or --version to select another version",
                existing.display(),
                existing.version_number
            )));
        }
        let requests = vec![Request {
            project: project.into(),
            user_version: version.map(str::to_owned),
            pinned_version: None,
            role: Requested,
            known_id: false,
        }];
        use Role::Requested;
        self.resolve(id, &record, requests, policy, Known::default(), cancel)
            .await
    }

    /// Plan updates for `keys` (all managed entries when empty). Pinned
    /// entries are skipped unless named; `version` applies to a single key.
    pub async fn plan_update(
        &self,
        id: &str,
        keys: &[String],
        version: Option<&str>,
        policy: Policy,
        cancel: &Cancellation,
    ) -> Result<Plan> {
        let record = self.list(id)?;
        if version.is_some() && keys.len() != 1 {
            return Err(Error::Invalid(
                "--version requires exactly one project".into(),
            ));
        }
        let mut requests = Vec::new();
        let mut skipped = Vec::new();
        let mut unsupported = Vec::new();
        if keys.is_empty() {
            for e in &record.entries {
                if e.provider != "modrinth" {
                    unsupported.push(format!("{} (provider {})", e.display(), e.provider));
                } else if e.pinned {
                    skipped.push(e.display().to_owned());
                } else {
                    requests.push(e.project_id.clone());
                }
            }
        } else {
            for key in keys {
                let e = record.find(key)?;
                if e.provider != "modrinth" {
                    return Err(Error::Invalid(format!(
                        "{} came from provider '{}' and cannot be updated from Modrinth",
                        e.display(),
                        e.provider
                    )));
                }
                requests.push(e.project_id.clone());
            }
        }
        let requests: Vec<Request> = requests
            .into_iter()
            .map(|project| Request {
                project,
                user_version: version.map(str::to_owned),
                pinned_version: None,
                role: Role::Update,
                known_id: false,
            })
            .collect();
        // One batched request (`POST /v2/version_files/update`) finds the
        // newest channel-allowed build per installed file; projects missing
        // from the answer fall back to per-project lookups.
        let channel = ChannelPolicy::effective(policy.channel, record.channel, policy.default);
        let mut prefetched = BTreeMap::new();
        if version.is_none() && requests.len() > 1 {
            let target = self.target(id)?;
            let types: Vec<String> = ["release", "beta", "alpha"]
                .into_iter()
                .filter(|t| channel.allows(t))
                .map(String::from)
                .collect();
            let wanted: Vec<&Request> = requests.iter().collect();
            let hashes: Vec<String> = wanted
                .iter()
                .filter_map(|r| record.entries.iter().find(|e| e.project_id == r.project))
                .map(|e| e.sha1.clone())
                .filter(|h| crate::downloads::validate_sha1(h).is_ok())
                .collect();
            match self
                .provider
                .latest_versions(&hashes, &target.loaders, &target.minecraft, &types, cancel)
                .await
            {
                Ok(found) => {
                    for v in found.into_values() {
                        if modrinth::compatible(&v, Some(&target.minecraft), &target.loaders) {
                            prefetched.insert(v.project_id.clone(), v);
                        }
                    }
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => {
                    tracing::warn!(error = %e, "batched update check failed; checking per project")
                }
            }
        }
        // Entries from modpacks, Prism imports or dev.5 lack a publication
        // date, which the no-downgrade rule needs: fetch them (batched).
        let mut record = record;
        let undated: Vec<String> = record
            .entries
            .iter()
            .filter(|e| e.date_published.is_empty() && e.provider == self.provider.id())
            .filter(|e| requests.iter().any(|r| r.project == e.project_id))
            .map(|e| e.version_id.clone())
            .collect();
        if !undated.is_empty() {
            match self.provider.versions_by_id(&undated, cancel).await {
                Ok(found) => {
                    for v in found {
                        if let Some(e) = record.entries.iter_mut().find(|e| e.version_id == v.id) {
                            e.date_published = v.date_published;
                        }
                    }
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => tracing::warn!(error = %e, "installed version dates unavailable"),
            }
        }
        let mut plan = self
            .resolve(
                id,
                &record,
                requests,
                policy,
                Known {
                    prefetched: &prefetched,
                    names: &BTreeMap::new(),
                },
                cancel,
            )
            .await?;
        plan.skipped_pinned = skipped;
        plan.notes.extend(
            unsupported
                .into_iter()
                .map(|u| format!("{u} is not updatable from Modrinth")),
        );
        Ok(plan)
    }

    /// Plan restoring the previous version recorded for `key` (no network
    /// needed when the old file is still in the verified cache). The result
    /// is pinned so automatic updates do not immediately undo it.
    pub fn plan_rollback(&self, id: &str, key: &str) -> Result<Plan> {
        let record = self.list(id)?;
        let entry = record.find(key)?;
        let previous = entry.history.last().ok_or_else(|| {
            Error::Invalid(format!(
                "no earlier version of {} is recorded; nothing changed",
                entry.display()
            ))
        })?;
        let target = self.target(id)?;
        Ok(Plan {
            kind: self.kind,
            instance: id.into(),
            channel: ChannelPolicy::effective(None, record.channel, None),
            target,
            items: vec![PlanItem {
                action: Action::Rollback,
                project_id: entry.project_id.clone(),
                slug: entry.slug.clone(),
                title: entry.title.clone(),
                version_id: previous.version_id.clone(),
                version_number: previous.version_number.clone(),
                version_type: previous.version_type.clone(),
                date_published: String::new(),
                file: previous.file.clone(),
                dependencies: previous.dependencies.clone(),
                dependency: entry.dependency,
                required_by: Vec::new(),
                reason: format!(
                    "restore previously installed {} (pinned afterwards)",
                    previous.version_number
                ),
                approval: Approval::UserChosen,
                channel_exception: false,
                pin: true,
                previous: Some(Previous {
                    version_id: entry.version_id.clone(),
                    version_number: entry.version_number.clone(),
                    filename: entry.filename.clone(),
                    enabled: entry.enabled,
                }),
            }],
            optional: Vec::new(),
            notes: Vec::new(),
            up_to_date: Vec::new(),
            skipped_pinned: Vec::new(),
            already_installed: Vec::new(),
            download_files: 0,
            download_bytes: 0,
            approved: None,
            cache_hits: 0,
        })
    }

    /// Resolve `requests` into a plan, or report every blocking problem.
    /// When a later dependent requires an exact build of a project already
    /// planned at its newest build, resolution restarts with that build
    /// seeded (a bounded number of times), so every check and the seeded
    /// build's own dependencies apply; nothing is patched in place.
    async fn resolve(
        &self,
        id: &str,
        record: &ContentRecord,
        requests: Vec<Request>,
        policy: Policy,
        known: Known<'_>,
        cancel: &Cancellation,
    ) -> Result<Plan> {
        // Exceptions may name projects by slug; dependencies are known by id,
        // so slugs are resolved to ids first (one bulk request, only when
        // exceptions were given).
        let mut policy = policy;
        let slugs: Vec<String> = policy
            .allow
            .iter()
            .map(|a| a.project.clone())
            .filter(|p| modrinth::identifier(p).is_ok())
            .collect();
        if !slugs.is_empty() {
            match self.provider.projects(&slugs, cancel).await {
                Ok(found) => {
                    for a in &mut policy.allow {
                        if let Some(p) = found
                            .iter()
                            .find(|p| p.slug.eq_ignore_ascii_case(&a.project) || p.id == a.project)
                        {
                            a.project = p.id.clone();
                        }
                    }
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => {
                    tracing::debug!(error = %e, "exception projects not resolved; matching by name")
                }
            }
        }
        let mut cache = Cache::default();
        let mut seeds: BTreeMap<String, (String, String)> = BTreeMap::new();
        let mut notes = Vec::new();
        for _ in 0..=MAX_SEED_PASSES {
            match self
                .resolve_pass(
                    id,
                    record,
                    requests.clone(),
                    &policy,
                    known,
                    &seeds,
                    &mut cache,
                    cancel,
                )
                .await?
            {
                Pass::Done(mut plan) => {
                    plan.cache_hits += cache.hits;
                    plan.notes.splice(0..0, notes);
                    return Ok(*plan);
                }
                Pass::Seed {
                    project,
                    version,
                    by,
                    note,
                } => {
                    notes.push(note);
                    seeds.insert(project, (version, by));
                }
            }
        }
        let target = self.target(id)?;
        Err(Error::Conflicts(Box::new(
            ConflictReport {
                instance: id.into(),
                kind: self.kind,
                policy: ChannelPolicy::effective(policy.channel, record.channel, policy.default),
                minecraft: target.minecraft,
                loaders: target.loaders,
                diagnostics: vec![Diagnostic::new(
                    ConflictKind::LimitExceeded,
                    "the selection",
                    format!("exact dependency requirements kept changing after {MAX_SEED_PASSES} re-resolutions"),
                )],
                complete: false,
                unexplored: Vec::new(),
            }
            .finish(),
        )))
    }

    /// Fetch, before they are needed, the compatible versions of queued
    /// projects (bounded concurrency) and queued exact versions (one bulk
    /// request). Failures are cached and reported when the project is
    /// reached, so ordering and diagnostics stay deterministic.
    #[allow(clippy::too_many_arguments)]
    async fn prefetch(
        &self,
        queue: &VecDeque<Request>,
        current: &Request,
        record: &ContentRecord,
        decided: &BTreeMap<String, String>,
        target: &Target,
        versions: &mut BTreeMap<String, Result<Vec<Version>>>,
        by_id: &mut BTreeMap<String, Version>,
        cancel: &Cancellation,
    ) -> Result<()> {
        let needs_versions = |r: &Request| {
            r.pinned_version.is_none()
                && !r.project.is_empty()
                && (r.known_id || matches!(r.role, Role::Dependency { .. }))
                && !decided.contains_key(&r.project)
                && record.find(&r.project).is_err()
                && !versions.contains_key(&r.project)
                && modrinth::identifier(&r.project).is_ok()
        };
        if !needs_versions(current) && current.pinned_version.is_none() {
            return Ok(());
        }
        let mut wanted: Vec<String> = std::iter::once(current)
            .chain(queue.iter())
            .filter(|r| needs_versions(r))
            .map(|r| r.project.clone())
            .collect();
        wanted.sort();
        wanted.dedup();
        wanted.truncate(PREFETCH_CONCURRENCY * 4);
        if !wanted.is_empty() {
            let futures = wanted.iter().map(|p| {
                self.provider
                    .versions(p, Some(&target.minecraft), &target.loaders, cancel)
            });
            let results = policy::join_bounded(futures.collect(), PREFETCH_CONCURRENCY).await;
            for (p, r) in wanted.into_iter().zip(results) {
                if matches!(r, Err(Error::Cancelled)) {
                    return Err(Error::Cancelled);
                }
                versions.insert(p, r);
            }
        }
        let mut exact: Vec<String> = std::iter::once(current)
            .chain(queue.iter())
            .filter_map(|r| r.pinned_version.clone())
            .filter(|v| !by_id.contains_key(v))
            .collect();
        exact.sort();
        exact.dedup();
        if exact.len() > 1 {
            match self.provider.versions_by_id(&exact, cancel).await {
                Ok(found) => {
                    for v in found {
                        by_id.insert(v.id.clone(), v);
                    }
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                // Missing ones are fetched (and reported) one by one.
                Err(e) => tracing::debug!(error = %e, "bulk version lookup failed"),
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_pass(
        &self,
        id: &str,
        record: &ContentRecord,
        requests: Vec<Request>,
        policy: &Policy,
        known: Known<'_>,
        seeds: &BTreeMap<String, (String, String)>,
        cache: &mut Cache,
        cancel: &Cancellation,
    ) -> Result<Pass> {
        let Known { prefetched, names } = known;
        // Names learnt while resolving (projects looked up by slug).
        let mut learnt: BTreeMap<String, String> = names.clone();
        let names = &mut learnt;
        let target = self.target(id)?;
        let channel = ChannelPolicy::effective(policy.channel, record.channel, policy.default);
        let mut plan = Plan {
            kind: self.kind,
            instance: id.into(),
            target: target.clone(),
            channel,
            items: Vec::new(),
            optional: Vec::new(),
            notes: Vec::new(),
            up_to_date: Vec::new(),
            skipped_pinned: Vec::new(),
            already_installed: Vec::new(),
            download_files: 0,
            download_bytes: 0,
            approved: None,
            cache_hits: 0,
        };
        let mut queue: VecDeque<Request> = requests.into();
        // Every independently discoverable blocking problem (typed).
        let mut diags: Vec<Diagnostic> = Vec::new();
        // Per-plan caches (kept across seeded passes).
        let Cache {
            versions,
            by_id,
            hits,
        } = cache;
        // project id -> chosen version id (or the installed one when kept).
        let mut decided: BTreeMap<String, String> = BTreeMap::new();
        let mut optional: BTreeMap<String, String> = BTreeMap::new();
        // project id -> (exact version id, dependent that requires it).
        let mut pins: BTreeMap<String, (String, String)> = BTreeMap::new();
        let mut steps = 0;
        // Provider lookups: cancellation propagates; a 404 is a finding about
        // this project; any other failure stops resolution (reported as
        // incomplete).
        macro_rules! fetch {
            ($l:lifetime, $fut:expr, $who:expr, $role:expr) => {
                match $fut {
                    Ok(x) => x,
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e) => {
                        let d = diagnostics::from_provider(&e, &$who, dependent($role));
                        let stop = d.kind.stops_resolution();
                        diags.push(d);
                        if stop {
                            break $l;
                        }
                        continue $l;
                    }
                }
            };
        }
        'requests: while let Some(request) = queue.pop_front() {
            cancel.check()?;
            steps += 1;
            if steps > MAX_RESOLUTION_STEPS || plan.items.len() > MAX_PLAN_ITEMS {
                diags.push(Diagnostic::new(
                    ConflictKind::LimitExceeded,
                    "the selection",
                    format!(
                        "the dependency graph exceeds {MAX_PLAN_ITEMS} items or {MAX_RESOLUTION_STEPS} resolution steps"
                    ),
                ));
                break;
            }
            // Prefetch the next layer: compatible versions of every queued
            // project that will need them (bounded concurrency, one request
            // per project), and every queued exact version in one request.
            self.prefetch(
                &queue, &request, record, &decided, &target, versions, by_id, cancel,
            )
            .await?;
            // Canonical project id.
            let pinned = match &request.pinned_version {
                Some(v) => match by_id.get(v) {
                    Some(found) => {
                        *hits += 1;
                        Some(found.clone())
                    }
                    None => {
                        let who = if request.project.is_empty() {
                            format!("version {v}")
                        } else {
                            names
                                .get(&request.project)
                                .cloned()
                                .unwrap_or_else(|| request.project.clone())
                        };
                        let found = fetch!('requests, self.provider.version(v, cancel).await, who, &request.role);
                        by_id.insert(v.clone(), found.clone());
                        Some(found)
                    }
                },
                None => None,
            };
            let project_id = match (&pinned, record.find(&request.project)) {
                (Some(v), _) => v.project_id.clone(),
                (None, Ok(e)) => e.project_id.clone(),
                (None, Err(_))
                    if request.known_id || matches!(request.role, Role::Dependency { .. }) =>
                {
                    request.project.clone()
                }
                (None, Err(_)) => {
                    let p = fetch!(
                        'requests,
                        self.provider.project(&request.project, cancel).await,
                        request.project.clone(),
                        &request.role
                    );
                    names.insert(p.id.clone(), format!("{} ({})", p.title, p.slug));
                    p.id
                }
            };
            // An unsafe identifier from the provider blocks only this project.
            if modrinth::identifier(&project_id).is_err() {
                diags.push(
                    Diagnostic::new(
                        ConflictKind::InvalidMetadata,
                        request.project.clone(),
                        "the provider returned an invalid project identifier",
                    )
                    .required_by(dependent(&request.role)),
                );
                continue 'requests;
            }
            // Display name; bare ids are named in one bulk request at the end.
            let who = names
                .get(&project_id)
                .cloned()
                .unwrap_or_else(|| project_id.clone());
            let installed = record.entries.iter().find(|e| e.project_id == project_id);
            if let Some(v) = &pinned {
                let parent = role_name(&request.role);
                match pins.get(&project_id) {
                    Some((other, by)) if other != &v.id => {
                        let other_number = by_id
                            .get(other)
                            .map_or(other.clone(), |o| o.version_number.clone());
                        diags.push(
                            Diagnostic::new(
                                ConflictKind::ConflictingPins,
                                who.clone(),
                                format!(
                                    "{by} requires {who} {other_number} exactly, but {parent} requires {} exactly",
                                    v.version_number
                                ),
                            )
                            .id(&project_id)
                            .version(v.version_number.clone())
                            .related(by.clone())
                            .related(parent.clone()),
                        );
                        continue;
                    }
                    _ => {
                        pins.insert(project_id.clone(), (v.id.clone(), parent));
                    }
                }
            }
            if let Some(chosen) = decided.get(&project_id).cloned() {
                // A queued update conflicts with a later exact pin that the
                // installed version satisfies: keep the installed version.
                // Resolve again with the installed build seeded (never by
                // removing the item in place: the update's own dependencies
                // would stay planned).
                if let Some(v) = &pinned
                    && v.id != chosen
                    && installed.is_some_and(|e| e.version_id == v.id)
                    && !seeds.contains_key(&project_id)
                    && let Some(item) = plan.items.iter().find(|i| {
                        i.project_id == project_id && i.action == Action::Update && !i.pin
                    })
                {
                    let note = format!(
                        "{} stays at {}: {} requires that exact version (update to {} skipped)",
                        v.name,
                        v.version_number,
                        role_name(&request.role),
                        item.version_number
                    );
                    return Ok(Pass::Seed {
                        project: project_id,
                        version: v.id.clone(),
                        by: role_name(&request.role),
                        note,
                    });
                }
                // The entry was planned at the newest build (not a version the
                // user chose) and a later dependent requires another exact
                // build, e.g. [iris, sodium] where Iris pins a Sodium build
                // that is not the newest: resolve again with that exact build
                // seeded, so its own dependencies and every check apply to it.
                if let Some(v) = &pinned
                    && v.id != chosen
                    && modrinth::compatible(v, Some(&target.minecraft), &target.loaders)
                    && !seeds.contains_key(&project_id)
                    && let Some(item) = plan.items.iter().find(|i| {
                        i.project_id == project_id
                            && !i.pin
                            && matches!(i.action, Action::Update | Action::Install)
                    })
                {
                    let note = format!(
                        "{} {} {} instead of {}: {} requires that exact version",
                        v.name,
                        if item.action == Action::Install {
                            "installs"
                        } else {
                            "updates to"
                        },
                        v.version_number,
                        item.version_number,
                        role_name(&request.role)
                    );
                    return Ok(Pass::Seed {
                        project: project_id,
                        version: v.id.clone(),
                        by: role_name(&request.role),
                        note,
                    });
                }
                if let Some(v) = &pinned
                    && v.id != chosen
                {
                    let user_pin = plan
                        .items
                        .iter()
                        .find(|i| i.project_id == project_id)
                        .filter(|i| i.pin);
                    let (kind, detail) = match user_pin {
                        Some(i) => (
                            ConflictKind::UserPinConflict,
                            format!(
                                "{} requires {who} {} exactly, but you chose {}",
                                role_name(&request.role),
                                v.version_number,
                                i.version_number
                            ),
                        ),
                        None => (
                            ConflictKind::ConflictingPins,
                            format!(
                                "{} requires {who} {} exactly, but another requirement already chose a different version",
                                role_name(&request.role),
                                v.version_number
                            ),
                        ),
                    };
                    diags.push(
                        Diagnostic::new(kind, who.clone(), detail)
                            .id(&project_id)
                            .version(v.version_number.clone())
                            .related(role_name(&request.role)),
                    );
                    continue;
                }
                if let Role::Dependency { parent } = &request.role
                    && let Some(item) = plan.items.iter_mut().find(|i| i.project_id == project_id)
                    && !item.required_by.contains(parent)
                {
                    item.required_by.push(parent.clone());
                }
                continue;
            }
            // An installed dependency is kept; report a pin it does not meet.
            if let (Role::Dependency { parent }, Some(e)) = (&request.role, installed) {
                if let Some(v) = &pinned
                    && v.id != e.version_id
                {
                    let note = format!(
                        "{parent} declares {} exactly; installed {} {} is kept (installed content is never replaced implicitly)",
                        describe(v),
                        e.display(),
                        e.version_number
                    );
                    if policy.strict {
                        diags.push(
                            Diagnostic::new(ConflictKind::StrictRefusal, e.display(), note)
                                .id(&project_id)
                                .version(v.version_number.clone())
                                .related(parent.clone()),
                        );
                        continue;
                    }
                    plan.notes.push(note);
                }
                decided.insert(project_id, e.version_id.clone());
                continue;
            }
            // A seeded exact build (see `Pass::Seed`) acts as a dependency pin
            // for a project the user did not choose a version of.
            let seeded = pinned.is_none()
                && request.user_version.is_none()
                && seeds.contains_key(&project_id);
            let pinned = match (&pinned, &request.user_version, seeds.get(&project_id)) {
                (None, None, Some((sv, by))) => {
                    pins.insert(project_id.clone(), (sv.clone(), by.clone()));
                    match by_id.get(sv) {
                        Some(v) => Some(v.clone()),
                        None => {
                            let v = fetch!('requests, self.provider.version(sv, cancel).await, who, &request.role);
                            by_id.insert(sv.clone(), v.clone());
                            Some(v)
                        }
                    }
                }
                (p, _, _) => p.clone(),
            };
            let allowance = policy
                .allow
                .iter()
                .find(|a| a.matches(&project_id, Some(&request.project)));
            let rule = record.rules.get(&project_id);
            let (chosen, fallback) = match (&pinned, &request.user_version) {
                (Some(v), _) => {
                    if !modrinth::compatible(v, Some(&target.minecraft), &target.loaders) {
                        diags.push(
                            Diagnostic::new(
                                ConflictKind::PinIncompatible,
                                who.clone(),
                                format!(
                                    "{} requires {who} {} exactly, which does not support Minecraft {} with {}",
                                    role_name(&request.role),
                                    v.version_number,
                                    target.minecraft,
                                    target.loaders.join("/")
                                ),
                            )
                            .id(&project_id)
                            .version(v.version_number.clone())
                            .required_by(dependent(&request.role)),
                        );
                        continue;
                    }
                    (v.clone(), false)
                }
                (None, Some(wanted)) => {
                    let candidates = match versions.remove(&project_id) {
                        Some(r) => {
                            *hits += 1;
                            fetch!('requests, r, who, &request.role)
                        }
                        None => fetch!(
                        'requests,
                                                    self.provider
                                                        .versions(&project_id, Some(&target.minecraft), &target.loaders, cancel)
                                                        .await,
                                                    who,
                                                    &request.role
                                                ),
                    };
                    match candidates
                        .into_iter()
                        .find(|c| &c.id == wanted || &c.version_number == wanted)
                    {
                        Some(v) => (v, false),
                        None => {
                            diags.push(
                                Diagnostic::new(
                                    ConflictKind::VersionUnavailable,
                                    who.clone(),
                                    format!(
                                        "the chosen version {wanted} of {who} is not available for Minecraft {} with {}",
                                        target.minecraft,
                                        target.loaders.join("/")
                                    ),
                                )
                                .id(&project_id)
                                .version(wanted.clone()),
                            );
                            continue;
                        }
                    }
                }
                (None, None) => {
                    let candidates = match (&request.role, prefetched.get(&project_id)) {
                        (Role::Update, Some(v)) => vec![v.clone()],
                        _ => match versions.remove(&project_id) {
                            Some(r) => {
                                *hits += 1;
                                fetch!('requests, r, who, &request.role)
                            }
                            None => fetch!(
                            'requests,
                                                            self.provider
                                                                .versions(&project_id, Some(&target.minecraft), &target.loaders, cancel)
                                                                .await,
                                                            who,
                                                            &request.role
                                                        ),
                        },
                    };
                    // Narrow exceptions first (exact version, then channel).
                    let excepted = allowance
                        .map(|a| (a.version.clone(), a.channel))
                        .or_else(|| rule.map(|r| (r.version.clone(), r.channel)));
                    let exact = excepted
                        .as_ref()
                        .and_then(|(v, _)| v.as_ref())
                        .and_then(|v| {
                            candidates
                                .iter()
                                .find(|c| &c.id == v || &c.version_number == v)
                                .cloned()
                        });
                    // An exception naming a version that is not among the
                    // compatible candidates is reported, never widened into
                    // "newest of any channel".
                    if let Some((Some(v), _)) = &excepted
                        && exact.is_none()
                    {
                        diags.push(
                            Diagnostic::new(
                                ConflictKind::VersionUnavailable,
                                who.clone(),
                                format!(
                                    "the exception names {who} {v}, which is not available for Minecraft {} with {}",
                                    target.minecraft,
                                    target.loaders.join("/")
                                ),
                            )
                            .id(&project_id)
                            .version(v.clone())
                            .required_by(dependent(&request.role)),
                        );
                        continue;
                    }
                    let ceiling = match &excepted {
                        Some((_, c)) if c > &channel => *c,
                        _ => channel,
                    };
                    let auto = exact.or_else(|| select(&candidates, ceiling).cloned());
                    match auto {
                        Some(v) => (v, false),
                        None if matches!(request.role, Role::Update) && installed.is_some() => {
                            // Updating never fails the whole plan because one
                            // entry has no build in the channel: it is kept.
                            let e = installed.ok_or(Error::Unsupported("installed entry"))?;
                            plan.notes.push(format!(
                                "{} kept at {}: no {} build supports Minecraft {} with {}",
                                e.display(),
                                e.version_number,
                                channel.automatic(),
                                target.minecraft,
                                target.loaders.join("/")
                            ));
                            plan.up_to_date.push(format!("{} (kept)", e.display()));
                            decided.insert(project_id, e.version_id.clone());
                            continue;
                        }
                        None if candidates.is_empty() => {
                            diags.push(
                                Diagnostic::new(
                                    ConflictKind::NoCompatibleVersion,
                                    who.clone(),
                                    format!(
                                        "no version of {who}{} supports Minecraft {} with {}",
                                        wanted_by(&request.role),
                                        target.minecraft,
                                        target.loaders.join("/")
                                    ),
                                )
                                .id(&project_id)
                                .required_by(dependent(&request.role)),
                            );
                            continue;
                        }
                        // Prefer Release: the least experimental compatible
                        // build, proposed as an exception needing approval.
                        None if channel.falls_back() => {
                            match select(&candidates, ChannelPolicy::Beta)
                                .or_else(|| select(&candidates, ChannelPolicy::Alpha))
                            {
                                Some(v) => (v.clone(), true),
                                None => {
                                    diags.push(channel_restricted(
                                        &who,
                                        &project_id,
                                        &request.role,
                                        &candidates,
                                        &target,
                                        channel,
                                    ));
                                    continue;
                                }
                            }
                        }
                        None => {
                            diags.push(channel_restricted(
                                &who,
                                &project_id,
                                &request.role,
                                &candidates,
                                &target,
                                channel,
                            ));
                            continue;
                        }
                    }
                }
            };
            if chosen.project_id != project_id {
                return Err(Error::Unsupported(
                    "provider returned a version of a different project",
                ));
            }
            let channel_exception = !channel.allows(&chosen.version_type);
            // Why this version may be installed. A pre-release nobody chose
            // or allowed needs approval of this exact plan.
            let approval = if !channel_exception {
                Approval::NotNeeded
            } else if request.user_version.is_some() {
                Approval::UserChosen
            } else if allowance.is_some_and(|a| {
                a.version
                    .as_ref()
                    .is_none_or(|v| v == &chosen.id || v == &chosen.version_number)
                    && a.channel.allows(&chosen.version_type)
            }) {
                Approval::Allowance
            } else if rule.is_some_and(|r| {
                r.version
                    .as_ref()
                    .is_none_or(|v| v == &chosen.id || v == &chosen.version_number)
                    && r.channel.allows(&chosen.version_type)
            }) {
                Approval::Rule
            } else {
                Approval::Required
            };
            let reason = match (&request.role, &pinned, &request.user_version) {
                (Role::Dependency { parent }, Some(_), _) => {
                    format!("exact version required by {parent}")
                }
                (_, Some(_), None) => "exact version required by another selected project".into(),
                (Role::Dependency { parent }, None, _) if fallback => format!(
                    "required by {parent}; no release build exists, so the least experimental compatible {} is proposed",
                    chosen.version_type
                ),
                (Role::Dependency { parent }, None, _) => {
                    format!("required by {parent}; newest {} build", channel.automatic())
                }
                (_, _, Some(_)) => "explicitly selected version (pinned)".into(),
                (_, None, None) if fallback => format!(
                    "no release build exists, so the least experimental compatible {} is proposed",
                    chosen.version_type
                ),
                (_, _, None) => format!("newest {} build", channel.automatic()),
            };
            let reason = match approval {
                Approval::Allowance => format!(
                    "{}; a {} allowed by a one-time exception",
                    reason.split("; newest").next().unwrap_or(&reason),
                    chosen.version_type
                ),
                Approval::Rule => format!(
                    "{}; a {} allowed by this instance's persistent rule",
                    reason.split("; newest").next().unwrap_or(&reason),
                    chosen.version_type
                ),
                _ => reason,
            };
            if channel_exception && policy.strict && approval == Approval::Required {
                diags.push(
                    Diagnostic::new(
                        ConflictKind::StrictRefusal,
                        who.clone(),
                        format!(
                            "{who} {} is a {} build outside the {} policy ({reason})",
                            chosen.version_number,
                            chosen.version_type,
                            channel.label()
                        ),
                    )
                    .id(&project_id)
                    .version(chosen.version_number.clone())
                    .required_by(dependent(&request.role)),
                );
                continue;
            }
            // Incompatibilities in both directions, against kept and planned content.
            let mut blocked = false;
            for dep in chosen
                .dependencies
                .iter()
                .filter(|d| d.dependency_type == "incompatible")
            {
                if let Some(p) = &dep.project_id
                    && p != &project_id
                {
                    let kept = record.entries.iter().find(|e| &e.project_id == p);
                    if kept.is_some() || decided.contains_key(p) {
                        let other = kept.map_or_else(
                            || names.get(p).cloned().unwrap_or_else(|| p.clone()),
                            |e| format!("installed {}", e.display()),
                        );
                        diags.push(
                            Diagnostic::new(
                                if kept.is_some() {
                                    ConflictKind::InstalledIncompatible
                                } else {
                                    ConflictKind::DeclaredIncompatible
                                },
                                who.clone(),
                                format!(
                                    "{who} {} declares {other} incompatible",
                                    chosen.version_number
                                ),
                            )
                            .id(&project_id)
                            .version(chosen.version_number.clone())
                            .related(other),
                        );
                        blocked = true;
                    }
                }
            }
            // Planned new items that declare this project incompatible.
            for item in plan.items.iter().filter(|i| {
                i.dependencies.iter().any(|d| {
                    d.kind == "incompatible" && d.project_id.as_deref() == Some(project_id.as_str())
                })
            }) {
                diags.push(
                    Diagnostic::new(
                        ConflictKind::DeclaredIncompatible,
                        who.clone(),
                        format!(
                            "{} {} declares {who} incompatible",
                            if item.title.is_empty() {
                                &item.project_id
                            } else {
                                &item.title
                            },
                            item.version_number
                        ),
                    )
                    .id(&project_id)
                    .related(item.project_id.clone()),
                );
                blocked = true;
            }
            for e in record.entries.iter().filter(|e| e.project_id != project_id) {
                if e.dependencies.iter().any(|d| {
                    d.kind == "incompatible" && d.project_id.as_deref() == Some(project_id.as_str())
                }) {
                    diags.push(
                        Diagnostic::new(
                            ConflictKind::InstalledIncompatible,
                            who.clone(),
                            format!("installed {} declares {who} incompatible", e.display()),
                        )
                        .id(&project_id)
                        .related(e.display().to_owned()),
                    );
                    blocked = true;
                }
            }
            if blocked {
                // Recorded as decided so dependents do not report it again.
                decided.insert(project_id.clone(), chosen.id.clone());
                continue;
            }
            // A missing or unsafe file name blocks only this project: the
            // other projects are still planned and their problems reported.
            let file = match file_ref(&chosen, self.kind.extension()) {
                Ok(f) => f,
                Err(e) => {
                    diags.push(
                        Diagnostic::new(
                            ConflictKind::InvalidMetadata,
                            who.clone(),
                            format!(
                                "version {} has unusable file data ({e}); nothing of it is downloaded",
                                chosen.version_number
                            ),
                        )
                        .id(&project_id)
                        .required_by(dependent(&request.role)),
                    );
                    decided.insert(project_id.clone(), chosen.id.clone());
                    continue;
                }
            };
            let item = match (&request.role, installed) {
                (Role::Update, Some(e)) | (Role::Requested, Some(e)) => {
                    let explicit = request.user_version.is_some();
                    // Installed dependents that require an exact version hold
                    // this entry there; only an explicit --version overrides.
                    let holders: Vec<String> = record
                        .entries
                        .iter()
                        .filter(|d| d.project_id != project_id)
                        .filter(|d| {
                            d.dependencies.iter().any(|x| {
                                x.kind == "required"
                                    && x.project_id.as_deref() == Some(project_id.as_str())
                                    && x.version_id.as_deref().is_some_and(|v| v != chosen.id)
                            })
                        })
                        .map(|d| format!("{} {}", d.display(), d.version_number))
                        .collect();
                    if !holders.is_empty() && chosen.id != e.version_id {
                        let note = format!(
                            "{} is held at {}: {} require(s) that exact version",
                            e.display(),
                            e.version_number,
                            holders.join(", ")
                        );
                        if !explicit {
                            plan.notes.push(note);
                            plan.up_to_date.push(format!("{} (held)", e.display()));
                            decided.insert(project_id, e.version_id.clone());
                            continue;
                        }
                        plan.notes
                            .push(format!("{note}; overridden by the explicit --version"));
                    }
                    if chosen.id == e.version_id {
                        plan.up_to_date.push(e.display().to_owned());
                        decided.insert(project_id, chosen.id.clone());
                        continue;
                    }
                    // Automatic updates never downgrade (e.g. installed beta
                    // newer than the newest release), and never move an
                    // installed release to a fallback pre-release.
                    if !explicit
                        && !seeded
                        && (fallback
                            || e.history_date().is_some_and(|current| {
                                compare_dates(&chosen.date_published, current) != Ordering::Greater
                            }))
                    {
                        plan.up_to_date.push(format!(
                            "{} ({} is kept: no newer {} build)",
                            e.display(),
                            e.version_number,
                            channel.automatic()
                        ));
                        decided.insert(project_id, e.version_id.clone());
                        continue;
                    }
                    PlanItem {
                        action: Action::Update,
                        project_id: project_id.clone(),
                        slug: e.slug.clone(),
                        title: e.title.clone(),
                        version_id: chosen.id.clone(),
                        version_number: chosen.version_number.clone(),
                        version_type: chosen.version_type.clone(),
                        date_published: chosen.date_published.clone(),
                        file,
                        dependencies: dependency_refs(&chosen),
                        dependency: e.dependency,
                        required_by: match &request.role {
                            Role::Dependency { parent } => vec![parent.clone()],
                            _ => Vec::new(),
                        },
                        reason,
                        channel_exception,
                        pin: explicit || e.pinned,
                        previous: Some(Previous {
                            version_id: e.version_id.clone(),
                            version_number: e.version_number.clone(),
                            filename: e.filename.clone(),
                            enabled: e.enabled,
                        }),
                        approval,
                    }
                }
                (role, _) => PlanItem {
                    action: Action::Install,
                    project_id: project_id.clone(),
                    slug: String::new(),
                    title: String::new(),
                    version_id: chosen.id.clone(),
                    version_number: chosen.version_number.clone(),
                    version_type: chosen.version_type.clone(),
                    date_published: chosen.date_published.clone(),
                    file,
                    dependencies: dependency_refs(&chosen),
                    dependency: matches!(role, Role::Dependency { .. }),
                    required_by: match role {
                        Role::Dependency { parent } => vec![parent.clone()],
                        _ => Vec::new(),
                    },
                    reason,
                    channel_exception,
                    pin: request.user_version.is_some(),
                    previous: None,
                    approval,
                },
            };
            decided.insert(project_id.clone(), chosen.id.clone());
            let parent = described(&chosen, names);
            for dep in &chosen.dependencies {
                match dep.dependency_type.as_str() {
                    "required" => match (&dep.project_id, &dep.version_id) {
                        (None, None) => plan.notes.push(format!(
                            "{parent} requires an external file{} that is not on Modrinth; it was not installed",
                            dep.file_name
                                .as_deref()
                                .map(|f| format!(" ({f})"))
                                .unwrap_or_default()
                        )),
                        (project, pin) => queue.push_back(Request {
                            project: project.clone().unwrap_or_default(),
                            user_version: None,
                            pinned_version: pin.clone(),
                            role: Role::Dependency {
                                parent: parent.clone(),
                            },
                            known_id: false,
                        }),
                    },
                    "optional" => {
                        if let Some(p) = &dep.project_id {
                            optional.entry(p.clone()).or_insert_with(|| parent.clone());
                        }
                    }
                    "embedded" => plan.notes.push(format!(
                        "{parent} embeds {}; nothing extra is installed",
                        dep.project_id.as_deref().unwrap_or("a bundled dependency")
                    )),
                    _ => {}
                }
            }
            plan.items.push(item);
        }
        // Names for display (one batched request), including projects named
        // only by id in diagnostics.
        let mut ids: Vec<String> = plan
            .items
            .iter()
            .filter(|i| i.slug.is_empty() || i.title.is_empty())
            .map(|i| i.project_id.clone())
            .chain(
                optional
                    .keys()
                    .filter(|p| !decided.contains_key(*p))
                    .cloned(),
            )
            .chain(
                diags
                    .iter()
                    .filter(|d| d.project_id.as_deref() == Some(d.project.as_str()))
                    .filter_map(|d| d.project_id.clone()),
            )
            .filter(|p| modrinth::identifier(p).is_ok())
            .collect();
        ids.sort();
        ids.dedup();
        let display: BTreeMap<String, (String, String)> = if ids.is_empty() {
            BTreeMap::new()
        } else {
            match self.provider.projects(&ids, cancel).await {
                Ok(found) => found
                    .into_iter()
                    .map(|p| (p.id, (p.slug, p.title)))
                    .collect(),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                // Names are cosmetic once a plan is already refused.
                Err(_) if !diags.is_empty() => BTreeMap::new(),
                Err(e) => return Err(e),
            }
        };
        for d in &mut diags {
            if let Some(id) = &d.project_id
                && d.project == *id
                && let Some((slug, title)) = display.get(id)
            {
                let name = format!("{title} ({slug})");
                d.detail = d.detail.replace(id.as_str(), &name);
                d.project = name;
            }
        }
        for item in &mut plan.items {
            // An unsafe slug is never used (the project id names the item).
            if let Some((slug, title)) = display
                .get(&item.project_id)
                .filter(|(slug, _)| modrinth::identifier(slug).is_ok())
            {
                if item.slug.is_empty() {
                    item.slug = slug.clone();
                }
                if item.title.is_empty() {
                    item.title = title.clone();
                }
            }
            if item.slug.is_empty() {
                item.slug = item.project_id.clone();
            }
        }
        for (project_id, wanted_by) in optional {
            if decided.contains_key(&project_id) {
                continue;
            }
            let (slug, title) = display
                .get(&project_id)
                .cloned()
                .unwrap_or_else(|| (project_id.clone(), project_id.clone()));
            plan.optional.push(OptionalDependency {
                installed: record.entries.iter().any(|e| e.project_id == project_id),
                project_id,
                slug,
                title,
                wanted_by,
            });
        }
        // Filenames must be unique among the planned and kept files.
        let replaced: BTreeSet<&str> = plan.items.iter().map(|i| i.project_id.as_str()).collect();
        let mut names_seen: BTreeMap<String, String> = BTreeMap::new();
        for e in record
            .entries
            .iter()
            .filter(|e| !replaced.contains(e.project_id.as_str()))
        {
            names_seen.insert(
                e.filename.to_ascii_lowercase(),
                format!("installed {}", e.display()),
            );
        }
        for item in &plan.items {
            let key = item.file.filename.to_ascii_lowercase();
            if let Some(other) = names_seen.get(&key) {
                diags.push(
                    Diagnostic::new(
                        ConflictKind::FileCollision,
                        item.title.clone(),
                        format!(
                            "{} and {other} would share the file name {}",
                            item.title, item.file.filename
                        ),
                    )
                    .id(&item.project_id)
                    .related(other.clone()),
                );
            } else {
                names_seen.insert(key, item.title.clone());
            }
        }
        if !diags.is_empty() {
            return Err(Error::Conflicts(Box::new(
                ConflictReport {
                    instance: id.into(),
                    kind: self.kind,
                    policy: channel,
                    minecraft: target.minecraft.clone(),
                    loaders: target.loaders.clone(),
                    diagnostics: diags,
                    complete: true,
                    unexplored: Vec::new(),
                }
                .finish(),
            )));
        }
        plan.download_files = plan.items.len();
        plan.download_bytes = plan.items.iter().map(|i| i.file.size).sum();
        Ok(Pass::Done(Box::new(plan)))
    }

    /// Plan installing several projects together: one shared dependency
    /// graph (common dependencies deduplicated, exact pins and conflicts
    /// checked across the whole selection), one preview, one transaction.
    /// Each request is `(project id or slug, optional exact version)`.
    /// Already-installed projects are skipped and reported; selecting the
    /// same project twice (by id or slug) is refused unless identical.
    pub async fn plan_install_many(
        &self,
        id: &str,
        requests: &[(String, Option<String>)],
        policy: Policy,
        cancel: &Cancellation,
    ) -> Result<Plan> {
        if requests.is_empty() {
            return Err(Error::Invalid("select at least one project".into()));
        }
        if requests.len() > MAX_PLAN_ITEMS {
            return Err(Error::Invalid(format!(
                "at most {MAX_PLAN_ITEMS} projects per batch"
            )));
        }
        let record = self.list(id)?;
        // Canonical ids: installed entries locally, the rest with one bulk
        // provider request (ids and slugs), not one lookup per project.
        let unknown: Vec<String> = requests
            .iter()
            .filter(|(p, _)| record.find(p).is_err())
            .map(|(p, _)| p.clone())
            .collect();
        let mut found: BTreeMap<String, String> = BTreeMap::new();
        let mut titles: Vec<(String, String)> = Vec::new();
        if !unknown.is_empty() {
            for p in self.provider.projects(&unknown, cancel).await? {
                titles.push((p.id.clone(), format!("{} ({})", p.title, p.slug)));
                found.insert(p.slug.to_ascii_lowercase(), p.id.clone());
                found.insert(p.id.clone(), p.id);
            }
        }
        let mut queue = Vec::new();
        let mut skipped = Vec::new();
        let mut selection_diags: Vec<Diagnostic> = Vec::new();
        let mut seen: BTreeMap<String, Option<String>> = BTreeMap::new();
        for (project, version) in requests {
            let (canonical, installed) = match record.find(project) {
                Ok(e) => (e.project_id.clone(), Some(e)),
                Err(_) => match found
                    .get(project)
                    .or_else(|| found.get(&project.to_ascii_lowercase()))
                {
                    Some(id) => (id.clone(), None),
                    None => {
                        selection_diags.push(Diagnostic::new(
                            ConflictKind::NotFound,
                            project.clone(),
                            format!("{project} was not found on Modrinth"),
                        ));
                        continue;
                    }
                },
            };
            match seen.get(&canonical) {
                Some(v) if v == version => continue, // exact duplicate selection
                Some(_) => {
                    let name = titles
                        .iter()
                        .find(|(i, _)| *i == canonical)
                        .map_or(project.clone(), |(_, n)| n.clone());
                    selection_diags.push(
                        Diagnostic::new(
                            ConflictKind::DuplicateSelection,
                            name.clone(),
                            format!("{name} is selected twice with different versions"),
                        )
                        .id(&canonical),
                    );
                    continue;
                }
                None => {
                    seen.insert(canonical.clone(), version.clone());
                }
            }
            if let Some(e) = installed
                && version
                    .as_ref()
                    .is_none_or(|v| *v == e.version_id || *v == e.version_number)
            {
                skipped.push(format!("{} {}", e.display(), e.version_number));
                continue;
            }
            queue.push(Request {
                project: canonical,
                user_version: version.clone(),
                pinned_version: None,
                role: Role::Requested,
                known_id: true,
            });
        }
        if queue.is_empty() && selection_diags.is_empty() {
            let mut plan = self
                .resolve(id, &record, Vec::new(), policy, Known::default(), cancel)
                .await?;
            plan.already_installed = skipped;
            return Ok(plan);
        }
        // Errors name projects ("Just Enough Items (jei)"), not opaque ids.
        let mut names: Vec<(String, String)> = record
            .entries
            .iter()
            .map(|e| (e.project_id.clone(), e.display().to_string()))
            .collect();
        names.extend(titles);
        let named: BTreeMap<String, String> = names.iter().cloned().collect();
        // Selection problems and resolution problems are reported together.
        let result = self
            .resolve(
                id,
                &record,
                queue,
                policy,
                Known {
                    prefetched: &BTreeMap::new(),
                    names: &named,
                },
                cancel,
            )
            .await;
        let mut plan = match result {
            Ok(plan) if selection_diags.is_empty() => plan,
            Ok(plan) => {
                return Err(Error::Conflicts(Box::new(
                    ConflictReport {
                        instance: id.into(),
                        kind: self.kind,
                        policy: plan.channel,
                        minecraft: plan.target.minecraft,
                        loaders: plan.target.loaders,
                        diagnostics: selection_diags,
                        complete: true,
                        unexplored: Vec::new(),
                    }
                    .finish(),
                )));
            }
            Err(Error::Conflicts(mut report)) => {
                report.diagnostics.extend(selection_diags);
                for d in &mut report.diagnostics {
                    d.detail = name_ids(&d.detail, &names);
                    d.related = d.related.iter().map(|r| name_ids(r, &names)).collect();
                }
                return Err(Error::Conflicts(Box::new(report.finish())));
            }
            Err(Error::Invalid(m)) => return Err(Error::Invalid(name_ids(&m, &names))),
            Err(e) => return Err(e),
        };
        plan.already_installed = skipped;
        Ok(plan)
    }

    /// Download and verify every planned file, then apply the plan as one
    /// journaled transaction. The record is re-read under the lock and must
    /// still match the planned previous versions.
    pub async fn apply(
        &self,
        id: &str,
        plan: &Plan,
        cancel: &Cancellation,
    ) -> Result<ContentRecord> {
        let _cache = self.downloads.cache_lease()?;
        if plan.instance != id || plan.kind != self.kind {
            return Err(Error::Invalid(
                "plan belongs to another instance or kind".into(),
            ));
        }
        // Pre-release exceptions must be approved for this exact plan.
        plan.check_approved()?;
        self.store.get(id)?;
        let root = self.store.root().join(id);
        let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
        let result = self.apply_locked(id, plan, cancel).await;
        lock.finish(result)
    }

    async fn apply_locked(
        &self,
        id: &str,
        plan: &Plan,
        cancel: &Cancellation,
    ) -> Result<ContentRecord> {
        let root = self.store.root().join(id);
        recover_instance(&root)?;
        // The instance must still be what the plan was made for (another
        // process or command may have changed its version or loader since).
        let now = self.target(id)?;
        if now.minecraft != plan.target.minecraft || now.loaders != plan.target.loaders {
            return Err(Error::Invalid(format!(
                "the plan was made for Minecraft {} ({}), but '{id}' is now Minecraft {} ({}); plan again (nothing was changed)",
                plan.target.minecraft,
                plan.target.loaders.join(", "),
                now.minecraft,
                now.loaders.join(", ")
            )));
        }
        let before = self.list(id)?;
        let mut record = before.clone();
        // Fetch and verify first: nothing in the instance changes before
        // every file is present and intact in the shared cache.
        // A stale plan is refused before anything is downloaded.
        for item in &plan.items {
            let current = record
                .entries
                .iter()
                .find(|e| e.project_id == item.project_id);
            match (&item.previous, current) {
                (None, None) => {}
                (Some(p), Some(c)) if p.version_id == c.version_id => {}
                _ => {
                    return Err(Error::Invalid(
                        "content changed since this plan was made; plan again".into(),
                    ));
                }
            }
        }
        // One bounded, deduplicating batch download with unified progress.
        let artifacts: Vec<Artifact> = plan
            .items
            .iter()
            .map(|i| verified_artifact(self.provider, &i.file, self.kind))
            .collect::<Result<_>>()?;
        if !artifacts.is_empty() {
            self.downloads.fetch_many(artifacts, cancel).await?;
        }
        let mut staged = Vec::new();
        for item in &plan.items {
            let current = record
                .entries
                .iter()
                .find(|e| e.project_id == item.project_id);
            match (&item.previous, current) {
                (None, None) => {}
                (Some(p), Some(c)) if p.version_id == c.version_id => {}
                _ => {
                    return Err(Error::Invalid(
                        "content changed since this plan was made; plan again".into(),
                    ));
                }
            }
            let artifact = verified_artifact(self.provider, &item.file, self.kind)?;
            let cached = self.downloads.obtain(&artifact, true, cancel).await?;
            if sha512_file(&cached, cancel)? != item.file.sha512 {
                return Err(Error::Integrity {
                    path: cached,
                    reason: "SHA-512 differs from provider metadata",
                });
            }
            staged.push((cached, artifact));
        }
        let dir = self.dir(id);
        storage::ensure_directory(&dir)?;
        let mut moves = Vec::new();
        let mut adds = Vec::new();
        for (item, (cached, artifact)) in plan.items.iter().zip(staged) {
            let old = record
                .entries
                .iter()
                .position(|e| e.project_id == item.project_id)
                .map(|i| record.entries.remove(i));
            let enabled = old.as_ref().is_none_or(|o| o.enabled);
            let mut history = Vec::new();
            if let Some(o) = &old {
                moves.push(o.disk_name(self.kind));
                history = o.history.clone();
                if item.action == Action::Rollback {
                    history.pop();
                } else {
                    history.push(HistoryEntry {
                        version_id: o.version_id.clone(),
                        version_number: o.version_number.clone(),
                        version_type: o.version_type.clone(),
                        file: o.file(),
                        dependencies: o.dependencies.clone(),
                    });
                    let excess = history.len().saturating_sub(MAX_HISTORY);
                    history.drain(..excess);
                }
            }
            let entry = InstalledContent {
                provider: self.provider.id().into(),
                project_id: item.project_id.clone(),
                slug: item.slug.clone(),
                title: item.title.clone(),
                version_id: item.version_id.clone(),
                version_number: item.version_number.clone(),
                version_type: item.version_type.clone(),
                date_published: item.date_published.clone(),
                filename: item.file.filename.clone(),
                sha1: item.file.sha1.clone(),
                sha512: item.file.sha512.clone(),
                size: item.file.size,
                url: item.file.url.clone(),
                enabled,
                dependency: item.dependency && old.as_ref().is_none_or(|o| o.dependency),
                pinned: item.pin,
                dependencies_known: true,
                dependencies: item.dependencies.clone(),
                history,
            };
            adds.push(Add {
                name: entry.disk_name(self.kind),
                source: cached,
                artifact,
            });
            if self.kind == ContentKind::Shader
                && let Some(o) = &old
            {
                // Iris keeps per-pack options in `<pack file name>.txt`.
                let from = dir.join(format!("{}.txt", o.filename));
                let to = format!("{}.txt", entry.filename);
                if o.filename != entry.filename && from.is_file() && !dir.join(&to).exists() {
                    let artifact = files::fingerprint(&from, cancel)?;
                    adds.push(Add {
                        name: to,
                        source: from,
                        artifact,
                    });
                }
            }
            record.entries.push(entry);
        }
        record
            .entries
            .sort_by(|a, b| a.project_id.cmp(&b.project_id));
        transact(
            self.store, id, self.kind, &before, &record, &moves, &adds, cancel,
        )
        .await?;
        if self.kind == ContentKind::Shader {
            for item in &plan.items {
                if let Some(p) = &item.previous
                    && p.filename != item.file.filename
                    && let Err(e) = crate::shaders::follow_rename(
                        self.store,
                        id,
                        &p.filename,
                        &item.file.filename,
                    )
                {
                    tracing::warn!(error = %e, "shader updated; active-pack selection not moved");
                }
            }
        }
        Ok(record)
    }

    /// Enable/disable a managed mod by renaming `name.jar` <-> `name.jar.disabled`.
    pub fn set_enabled(&self, id: &str, key: &str, enabled: bool) -> Result<InstalledContent> {
        if !self.kind.uses_disabled_suffix() {
            return Err(Error::Invalid(format!(
                "{}s are enabled through the game's selection, not by renaming",
                self.kind.label()
            )));
        }
        self.locked(id, |root| {
            recover_instance(root)?;
            let dir = self.dir(id);
            let mut record = self.list(id)?;
            let index = record
                .entries
                .iter()
                .position(|e| e.matches(key))
                .ok_or_else(|| {
                    Error::Invalid(format!("'{key}' is not managed in this instance"))
                })?;
            let entry = &mut record.entries[index];
            if entry.enabled != enabled {
                let from = dir.join(entry.disk_name(self.kind));
                entry.enabled = enabled;
                let to = dir.join(entry.disk_name(self.kind));
                if to.exists() {
                    return Err(Error::Invalid(
                        "target file name already exists; nothing renamed".into(),
                    ));
                }
                std::fs::rename(&from, &to).map_err(|e| Error::io("rename mod", &from, e))?;
                if let Err(e) = write_record(self.store, id, self.kind, &record) {
                    // Undo the rename so file state and record stay consistent.
                    let _undo = std::fs::rename(&to, &from);
                    return Err(e);
                }
                storage::sync_directory(&dir)?;
            }
            Ok(record.entries[index].clone())
        })
    }

    pub fn set_pinned(&self, id: &str, key: &str, pinned: bool) -> Result<InstalledContent> {
        self.locked(id, |root| {
            recover_instance(root)?;
            let mut record = self.list(id)?;
            let index = record
                .entries
                .iter()
                .position(|e| e.matches(key))
                .ok_or_else(|| {
                    Error::Invalid(format!("'{key}' is not managed in this instance"))
                })?;
            record.entries[index].pinned = pinned;
            write_record(self.store, id, self.kind, &record)?;
            Ok(record.entries[index].clone())
        })
    }

    pub fn set_channel(&self, id: &str, channel: Option<ChannelPolicy>) -> Result<ContentRecord> {
        self.locked(id, |root| {
            recover_instance(root)?;
            let mut record = self.list(id)?;
            record.channel = channel;
            write_record(self.store, id, self.kind, &record)?;
            Ok(record)
        })
    }

    /// Record (or with `None`, remove) a persistent pre-release rule for one
    /// project of this instance and kind. Only called on an explicit request.
    pub fn set_rule(
        &self,
        id: &str,
        project_id: &str,
        rule: Option<Rule>,
    ) -> Result<ContentRecord> {
        modrinth::identifier(project_id)?;
        self.locked(id, |root| {
            recover_instance(root)?;
            let mut record = self.list(id)?;
            match rule {
                Some(r) => {
                    record.rules.insert(project_id.to_owned(), r);
                }
                None => {
                    record.rules.remove(project_id);
                }
            }
            write_record(self.store, id, self.kind, &record)?;
            Ok(record)
        })
    }

    /// Remove managed entries. Refuses while another managed entry requires
    /// it (unless `force`); `prune` also removes automatically installed
    /// dependencies that nothing else needs. Unmanaged files are never touched.
    pub async fn remove(
        &self,
        id: &str,
        key: &str,
        force: bool,
        prune: bool,
        cancel: &Cancellation,
    ) -> Result<RemoveReport> {
        self.store.get(id)?;
        let root = self.store.root().join(id);
        let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
        let result = async {
            recover_instance(&root)?;
            let before = self.list(id)?;
            let target = before.find(key)?.clone();
            let dependents: Vec<String> = before
                .dependents(&target.project_id)
                .iter()
                .map(|e| e.display().to_owned())
                .collect();
            if !dependents.is_empty() && !force {
                return Err(Error::Invalid(format!(
                    "{} is required by {}; remove those first or pass --force; nothing changed",
                    target.display(),
                    dependents.join(", ")
                )));
            }
            let mut record = before.clone();
            let mut removed = vec![target.clone()];
            record.entries.retain(|e| e.project_id != target.project_id);
            let unknown: Vec<String> = record
                .entries
                .iter()
                .filter(|e| !e.dependencies_known)
                .map(|e| e.display().to_owned())
                .collect();
            let mut kept = Vec::new();
            if prune {
                // Iterate to a fixed point; skip pruning entirely when some
                // entry's requirements are unknown (dev.5 records).
                loop {
                    let orphan = record.entries.iter().position(|e| {
                        e.dependency
                            && unknown.is_empty()
                            && removed.iter().any(|r| r.requires(&e.project_id))
                            && record.dependents(&e.project_id).is_empty()
                    });
                    let Some(i) = orphan else { break };
                    removed.push(record.entries.remove(i));
                }
                for e in record.entries.iter().filter(|e| e.dependency) {
                    if removed.iter().any(|r| r.requires(&e.project_id)) {
                        kept.push(e.display().to_owned());
                    }
                }
            }
            let moves: Vec<String> = removed.iter().map(|e| e.disk_name(self.kind)).collect();
            transact(self.store, id, self.kind, &before, &record, &moves, &[], cancel).await?;
            if self.kind == ContentKind::ResourcePack {
                for e in &removed {
                    if let Err(err) = crate::resourcepacks::forget(self.store, id, &e.filename) {
                        tracing::warn!(error = %err, "pack removed; options.txt entry left in place");
                    }
                }
            }
            Ok(RemoveReport {
                removed,
                kept_dependencies: kept,
                unknown_dependents: unknown,
            })
        }
        .await;
        lock.finish(result)
    }

    /// Compare records with the directory: missing/modified managed files and
    /// unmanaged files (with SHA-1 and, for mods, embedded loader metadata).
    pub fn audit(&self, id: &str, deep: bool, cancel: &Cancellation) -> Result<Audit> {
        let record = self.list(id)?;
        let dir = self.dir(id);
        let mut audit = Audit::default();
        let mut claimed = BTreeSet::new();
        for e in &record.entries {
            let on = dir.join(&e.filename);
            let off = dir.join(format!("{}.disabled", e.filename));
            claimed.insert(e.filename.clone());
            claimed.insert(format!("{}.disabled", e.filename));
            let expected = dir.join(e.disk_name(self.kind));
            let state = if self.kind.uses_disabled_suffix() && on.exists() && off.exists() {
                AuditState::Duplicated
            } else if !expected.exists() {
                if (if e.enabled { &off } else { &on }).exists() {
                    AuditState::StateMismatch
                } else {
                    AuditState::Missing
                }
            } else {
                let print = files::fingerprint(&expected, cancel)?;
                if print.size != e.size
                    || print.sha1 != e.sha1
                    || (deep && sha512_file(&expected, cancel)? != e.sha512)
                {
                    AuditState::Modified
                } else {
                    AuditState::Ok
                }
            };
            audit.managed.push(AuditEntry {
                key: if e.slug.is_empty() {
                    e.project_id.clone()
                } else {
                    e.slug.clone()
                },
                filename: e.filename.clone(),
                version_number: e.version_number.clone(),
                state,
            });
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(audit),
            Err(e) => return Err(Error::io("read content directory", &dir, e)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| Error::io("read content entry", &dir, e))?;
            let Ok(name) = entry.file_name().into_string() else {
                audit
                    .notes
                    .push("a file with a non-UTF-8 name was skipped".into());
                continue;
            };
            if name.starts_with('.') || claimed.contains(&name) {
                continue;
            }
            names.push((
                name,
                entry
                    .file_type()
                    .map_err(|e| Error::io("inspect entry", entry.path(), e))?,
            ));
        }
        names.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in names {
            cancel.check()?;
            let lower = name.to_ascii_lowercase();
            let (enabled, base) = match lower.strip_suffix(".disabled") {
                Some(b) if self.kind.uses_disabled_suffix() => (false, b.to_owned()),
                _ => (true, lower.clone()),
            };
            let path = dir.join(&name);
            if kind.is_dir() {
                if self.kind != ContentKind::Mod {
                    audit.unmanaged.push(Unmanaged {
                        filename: name,
                        directory: true,
                        enabled,
                        size: 0,
                        sha1: String::new(),
                        metadata: None,
                    });
                }
                continue;
            }
            if !kind.is_file() || !base.ends_with(self.kind.extension()) {
                if self.kind == ContentKind::Shader && lower.ends_with(".txt") {
                    continue; // per-pack settings files
                }
                audit
                    .notes
                    .push(format!("{name}: not a {} file; ignored", self.kind.label()));
                continue;
            }
            let print = files::fingerprint(&path, cancel)?;
            let metadata = if self.kind == ContentKind::Mod {
                match crate::mod_metadata::read(&path, cancel) {
                    Ok(m) => m,
                    Err(e) => {
                        audit
                            .notes
                            .push(format!("{name}: metadata unreadable ({e})"));
                        None
                    }
                }
            } else {
                None
            };
            audit.unmanaged.push(Unmanaged {
                filename: name,
                directory: false,
                enabled,
                size: print.size,
                sha1: print.sha1,
                metadata,
            });
        }
        // Duplicate mod ids among enabled jars (managed metadata is read too).
        if self.kind == ContentKind::Mod {
            let mut ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for u in audit.unmanaged.iter().filter(|u| u.enabled) {
                if let Some(m) = &u.metadata {
                    ids.entry(m.id.clone())
                        .or_default()
                        .push(u.filename.clone());
                }
            }
            for e in record.entries.iter().filter(|e| e.enabled) {
                if let Ok(Some(m)) = crate::mod_metadata::read(&dir.join(&e.filename), cancel) {
                    ids.entry(m.id).or_default().push(e.filename.clone());
                }
            }
            audit.duplicates = ids
                .into_iter()
                .filter(|(_, f)| f.len() > 1)
                .map(|(id, files)| Duplicate { id, files })
                .collect();
        }
        Ok(audit)
    }

    /// Register unmanaged files whose SHA-1 the provider identifies and whose
    /// SHA-512 matches locally. No file is moved, downloaded or rewritten.
    pub async fn adopt(
        &self,
        id: &str,
        candidates: &[(String, Version)],
        cancel: &Cancellation,
    ) -> Result<Vec<InstalledContent>> {
        self.locked_async(id, async |root: PathBuf| {
            recover_instance(&root)?;
            let dir = self.dir(id);
            let mut record = self.list(id)?;
            let mut adopted = Vec::new();
            for (name, version) in candidates {
                let enabled = !name.ends_with(".disabled");
                let base = name.strip_suffix(".disabled").unwrap_or(name);
                let path = dir.join(name);
                let print = files::fingerprint(&path, cancel)?;
                let Some(file) = version.files.iter().find(|f| f.hashes.sha1 == print.sha1) else {
                    continue;
                };
                if file.size != print.size
                    || sha512_file(&path, cancel)? != file.hashes.sha512.to_ascii_lowercase()
                    || record
                        .entries
                        .iter()
                        .any(|e| e.project_id == version.project_id || e.filename == base)
                {
                    continue;
                }
                let entry = InstalledContent {
                    provider: self.provider.id().into(),
                    project_id: version.project_id.clone(),
                    slug: String::new(),
                    title: String::new(),
                    version_id: version.id.clone(),
                    version_number: version.version_number.clone(),
                    version_type: version.version_type.clone(),
                    date_published: version.date_published.clone(),
                    filename: base.into(),
                    sha1: print.sha1,
                    sha512: file.hashes.sha512.to_ascii_lowercase(),
                    size: print.size,
                    url: file.url.clone(),
                    enabled,
                    dependency: false,
                    pinned: false,
                    dependencies_known: true,
                    dependencies: dependency_refs(version),
                    history: Vec::new(),
                };
                record.entries.push(entry.clone());
                adopted.push(entry);
            }
            if !adopted.is_empty() {
                let ids: Vec<String> = adopted.iter().map(|a| a.project_id.clone()).collect();
                let names: BTreeMap<_, _> = self
                    .provider
                    .projects(&ids, cancel)
                    .await?
                    .into_iter()
                    .map(|p| (p.id, (p.slug, p.title)))
                    .collect();
                for e in record.entries.iter_mut().chain(adopted.iter_mut()) {
                    if let Some((slug, title)) = names.get(&e.project_id)
                        && e.slug.is_empty()
                    {
                        modrinth::identifier(slug)?;
                        e.slug = slug.clone();
                        e.title = title.clone();
                    }
                }
                record
                    .entries
                    .sort_by(|a, b| a.project_id.cmp(&b.project_id));
                write_record(self.store, id, self.kind, &record)?;
            }
            Ok(adopted)
        })
        .await
    }

    /// Fill missing slugs/titles (e.g. entries registered from a modpack)
    /// with one batched provider request. Returns how many were named.
    pub async fn refresh_names(&self, id: &str, cancel: &Cancellation) -> Result<usize> {
        let record = self.list(id)?;
        let ids: Vec<String> = record
            .entries
            .iter()
            .filter(|e| e.provider == self.provider.id() && e.slug.is_empty())
            .map(|e| e.project_id.clone())
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let names: BTreeMap<String, (String, String)> = self
            .provider
            .projects(&ids, cancel)
            .await?
            .into_iter()
            .map(|p| (p.id, (p.slug, p.title)))
            .collect();
        self.locked(id, |root| {
            recover_instance(root)?;
            let mut record = self.list(id)?;
            let mut named = 0;
            for e in record.entries.iter_mut().filter(|e| e.slug.is_empty()) {
                if let Some((slug, title)) = names.get(&e.project_id)
                    && modrinth::identifier(slug).is_ok()
                {
                    e.slug = slug.clone();
                    e.title = title.clone();
                    named += 1;
                }
            }
            write_record(self.store, id, self.kind, &record)?;
            Ok(named)
        })
    }

    fn locked<T>(&self, id: &str, f: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        let root = self.store.root().join(id);
        self.store.get(id)?;
        let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
        lock.finish(f(&root))
    }
    async fn locked_async<T>(
        &self,
        id: &str,
        f: impl AsyncFnOnce(PathBuf) -> Result<T>,
    ) -> Result<T> {
        let root = self.store.root().join(id);
        self.store.get(id)?;
        let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
        let result = f(root).await;
        lock.finish(result)
    }
}

impl InstalledContent {
    /// Publication date is not recorded for dev.5 entries; `None` disables
    /// the no-downgrade check for them.
    fn history_date(&self) -> Option<&str> {
        (!self.date_published.is_empty()).then_some(self.date_published.as_str())
    }
}

/// Replace whole-word project ids in a planner message with display names.
fn name_ids(message: &str, names: &[(String, String)]) -> String {
    let mut out = message.to_owned();
    for (id, name) in names {
        if id.is_empty() || id == name {
            continue;
        }
        let mut result = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(i) = rest.find(id.as_str()) {
            let before = rest[..i].chars().next_back();
            let after = rest[i + id.len()..].chars().next();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
            result.push_str(&rest[..i]);
            if word(before) || word(after) || rest[i..].starts_with(name.as_str()) {
                result.push_str(id);
            } else {
                result.push_str(name);
            }
            rest = &rest[i + id.len()..];
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// ", required by X" for a dependency, nothing for a requested project.
fn wanted_by(role: &Role) -> String {
    match role {
        Role::Dependency { parent } => format!(" (required by {parent})"),
        Role::Requested | Role::Update => String::new(),
    }
}

fn role_name(role: &Role) -> String {
    match role {
        Role::Dependency { parent } => parent.clone(),
        Role::Requested | Role::Update => "the request".into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditState {
    Ok,
    Missing,
    Modified,
    /// Enabled and disabled copies both exist.
    Duplicated,
    /// The file exists under the other enabled/disabled name.
    StateMismatch,
}
#[derive(Debug, Clone, Serialize)]
pub struct AuditEntry {
    pub key: String,
    pub filename: String,
    pub version_number: String,
    pub state: AuditState,
}
#[derive(Debug, Clone, Serialize)]
pub struct Unmanaged {
    pub filename: String,
    pub directory: bool,
    pub enabled: bool,
    pub size: u64,
    pub sha1: String,
    pub metadata: Option<crate::mod_metadata::ModMetadata>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Duplicate {
    pub id: String,
    pub files: Vec<String>,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct Audit {
    pub managed: Vec<AuditEntry>,
    pub unmanaged: Vec<Unmanaged>,
    pub duplicates: Vec<Duplicate>,
    pub notes: Vec<String>,
}

fn verified_artifact<P: ContentProvider>(
    provider: &P,
    file: &FileRef,
    kind: ContentKind,
) -> Result<Artifact> {
    provider.artifact(
        &modrinth::VersionFile {
            url: file.url.clone(),
            filename: file.filename.clone(),
            primary: true,
            size: file.size,
            hashes: modrinth::Hashes {
                sha1: file.sha1.clone(),
                sha512: file.sha512.clone(),
            },
            file_type: None,
        },
        kind.extension(),
    )
}

pub fn sha512_file(path: &Path, cancel: &Cancellation) -> Result<String> {
    use std::io::Read;
    let mut file = storage::open_regular(path, false)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA512);
    let mut buffer = vec![0u8; 65536];
    loop {
        cancel.check()?;
        let n = file
            .read(&mut buffer)
            .map_err(|e| Error::io("hash file", path, e))?;
        if n == 0 {
            break;
        }
        ctx.update(&buffer[..n]);
    }
    Ok(ctx
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Install a local file (`.jar` mod, `.zip` shader or resource pack) as a
/// managed entry with provider `local`: validated for its kind, imported into
/// the verified cache, then published through the same transaction. Local
/// entries can be removed, audited and rolled back, but not updated.
pub async fn install_local(
    store: &InstanceStore,
    downloads: &DownloadManager,
    id: &str,
    kind: ContentKind,
    source: &Path,
    cancel: &Cancellation,
) -> Result<InstalledContent> {
    let _cache = downloads.cache_lease()?;
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::Invalid("invalid file name".into()))?
        .to_owned();
    modrinth::safe_filename(&name, kind.extension())?;
    match kind {
        ContentKind::Mod => {
            target(store, id, kind)?;
            crate::mod_metadata::read(source, cancel)?;
        }
        ContentKind::Shader => crate::shaders::validate_pack(source, cancel)?,
        ContentKind::ResourcePack => {
            crate::resourcepacks::read_pack(source, cancel)?;
        }
    }
    store.get(id)?;
    let root = store.root().join(id);
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = async {
        recover_instance(&root)?;
        let artifact = downloads
            .import_local(source, &format!("local/{}", kind.dir()), cancel)
            .await?;
        let cached = downloads.object_path(&artifact.sha1)?;
        let sha512 = sha512_file(&cached, cancel)?;
        let before = read_record(store, id, kind)?;
        if before
            .entries
            .iter()
            .any(|e| e.filename.eq_ignore_ascii_case(&name))
        {
            return Err(Error::Invalid(format!(
                "{name} is already managed; nothing replaced"
            )));
        }
        let stem: String = name[..name.len() - kind.extension().len()]
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .take(48)
            .collect();
        let entry = InstalledContent {
            provider: "local".into(),
            project_id: format!("local-{}", &artifact.sha1[..12]),
            slug: if stem.is_empty() || stem.starts_with('.') {
                format!("local-{}", &artifact.sha1[..12])
            } else {
                stem
            },
            title: name.clone(),
            version_id: artifact.sha1.clone(),
            version_number: "local".into(),
            version_type: String::new(),
            date_published: String::new(),
            filename: name.clone(),
            sha1: artifact.sha1.clone(),
            sha512,
            size: artifact.size,
            url: String::new(),
            enabled: true,
            dependency: false,
            pinned: true,
            dependencies_known: true,
            dependencies: Vec::new(),
            history: Vec::new(),
        };
        if before
            .entries
            .iter()
            .any(|e| e.project_id == entry.project_id)
        {
            return Err(Error::Invalid(
                "identical content is already managed".into(),
            ));
        }
        let mut after = before.clone();
        after.entries.push(entry.clone());
        after
            .entries
            .sort_by(|a, b| a.project_id.cmp(&b.project_id));
        let add = Add {
            name: name.clone(),
            source: cached,
            artifact,
        };
        transact(store, id, kind, &before, &after, &[], &[add], cancel).await?;
        Ok(entry)
    }
    .await;
    lock.finish(result)
}

// ---------------------------------------------------------------------------
// Journaled transaction

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    schema: u32,
    kind: ContentKind,
    instance: String,
    /// Exact record before the change; restored on rollback.
    previous: ContentRecord,
    previous_existed: bool,
    /// Disk names moved into the backup directory.
    moved: Vec<String>,
    /// Disk names created, with the content that was written.
    added: Vec<AddedFile>,
}
#[derive(Debug, Serialize, Deserialize)]
struct AddedFile {
    name: String,
    sha1: String,
    size: u64,
}
pub(crate) struct Add {
    pub name: String,
    pub source: PathBuf,
    pub artifact: Artifact,
}

fn journal_path(root: &Path) -> PathBuf {
    root.join(".prism/content-transaction.json")
}
fn backup_dir(root: &Path) -> PathBuf {
    root.join(".prism/content-backup")
}

/// Roll back every interrupted transaction of an instance (pack update and
/// content), in that order. Call under the instance operation lock before
/// any operation that reads or changes instance content.
pub fn recover_instance(root: &Path) -> Result<()> {
    crate::mrpack::update_recover_root(root)?;
    recover(root)?;
    Ok(())
}

/// Roll back an interrupted content transaction. Must run under the
/// instance operation lock. Added files are removed only when their content
/// still matches what the transaction wrote; anything else is preserved.
pub fn recover(root: &Path) -> Result<bool> {
    let path = journal_path(root);
    let journal: Journal = match files::read_json(&path) {
        Ok(j) => j,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    if journal.schema != 1 {
        return Err(Error::Unsupported("unknown content transaction journal"));
    }
    let dir = root.join("minecraft").join(journal.kind.dir());
    let backup = backup_dir(root);
    let cancel = Cancellation::default();
    for add in journal.added.iter().rev() {
        modrinth::safe_filename(&add.name, "")?;
        let p = dir.join(&add.name);
        if storage::open_regular(&p, false).is_ok() {
            let print = files::fingerprint(&p, &cancel)?;
            if print.sha1 == add.sha1 && print.size == add.size {
                std::fs::remove_file(&p).map_err(|e| Error::io("roll back added file", &p, e))?;
            } else {
                tracing::warn!(file = %p.display(), "rollback preserved a file whose content changed");
            }
        }
    }
    let mut unrestored = false;
    for name in journal.moved.iter().rev() {
        modrinth::safe_filename(name, "")?;
        let (from, to) = (backup.join(name), dir.join(name));
        if from.exists() {
            if to.exists() {
                unrestored = true;
            } else {
                std::fs::rename(&from, &to).map_err(|e| Error::io("restore moved file", &to, e))?;
            }
        }
    }
    let record = dir.join(journal.kind.record_name());
    if journal.previous_existed {
        files::json(&record, &journal.previous)?;
    } else {
        match std::fs::remove_file(&record) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("remove uncommitted record", &record, e)),
        }
    }
    storage::sync_directory(&dir)?;
    std::fs::remove_file(&path).map_err(|e| Error::io("remove transaction journal", &path, e))?;
    preserve_or_remove_backup(&backup, unrestored)?;
    tracing::warn!(instance = %journal.instance, "rolled back an interrupted content transaction");
    Ok(true)
}

/// Delete a backup tree after rollback, unless some original could not be
/// restored (its name is occupied): then keep it aside for the user.
pub(crate) fn preserve_or_remove_backup(backup: &Path, unrestored: bool) -> Result<()> {
    if std::fs::symlink_metadata(backup).is_err() {
        return Ok(());
    }
    if unrestored {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let kept = backup.with_file_name(format!(
            "{}-preserved-{stamp}",
            backup
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("backup")
        ));
        std::fs::rename(backup, &kept).map_err(|e| Error::io("preserve backup", backup, e))?;
        tracing::warn!(path = %kept.display(), "some original files could not be restored; they were kept here");
        return Ok(());
    }
    files::remove_owned_tree(backup)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn transact(
    store: &InstanceStore,
    id: &str,
    kind: ContentKind,
    before: &ContentRecord,
    after: &ContentRecord,
    moved: &[String],
    added: &[Add],
    cancel: &Cancellation,
) -> Result<()> {
    let root = store.root().join(id);
    let dir = content_dir(store, id, kind);
    storage::ensure_directory(&dir)?;
    storage::ensure_directory(&root.join(".prism"))?;
    let backup = backup_dir(&root);
    if std::fs::symlink_metadata(&backup).is_ok() {
        // Leftover from a committed transaction whose cleanup was interrupted.
        files::remove_owned_tree(&backup)?;
    }
    storage::ensure_directory(&backup)?;
    for name in moved.iter().chain(added.iter().map(|a| &a.name)) {
        modrinth::safe_filename(name, "")?;
    }
    // Collisions are refused before anything is journaled or moved: a file
    // that exists now and is not being replaced belongs to the user.
    for add in added {
        if !moved.contains(&add.name) && std::fs::symlink_metadata(dir.join(&add.name)).is_ok() {
            return Err(Error::Invalid(format!(
                "{} already exists and is not managed; nothing replaced",
                add.name
            )));
        }
    }
    // `added` lists only files this transaction has actually created, so
    // rollback can never delete a file the user owned.
    let mut journal = Journal {
        schema: 1,
        kind,
        instance: id.into(),
        previous: before.clone(),
        previous_existed: record_path(store, id, kind).exists(),
        moved: moved.to_vec(),
        added: Vec::new(),
    };
    files::json(&journal_path(&root), &journal)?;
    let result = async {
        for name in moved {
            let from = dir.join(name);
            match std::fs::rename(&from, backup.join(name)) {
                Ok(()) => {}
                // A user may have deleted the file already; nothing to keep.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::io("move replaced file aside", &from, e)),
            }
        }
        for add in added {
            let to = dir.join(&add.name);
            if std::fs::symlink_metadata(&to).is_ok() {
                return Err(Error::Invalid(format!(
                    "{} already exists and is not managed; nothing replaced",
                    add.name
                )));
            }
            files::materialize(&add.source, &to, &add.artifact, cancel).await?;
            journal.added.push(AddedFile {
                name: add.name.clone(),
                sha1: add.artifact.sha1.clone(),
                size: add.artifact.size,
            });
            files::json(&journal_path(&root), &journal)?;
        }
        write_record(store, id, kind, after)?;
        storage::sync_directory(&dir)
    }
    .await;
    match result {
        Ok(()) => {
            // Commit point: removing the journal.
            let path = journal_path(&root);
            std::fs::remove_file(&path)
                .map_err(|e| Error::io("commit content transaction", &path, e))?;
            // Committed: a sync failure now must not be reported as failure.
            if let Err(e) = storage::sync_directory(&root.join(".prism")) {
                tracing::warn!(error = %e, "content committed; directory sync failed");
            }
            if let Err(e) = files::remove_owned_tree(&backup) {
                tracing::warn!(error = %e, "content committed; backup cleanup deferred");
            }
            Ok(())
        }
        Err(error) => match recover(&root) {
            Ok(_) => Err(error),
            Err(cleanup) => Err(Error::Cleanup {
                operation: error.to_string(),
                cleanup: cleanup.to_string(),
            }),
        },
    }
}

pub mod diagnostics;
pub mod policy;
pub use diagnostics::{ConflictKind, ConflictReport, Diagnostic, Explanation, Problem, explain};
pub use policy::{Allowance, Approval, Approved, DEFAULT_POLICY, Rule};

#[cfg(test)]
mod tests;
