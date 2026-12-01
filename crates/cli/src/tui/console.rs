//! Console view model: a bounded, incremental tail of one launch log.
//!
//! - Reads the launcher's JSONL capture (already redacted when written) or
//!   a raw game log (redacted here). Control characters are removed.
//! - Opening reads at most the last [`INITIAL_BYTES`]; following reads at
//!   most [`POLL_BYTES`] per poll, only while following is on.
//! - Keeps at most [`MAX_LINES`] lines (oldest dropped and counted).
//! - "Live" is derived from the launcher's process record, never assumed.
use std::{
    collections::VecDeque,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};
use tui_mc_core::console::{Level, LogEvent, Redactor};

pub const MAX_LINES: usize = 20_000;
pub const INITIAL_BYTES: u64 = 4 * 1024 * 1024;
pub const POLL_BYTES: u64 = 1024 * 1024;
/// Total text kept in memory (oldest lines dropped beyond it).
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
/// Longer lines are cut for display (the file keeps them).
pub const MAX_DISPLAY_CHARS: usize = 4096;
const MAX_LINE: usize = 64 * 1024;

/// (generation, level, lowercase query, matching line indexes).
type FilterCache = (u64, Level, String, Vec<usize>);

pub struct ConsoleView {
    pub instance: String,
    pub path: PathBuf,
    pub title: String,
    /// True while the launcher's record says the game is running.
    pub live: bool,
    pub follow: bool,
    pub lines: VecDeque<LogEvent>,
    pub dropped: usize,
    pub min_level: Level,
    pub search: Option<String>,
    pub typing: bool,
    /// Scroll offset from the bottom (0 = newest) when not following.
    pub scroll: usize,
    offset: u64,
    pending: Vec<u8>,
    /// The first line after a mid-file start is partial: skipped.
    skip_partial: bool,
    redactor: Option<Redactor>,
    pub polls: u32,
    bytes: usize,
    /// Identity of the open file (device, inode): a replaced log restarts.
    file_id: Option<(u64, u64)>,
    /// Mutation counter and cached filtered indexes (gen, level, query).
    generation: u64,
    cache: std::cell::RefCell<Option<FilterCache>>,
}

impl ConsoleView {
    pub fn open(instance: &str, path: PathBuf, title: String, live: bool) -> Self {
        let mut v = Self {
            instance: instance.to_owned(),
            path,
            title,
            live,
            follow: live,
            lines: VecDeque::new(),
            dropped: 0,
            min_level: Level::Debug,
            search: None,
            typing: false,
            scroll: 0,
            offset: 0,
            pending: Vec::new(),
            skip_partial: false,
            redactor: Redactor::new(Vec::new()).ok(),
            polls: 0,
            bytes: 0,
            file_id: None,
            generation: 0,
            cache: std::cell::RefCell::new(None),
        };
        if let Ok(meta) = std::fs::metadata(&v.path)
            && meta.len() > INITIAL_BYTES
        {
            v.offset = meta.len() - INITIAL_BYTES;
            v.dropped = 1; // marks a cut start ("earlier lines not loaded")
            v.pending.clear();
            v.skip_partial = true;
        }
        v.poll_limit(INITIAL_BYTES);
        v
    }
    /// Read newly appended bytes (bounded). Returns how many lines arrived.
    pub fn poll(&mut self) -> usize {
        self.poll_limit(POLL_BYTES)
    }
    fn poll_limit(&mut self, limit: u64) -> usize {
        let Ok(mut f) = tui_mc_core::storage::open_regular(&self.path, false) else {
            return 0;
        };
        let meta = f.metadata().ok();
        let len = meta.as_ref().map_or(0, |m| m.len());
        #[cfg(unix)]
        let id = meta.as_ref().map(|m| {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino())
        });
        #[cfg(not(unix))]
        let id: Option<(u64, u64)> = None;
        let replaced = self.file_id.is_some() && id != self.file_id;
        self.file_id = id;
        if len < self.offset || replaced {
            // Truncated or replaced by another file: start over.
            self.offset = 0;
            self.pending.clear();
            self.lines.clear();
            self.bytes = 0;
            self.generation += 1;
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return 0;
        }
        let mut buf = Vec::new();
        if (&mut f).take(limit).read_to_end(&mut buf).is_err() {
            return 0;
        }
        self.offset += buf.len() as u64;
        let mut added = 0;
        for b in buf {
            if b == b'\n' {
                let raw = std::mem::take(&mut self.pending);
                if std::mem::take(&mut self.skip_partial) {
                    continue;
                }
                self.push_line(&raw);
                added += 1;
            } else if self.pending.len() < MAX_LINE {
                self.pending.push(b);
            }
        }
        added
    }
    fn push_line(&mut self, raw: &[u8]) {
        let text = String::from_utf8_lossy(raw);
        let text = text.trim_end();
        let event = match serde_json::from_str::<LogEvent>(text) {
            Ok(mut e) => {
                e.text = e
                    .text
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\t')
                    .collect();
                e
            }
            Err(_) => {
                let clean = match &self.redactor {
                    Some(r) => r.redact(text),
                    None => crate::tui::i18n::t("console.redaction_unavailable").into(),
                };
                LogEvent {
                    at_unix_ms: 0,
                    stream: "log".into(),
                    level: level_of(&clean),
                    text: clean,
                }
            }
        };
        let mut event = event;
        if event.text.chars().count() > MAX_DISPLAY_CHARS {
            event.text = event
                .text
                .chars()
                .take(MAX_DISPLAY_CHARS)
                .collect::<String>()
                + " […]";
        }
        self.bytes += event.text.len();
        self.lines.push_back(event);
        while self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES {
            let Some(old) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= old.text.len();
            self.dropped += 1;
        }
        self.generation += 1;
    }
    /// Lines passing the level filter and search; the filtered indexes are
    /// cached until the lines, the level or the query change.
    pub fn visible(&self) -> Vec<&LogEvent> {
        let q = self.search.as_deref().unwrap_or("").to_lowercase();
        let mut cache = self.cache.borrow_mut();
        let fresh = matches!(&*cache, Some((g, l, cq, _)) if *g == self.generation && *l == self.min_level && *cq == q);
        if !fresh {
            let idx = self
                .lines
                .iter()
                .enumerate()
                .filter(|(_, e)| e.level >= self.min_level)
                .filter(|(_, e)| q.is_empty() || e.text.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect();
            *cache = Some((self.generation, self.min_level.clone(), q, idx));
        }
        cache.as_ref().map_or_else(Vec::new, |(_, _, _, idx)| {
            idx.iter().filter_map(|i| self.lines.get(*i)).collect()
        })
    }
    pub fn cycle_level(&mut self) {
        self.min_level = match self.min_level {
            Level::Debug => Level::Info,
            Level::Info => Level::Warn,
            Level::Warn => Level::Error,
            Level::Error => Level::Debug,
        };
    }
}

fn level_of(text: &str) -> Level {
    if text.contains("ERROR") || text.contains("FATAL") {
        Level::Error
    } else if text.contains("WARN") {
        Level::Warn
    } else if text.contains("DEBUG") || text.contains("TRACE") {
        Level::Debug
    } else {
        Level::Info
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn tails_incrementally_bounds_redacts_and_filters()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let p = t.path().join("latest.log");
        let mut f = std::fs::File::create(&p)?;
        writeln!(f, "[main/INFO]: start")?;
        writeln!(f, "[main/WARN]: careful accessToken=SECRET123")?;
        write!(f, "[main/ERROR]: partial")?;
        f.flush()?;
        let mut v = ConsoleView::open("a", p.clone(), "t".into(), true);
        assert_eq!(v.lines.len(), 2, "a partial line waits for its newline");
        assert!(
            !v.lines[1].text.contains("SECRET123"),
            "raw logs are redacted"
        );
        writeln!(f, " line\x1b[31m done")?;
        f.flush()?;
        assert_eq!(v.poll(), 1);
        assert_eq!(v.lines[2].level, Level::Error);
        assert!(
            !v.lines[2].text.contains('\x1b'),
            "control characters removed"
        );
        v.min_level = Level::Warn;
        assert_eq!(v.visible().len(), 2);
        v.search = Some("CAREFUL".into());
        assert_eq!(v.visible().len(), 1);
        // JSONL capture.
        let j = t.path().join("console.jsonl");
        let ev = LogEvent {
            at_unix_ms: 5,
            stream: "stdout".into(),
            level: Level::Info,
            text: "hello".into(),
        };
        std::fs::write(&j, format!("{}\n", serde_json::to_string(&ev)?))?;
        let v = ConsoleView::open("a", j, "t".into(), false);
        assert_eq!(
            (
                v.lines[0].text.as_str(),
                v.lines[0].stream.as_str(),
                v.follow
            ),
            ("hello", "stdout", false)
        );
        // Truncation restarts; the ring buffer is bounded.
        std::fs::write(&p, "")?;
        let mut v2 = ConsoleView::open("a", p.clone(), "t".into(), true);
        let mut f = std::fs::OpenOptions::new().append(true).open(&p)?;
        for i in 0..(MAX_LINES + 50) {
            writeln!(f, "line {i}")?;
        }
        f.flush()?;
        while v2.poll() > 0 {}
        assert_eq!(v2.lines.len(), MAX_LINES);
        assert_eq!(v2.dropped, 50);
        Ok(())
    }
    #[test]
    fn byte_budget_long_lines_and_replaced_files()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let p = t.path().join("latest.log");
        let long = "y".repeat(MAX_DISPLAY_CHARS * 3);
        std::fs::write(&p, format!("{long}\nshort\n"))?;
        let mut v = ConsoleView::open("a", p.clone(), "t".into(), true);
        assert!(
            v.lines[0].text.chars().count() <= MAX_DISPLAY_CHARS + 4,
            "long lines cut for display"
        );
        assert!(v.bytes <= MAX_BYTES);
        // Replace the file with a larger one: the console restarts on it.
        let other = t.path().join("new.log");
        std::fs::write(&other, format!("{}\nreplacement\n", "z".repeat(200)))?;
        std::fs::rename(&other, &p)?;
        v.poll();
        assert!(
            v.lines.iter().any(|e| e.text == "replacement")
                && !v.lines.iter().any(|e| e.text == "short")
        );
        // The filter cache follows level and search changes.
        v.search = Some("REPLACE".into());
        assert_eq!(v.visible().len(), 1);
        v.search = None;
        assert_eq!(v.visible().len(), 2);
        Ok(())
    }
    #[test]
    fn large_files_open_from_their_tail() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let p = t.path().join("big.log");
        let mut f = std::fs::File::create(&p)?;
        let filler = "x".repeat(999) + "\n";
        for _ in 0..(INITIAL_BYTES / 1000 + 100) {
            f.write_all(filler.as_bytes())?;
        }
        writeln!(f, "[main/ERROR]: the end")?;
        f.flush()?;
        let start = std::time::Instant::now();
        let v = ConsoleView::open("a", p, "t".into(), false);
        assert!(v.lines.back().is_some_and(|e| e.text.contains("the end")));
        assert!(
            v.lines
                .iter()
                .all(|e| e.text.len() == 999 || e.text.contains("end")),
            "the cut first line is skipped"
        );
        assert!(v.dropped > 0 && v.lines.len() < 5000);
        assert!(start.elapsed().as_secs() < 5);
        Ok(())
    }
}
