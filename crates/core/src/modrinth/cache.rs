//! Shared, memory-only Modrinth metadata cache.
//!
//! Keys are full GET URLs of the public Modrinth API (search, projects,
//! version lists, versions); POST requests (hash identification) and every
//! other host are never cached, so nothing sensitive is stored. Entries
//! are fresh for `ttl`; after that the next request revalidates with
//! `If-Modified-Since` (Modrinth sends `Last-Modified` and answers 304; it
//! sends no ETag) and a 304 refreshes the entry without a body. Memory is
//! bounded by bytes and entries (least recently used evicted first).
//! Identical requests in flight at the same time are de-duplicated: the
//! second waits for the first and reuses its answer.
//!
//! Cached metadata only chooses versions: every downloaded file is still
//! verified against its SHA-512/SHA-1, and plans keep their fingerprints
//! and approval checks, so stale metadata can never bypass verification.
//! A persistent cache was measured as not worthwhile (see docs/BENCHMARKS.md).
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub const API_PREFIX: &str = "https://api.modrinth.com/";
pub const DEFAULT_TTL: Duration = Duration::from_secs(600);
pub const DEFAULT_MAX_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_MAX_ENTRIES: usize = 2048;

struct Entry {
    data: Arc<[u8]>,
    fetched: Instant,
    last_modified: Option<String>,
    used: u64,
}
#[derive(Default)]
struct Inner {
    map: HashMap<String, Entry>,
    bytes: usize,
    tick: u64,
    hits: u64,
    misses: u64,
    revalidated: u64,
    evicted: u64,
    gates: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

pub struct MetadataCache {
    inner: Mutex<Inner>,
    pub ttl: Duration,
    pub max_bytes: usize,
    pub max_entries: usize,
}
impl Default for MetadataCache {
    fn default() -> Self {
        Self::new(DEFAULT_TTL, DEFAULT_MAX_BYTES, DEFAULT_MAX_ENTRIES)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    pub entries: usize,
    pub bytes: usize,
    pub hits: u64,
    pub misses: u64,
    pub revalidated: u64,
    pub evicted: u64,
    pub ttl_secs: u64,
}

impl MetadataCache {
    pub fn new(ttl: Duration, max_bytes: usize, max_entries: usize) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            ttl,
            max_bytes,
            max_entries: max_entries.max(1),
        }
    }
    /// Whether a request may use the cache (public Modrinth API GET only).
    pub fn cacheable(url: &str, post: bool) -> bool {
        !post && url.starts_with(API_PREFIX) && !url.contains('@')
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic while holding the lock cannot leave the map inconsistent
        // (every update is a single insert/remove), so poisoning is ignored.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// The per-URL gate serializing identical requests.
    pub fn gate(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.lock().gates.entry(key.to_owned()).or_default().clone()
    }
    /// Forget a gate nobody else is waiting on (keeps the map bounded).
    pub fn release(&self, key: &str, gate: Arc<tokio::sync::Mutex<()>>) {
        let mut i = self.lock();
        // Ours plus the map's reference: nobody else holds it.
        if Arc::strong_count(&gate) <= 2 {
            i.gates.remove(key);
        }
    }
    /// A fresh entry (counted as a hit), or `None` (counted as a miss).
    pub fn fresh(&self, key: &str) -> Option<Arc<[u8]>> {
        let mut i = self.lock();
        i.tick += 1;
        let tick = i.tick;
        let ttl = self.ttl;
        let found = i.map.get_mut(key).and_then(|e| {
            (e.fetched.elapsed() < ttl).then(|| {
                e.used = tick;
                e.data.clone()
            })
        });
        if found.is_some() {
            i.hits += 1;
        } else {
            i.misses += 1;
        }
        found
    }
    /// The `Last-Modified` of an expired entry (to revalidate it).
    pub fn validator(&self, key: &str) -> Option<String> {
        self.lock()
            .map
            .get(key)
            .and_then(|e| e.last_modified.clone())
    }
    /// The server answered 304: the stored body is current again.
    pub fn revalidated(&self, key: &str) -> Option<Arc<[u8]>> {
        let mut i = self.lock();
        i.tick += 1;
        let tick = i.tick;
        let data = i.map.get_mut(key).map(|e| {
            e.fetched = Instant::now();
            e.used = tick;
            e.data.clone()
        });
        if data.is_some() {
            i.revalidated += 1;
        }
        data
    }
    pub fn store(&self, key: &str, data: &[u8], last_modified: Option<String>) {
        // One response may use at most an eighth of the budget.
        if data.len() > self.max_bytes / 8 {
            return;
        }
        let mut i = self.lock();
        i.tick += 1;
        let tick = i.tick;
        if let Some(old) = i.map.remove(key) {
            i.bytes -= old.data.len();
        }
        i.bytes += data.len();
        i.map.insert(
            key.to_owned(),
            Entry {
                data: Arc::from(data),
                fetched: Instant::now(),
                last_modified: last_modified.filter(|v| v.len() < 100 && v.is_ascii()),
                used: tick,
            },
        );
        while i.bytes > self.max_bytes || i.map.len() > self.max_entries {
            let Some(oldest) = i
                .map
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(e) = i.map.remove(&oldest) {
                i.bytes -= e.data.len();
                i.evicted += 1;
            }
        }
    }
    /// Drop one entry (its body did not parse).
    pub fn remove(&self, key: &str) {
        let mut i = self.lock();
        if let Some(e) = i.map.remove(key) {
            i.bytes -= e.data.len();
        }
    }
    pub fn clear(&self) {
        let mut i = self.lock();
        i.map.clear();
        i.bytes = 0;
    }
    pub fn stats(&self) -> Stats {
        let i = self.lock();
        Stats {
            entries: i.map.len(),
            bytes: i.bytes,
            hits: i.hits,
            misses: i.misses,
            revalidated: i.revalidated,
            evicted: i.evicted,
            ttl_secs: self.ttl.as_secs(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_modrinth_gets_are_cacheable() {
        assert!(MetadataCache::cacheable(
            "https://api.modrinth.com/v2/project/sodium",
            false
        ));
        assert!(!MetadataCache::cacheable(
            "https://api.modrinth.com/v2/version_files",
            true
        ));
        assert!(!MetadataCache::cacheable(
            "https://login.live.com/oauth20_token.srf",
            false
        ));
        assert!(!MetadataCache::cacheable(
            "https://api.modrinth.com@evil.example/x",
            false
        ));
    }

    #[test]
    fn entries_expire_revalidate_and_stay_bounded() {
        let c = MetadataCache::new(Duration::from_millis(30), 1000, 3);
        let k = "https://api.modrinth.com/v2/project/a";
        assert!(c.fresh(k).is_none());
        c.store(
            k,
            b"{\"a\":1}",
            Some("Mon, 30 Nov 2026 14:25:29 GMT".into()),
        );
        assert_eq!(c.fresh(k).as_deref(), Some(&b"{\"a\":1}"[..]));
        std::thread::sleep(Duration::from_millis(40));
        assert!(c.fresh(k).is_none(), "expired");
        assert_eq!(
            c.validator(k).as_deref(),
            Some("Mon, 30 Nov 2026 14:25:29 GMT")
        );
        assert!(c.revalidated(k).is_some());
        assert!(c.fresh(k).is_some(), "fresh again after a 304");
        // Bounded by entries (LRU) and bytes; oversized bodies are skipped.
        for n in 0..5 {
            c.store(&format!("{k}{n}"), &[b'x'; 50], None);
        }
        let s = c.stats();
        assert!(s.entries <= 3 && s.bytes <= 1000, "{s:?}");
        assert!(s.evicted >= 3);
        c.store("https://api.modrinth.com/big", &[b'x'; 200], None);
        assert!(c.fresh("https://api.modrinth.com/big").is_none());
        c.clear();
        assert_eq!(c.stats().entries, 0);
        assert_eq!(c.stats().bytes, 0);
    }

    #[tokio::test]
    async fn identical_concurrent_requests_share_one_gate() -> Result<(), Box<dyn std::error::Error>>
    {
        let c = Arc::new(MetadataCache::default());
        let k = "https://api.modrinth.com/v2/project/x";
        let g1 = c.gate(k);
        let held = g1.lock().await;
        let c2 = c.clone();
        let waiter = tokio::spawn(async move {
            let g2 = c2.gate(k);
            let _l = g2.lock().await;
            // The first request stored the body before releasing the gate.
            let got = c2.fresh(k);
            drop(_l);
            c2.release(k, g2);
            got
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        c.store(k, b"[]", None);
        drop(held);
        c.release(k, g1);
        assert_eq!(waiter.await?.as_deref(), Some(&b"[]"[..]));
        assert!(c.lock().gates.is_empty(), "gates are released");
        Ok(())
    }
}
