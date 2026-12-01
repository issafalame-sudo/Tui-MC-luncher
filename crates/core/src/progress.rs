//! Coalesced bounded snapshots, not a queue of per-byte events. UI independent.
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Snapshot {
    pub operation: String,
    pub completed_files: u64,
    pub total_files: u64,
    pub downloaded_bytes: u64,
    pub verified_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<f64>,
    pub bytes_per_second: f64,
    pub average_bytes_per_second: f64,
    pub remaining_seconds: Option<f64>,
    pub cache_hits: u64,
    pub completed: bool,
    pub failed: bool,
    pub phase_complete: bool,
    pub byte_percent: Option<f64>,
    /// Smoothed rate of verified bytes (network + cache), used for the ETA.
    pub verified_bytes_per_second: f64,
    /// Bytes already present in partial files when a transfer resumed.
    pub resumed_bytes: u64,
}
struct State {
    snapshot: Snapshot,
    started: Instant,
    published: Instant,
    last_bytes: u64,
    last_verified: u64,
}

/// Exponential smoothing with a ~2 s time constant, independent of how often
/// snapshots are published.
fn smooth(previous: f64, sample: f64, elapsed: f64, first: bool) -> f64 {
    if first {
        return sample;
    }
    let alpha = 1.0 - (-elapsed / 2.0).exp();
    previous + alpha * (sample - previous)
}
#[derive(Clone)]
pub struct Progress {
    state: Arc<Mutex<State>>,
    sender: watch::Sender<Snapshot>,
}
impl Progress {
    pub fn channel() -> (Self, watch::Receiver<Snapshot>) {
        let now = Instant::now();
        let (sender, receiver) = watch::channel(Snapshot::default());
        (
            Self {
                state: Arc::new(Mutex::new(State {
                    snapshot: Snapshot::default(),
                    started: now,
                    published: now,
                    last_bytes: 0,
                    last_verified: 0,
                })),
                sender,
            },
            receiver,
        )
    }
    fn update(&self, force: bool, f: impl FnOnce(&mut State)) {
        // Recover progress-only poisoned state; it never governs durable work.
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut state);
        if !force && state.published.elapsed() < Duration::from_millis(100) {
            return;
        }
        state.snapshot.percent = if state.snapshot.completed {
            Some(100.0)
        } else {
            (state.snapshot.total_files > 0).then(|| {
                (100.0 * state.snapshot.completed_files as f64 / state.snapshot.total_files as f64)
                    .min(99.9)
            })
        };
        state.snapshot.byte_percent = state.snapshot.total_bytes.filter(|n| *n > 0).map(|n| {
            (100.0 * state.snapshot.verified_bytes as f64 / n as f64).min(
                if state.snapshot.completed {
                    100.0
                } else {
                    99.9
                },
            )
        });
        let elapsed = state.published.elapsed().as_secs_f64().max(0.001);
        let network = state
            .snapshot
            .downloaded_bytes
            .saturating_sub(state.last_bytes) as f64
            / elapsed;
        let verified = state
            .snapshot
            .verified_bytes
            .saturating_sub(state.last_verified) as f64
            / elapsed;
        state.snapshot.bytes_per_second = smooth(
            state.snapshot.bytes_per_second,
            network,
            elapsed,
            state.last_bytes == 0,
        );
        state.snapshot.verified_bytes_per_second = smooth(
            state.snapshot.verified_bytes_per_second,
            verified,
            elapsed,
            state.last_verified == 0,
        );
        state.snapshot.average_bytes_per_second = state.snapshot.downloaded_bytes as f64
            / state.started.elapsed().as_secs_f64().max(0.001);
        state.last_bytes = state.snapshot.downloaded_bytes;
        state.last_verified = state.snapshot.verified_bytes;
        let s = &state.snapshot;
        // ETA from the verified-byte rate (cache hits included), never shown
        // for a finished or unsized phase.
        state.snapshot.remaining_seconds = s
            .total_bytes
            .filter(|_| s.verified_bytes_per_second > 0.0 && !s.phase_complete && !s.completed)
            .map(|n| n.saturating_sub(s.verified_bytes) as f64 / s.verified_bytes_per_second);
        self.sender.send_replace(state.snapshot.clone());
        state.published = Instant::now();
    }
    pub fn begin(&self, operation: &str, files: u64, bytes: Option<u64>) {
        self.update(true, |s| {
            s.started = Instant::now();
            s.last_bytes = 0;
            s.last_verified = 0;
            s.published = Instant::now();
            s.snapshot = Snapshot {
                operation: operation.into(),
                total_files: files,
                total_bytes: bytes,
                ..Snapshot::default()
            };
        });
    }
    pub fn resumed(&self, bytes: u64) {
        self.update(false, |s| {
            s.snapshot.resumed_bytes = s.snapshot.resumed_bytes.saturating_add(bytes)
        });
    }
    pub fn transferred(&self, bytes: u64) {
        self.update(false, |s| {
            s.snapshot.downloaded_bytes = s.snapshot.downloaded_bytes.saturating_add(bytes)
        });
    }
    pub fn verified(&self, bytes: u64, cache: bool) {
        self.update(false, |s| {
            if s.snapshot.completed_files < s.snapshot.total_files {
                s.snapshot.completed_files += 1;
                s.snapshot.verified_bytes = s.snapshot.verified_bytes.saturating_add(bytes);
                s.snapshot.cache_hits += u64::from(cache);
            }
        });
    }
    pub fn finish(&self) {
        self.update(true, |s| s.snapshot.phase_complete = true);
    }
    /// Only the command/operation owner can announce overall success, after commit.
    pub fn complete(&self, success: bool) {
        self.update(true, |s| {
            s.snapshot.completed = success;
            s.snapshot.failed = !success;
            if s.snapshot.operation.is_empty() {
                s.snapshot.operation = "Operation".into();
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn success_only_after_owner_completion_and_failure_never_100() {
        let (p, r) = Progress::channel();
        p.begin("verify", 1, Some(10));
        p.verified(10, false);
        p.finish();
        assert_eq!(r.borrow().percent, Some(99.9));
        assert!(r.borrow().phase_complete);
        assert!(!r.borrow().completed);
        p.complete(false);
        assert!(r.borrow().failed);
        assert_ne!(r.borrow().percent, Some(100.0));
        p.begin("commit", 1, None);
        p.verified(0, false);
        p.complete(true);
        assert_eq!(r.borrow().percent, Some(100.0));
    }
    #[test]
    fn aggregates_and_coalesces_concurrent_workers() {
        let (p, r) = Progress::channel();
        p.begin("download", 100, Some(1000));
        std::thread::scope(|s| {
            for _ in 0..4 {
                let p = p.clone();
                s.spawn(move || {
                    for _ in 0..25 {
                        p.transferred(5);
                        p.verified(10, true);
                    }
                });
            }
        });
        p.finish();
        let v = r.borrow();
        assert_eq!(v.completed_files, 100);
        assert_eq!(v.downloaded_bytes, 500);
        assert_eq!(v.cache_hits, 100);
        assert_eq!(v.percent, Some(99.9));
        drop(v);
        p.complete(true);
        assert_eq!(r.borrow().percent, Some(100.0));
        assert!(r.borrow().completed);
    }
}
