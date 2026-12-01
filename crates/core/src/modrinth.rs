//! Official Modrinth API v2 provider.
//!
//! Contracts verified live 2026-11-29: `GET /v2/search` (facets JSON),
//! `GET /v2/project/{id|slug}`, `GET /v2/projects?ids=[..]`,
//! `GET /v2/project/{id}/version?loaders=[..]&game_versions=[..]`,
//! `GET /v2/version/{id}`. Files carry `sha1`/`sha512` and are served from
//! `cdn.modrinth.com`; 300 requests/minute with `X-Ratelimit-*` headers. The
//! shared client sends `User-Agent: tui-mc-launcher/<version> (+<repository>)` and refuses
//! redirects. A 429 response waits for the advertised reset (at most 60 s,
//! cancellable) and retries once. Downloaded content is untrusted: verified by
//! size, SHA-1 and SHA-512 and copied, never executed or opened as code.
use crate::{
    Error, Result,
    downloads::{Artifact, Cancellation, DownloadManager},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const API: &str = "https://api.modrinth.com/v2";
pub const CDN_HOST: &str = "cdn.modrinth.com";
const MAX_RATE_LIMIT_WAIT: u64 = 60;
const MAX_BATCH: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub project_type: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub client_side: String,
    #[serde(default)]
    pub server_side: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub date_modified: String,
    #[serde(default)]
    pub categories: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct License {
    pub id: String,
    #[serde(default)]
    pub url: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub project_type: String,
    #[serde(default)]
    pub client_side: String,
    #[serde(default)]
    pub server_side: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub game_versions: Vec<String>,
    pub license: Option<License>,
    #[serde(default)]
    pub team: String,
    #[serde(default)]
    pub updated: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hashes {
    pub sha1: String,
    pub sha512: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionFile {
    pub url: String,
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    pub size: u64,
    pub hashes: Hashes,
    /// `required-resource-pack` / `optional-resource-pack` for resource-pack
    /// side files; `None` for ordinary files.
    #[serde(default)]
    pub file_type: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dependency {
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
    pub dependency_type: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub version_number: String,
    pub version_type: String,
    pub loaders: Vec<String>,
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub date_published: String,
    #[serde(default)]
    pub changelog: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub status: Option<String>,
}

impl Version {
    /// The primary file, else the first one (Modrinth's documented fallback).
    pub fn primary_file(&self) -> Option<&VersionFile> {
        self.files
            .iter()
            .find(|f| f.primary)
            .or_else(|| self.files.first())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}
impl Sort {
    fn index(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Downloads => "downloads",
            Self::Follows => "follows",
            Self::Newest => "newest",
            Self::Updated => "updated",
        }
    }
}
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub text: String,
    pub project_type: Option<String>,
    pub minecraft: Option<String>,
    pub loader: Option<String>,
    pub category: Option<String>,
    pub sort: Sort,
    pub limit: u8,
    pub offset: u32,
}

/// Provider interface shared by every content kind. Modrinth is the only
/// implementation; CurseForge requires an approved API key (see
/// docs/CURSEFORGE.md) and stays disabled. Tests use an in-memory catalog.
pub trait ContentProvider: Sync {
    fn id(&self) -> &'static str;
    fn search(
        &self,
        query: &SearchQuery,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Vec<ProjectSummary>>> + Send;
    fn project(
        &self,
        id: &str,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Project>> + Send;
    fn projects(
        &self,
        ids: &[String],
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Vec<Project>>> + Send;
    /// Versions compatible with every given filter (re-checked locally).
    fn versions(
        &self,
        id: &str,
        minecraft: Option<&str>,
        loaders: &[String],
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Vec<Version>>> + Send;
    fn version(
        &self,
        id: &str,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Version>> + Send;
    /// Several versions by id (batched where supported). Unknown ids are
    /// omitted. The default fetches them one by one.
    fn versions_by_id(
        &self,
        ids: &[String],
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Vec<Version>>> + Send {
        async move {
            let mut out = Vec::new();
            for id in ids {
                if let Ok(v) = self.version(id, cancel).await {
                    out.push(v);
                }
            }
            Ok(out)
        }
    }
    /// Newest version per file hash (SHA-1) allowed by the filters, in one
    /// request where the provider supports it. The default returns nothing,
    /// so callers fall back to per-project `versions`.
    fn latest_versions(
        &self,
        hashes: &[String],
        loaders: &[String],
        minecraft: &str,
        version_types: &[String],
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<std::collections::BTreeMap<String, Version>>> + Send
    {
        let _ = (hashes, loaders, minecraft, version_types, cancel);
        async { Ok(std::collections::BTreeMap::new()) }
    }
    /// Convert a provider file into a verified-cache artifact, refusing
    /// unexpected hosts, names and malformed hashes.
    fn artifact(&self, file: &VersionFile, extension: &str) -> Result<Artifact>;
}

pub mod cache;

pub struct Modrinth {
    pub downloads: DownloadManager,
}

pub fn identifier(text: &str) -> Result<()> {
    // A leading dot would allow `.`/`..` URL path segments.
    if text.is_empty()
        || text.len() > 64
        || text.starts_with('.')
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(Error::Invalid(
            "invalid Modrinth project/version identifier".into(),
        ));
    }
    Ok(())
}
fn facet_value(text: &str) -> Result<&str> {
    if text.is_empty()
        || text.len() > 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    {
        return Err(Error::Invalid("invalid search filter value".into()));
    }
    Ok(text)
}
/// Percent-encode a query component (RFC 3986 unreserved kept).
fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
fn json_list(items: &[String]) -> Result<String> {
    serde_json::to_string(items).map_err(|_| Error::Unsupported("list serialization failed"))
}

/// Validate a downloadable file: official CDN over HTTPS, a plain safe file
/// name with the expected extension, and well-formed SHA-1 and SHA-512.
pub fn cdn_artifact(file: &VersionFile, extension: &str) -> Result<Artifact> {
    safe_filename(&file.filename, extension)?;
    let url = reqwest::Url::parse(&file.url).map_err(|_| Error::Unsupported("invalid file URL"))?;
    if url.scheme() != "https" || url.host_str() != Some(CDN_HOST) || url.port().is_some() {
        return Err(Error::Unsupported(
            "file is not served by the official Modrinth CDN",
        ));
    }
    validate_sha512(&file.hashes.sha512)?;
    let artifact = Artifact {
        url: file.url.clone(),
        sha1: file.hashes.sha1.to_ascii_lowercase(),
        size: file.size,
    };
    artifact.validate()?;
    Ok(artifact)
}
pub fn validate_sha512(hash: &str) -> Result<()> {
    if hash.len() != 128 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Unsupported("SHA-512 missing or malformed"));
    }
    Ok(())
}
/// A single portable file name (no directories, not hidden, bounded) with
/// the given extension.
pub fn safe_filename(name: &str, extension: &str) -> Result<()> {
    crate::minecraft::safe_relative_path(name)?;
    if name.contains('/')
        || name.contains('\\')
        || !name.to_ascii_lowercase().ends_with(extension)
        || name.len() > 200
        || name.starts_with('.')
        || name.chars().any(char::is_control)
    {
        return Err(Error::Unsupported(
            "unsafe file name or unexpected extension",
        ));
    }
    Ok(())
}

/// Parse `https://cdn.modrinth.com/data/{project}/versions/{version}/{file}`.
pub fn cdn_ids(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://cdn.modrinth.com/data/")?;
    let mut parts = rest.split('/');
    let project = parts.next()?;
    if parts.next()? != "versions" {
        return None;
    }
    let version = parts.next()?;
    parts.next()?;
    (identifier(project).is_ok() && identifier(version).is_ok())
        .then(|| (project.to_owned(), version.to_owned()))
}

impl Modrinth {
    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        cancel: &Cancellation,
    ) -> Result<T> {
        let mut retried = false;
        loop {
            let response = self.downloads.api(url, None, cancel).await?;
            match response.status {
                200 => {
                    return serde_json::from_slice(&response.bytes).map_err(|_| {
                        // Never keep a body that does not parse.
                        if let Some(c) = self.downloads.metadata_cache() {
                            c.remove(url);
                        }
                        Error::Unsupported("unexpected Modrinth API response shape")
                    });
                }
                429 if !retried => {
                    let wait = response.reset_seconds.unwrap_or(MAX_RATE_LIMIT_WAIT);
                    if wait > MAX_RATE_LIMIT_WAIT {
                        return Err(rate_limited());
                    }
                    tracing::warn!(wait, "Modrinth rate limit reached; waiting once");
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_secs(wait.max(1))) => {}
                        () = cancel.cancelled() => return Err(Error::Cancelled),
                    }
                    retried = true;
                }
                429 => return Err(rate_limited()),
                404 => {
                    return Err(Error::Invalid(
                        "Modrinth project or version not found".into(),
                    ));
                }
                status => return Err(Error::Http { status }),
            }
        }
    }
    pub(crate) fn search_url(query: &SearchQuery) -> Result<String> {
        if query.text.len() > 256 || query.text.chars().any(char::is_control) {
            return Err(Error::Invalid("invalid search text".into()));
        }
        let mut facets: Vec<Vec<String>> = Vec::new();
        if let Some(t) = &query.project_type {
            facets.push(vec![format!("project_type:{}", facet_value(t)?)]);
        }
        if let Some(l) = &query.loader {
            facets.push(vec![format!("categories:{}", facet_value(l)?)]);
        }
        if let Some(c) = &query.category {
            facets.push(vec![format!("categories:{}", facet_value(c)?)]);
        }
        if let Some(v) = &query.minecraft {
            facets.push(vec![format!("versions:{}", facet_value(v)?)]);
        }
        let mut url = format!(
            "{API}/search?query={}&limit={}&index={}",
            encode(&query.text),
            query.limit.clamp(1, 100),
            query.sort.index()
        );
        if query.offset > 0 {
            url.push_str(&format!("&offset={}", query.offset.min(10_000)));
        }
        if !facets.is_empty() {
            let json = serde_json::to_string(&facets)
                .map_err(|_| Error::Unsupported("facet serialization failed"))?;
            url.push_str(&format!("&facets={}", encode(&json)));
        }
        Ok(url)
    }
    pub(crate) fn versions_url(
        id: &str,
        minecraft: Option<&str>,
        loaders: &[String],
    ) -> Result<String> {
        identifier(id)?;
        let mut url = format!("{API}/project/{id}/version?include_changelog=false");
        if !loaders.is_empty() {
            for l in loaders {
                facet_value(l)?;
            }
            url.push_str(&format!("&loaders={}", encode(&json_list(loaders)?)));
        }
        if let Some(v) = minecraft {
            url.push_str(&format!(
                "&game_versions={}",
                encode(&json_list(&[facet_value(v)?.to_owned()])?)
            ));
        }
        Ok(url)
    }
}
impl Modrinth {
    /// Identify files by SHA-1 (`POST /v2/version_files`). Only hashes are
    /// sent, and only when the user asks (`scan --identify`).
    pub async fn identify(
        &self,
        sha1s: &[String],
        cancel: &Cancellation,
    ) -> Result<std::collections::BTreeMap<String, Version>> {
        let mut out = std::collections::BTreeMap::new();
        for chunk in sha1s.chunks(MAX_BATCH) {
            for h in chunk {
                crate::downloads::validate_sha1(h)?;
            }
            let body =
                serde_json::to_vec(&serde_json::json!({"hashes": chunk, "algorithm": "sha1"}))
                    .map_err(|_| Error::Unsupported("request serialization failed"))?;
            let response = self
                .downloads
                .api(&format!("{API}/version_files"), Some(body), cancel)
                .await?;
            match response.status {
                200 => {}
                429 => return Err(rate_limited()),
                status => return Err(Error::Http { status }),
            }
            let map: std::collections::BTreeMap<String, Version> =
                serde_json::from_slice(&response.bytes)
                    .map_err(|_| Error::Unsupported("unexpected Modrinth API response shape"))?;
            out.extend(map);
        }
        Ok(out)
    }
}

fn rate_limited() -> Error {
    Error::Invalid("Modrinth rate limit reached (300 requests/minute); retry in a minute".into())
}

/// Local re-check: never trust server-side filtering alone.
pub fn compatible(version: &Version, minecraft: Option<&str>, loaders: &[String]) -> bool {
    minecraft.is_none_or(|mc| version.game_versions.iter().any(|g| g == mc))
        && (loaders.is_empty() || version.loaders.iter().any(|l| loaders.contains(l)))
}

impl ContentProvider for Modrinth {
    fn id(&self) -> &'static str {
        "modrinth"
    }
    async fn search(
        &self,
        query: &SearchQuery,
        cancel: &Cancellation,
    ) -> Result<Vec<ProjectSummary>> {
        #[derive(Deserialize)]
        struct Response {
            hits: Vec<ProjectSummary>,
        }
        let response: Response = self.get(&Self::search_url(query)?, cancel).await?;
        Ok(response.hits)
    }
    async fn project(&self, id: &str, cancel: &Cancellation) -> Result<Project> {
        identifier(id)?;
        self.get(&format!("{API}/project/{id}"), cancel).await
    }
    async fn projects(&self, ids: &[String], cancel: &Cancellation) -> Result<Vec<Project>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(MAX_BATCH) {
            for id in chunk {
                identifier(id)?;
            }
            let url = format!("{API}/projects?ids={}", encode(&json_list(chunk)?));
            out.extend(self.get::<Vec<Project>>(&url, cancel).await?);
        }
        Ok(out)
    }
    async fn versions(
        &self,
        id: &str,
        minecraft: Option<&str>,
        loaders: &[String],
        cancel: &Cancellation,
    ) -> Result<Vec<Version>> {
        let versions: Vec<Version> = self
            .get(&Self::versions_url(id, minecraft, loaders)?, cancel)
            .await?;
        Ok(versions
            .into_iter()
            .filter(|v| compatible(v, minecraft, loaders))
            .collect())
    }
    async fn version(&self, id: &str, cancel: &Cancellation) -> Result<Version> {
        identifier(id)?;
        self.get(&format!("{API}/version/{id}"), cancel).await
    }
    fn artifact(&self, file: &VersionFile, extension: &str) -> Result<Artifact> {
        cdn_artifact(file, extension)
    }
    async fn versions_by_id(&self, ids: &[String], cancel: &Cancellation) -> Result<Vec<Version>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(MAX_BATCH) {
            for id in chunk {
                identifier(id)?;
            }
            let url = format!("{API}/versions?ids={}", encode(&json_list(chunk)?));
            out.extend(self.get::<Vec<Version>>(&url, cancel).await?);
        }
        Ok(out)
    }
    async fn latest_versions(
        &self,
        hashes: &[String],
        loaders: &[String],
        minecraft: &str,
        version_types: &[String],
        cancel: &Cancellation,
    ) -> Result<std::collections::BTreeMap<String, Version>> {
        let mut out = std::collections::BTreeMap::new();
        facet_value(minecraft)?;
        for l in loaders.iter().chain(version_types) {
            facet_value(l)?;
        }
        for chunk in hashes.chunks(MAX_BATCH) {
            for h in chunk {
                crate::downloads::validate_sha1(h)?;
            }
            let body = serde_json::to_vec(&serde_json::json!({
                "hashes": chunk, "algorithm": "sha1", "loaders": loaders,
                "game_versions": [minecraft], "version_types": version_types,
            }))
            .map_err(|_| Error::Unsupported("request serialization failed"))?;
            let r = self
                .downloads
                .api(&format!("{API}/version_files/update"), Some(body), cancel)
                .await?;
            match r.status {
                200 => {}
                429 => return Err(rate_limited()),
                status => return Err(Error::Http { status }),
            }
            let map: std::collections::BTreeMap<String, Version> = serde_json::from_slice(&r.bytes)
                .map_err(|_| Error::Unsupported("unexpected Modrinth API response shape"))?;
            out.extend(map);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_urls_encode_filters_and_reject_injection() -> Result<()> {
        let url = Modrinth::search_url(&SearchQuery {
            text: "sodium & co".into(),
            project_type: Some("mod".into()),
            loader: Some("fabric".into()),
            minecraft: Some("1.20.1".into()),
            sort: Sort::Downloads,
            limit: 5,
            ..SearchQuery::default()
        })?;
        assert_eq!(
            url,
            "https://api.modrinth.com/v2/search?query=sodium%20%26%20co&limit=5&index=downloads&facets=%5B%5B%22project_type%3Amod%22%5D%2C%5B%22categories%3Afabric%22%5D%2C%5B%22versions%3A1.20.1%22%5D%5D"
        );
        let bad = SearchQuery {
            text: "x".into(),
            loader: Some("fabric\"],[\"x".into()),
            ..SearchQuery::default()
        };
        assert!(Modrinth::search_url(&bad).is_err());
        assert!(identifier("../etc").is_err());
        // dev.5 accepted `..`, letting `/v2/project/..` normalize to another endpoint.
        assert!(identifier("..").is_err());
        assert!(identifier(".").is_err());
        assert!(identifier("AANobbMI").is_ok());
        assert!(identifier("fabric-api").is_ok());
        assert_eq!(
            Modrinth::versions_url("iris", Some("1.20.1"), &["quilt".into(), "fabric".into()])?,
            "https://api.modrinth.com/v2/project/iris/version?include_changelog=false&loaders=%5B%22quilt%22%2C%22fabric%22%5D&game_versions=%5B%221.20.1%22%5D"
        );
        assert!(Modrinth::versions_url("iris", None, &["a\"]".into()]).is_err());
        Ok(())
    }
    #[test]
    fn files_must_be_official_cdn_with_hashes_and_expected_extension() {
        let file = |url: &str, name: &str, sha512: &str| VersionFile {
            url: url.into(),
            filename: name.into(),
            primary: true,
            size: 10,
            hashes: Hashes {
                sha1: "0123456789abcdef0123456789abcdef01234567".into(),
                sha512: sha512.into(),
            },
            file_type: None,
        };
        let h = "a".repeat(128);
        assert!(
            cdn_artifact(
                &file("https://cdn.modrinth.com/data/x/a.jar", "a.jar", &h),
                ".jar"
            )
            .is_ok()
        );
        assert!(
            cdn_artifact(
                &file("https://cdn.modrinth.com/data/x/a.zip", "a.zip", &h),
                ".zip"
            )
            .is_ok()
        );
        for (bad, ext) in [
            (file("https://evil.example/a.jar", "a.jar", &h), ".jar"),
            (file("http://cdn.modrinth.com/a.jar", "a.jar", &h), ".jar"),
            (
                file("https://cdn.modrinth.com:8443/a.jar", "a.jar", &h),
                ".jar",
            ),
            (
                file("https://cdn.modrinth.com/a.jar", "../a.jar", &h),
                ".jar",
            ),
            (file("https://cdn.modrinth.com/a.jar", "a.sh", &h), ".jar"),
            (file("https://cdn.modrinth.com/a.jar", "a.jar", &h), ".zip"),
            (
                file("https://cdn.modrinth.com/a.jar", ".hidden.jar", &h),
                ".jar",
            ),
            (
                file("https://cdn.modrinth.com/a.jar", "a\\b.jar", &h),
                ".jar",
            ),
            (
                file("https://cdn.modrinth.com/a.jar", "a.jar", "short"),
                ".jar",
            ),
        ] {
            assert!(cdn_artifact(&bad, ext).is_err(), "{}", bad.filename);
        }
    }
    #[test]
    fn cdn_urls_yield_project_and_version_ids() {
        assert_eq!(
            cdn_ids("https://cdn.modrinth.com/data/AANobbMI/versions/ryOMVRuG/sodium.jar"),
            Some(("AANobbMI".into(), "ryOMVRuG".into()))
        );
        assert_eq!(
            cdn_ids("https://cdn.modrinth.com/data/../versions/x/y"),
            None
        );
        assert_eq!(cdn_ids("https://github.com/a/b"), None);
    }
}
