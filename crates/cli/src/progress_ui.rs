//! Terminal rendering of core `progress::Snapshot`s.
//!
//! Interactive stderr: one line rewritten in place (`\r` + erase-line; padding
//! instead of escapes on `TERM=dumb`), never wrapping. Non-interactive
//! (`--progress` on a pipe): one plain line per throttled update. No raw mode,
//! alternate screen, color or animation. All data comes from the UI-independent
//! snapshot, so a future TUI can render the same state differently.
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};
use tui_mc_core::{Error, Result, progress::Snapshot};

pub(super) struct Renderer<W: Write = io::Stderr> {
    out: W,
    interactive: bool,
    escapes: bool,
    width: Box<dyn Fn() -> usize + Send>,
    visible: bool,
    last: Instant,
    phase: String,
    last_line: String,
}
impl Renderer {
    pub fn new(interactive: bool) -> Self {
        let dumb = std::env::var_os("TERM").is_some_and(|t| t == "dumb");
        Self::with_writer(io::stderr(), interactive, !dumb, Box::new(terminal_width))
    }
}
impl<W: Write> Renderer<W> {
    pub fn with_writer(
        out: W,
        interactive: bool,
        escapes: bool,
        width: Box<dyn Fn() -> usize + Send>,
    ) -> Self {
        Self {
            out,
            interactive,
            escapes,
            width,
            visible: false,
            last: Instant::now() - Duration::from_secs(1),
            phase: String::new(),
            last_line: String::new(),
        }
    }
    /// Draw a snapshot; non-final updates within one phase are throttled to 8/s.
    pub fn draw(&mut self, s: &Snapshot, final_event: bool) -> Result<()> {
        if !final_event
            && s.operation == self.phase
            && self.last.elapsed() < Duration::from_millis(125)
        {
            return Ok(());
        }
        // Nothing to say yet (no phase begun) and not the final state.
        if s.operation.is_empty() && !final_event {
            return Ok(());
        }
        let width = if self.interactive {
            (self.width)().max(2)
        } else {
            usize::MAX
        };
        let line = format_line(s, width);
        if !final_event && line == self.last_line {
            return Ok(());
        }
        let result = if self.interactive {
            if self.escapes {
                write!(self.out, "\r\x1b[2K{line}")
            } else {
                // Pad over a longer previous line without escape sequences.
                let pad = self
                    .last_line
                    .chars()
                    .count()
                    .saturating_sub(line.chars().count());
                write!(self.out, "\r{line}{}", " ".repeat(pad))
            }
        } else {
            writeln!(self.out, "{line}")
        };
        result.map_err(|e| Error::io("write progress", "stderr", e))?;
        self.out
            .flush()
            .map_err(|e| Error::io("flush progress", "stderr", e))?;
        self.visible = true;
        self.last = Instant::now();
        self.phase.clone_from(&s.operation);
        self.last_line = line;
        if final_event {
            self.finish()?;
        }
        Ok(())
    }
    /// End the in-place line so later output starts on a fresh row.
    fn finish(&mut self) -> Result<()> {
        if self.interactive && self.visible {
            writeln!(self.out).map_err(|e| Error::io("finish progress", "stderr", e))?;
            self.out
                .flush()
                .map_err(|e| Error::io("flush progress", "stderr", e))?;
        }
        self.visible = false;
        Ok(())
    }
}
impl<W: Write> Drop for Renderer<W> {
    fn drop(&mut self) {
        if self.interactive && self.visible {
            let _best_effort_newline = self.finish();
        }
    }
}
fn terminal_width() -> usize {
    #[cfg(unix)]
    if let Ok(size) = rustix::termios::tcgetwinsize(io::stderr())
        && size.ws_col > 0
    {
        return usize::from(size.ws_col);
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(80)
}
pub(super) fn human_bytes(n: f64) -> String {
    let mut n = if n.is_finite() { n.max(0.0) } else { 0.0 };
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut i = 0;
    while n >= 1024.0 && i < units.len() - 1 {
        n /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n:.0} B")
    } else {
        format!("{n:.1} {}", units[i])
    }
}
fn human_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "?".into();
    }
    let s = seconds.round() as u64;
    if s >= 3600 {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}
/// Build the progress line, dropping optional fields to fit `width`.
fn format_line(s: &Snapshot, width: usize) -> String {
    // Byte progress is preferred when the phase is sized; otherwise files.
    let percent = if s.completed {
        Some(100.0)
    } else {
        s.byte_percent.or(s.percent)
    };
    let pct = percent.map_or_else(|| "--.-%".into(), |p| format!("{p:.1}%"));
    let state = if s.completed {
        " done"
    } else if s.failed {
        " failed"
    } else {
        ""
    };
    let filled = (percent.unwrap_or(0.0) / 10.0).floor().clamp(0.0, 10.0) as usize;
    let bar = format!("[{}{}]", "#".repeat(filled), "-".repeat(10 - filled));
    let operation = if s.operation.is_empty() {
        "Progress"
    } else {
        s.operation.as_str()
    };
    let files = format!("files {}/{}", s.completed_files, s.total_files);
    let budget = width.saturating_sub(1);
    // The bar is decoration: drop it before dropping the file count.
    let full = format!("{operation}: {bar} {pct}{state}");
    let head = if format!("{full} | {files}").chars().count() <= budget {
        full
    } else {
        format!("{operation}: {pct}{state}")
    };
    let mut fields = vec![files];
    if let Some(total) = s.total_bytes {
        fields.push(format!(
            "{} / {}",
            human_bytes(s.verified_bytes as f64),
            human_bytes(total as f64)
        ));
    }
    if s.downloaded_bytes > 0 || s.bytes_per_second > 0.0 {
        fields.push(format!(
            "net {} @ {}/s",
            human_bytes(s.downloaded_bytes as f64),
            human_bytes(s.bytes_per_second)
        ));
    }
    if let Some(eta) = s.remaining_seconds.filter(|_| !s.completed && !s.failed) {
        fields.push(format!("ETA {}", human_duration(eta)));
    }
    if s.cache_hits > 0 {
        fields.push(format!("{} cached", s.cache_hits));
    }
    // Add fields in priority order while they fit on one row.
    let mut line = head;
    for field in fields {
        let candidate = format!("{line} | {field}");
        if candidate.chars().count() > budget {
            break;
        }
        line = candidate;
    }
    // Core names are ASCII; strip anything else and never wrap.
    line.chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control())
        .take(budget)
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| io::Error::other("poisoned"))?
                .extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Shared {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().map(|v| v.clone()).unwrap_or_default())
                .into_owned()
        }
    }
    fn snapshot() -> Snapshot {
        Snapshot {
            operation: "Download / cache verification".into(),
            total_files: 300,
            completed_files: 120,
            total_bytes: Some(500 * 1024 * 1024),
            verified_bytes: 210 * 1024 * 1024,
            downloaded_bytes: 120 * 1024 * 1024,
            bytes_per_second: 12.0 * 1024.0 * 1024.0,
            remaining_seconds: Some(25.4),
            cache_hits: 80,
            percent: Some(40.0),
            byte_percent: Some(42.0),
            ..Snapshot::default()
        }
    }
    #[test]
    fn units_and_durations() {
        assert_eq!(human_bytes(1048576.0), "1.0 MiB");
        assert_eq!(human_bytes(512.0), "512 B");
        assert_eq!(human_bytes(f64::NAN), "0 B");
        assert_eq!(human_duration(25.4), "25s");
        assert_eq!(human_duration(125.0), "2m05s");
        assert_eq!(human_duration(3725.0), "1h02m");
    }
    #[test]
    fn wide_line_labels_files_bytes_network_and_cache_separately() {
        let line = format_line(&snapshot(), 200);
        assert_eq!(
            line,
            "Download / cache verification: [####------] 42.0% | files 120/300 | 210.0 MiB / 500.0 MiB | net 120.0 MiB @ 12.0 MiB/s | ETA 25s | 80 cached"
        );
    }
    #[test]
    fn unknown_fields_are_omitted_and_never_premature_100() {
        let s = Snapshot {
            operation: "Materialize verified files".into(),
            total_files: 10,
            completed_files: 10,
            percent: Some(99.9),
            phase_complete: true,
            ..Snapshot::default()
        };
        let line = format_line(&s, 200);
        assert_eq!(
            line,
            "Materialize verified files: [#########-] 99.9% | files 10/10"
        );
        let failed = Snapshot {
            failed: true,
            ..s.clone()
        };
        assert!(!format_line(&failed, 200).contains("100.0%"));
        assert!(format_line(&failed, 200).contains("failed"));
        let done = Snapshot {
            completed: true,
            ..s
        };
        assert!(format_line(&done, 200).contains("100.0% done"));
    }
    #[test]
    fn narrow_layouts_never_wrap() {
        for w in [2, 12, 30, 40, 55, 80, 120] {
            let line = format_line(&snapshot(), w);
            assert!(line.chars().count() < w, "{w}: {line}");
            assert!(!line.contains('\x1b'));
        }
        assert!(format_line(&snapshot(), 60).contains("files 120/300"));
        assert!(!format_line(&snapshot(), 60).contains("cached"));
    }
    #[test]
    fn interactive_rewrites_one_line_and_ends_with_newline() -> Result<()> {
        let out = Shared::default();
        let mut r = Renderer::with_writer(out.clone(), true, true, Box::new(|| 100));
        r.draw(&snapshot(), false)?;
        let mut next = snapshot();
        next.operation = "Verify installation".into();
        r.draw(&next, false)?;
        next.completed = true;
        r.draw(&next, true)?;
        let text = out.text();
        assert_eq!(text.matches('\n').count(), 1, "{text:?}");
        assert!(text.ends_with('\n'));
        assert_eq!(text.matches("\r\x1b[2K").count(), 3);
        Ok(())
    }
    #[test]
    fn dumb_terminal_uses_padding_not_escapes() -> Result<()> {
        let out = Shared::default();
        let mut r = Renderer::with_writer(out.clone(), true, false, Box::new(|| 200));
        r.draw(&snapshot(), false)?;
        let mut short = snapshot();
        short.operation = "X".into();
        short.total_bytes = None;
        r.draw(&short, true)?;
        let text = out.text();
        assert!(!text.contains('\x1b'));
        assert!(text.ends_with('\n'));
        Ok(())
    }
    #[test]
    fn pipe_mode_is_line_oriented_without_escapes() -> Result<()> {
        let out = Shared::default();
        let mut r = Renderer::with_writer(out.clone(), false, true, Box::new(|| 10));
        r.draw(&snapshot(), false)?;
        let mut done = snapshot();
        done.completed = true;
        r.draw(&done, true)?;
        let text = out.text();
        assert_eq!(text.lines().count(), 2);
        assert!(!text.contains('\r') && !text.contains('\x1b'));
        // Width limits apply only to terminals.
        assert!(text.contains("cached"));
        Ok(())
    }
    #[test]
    fn throttles_repeated_updates_within_a_phase() -> Result<()> {
        let out = Shared::default();
        let mut r = Renderer::with_writer(out.clone(), false, true, Box::new(|| 80));
        let mut s = snapshot();
        for i in 0..100 {
            s.completed_files = i;
            r.draw(&s, false)?;
        }
        assert!(out.text().lines().count() <= 2);
        Ok(())
    }
}
