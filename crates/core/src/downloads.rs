//! HTTPS-only streaming, verified content-addressed cache. Partial data is never
//! exposed as a completed object. SHA-1 is used only to match Mojang metadata,
//! not as a signature or proof that executable content is safe.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use reqwest::{Client, StatusCode, Url, header};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::{Semaphore, watch},
    task::JoinSet,
};

use crate::{APP_ID, Error, Result, storage};

/// `tui-mc-launcher/<version> (+<repository>)`: unique and identifying, as
/// Modrinth's API terms ask; the contact is the public project page, never
/// a personal address.
pub fn user_agent() -> String {
    match env!("CARGO_PKG_REPOSITORY") {
        "" => format!("{APP_ID}/{}", env!("CARGO_PKG_VERSION")),
        repo => format!("{APP_ID}/{} (+{repo})", env!("CARGO_PKG_VERSION")),
    }
}

pub const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ARTIFACT_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Whole-exchange deadline for bounded metadata requests (≤ 8 MiB).
const JSON_DEADLINE: Duration = Duration::from_secs(120);

#[derive(Clone)]
pub struct Cancellation {
    sender: watch::Sender<bool>,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self {
            sender: watch::channel(false).0,
        }
    }
}

impl Cancellation {
    pub fn cancel(&self) {
        self.sender.send_replace(true);
    }
    pub fn check(&self) -> Result<()> {
        if *self.sender.borrow() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
    pub async fn cancelled(&self) {
        let mut receiver = self.sender.subscribe();
        while !*receiver.borrow_and_update() {
            if receiver.changed().await.is_err() {
                break;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    pub sha1: String,
    pub size: u64,
}

/// URL prefix for content that exists only in the local verified cache:
/// installer-embedded or sandbox-generated files. Never fetched from a network.
pub const LOCAL_URL_PREFIX: &str = "prism-local:";
/// Lock file shared by cache users and taken exclusively by cleanup.
pub const CLEAN_LOCK: &str = ".prism-clean.lock";

impl Artifact {
    /// Local artifacts are verified by content hash from the cache only.
    pub fn is_local(&self) -> bool {
        self.url.starts_with(LOCAL_URL_PREFIX)
    }
    pub fn validate(&self) -> Result<()> {
        validate_sha1(&self.sha1)?;
        if self.size > MAX_ARTIFACT_BYTES {
            return Err(Error::Unsupported(
                "artifact exceeds the 4 GiB per-file safety limit",
            ));
        }
        Ok(())
    }
}

pub fn validate_sha1(hash: &str) -> Result<()> {
    if hash.len() != 40
        || !hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(Error::Invalid(
            "SHA-1 must be 40 lowercase hexadecimal characters".into(),
        ));
    }
    Ok(())
}

pub(crate) fn sha1_hex(bytes: &[u8]) -> String {
    hex_digest(&Sha1::digest(bytes))
}

fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(HEX[usize::from(byte >> 4)]));
        text.push(char::from(HEX[usize::from(byte & 15)]));
    }
    text
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    pub sha1: String,
    pub downloaded: u64,
    pub total: u64,
    pub resumed_from: u64,
    pub average_bytes_per_second: f64,
    pub remaining_seconds_estimate: Option<f64>,
}

#[derive(Debug)]
pub struct ApiResponse {
    pub status: u16,
    /// Seconds until the provider's rate-limit window resets, when supplied.
    pub reset_seconds: Option<u64>,
    pub bytes: Vec<u8>,
}

#[derive(Clone)]
pub struct DownloadManager {
    client: Client,
    root: PathBuf,
    parallelism: usize,
    slots: Arc<Semaphore>,
    /// Connection limit of API and JSON metadata requests: separate from
    /// file transfers, so a search or version list never waits behind a
    /// large download (each request still counts toward provider limits).
    api_slots: Arc<Semaphore>,
    progress: Option<watch::Sender<Option<DownloadProgress>>>,
    reporter: Option<crate::progress::Progress>,
    /// Shared Modrinth metadata cache (public API GETs only).
    metadata: Option<Arc<crate::modrinth::cache::MetadataCache>>,
    #[cfg(test)]
    allow_loopback: bool,
}

impl DownloadManager {
    pub fn new(root: PathBuf, parallelism: usize) -> Result<Self> {
        Self::build(root, parallelism, false)
    }

    fn build(root: PathBuf, parallelism: usize, test_http: bool) -> Result<Self> {
        if !(1..=16).contains(&parallelism) {
            return Err(Error::Invalid(
                "download concurrency must be between 1 and 16".into(),
            ));
        }
        if rustls::crypto::CryptoProvider::get_default().is_none()
            && rustls::crypto::ring::default_provider()
                .install_default()
                .is_err()
            && rustls::crypto::CryptoProvider::get_default().is_none()
        {
            return Err(Error::Network {
                operation: "initialize TLS",
                kind: "crypto provider unavailable",
            });
        }
        let builder = Client::builder();
        // Production: every name must resolve to public addresses, checked
        // at connect time (covers DNS rebinding between checks). Tests use
        // loopback literals, which never reach a resolver.
        let builder = if test_http {
            builder
        } else {
            builder.dns_resolver(Arc::new(PublicResolver))
        };
        let client = builder
            .user_agent(user_agent())
            .https_only(!test_http)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            // No whole-request timeout: it also bounds the body, so large
            // artifacts on slow links could never finish. Stalls are caught
            // by read_timeout; bounded JSON calls add their own deadline.
            .read_timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(parallelism)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .referer(false)
            .build()
            .map_err(|_| Error::Network {
                operation: "initialize HTTPS",
                kind: "client configuration",
            })?;
        Ok(Self {
            client,
            root,
            parallelism,
            slots: Arc::new(Semaphore::new(parallelism)),
            api_slots: Arc::new(Semaphore::new(parallelism.clamp(1, 4))),
            progress: None,
            reporter: None,
            metadata: None,
            #[cfg(test)]
            allow_loopback: test_http,
        })
    }

    pub fn with_progress(mut self, sender: watch::Sender<Option<DownloadProgress>>) -> Self {
        self.progress = Some(sender);
        self
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn reporting(mut self, reporter: crate::progress::Progress) -> Self {
        self.reporter = Some(reporter);
        self
    }
    pub fn reporter(&self) -> Option<&crate::progress::Progress> {
        self.reporter.as_ref()
    }
    /// Share a metadata cache between the API calls of this manager and of
    /// every manager given the same cache.
    pub fn with_metadata_cache(
        mut self,
        cache: Arc<crate::modrinth::cache::MetadataCache>,
    ) -> Self {
        self.metadata = Some(cache);
        self
    }
    pub fn metadata_cache(&self) -> Option<&Arc<crate::modrinth::cache::MetadataCache>> {
        self.metadata.as_ref()
    }

    /// Maven's official checksum sidecar + bounded HEAD descriptor. Never infer a
    /// checksum from downloaded executable bytes and call it upstream integrity.
    pub async fn describe(&self, url: &str, cancel: &Cancellation) -> Result<Artifact> {
        let hash = self.json_bytes(&format!("{url}.sha1"), cancel).await?;
        let sha1 = std::str::from_utf8(&hash)
            .map_err(|_| Error::Unsupported("checksum sidecar is not UTF-8"))?
            .trim()
            .to_owned();
        validate_sha1(&sha1)?;
        let response = tokio::select! {r=self.client.head(self.url(url)?).timeout(JSON_DEADLINE).send()=>r.map_err(|e|network_error("describe artifact",&e))?,() = cancel.cancelled()=>return Err(Error::Cancelled)};
        if response.status() != StatusCode::OK {
            return Err(Error::Http {
                status: response.status().as_u16(),
            });
        }
        let a = Artifact {
            url: url.into(),
            sha1,
            size: response
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok())
                .ok_or(Error::Unsupported("artifact size not supplied"))?,
        };
        a.validate()?;
        Ok(a)
    }

    pub async fn obtain(
        &self,
        artifact: &Artifact,
        offline: bool,
        cancel: &Cancellation,
    ) -> Result<PathBuf> {
        artifact.validate()?;
        cancel.check()?;
        if !offline && !artifact.is_local() {
            // Batch accounting belongs to fetch_many. Subsequent verified
            // materialization obtains must not count the same file twice.
            let mut manager = self.clone();
            manager.reporter = None;
            return manager.fetch(artifact, cancel).await;
        }
        let path = self.object_path(&artifact.sha1)?;
        if verify_file(&path, artifact, cancel).await? {
            Ok(path)
        } else {
            Err(Error::Integrity {
                path,
                reason: "offline cache object missing or corrupt; no network request made",
            })
        }
    }
    /// Import a launcher-produced file into the content-addressed cache.
    /// `origin` documents provenance (for example `neoforge/21.1.1/generated`).
    pub async fn import_local(
        &self,
        source: &Path,
        origin: &str,
        cancel: &Cancellation,
    ) -> Result<Artifact> {
        if origin.is_empty() || origin.len() > 256 || origin.chars().any(char::is_control) {
            return Err(Error::Invalid("invalid local artifact origin".into()));
        }
        let mut artifact = crate::files::fingerprint(source, cancel)?;
        artifact.url = format!("{LOCAL_URL_PREFIX}{origin}");
        artifact.validate()?;
        let path = self.object_path(&artifact.sha1)?;
        let parent = path
            .parent()
            .ok_or_else(|| Error::Invalid("cache path lacks parent".into()))?;
        storage::ensure_directory(parent)?;
        let lock = storage::FileLock::acquire(&path.with_extension("lock"))?;
        let result = async {
            reject_nonregular_destination(&path)?;
            crate::files::materialize(source, &path, &artifact, cancel).await
        }
        .await;
        lock.finish(result)?;
        Ok(artifact)
    }
    /// A shared lease on the download cache for an operation that copies
    /// files out of it after obtaining them (installs, updates, preparation).
    /// Cache cleanup takes the same lock exclusively, so it never removes a
    /// file such an operation is about to use; while cleanup runs, the
    /// operation is refused with a clear message instead of failing midway.
    pub fn cache_lease(&self) -> Result<storage::FileLock> {
        storage::ensure_directory(&self.root)?;
        match storage::FileLock::shared(&self.root.join(CLEAN_LOCK)) {
            Err(Error::Busy { .. }) => Err(Error::Invalid(
                "the download cache is being cleaned; try again in a moment (nothing was changed)"
                    .into(),
            )),
            other => other,
        }
    }
    pub fn object_path(&self, hash: &str) -> Result<PathBuf> {
        validate_sha1(hash)?;
        Ok(self.root.join("objects/sha1").join(&hash[..2]).join(hash))
    }

    fn url(&self, text: &str) -> Result<Url> {
        if text.len() > 4096 {
            return Err(Error::Invalid("download URL exceeds length limit".into()));
        }
        let url = Url::parse(text).map_err(|_| Error::Invalid("invalid download URL".into()))?;
        let allowed = url.scheme() == "https";
        #[cfg(test)]
        let allowed = allowed
            || (self.allow_loopback
                && url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1"));
        if !allowed
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::Invalid(
                "download URL must use HTTPS without credentials or fragments".into(),
            ));
        }
        #[cfg(test)]
        let loopback_ok = self.allow_loopback;
        #[cfg(not(test))]
        let loopback_ok = false;
        if crate::game_files::restricted() && crate::game_files::restricted_url(&url) {
            return Err(Error::Restricted {
                operation: "downloading Minecraft game files",
            });
        }
        if !loopback_ok && !public_host(&url) {
            return Err(Error::Invalid(
                "download URL points at a local or private network address; refused".into(),
            ));
        }
        Ok(url)
    }

    /// Send a GET, following at most [`MAX_REDIRECTS`] redirects manually:
    /// every hop is validated like the original URL (HTTPS, no
    /// credentials, public host), must go to an allow-listed download host
    /// and must not repeat. Requests carry no authentication headers, so
    /// none can be forwarded. The artifact's hash and size are verified on
    /// the final bytes exactly as without redirects.
    async fn get_following(
        &self,
        url: &Url,
        offset: u64,
        if_range: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<reqwest::Response> {
        let mut current = url.clone();
        let mut seen = BTreeSet::new();
        for hop in 0..=MAX_REDIRECTS {
            seen.insert(current.as_str().to_owned());
            let mut request = self
                .client
                .get(current.clone())
                .header(header::ACCEPT_ENCODING, "identity");
            if offset > 0 {
                request = request.header(header::RANGE, format!("bytes={offset}-"));
                // RFC 9110 If-Range: the server sends the remaining range only
                // if the representation is unchanged, else the whole new one.
                if let Some(v) = if_range {
                    request = request.header(header::IF_RANGE, v);
                }
            }
            let response = tokio::select! {
                r = request.send() => r.map_err(|e| network_error("download", &e))?,
                () = cancel.cancelled() => return Err(Error::Cancelled),
            };
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            if hop == MAX_REDIRECTS {
                return Err(Error::Invalid(format!(
                    "more than {MAX_REDIRECTS} redirects; refused"
                )));
            }
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    Error::Invalid("redirect without a valid Location; refused".into())
                })?;
            let next = current
                .join(location)
                .map_err(|_| Error::Invalid("invalid redirect target; refused".into()))?;
            let next = self.redirect_target(&current, next)?;
            if seen.contains(next.as_str()) {
                return Err(Error::Invalid("redirect loop; refused".into()));
            }
            tracing::debug!(from = %current.host_str().unwrap_or(""), to = %next.host_str().unwrap_or(""), "following verified redirect");
            current = next;
        }
        Err(Error::Invalid("redirect budget exhausted".into()))
    }

    fn redirect_target(&self, from: &Url, next: Url) -> Result<Url> {
        let next = self.url(next.as_str())?;
        if from.scheme() == "https" && next.scheme() != "https" {
            return Err(Error::Invalid("redirect downgrades HTTPS; refused".into()));
        }
        #[cfg(test)]
        if self.allow_loopback && next.host_str() == Some("127.0.0.1") {
            return Ok(next);
        }
        match next.host_str() {
            Some(h) if REDIRECT_HOSTS.contains(&h) => Ok(next),
            other => Err(Error::Invalid(format!(
                "redirect to {} is not an allowed download host; refused",
                other.unwrap_or("?")
            ))),
        }
    }

    #[cfg(test)]
    pub(crate) fn test_client(root: PathBuf, parallelism: usize) -> Result<Self> {
        Self::build(root, parallelism, true)
    }

    /// Bounded JSON cache writes share the same hash namespace as large files.
    pub fn store_bytes(&self, hash: &str, data: &[u8]) -> Result<PathBuf> {
        validate_sha1(hash)?;
        if data.len() as u64 > MAX_JSON_BYTES || sha1_hex(data) != hash {
            return Err(Error::Integrity {
                path: self.object_path(hash)?,
                reason: "JSON size or SHA-1 mismatch",
            });
        }
        let path = self.object_path(hash)?;
        let parent = path
            .parent()
            .ok_or_else(|| Error::Invalid("cache path lacks parent".into()))?;
        storage::ensure_directory(parent)?;
        let lock = storage::FileLock::acquire(&path.with_extension("lock"))?;
        lock.finish((|| {
            reject_nonregular_destination(&path)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)
                .map_err(|e| Error::io("create JSON cache temporary file", parent, e))?;
            temp.write_all(data)
                .map_err(|e| Error::io("write JSON cache", &path, e))?;
            temp.as_file()
                .sync_all()
                .map_err(|e| Error::io("sync JSON cache", &path, e))?;
            temp.persist(&path)
                .map_err(|e| Error::io("publish JSON cache", &path, e.error))?;
            storage::sync_directory(parent)?;
            Ok(path.clone())
        })())
    }

    pub async fn json_bytes(&self, url: &str, cancel: &Cancellation) -> Result<Vec<u8>> {
        let url = self.url(url)?;
        let _permit = tokio::select! {
            permit = self.api_slots.acquire() => permit.map_err(|_| Error::Cancelled)?,
            () = cancel.cancelled() => return Err(Error::Cancelled),
        };
        cancel.check()?;
        let mut response = tokio::select! {
            r = self.client.get(url).header(header::ACCEPT_ENCODING, "identity").timeout(JSON_DEADLINE).send() => r.map_err(|e| network_error("fetch JSON", &e))?,
            () = cancel.cancelled() => return Err(Error::Cancelled),
        };
        if response.status() != StatusCode::OK {
            return Err(Error::Http {
                status: response.status().as_u16(),
            });
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_JSON_BYTES)
        {
            return Err(Error::Unsupported("JSON response exceeds 8 MiB limit"));
        }
        let mut data = Vec::new();
        loop {
            let chunk = tokio::select! {
                r = response.chunk() => r.map_err(|e| network_error("read JSON", &e))?,
                () = cancel.cancelled() => return Err(Error::Cancelled),
            };
            let Some(chunk) = chunk else { break };
            if data.len() as u64 + chunk.len() as u64 > MAX_JSON_BYTES {
                return Err(Error::Unsupported("JSON response exceeds 8 MiB limit"));
            }
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }

    /// Bounded JSON API exchange that exposes the status and rate-limit reset
    /// instead of failing on non-200 responses. `body` sends a JSON POST.
    /// With a metadata cache, a cacheable GET is answered from a fresh
    /// entry, or revalidated (`If-Modified-Since` → 304) once expired, and
    /// identical requests in flight wait for one another.
    pub async fn api(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
        cancel: &Cancellation,
    ) -> Result<ApiResponse> {
        use crate::modrinth::cache::MetadataCache;
        let Some(cache) = self
            .metadata
            .as_ref()
            .filter(|_| MetadataCache::cacheable(url, body.is_some()))
        else {
            return self.api_request(url, body, None, cancel).await.map(|r| r.0);
        };
        let gate = cache.gate(url);
        let result = async {
            let _serial = tokio::select! {
                g = gate.lock() => g,
                () = cancel.cancelled() => return Err(Error::Cancelled),
            };
            if let Some(data) = cache.fresh(url) {
                return Ok(ApiResponse {
                    status: 200,
                    reset_seconds: None,
                    bytes: data.to_vec(),
                });
            }
            let since = cache.validator(url);
            let (r, last_modified) = self
                .api_request(url, None, since.as_deref(), cancel)
                .await?;
            if r.status == 304 {
                if let Some(data) = cache.revalidated(url) {
                    return Ok(ApiResponse {
                        status: 200,
                        reset_seconds: r.reset_seconds,
                        bytes: data.to_vec(),
                    });
                }
                // The entry was evicted meanwhile (dev.12 review S2): ask
                // again without a validator instead of failing on a 304.
                let (r, last_modified) = self.api_request(url, None, None, cancel).await?;
                if r.status == 200 {
                    cache.store(url, &r.bytes, last_modified);
                }
                return Ok(r);
            }
            if r.status == 200 {
                cache.store(url, &r.bytes, last_modified);
            }
            Ok(r)
        }
        .await;
        cache.release(url, gate);
        result
    }
    /// One bounded API exchange; returns the response and its
    /// `Last-Modified` header.
    async fn api_request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
        if_modified_since: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<(ApiResponse, Option<String>)> {
        let url = self.url(url)?;
        if body
            .as_ref()
            .is_some_and(|b| b.len() as u64 > MAX_JSON_BYTES)
        {
            return Err(Error::Invalid("API request body exceeds limit".into()));
        }
        let _permit = tokio::select! {
            permit = self.api_slots.acquire() => permit.map_err(|_| Error::Cancelled)?,
            () = cancel.cancelled() => return Err(Error::Cancelled),
        };
        cancel.check()?;
        let request = match body {
            Some(body) => self
                .client
                .post(url)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body),
            None => self.client.get(url),
        }
        .header(header::ACCEPT_ENCODING, "identity")
        .timeout(JSON_DEADLINE);
        let request = match if_modified_since {
            Some(v) if v.is_ascii() && !v.contains(['\r', '\n']) => {
                request.header(header::IF_MODIFIED_SINCE, v)
            }
            _ => request,
        };
        let mut response = tokio::select! {
            r = request.send() => r.map_err(|e| network_error("call API", &e))?,
            () = cancel.cancelled() => return Err(Error::Cancelled),
        };
        let status = response.status().as_u16();
        let number = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        let reset_seconds = number("x-ratelimit-reset").or_else(|| number("retry-after"));
        let last_modified = response
            .headers()
            .get(header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if status != 200 {
            return Ok((
                ApiResponse {
                    status,
                    reset_seconds,
                    bytes: Vec::new(),
                },
                last_modified,
            ));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_JSON_BYTES)
        {
            return Err(Error::Unsupported("API response exceeds 8 MiB limit"));
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = tokio::select! {
                r = response.chunk() => r.map_err(|e| network_error("read API response", &e))?,
                () = cancel.cancelled() => return Err(Error::Cancelled),
            };
            let Some(chunk) = chunk else { break };
            if bytes.len() as u64 + chunk.len() as u64 > MAX_JSON_BYTES {
                return Err(Error::Unsupported("API response exceeds 8 MiB limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((
            ApiResponse {
                status,
                reset_seconds,
                bytes,
            },
            last_modified,
        ))
    }

    pub async fn fetch(&self, artifact: &Artifact, cancel: &Cancellation) -> Result<PathBuf> {
        artifact.validate()?;
        let url = self.url(&artifact.url)?;
        let path = self.object_path(&artifact.sha1)?;
        let _permit = tokio::select! {
            permit = self.slots.acquire() => permit.map_err(|_| Error::Cancelled)?,
            () = cancel.cancelled() => return Err(Error::Cancelled),
        };
        cancel.check()?;
        let parent = path
            .parent()
            .ok_or_else(|| Error::Invalid("cache path lacks parent".into()))?;
        storage::ensure_directory(parent)?;
        let lock = storage::FileLock::acquire(&path.with_extension("lock"))?;
        let result = self.fetch_locked(artifact, url, &path, cancel).await;
        lock.finish(result)
    }

    async fn fetch_locked(
        &self,
        artifact: &Artifact,
        url: Url,
        path: &Path,
        cancel: &Cancellation,
    ) -> Result<PathBuf> {
        if verify_file(path, artifact, cancel).await? {
            if let Some(p) = &self.reporter {
                p.verified(artifact.size, true);
            }
            return Ok(path.into());
        }
        let part_path = path.with_extension("part");
        let std_file = storage::open_regular(&part_path, true)?;
        let mut part = tokio::fs::File::from_std(std_file);
        for attempt in 0..=2 {
            let mut delay = Duration::from_millis(200 << attempt);
            cancel.check()?;
            let mut offset = part
                .metadata()
                .await
                .map_err(|e| Error::io("inspect partial download", &part_path, e))?
                .len();
            if offset > artifact.size
                || (offset == artifact.size && !verify_file(&part_path, artifact, cancel).await?)
            {
                part.set_len(0)
                    .await
                    .map_err(|e| Error::io("reset invalid partial download", &part_path, e))?;
                offset = 0;
            }
            if offset == artifact.size && verify_file(&part_path, artifact, cancel).await? {
                if let Some(p) = &self.reporter {
                    p.verified(artifact.size, true);
                }
                return publish_file(part, &part_path, path).await;
            }
            let meta_path = part_path.with_extension("part.validator");
            let validator = if offset > 0 {
                read_validator(&meta_path)
            } else {
                None
            };
            if offset > 0
                && let Some(p) = &self.reporter
            {
                p.resumed(offset);
            }
            let response = match self
                .get_following(&url, offset, validator.as_deref(), cancel)
                .await
            {
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e @ Error::Invalid(_)) => return Err(e),
                other => other,
            };
            let result = match response {
                Ok(mut response) => {
                    let status = response.status();
                    if status == StatusCode::RANGE_NOT_SATISFIABLE {
                        part.set_len(0)
                            .await
                            .map_err(|e| Error::io("restart unsupported range", &part_path, e))?;
                        Err(Error::Http { status: 416 })
                    } else if status != StatusCode::OK && status != StatusCode::PARTIAL_CONTENT {
                        if let Some(value) = response.headers().get(header::RETRY_AFTER) {
                            // Do not retry earlier than the server permits. Long or
                            // HTTP-date limits are reported rather than guessed.
                            let seconds = value.to_str().ok().and_then(|v| v.parse::<u64>().ok());
                            match seconds {
                                Some(seconds) if seconds <= 30 => {
                                    delay = delay.max(Duration::from_secs(seconds))
                                }
                                _ => {
                                    return Err(Error::Http {
                                        status: status.as_u16(),
                                    });
                                }
                            }
                        }
                        Err(Error::Http {
                            status: status.as_u16(),
                        })
                    } else {
                        if status == StatusCode::PARTIAL_CONTENT {
                            let range = response
                                .headers()
                                .get(header::CONTENT_RANGE)
                                .and_then(|v| v.to_str().ok());
                            if !valid_range(range, offset, artifact.size) {
                                return Err(Error::Unsupported(
                                    "invalid Content-Range; partial data not appended",
                                ));
                            }
                        } else if offset > 0 {
                            // Range ignored, or If-Range says the remote file
                            // changed: the old prefix is discarded, never spliced.
                            part.set_len(0)
                                .await
                                .map_err(|e| Error::io("restart ignored range", &part_path, e))?;
                            offset = 0;
                        }
                        if offset == 0 {
                            write_validator(&meta_path, response.headers());
                        }
                        if response
                            .headers()
                            .get(header::CONTENT_ENCODING)
                            .is_some_and(|v| v != "identity")
                        {
                            return Err(Error::Unsupported("encoded artifact response refused"));
                        }
                        part.seek(std::io::SeekFrom::Start(offset))
                            .await
                            .map_err(|e| Error::io("seek partial download", &part_path, e))?;
                        self.stream(&mut response, &mut part, artifact, offset, cancel)
                            .await
                    }
                }
                Err(error) => Err(error),
            };
            // Flush the prefix even when the transfer fails so future calls can resume.
            part.flush()
                .await
                .map_err(|e| Error::io("flush partial download", &part_path, e))?;
            match result {
                Ok(()) => {
                    part.sync_all()
                        .await
                        .map_err(|e| Error::io("sync partial download", &part_path, e))?;
                    if verify_file(&part_path, artifact, cancel).await? {
                        if let Some(p) = &self.reporter {
                            p.verified(artifact.size, false);
                        }
                        return publish_file(part, &part_path, path).await;
                    }
                    part.set_len(0)
                        .await
                        .map_err(|e| Error::io("discard failed integrity data", &part_path, e))?;
                    return Err(Error::Integrity {
                        path: path.into(),
                        reason: "SHA-1 or size mismatch; corrupt partial data discarded",
                    });
                }
                Err(error) if attempt < 2 && retryable(&error) => {
                    tokio::select! { () = tokio::time::sleep(delay) => {}, () = cancel.cancelled() => return Err(Error::Cancelled) }
                }
                Err(error) => return Err(error),
            }
        }
        Err(Error::Unsupported("download retry budget exhausted"))
    }

    async fn stream(
        &self,
        response: &mut reqwest::Response,
        file: &mut tokio::fs::File,
        artifact: &Artifact,
        offset: u64,
        cancel: &Cancellation,
    ) -> Result<()> {
        let mut downloaded = offset;
        let start = Instant::now();
        let mut last_progress: Option<Instant> = None;
        loop {
            let chunk = tokio::select! { r = response.chunk() => r.map_err(|e| network_error("stream download", &e))?, () = cancel.cancelled() => return Err(Error::Cancelled) };
            let Some(chunk) = chunk else { break };
            if chunk.len() as u64 > artifact.size.saturating_sub(downloaded) {
                return Err(Error::Integrity {
                    path: self.object_path(&artifact.sha1)?,
                    reason: "response exceeds expected size",
                });
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| Error::io("write download", self.root(), e))?;
            downloaded += chunk.len() as u64;
            if let Some(p) = &self.reporter {
                p.transferred(chunk.len() as u64);
            }
            if let Some(progress) = &self.progress
                && (downloaded == artifact.size
                    || last_progress
                        .is_none_or(|last| last.elapsed() >= Duration::from_millis(100)))
            {
                let speed = (downloaded - offset) as f64 / start.elapsed().as_secs_f64().max(0.001);
                progress.send_replace(Some(DownloadProgress {
                    sha1: artifact.sha1.clone(),
                    downloaded,
                    total: artifact.size,
                    resumed_from: offset,
                    average_bytes_per_second: speed,
                    remaining_seconds_estimate: (speed > 0.0)
                        .then(|| (artifact.size - downloaded) as f64 / speed),
                }));
                last_progress = Some(Instant::now());
            }
        }
        if downloaded != artifact.size {
            return Err(Error::Network {
                operation: "complete download",
                kind: "truncated response",
            });
        }
        Ok(())
    }

    /// Bounded task queue, deduplicated by content hash before any I/O.
    pub async fn fetch_many(
        &self,
        artifacts: Vec<Artifact>,
        cancel: &Cancellation,
    ) -> Result<Vec<PathBuf>> {
        cancel.check()?;
        let mut unique = BTreeMap::<String, Artifact>::new();
        for artifact in artifacts {
            artifact.validate()?;
            if artifact.is_local() {
                // Generated/embedded content cannot be downloaded; it must already
                // be present and intact in the content-addressed cache.
                let path = self.object_path(&artifact.sha1)?;
                if !verify_file(&path, &artifact, cancel).await? {
                    return Err(Error::Integrity {
                        path,
                        reason: "locally generated loader file missing or corrupt; reinstall the loader",
                    });
                }
                if let Some(p) = &self.reporter {
                    p.verified(0, true);
                }
                continue;
            }
            self.url(&artifact.url)?;
            if unique
                .get(&artifact.sha1)
                .is_some_and(|previous| previous.size != artifact.size)
            {
                return Err(Error::Invalid(
                    "same content hash has contradictory sizes".into(),
                ));
            }
            unique.entry(artifact.sha1.clone()).or_insert(artifact);
        }
        if let Some(p) = &self.reporter {
            p.begin(
                "Download / cache verification",
                unique.len() as u64,
                Some(unique.values().map(|a| a.size).sum()),
            );
        }
        let mut pending = unique.into_values();
        let mut tasks = JoinSet::new();
        let group = Cancellation::default();
        let mut paths = Vec::new();
        loop {
            while tasks.len() < self.parallelism {
                let Some(artifact) = pending.next() else {
                    break;
                };
                let manager = self.clone();
                let parent = cancel.clone();
                let child = group.clone();
                tasks.spawn(async move {
                    let future = manager.fetch(&artifact, &child);
                    tokio::pin!(future);
                    tokio::select! {
                        result = &mut future => result,
                        () = parent.cancelled() => { child.cancel(); future.await }
                    }
                });
            }
            let Some(result) = tasks.join_next().await else {
                break;
            };
            match result.unwrap_or(Err(Error::Unsupported(
                "download worker terminated unexpectedly",
            ))) {
                Ok(path) => paths.push(path),
                Err(error) => {
                    group.cancel();
                    // Cooperative cancellation drains writes/flushes/unlocks;
                    // aborting an async filesystem write could race the next caller.
                    let mut cleanup_errors = Vec::new();
                    while let Some(result) = tasks.join_next().await {
                        match result {
                            Ok(Ok(_)) | Ok(Err(Error::Cancelled)) => {}
                            Ok(Err(error)) => cleanup_errors.push(error.to_string()),
                            Err(_) => cleanup_errors
                                .push("download worker terminated during cancellation".into()),
                        }
                    }
                    if !cleanup_errors.is_empty() {
                        return Err(Error::Cleanup {
                            operation: error.to_string(),
                            cleanup: cleanup_errors.join("; "),
                        });
                    }
                    return Err(error);
                }
            }
        }
        paths.sort();
        if let Some(p) = &self.reporter {
            p.finish();
        }
        Ok(paths)
    }
}

pub(crate) fn reject_nonregular_destination(path: &Path) -> Result<()> {
    match storage::open_regular(path, false) {
        Ok(_) => Ok(()),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub async fn verify_file(path: &Path, artifact: &Artifact, cancel: &Cancellation) -> Result<bool> {
    cancel.check()?;
    let file = match storage::open_regular(path, false) {
        Ok(file) => file,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    if file
        .metadata()
        .map_err(|e| Error::io("inspect cached file", path, e))?
        .len()
        != artifact.size
    {
        return Ok(false);
    }
    let mut file = tokio::fs::File::from_std(file);
    let mut hasher = Sha1::new();
    // Keep large buffers off nested async-future stacks (prepare -> obtain ->
    // fetch -> verify otherwise multiplies inline 64 KiB arrays).
    let mut buffer = vec![0; 64 * 1024].into_boxed_slice();
    let mut total = 0u64;
    loop {
        cancel.check()?;
        let count = file
            .read(&mut buffer)
            .await
            .map_err(|e| Error::io("hash cached file", path, e))?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > artifact.size {
            return Ok(false);
        }
        hasher.update(&buffer[..count]);
    }
    Ok(total == artifact.size && hex_digest(&hasher.finalize()) == artifact.sha1)
}

/// Strong ETag (preferred) or Last-Modified of a full response, kept next
/// to the partial file so a later resume can send `If-Range`.
fn write_validator(path: &Path, headers: &header::HeaderMap) {
    let v = headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .filter(|e| !e.starts_with("W/"))
        .or_else(|| {
            headers
                .get(header::LAST_MODIFIED)
                .and_then(|v| v.to_str().ok())
        });
    match v.filter(|v| v.len() <= 256 && v.bytes().all(|b| (0x20..0x7f).contains(&b))) {
        Some(v) => {
            let _ = std::fs::write(path, v);
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}
fn read_validator(path: &Path) -> Option<String> {
    let v = std::fs::read_to_string(path).ok()?;
    (v.len() <= 256 && v.bytes().all(|b| (0x20..0x7f).contains(&b))).then_some(v)
}

async fn publish_file(file: tokio::fs::File, part: &Path, destination: &Path) -> Result<PathBuf> {
    let _ = std::fs::remove_file(part.with_extension("part.validator"));
    file.sync_all()
        .await
        .map_err(|e| Error::io("sync verified download", part, e))?;
    drop(file);
    // Replacement is limited to launcher-owned cache objects, under the hash lock.
    tokio::fs::rename(part, destination)
        .await
        .map_err(|e| Error::io("publish verified cache object", destination, e))?;
    if let Some(parent) = destination.parent() {
        storage::sync_directory(parent)?;
    }
    Ok(destination.into())
}

fn valid_range(value: Option<&str>, start: u64, total: u64) -> bool {
    let expected = format!("bytes {start}-{}/{total}", total.saturating_sub(1));
    value == Some(expected.as_str()) && start < total
}

/// Redirect budget for artifact downloads.
pub const MAX_REDIRECTS: usize = 5;
/// Hosts a download may be redirected to (GitHub/GitLab release storage and
/// the Modrinth CDN). The original URL is checked by its own policy.
pub const REDIRECT_HOSTS: &[&str] = &[
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
    "raw.githubusercontent.com",
    "codeload.github.com",
    "gitlab.com",
    "cdn.modrinth.com",
];

/// True for addresses on the public Internet (not loopback, private,
/// link-local, CGNAT, unique-local, multicast, documentation, benchmark or
/// unspecified ranges; IPv4-mapped/compatible IPv6 is checked as IPv4).
pub fn is_public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_unspecified()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || o[0] >= 240
                || (o[0] == 192 && o[1] == 0 && o[2] == 0))
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x64 && s[1] == 0xff9b)
                // 64:ff9b:1::/48 (local-use NAT64), fec0::/10 (site-local),
                // Teredo 2001::/32 (tunnels to arbitrary IPv4).
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
                || (s[0] & 0xffc0) == 0xfec0
                || (s[0] == 0x2001 && s[1] == 0)
                // 6to4 2002::/16 embeds an IPv4 address: judge that one.
                || (s[0] == 0x2002 && !is_public(IpAddr::V4(std::net::Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8))))
                || s[..6] == [0, 0, 0, 0, 0, 0])
        }
    }
}
fn public_host(url: &Url) -> bool {
    let Some(h) = url.host_str() else {
        return false;
    };
    let bare = h.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        return is_public(ip);
    }
    let d = h.trim_end_matches('.').to_ascii_lowercase();
    !(d == "localhost"
        || d.ends_with(".localhost")
        || d.ends_with(".local")
        || d.ends_with(".internal")
        || !d.contains('.'))
}

/// DNS resolution that only yields public addresses.
struct PublicResolver;
impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<std::net::SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let public: Vec<std::net::SocketAddr> =
                addrs.into_iter().filter(|a| is_public(a.ip())).collect();
            if public.is_empty() {
                return Err(
                    format!("{host} resolves only to local or private addresses; refused").into(),
                );
            }
            Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn retryable(error: &Error) -> bool {
    matches!(
        error,
        Error::Network { .. }
            | Error::Http {
                status: 408 | 416 | 429 | 500..=599
            }
    )
}
fn network_error(operation: &'static str, error: &reqwest::Error) -> Error {
    Error::Network {
        operation,
        kind: if error.is_timeout() {
            "timeout"
        } else if error.is_connect() {
            "connection"
        } else {
            "transport"
        },
    }
}

#[cfg(test)]
mod tests;
