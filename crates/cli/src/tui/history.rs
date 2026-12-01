//! Persistent task and error history (`<data>/tui/history.json`).
//!
//! One small record per finished (or interrupted) non-silent task: what ran,
//! on which instance, when, how it ended, transfer totals and the sanitized
//! error with its explanation. A record is written when a task starts (as
//! running) and when it ends, never per progress update. Records left
//! "running" by a launcher process that no longer exists are marked
//! interrupted on the next start; success is never assumed, and nothing is
//! restarted automatically (interrupted transactions are rolled back by the
//! core's recovery on the next operation on that instance).
//!
//! Sanitized: secrets and token-like values are redacted, URL query strings
//! and credentials are dropped, control characters removed, lengths bounded.
use super::i18n::{t, tf};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tui_mc_core::{Error, Result};

const SCHEMA: u32 = 1;
pub const FILE: &str = "history.json";
const MAX_MESSAGE: usize = 2000;
const MAX_DETAILS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Paused,
    Succeeded,
    Failed,
    Cancelled,
    /// The launcher stopped before the task ended.
    Interrupted,
}
impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Succeeded => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }
    pub const FILTERS: [Option<Status>; 5] = [
        None,
        Some(Self::Failed),
        Some(Self::Interrupted),
        Some(Self::Cancelled),
        Some(Self::Succeeded),
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// `<pid>-<process start ms>-<task id>`: unique across launcher runs.
    pub id: String,
    /// Operation type ("Plan batch", "Install batch", "Prepare", …).
    pub operation: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub started_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    pub status: Status,
    /// Sanitized result or error message.
    #[serde(default)]
    pub message: String,
    /// Sanitized explanation and context lines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<(u64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// Launcher process that ran it (interruption detection).
    pub pid: u32,
    /// Identity of that launcher process beyond its pid (absent in records
    /// written before 0.1.0-dev.11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Session>,
}

/// Who wrote a record: a pid alone can be reused by an unrelated process
/// (or by a later launcher), so liveness also needs the boot and the
/// process start time; the nonce tells this process from a predecessor
/// that had the same pid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// `/proc/sys/kernel/random/boot_id` (empty where unavailable).
    #[serde(default)]
    pub boot: String,
    /// Start time of the process in clock ticks since boot (`/proc/<pid>/stat`
    /// field 22; 0 where unavailable).
    #[serde(default)]
    pub start: u64,
    /// Random per launcher process.
    pub nonce: String,
}
impl Session {
    /// This launcher process (computed once).
    pub fn current() -> &'static Session {
        static S: std::sync::OnceLock<Session> = std::sync::OnceLock::new();
        S.get_or_init(|| Session {
            boot: boot_id().unwrap_or_default(),
            start: start_ticks(std::process::id()).unwrap_or(0),
            nonce: format!(
                "{:x}{:x}",
                now_ms(),
                std::collections::hash_map::RandomState::new().hash_one(std::process::id())
            ),
        })
    }
}
use std::hash::BuildHasher;
fn boot_id() -> Option<String> {
    let s = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let s = s.trim();
    (s.len() <= 64 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')).then(|| s.to_owned())
}
/// Field 22 of `/proc/<pid>/stat` (after the parenthesized command name).
fn start_ticks(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &s[s.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}
impl Record {
    pub fn duration_s(&self) -> Option<f64> {
        self.ended_ms
            .map(|e| e.saturating_sub(self.started_ms) as f64 / 1000.0)
    }
}

#[derive(Serialize, Deserialize)]
struct HistoryFile {
    schema: u32,
    records: Vec<Record>,
}

/// Operation type from a task title: the words before " of ", " for ",
/// " into " or the first instance/project name.
pub fn operation(title: &str) -> String {
    let cut = [" of ", " for ", " into ", " from ", ": "]
        .iter()
        .filter_map(|s| title.find(s))
        .min()
        .unwrap_or(title.len());
    let op = title[..cut].trim();
    // "Plan batch of 5" → "Plan batch"; drop trailing counts.
    op.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ')
        .to_owned()
}

/// Redact secrets, drop URL queries and credentials, bound the length.
pub fn sanitize(text: &str) -> String {
    let redacted = match tui_mc_core::console::Redactor::new(Vec::new()) {
        Ok(r) => r.redact(text),
        Err(_) => text.chars().filter(|c| !c.is_control()).collect(),
    };
    let mut out = String::with_capacity(redacted.len());
    for word in redacted.split_inclusive(char::is_whitespace) {
        let (body, space) = match word.char_indices().last() {
            Some((i, c)) if c.is_whitespace() => (&word[..i], &word[i..]),
            _ => (word, ""),
        };
        if let Some(scheme) = ["https://", "http://"]
            .iter()
            .find(|s| body.starts_with(**s))
        {
            let rest = &body[scheme.len()..];
            let rest = rest.split(['?', '#']).next().unwrap_or("");
            // Drop "user:password@" from the authority.
            let rest = match rest.split_once('/') {
                Some((auth, path)) => {
                    format!("{}/{path}", auth.rsplit_once('@').map_or(auth, |(_, h)| h))
                }
                None => rest.rsplit_once('@').map_or(rest, |(_, h)| h).to_owned(),
            };
            out.push_str(scheme);
            out.push_str(&rest);
        } else {
            out.push_str(body);
        }
        out.push_str(space);
    }
    if out.chars().count() > MAX_MESSAGE {
        out = out.chars().take(MAX_MESSAGE).collect::<String>() + "…";
    }
    out
}

/// Whether the launcher process that wrote `r` still runs. A pid alone is
/// never enough: the record's session (boot, process start time, nonce)
/// must match, so a reused pid or a reboot marks the task interrupted.
fn alive(r: &Record) -> bool {
    let me = Session::current();
    match &r.session {
        Some(s) if s == me && r.pid == std::process::id() => true,
        Some(s) => {
            if r.pid == std::process::id() {
                return false; // our pid, another (earlier) process
            }
            if !s.boot.is_empty() && !me.boot.is_empty() && s.boot != me.boot {
                return false; // the system restarted since
            }
            match start_ticks(r.pid) {
                Some(t) => s.start != 0 && t == s.start,
                // No /proc, or its stat unreadable (hidepid, a sandbox):
                // only the pid can be tested (dev.12 review S4: a running
                // launcher's tasks are never declared interrupted for
                // lack of permission).
                None => pid_exists(r.pid),
            }
        }
        // Records from before sessions: our own pid cannot be them (we
        // always write a session), otherwise the pid test.
        None => r.pid != std::process::id() && pid_exists(r.pid),
    }
}
fn pid_exists(pid: u32) -> bool {
    #[cfg(unix)]
    {
        i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
    }
    #[cfg(not(unix))]
    {
        // Unknown: treat as stopped (the record then says "interrupted",
        // which never claims success).
        let _ = pid;
        false
    }
}

pub struct History {
    pub records: Vec<Record>,
    pub path: Option<std::path::PathBuf>,
    pub retention: u32,
    /// Process start, part of record ids.
    pub epoch_ms: u64,
}
impl History {
    pub fn disabled() -> Self {
        Self {
            records: Vec::new(),
            path: None,
            retention: 0,
            epoch_ms: now_ms(),
        }
    }
    /// Load and mark records of launcher processes that no longer run as
    /// interrupted (saved). Returns a warning for the user when the file was
    /// unreadable (kept aside) or interrupted tasks were found.
    pub fn load(path: &Path, retention: u32) -> (Self, Option<String>) {
        let mut h = Self {
            records: Vec::new(),
            path: Some(path.to_owned()),
            retention,
            epoch_ms: now_ms(),
        };
        let mut warning = None;
        match super::persist::read(path) {
            Ok(None) => {}
            Ok(Some(b)) => match serde_json::from_slice::<HistoryFile>(&b) {
                Ok(f) if f.schema == SCHEMA => h.records = f.records,
                Ok(_) => warning = Some(t("history.newer_schema_load").into()),
                Err(_) => {
                    warning = Some(match super::persist::keep_aside(path) {
                        Ok(a) => tf("history.kept_aside", &[("path", &a.display())]),
                        Err(e) => tf("history.unreadable", &[("error", &e)]),
                    })
                }
            },
            Err(e) => warning = Some(tf("history.not_loaded", &[("error", &e)])),
        }
        let mut interrupted = 0;
        for r in &mut h.records {
            if matches!(r.status, Status::Running | Status::Paused) && !alive(r) {
                r.status = Status::Interrupted;
                r.message = "the launcher stopped before this task finished; it is not assumed to have succeeded. Interrupted changes are rolled back by the next operation on the instance; nothing was restarted.".into();
                interrupted += 1;
            }
        }
        if interrupted > 0 {
            let changed: Vec<Record> = h
                .records
                .iter()
                .filter(|r| r.status == Status::Interrupted)
                .cloned()
                .collect();
            if let Err(e) = h.save_records(&changed) {
                warning = Some(tf("history.not_updated", &[("error", &e)]));
            }
            warning.get_or_insert_with(|| tf("history.interrupted", &[("n", &interrupted)]));
        }
        (h, warning)
    }
    /// Record (insert or replace by id) and save under the lock, merging
    /// records written meanwhile by other launcher processes.
    pub fn upsert(&mut self, r: Record) -> Result<()> {
        if self.retention == 0 || self.path.is_none() {
            return Ok(());
        }
        self.save_records(std::slice::from_ref(&r))
    }
    fn save_records(&mut self, changed: &[Record]) -> Result<()> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let lock = super::persist::lock(&path)?;
        let result = (|| {
            // Another schema is never overwritten; an unreadable or
            // oversized file is kept aside (never destroyed) and replaced.
            let mut records = match super::persist::read(&path) {
                Ok(Some(b)) => match serde_json::from_slice::<HistoryFile>(&b) {
                    Ok(f) if f.schema == SCHEMA => f.records,
                    Ok(_) => {
                        return Err(Error::Invalid(t("history.newer_schema").into()));
                    }
                    Err(_) => {
                        super::persist::keep_aside(&path)?;
                        Vec::new()
                    }
                },
                Ok(None) => Vec::new(),
                Err(Error::Document { .. }) => {
                    super::persist::keep_aside(&path)?;
                    Vec::new()
                }
                Err(e) => return Err(e),
            };
            for r in changed {
                match records.iter_mut().find(|x| x.id == r.id) {
                    Some(x) => *x = r.clone(),
                    None => records.push(r.clone()),
                }
            }
            records.sort_by_key(|r| r.started_ms);
            let keep = usize::try_from(self.retention).unwrap_or(usize::MAX).max(1);
            if records.len() > keep {
                // Oldest finished records go first; running ones stay.
                let mut excess = records.len() - keep;
                records.retain(|r| {
                    if excess > 0 && !matches!(r.status, Status::Running | Status::Paused) {
                        excess -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
            // Bounded on disk too: the oldest finished records go until the
            // file fits well under the read limit (so it stays readable).
            let mut bytes;
            loop {
                bytes = serde_json::to_vec(&HistoryFile {
                    schema: SCHEMA,
                    records: records.clone(),
                })
                .map_err(|_| Error::Unsupported("serialize task history"))?;
                if bytes.len() as u64 <= super::persist::MAX_STATE_BYTES * 3 / 4 {
                    break;
                }
                match records
                    .iter()
                    .position(|r| !matches!(r.status, Status::Running | Status::Paused))
                {
                    Some(i) => {
                        records.remove(i);
                    }
                    None => break,
                }
            }
            super::persist::write(&path, &bytes)?;
            self.records = records;
            Ok(())
        })();
        lock.finish(result)
    }
    /// Apply a lower retention now.
    pub fn trim(&mut self) -> Result<()> {
        if self.path.is_none() || self.retention == 0 {
            return Ok(());
        }
        self.save_records(&[])
    }
    /// Delete every record (after confirmation).
    pub fn clear(&mut self) -> Result<()> {
        let Some(path) = self.path.clone() else {
            self.records.clear();
            return Ok(());
        };
        let lock = super::persist::lock(&path)?;
        let result = (|| {
            // dev.12 review F9: another schema's history is never replaced
            // (an unreadable file is kept aside first, as saves do).
            match super::persist::read(&path) {
                Ok(Some(b)) => match serde_json::from_slice::<HistoryFile>(&b) {
                    Ok(f) if f.schema != SCHEMA => {
                        return Err(Error::Invalid(t("history.newer_schema").into()));
                    }
                    Ok(_) => {}
                    Err(_) => {
                        super::persist::keep_aside(&path)?;
                    }
                },
                Ok(None) => {}
                Err(Error::Document { .. }) => {
                    super::persist::keep_aside(&path)?;
                }
                Err(e) => return Err(e),
            }
            let bytes = serde_json::to_vec(&HistoryFile {
                schema: SCHEMA,
                records: Vec::new(),
            })
            .map_err(|_| Error::Unsupported("serialize task history"))?;
            super::persist::write(&path, &bytes)?;
            self.records.clear();
            Ok(())
        })();
        lock.finish(result)
    }
    /// A sanitized plain-text report of the given records.
    pub fn report(records: &[&Record]) -> String {
        let mut out = String::from(
            "TUI MC Launcher task history (sanitized: secrets, URL queries and credentials removed)\n",
        );
        for r in records {
            out.push_str(&format!(
                "\n[{}] {} — {}{}\n  started {} ms, duration {}\n",
                r.status.label(),
                r.operation,
                r.title,
                r.instance
                    .as_ref()
                    .map(|i| format!(" (instance {i})"))
                    .unwrap_or_default(),
                r.started_ms,
                r.duration_s()
                    .map_or("unknown".into(), |d| format!("{d:.1} s")),
            ));
            if !r.message.is_empty() {
                out.push_str(&format!("  {}\n", r.message));
            }
            for d in &r.details {
                out.push_str(&format!("    {d}\n"));
            }
        }
        out
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// A sanitized record for a task.
#[allow(clippy::too_many_arguments)]
pub fn record(
    h: &History,
    task_id: u64,
    op: Option<&str>,
    title: &str,
    instance: Option<&str>,
    started_ms: u64,
    status: Status,
    message: &str,
    details: &[String],
    progress: Option<(u64, u64, u64)>,
) -> Record {
    Record {
        id: format!("{}-{}-{task_id}", std::process::id(), h.epoch_ms),
        // The task's stable kind when it has one (titles may be
        // translated); otherwise derived from the title as before.
        operation: op.map_or_else(|| operation(title), str::to_owned),
        title: sanitize(title),
        instance: instance.map(str::to_owned),
        started_ms,
        ended_ms: (!matches!(status, Status::Running | Status::Paused)).then(now_ms),
        status,
        message: sanitize(message),
        details: details
            .iter()
            .take(MAX_DETAILS)
            .map(|d| sanitize(d))
            .collect(),
        files: progress.map(|(d, t, _)| (d, t)),
        bytes: progress.map(|(_, _, b)| b),
        pid: std::process::id(),
        session: Some(Session::current().clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sanitizing_removes_secrets_queries_and_credentials() {
        let s = sanitize(
            "GET https://user:pw@cdn.example/a/b.jar?token=SECRET&x=1 failed; access_token=abc123 Bearer xyz",
        );
        assert!(
            !s.contains("SECRET") && !s.contains("pw@") && !s.contains("abc123"),
            "{s}"
        );
        assert!(s.contains("https://cdn.example/a/b.jar"), "{s}");
        assert_eq!(operation("Plan batch of 5 for fab"), "Plan batch");
        assert_eq!(operation("Install batch of 24 into smp"), "Install batch");
        assert_eq!(operation("Prepare fab"), "Prepare fab");
    }
    #[test]
    fn records_persist_merge_trim_and_unfinished_tasks_become_interrupted()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let path = t.path().join("tui/history.json");
        let (mut h, w) = History::load(&path, 3);
        assert!(w.is_none() && h.records.is_empty());
        for n in 0..5 {
            let r = record(
                &h,
                n,
                None,
                &format!("Prepare i{n}"),
                Some("i"),
                n,
                Status::Succeeded,
                "ok",
                &[],
                Some((3, 3, 100)),
            );
            h.upsert(r)?;
        }
        assert_eq!(h.records.len(), 3, "retention");
        h.retention = 20;
        // A record left running by a process that no longer exists.
        let mut dead = record(
            &h,
            99,
            None,
            "Install batch of 2 into i",
            Some("i"),
            10,
            Status::Running,
            "",
            &[],
            None,
        );
        dead.pid = u32::MAX - 1;
        dead.id = "gone-1".into();
        h.upsert(dead)?;
        // PID reuse: a record whose pid now belongs to another live process
        // (here: this test process itself, with a different session).
        let mut reused = record(
            &h,
            98,
            None,
            "Prepare x",
            Some("x"),
            11,
            Status::Running,
            "",
            &[],
            None,
        );
        reused.id = "reused-1".into();
        reused.session = Some(Session {
            nonce: "an-earlier-launcher".into(),
            ..Session::current().clone()
        });
        h.upsert(reused)?;
        // Another live process (pid 1 exists) but started at another time.
        let mut other_start = record(
            &h,
            97,
            None,
            "Prepare y",
            Some("y"),
            12,
            Status::Running,
            "",
            &[],
            None,
        );
        other_start.id = "restarted-1".into();
        other_start.pid = 1;
        other_start.session = Some(Session {
            start: u64::MAX,
            nonce: "x".into(),
            ..Session::current().clone()
        });
        h.upsert(other_start)?;
        // Written before a reboot.
        let mut rebooted = record(
            &h,
            96,
            None,
            "Prepare z",
            Some("z"),
            13,
            Status::Paused,
            "",
            &[],
            None,
        );
        rebooted.id = "rebooted-1".into();
        rebooted.session = Some(Session {
            boot: "00000000-0000-0000-0000-000000000000".into(),
            ..Session::current().clone()
        });
        rebooted.pid = 1;
        h.upsert(rebooted)?;
        // This very process: still running, never "interrupted".
        let mut live = record(
            &h,
            95,
            None,
            "Prepare w",
            Some("w"),
            14,
            Status::Running,
            "",
            &[],
            None,
        );
        live.id = "live-1".into();
        h.upsert(live)?;
        let (h2, w) = History::load(&path, 20);
        let r = h2.records.iter().find(|r| r.id == "gone-1").ok_or("kept")?;
        assert_eq!(r.status, Status::Interrupted, "never assumed successful");
        for id in ["reused-1", "restarted-1"] {
            let r = h2.records.iter().find(|r| r.id == id).ok_or("kept")?;
            if std::path::Path::new("/proc/self/stat").exists() {
                assert_eq!(
                    r.status,
                    Status::Interrupted,
                    "{id}: a reused pid is not the launcher"
                );
            }
        }
        let r = h2
            .records
            .iter()
            .find(|r| r.id == "rebooted-1")
            .ok_or("kept")?;
        if !Session::current().boot.is_empty() {
            assert_eq!(r.status, Status::Interrupted, "a reboot ends every task");
        }
        let r = h2.records.iter().find(|r| r.id == "live-1").ok_or("kept")?;
        assert_eq!(r.status, Status::Running, "this process is alive");
        assert!(w.is_some_and(|w| w.contains("interrupted")));
        // A second process's record is merged, not lost.
        let (mut other, _) = History::load(&path, 20);
        other.epoch_ms += 1;
        other.upsert(record(
            &other,
            1,
            None,
            "Search Mods",
            None,
            1000,
            Status::Failed,
            "timeout",
            &[],
            None,
        ))?;
        let (h3, _) = History::load(&path, 20);
        assert!(h3.records.iter().any(|r| r.title == "Search Mods"));
        assert!(h3.records.iter().any(|r| r.id == "gone-1"));
        // Corrupt files are kept aside, never destroyed.
        std::fs::write(&path, b"{nope")?;
        let (h4, w) = History::load(&path, 3);
        assert!(h4.records.is_empty() && w.is_some_and(|w| w.contains("kept as")));
        Ok(())
    }
}
