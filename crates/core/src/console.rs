use crate::{Error, Result, downloads::Cancellation, storage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEvent {
    pub at_unix_ms: u64,
    pub stream: String,
    pub level: Level,
    pub text: String,
}

pub struct Redactor {
    secrets: Vec<String>,
    pattern: regex::Regex,
}
impl Redactor {
    pub fn new(mut secrets: Vec<String>) -> Result<Self> {
        secrets.retain(|s| !s.is_empty());
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let pattern=regex::Regex::new(r#"(?i-u:(access[_-]?token|refresh[_-]?token|client[_-]?secret|authorization|password|session|api[_-]?key|token))([\s"':=]+)(?i-u:Bearer[ \t]+)?([^\s"'<>,}]+)"#).map_err(|_|Error::Unsupported("cannot initialize redactor"))?;
        Ok(Self { secrets, pattern })
    }
    pub fn redact(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for s in &self.secrets {
            text = text.replace(s, "[REDACTED]");
        }
        self.pattern
            .replace_all(&text, "$1$2[REDACTED]")
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect()
    }
}

pub async fn read_stream(
    reader: impl AsyncRead + Unpin,
    stream: &str,
    redactor: std::sync::Arc<Redactor>,
    sender: tokio::sync::mpsc::Sender<LogEvent>,
) -> Result<()> {
    read_cancellable(reader, stream, redactor, sender, &Cancellation::default()).await
}

pub async fn read_cancellable(
    reader: impl AsyncRead + Unpin,
    stream: &str,
    redactor: std::sync::Arc<Redactor>,
    sender: tokio::sync::mpsc::Sender<LogEvent>,
    cancel: &Cancellation,
) -> Result<()> {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let buffer = tokio::select! {buffer=reader.fill_buf()=>buffer.map_err(|e|Error::io("read console",stream,e))?,() = cancel.cancelled()=>return Ok(())};
        let eof = buffer.is_empty();
        let end = buffer.iter().position(|b| *b == b'\n');
        let used = end.map_or(buffer.len(), |i| i + 1);
        if !oversized {
            if line.len() + used > 65536 {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(&buffer[..used]);
            }
        }
        reader.consume(used);
        if end.is_some() || eof {
            if !line.is_empty() || oversized {
                let text = if oversized {
                    "[oversized console line omitted]".into()
                } else {
                    redactor.redact(String::from_utf8_lossy(&line).trim_end())
                };
                let level = if text.contains("ERROR") || text.contains("FATAL") {
                    Level::Error
                } else if text.contains("WARN") {
                    Level::Warn
                } else if text.contains("DEBUG") || text.contains("TRACE") {
                    Level::Debug
                } else {
                    Level::Info
                };
                let event = LogEvent {
                    at_unix_ms: now_ms()?,
                    stream: stream.into(),
                    level,
                    text,
                };
                sender
                    .send(event)
                    .await
                    .map_err(|_| Error::Unsupported("console consumer closed"))?;
            }
            line.clear();
            oversized = false;
        }
        if eof {
            break;
        }
    }
    Ok(())
}

pub fn now_ms() -> Result<u64> {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Unsupported("system clock before Unix epoch"))?
            .as_millis(),
    )
    .map_err(|_| Error::Unsupported("timestamp overflow"))
}

/// `YYYY-MM-DD HH:MM UTC` from Unix milliseconds (no time-zone database;
/// civil-from-days algorithm). Out-of-range values print as "unknown".
pub fn format_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    if !(0..=253_402_300_799).contains(&secs) {
        return "unknown".into();
    }
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

pub fn crash_reports(game: &Path) -> Result<Vec<PathBuf>> {
    let root = game.join("crash-reports");
    let mut result = Vec::new();
    let entries = match std::fs::read_dir(&root) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(Error::io("list crash reports", &root, e)),
    };
    for entry in entries.take(10000) {
        let entry = entry.map_err(|e| Error::io("read crash report entry", &root, e))?;
        if entry
            .file_type()
            .map_err(|e| Error::io("inspect crash report", entry.path(), e))?
            .is_file()
            && entry.path().extension().is_some_and(|e| e == "txt")
        {
            result.push(entry.path());
        }
    }
    result.sort();
    Ok(result)
}

pub async fn follow(
    path: &Path,
    minimum: Level,
    follow: bool,
    cancel: &Cancellation,
    mut emit: impl FnMut(LogEvent) -> Result<()>,
) -> Result<()> {
    let file = storage::open_regular(path, false)?;
    let mut file = tokio::fs::File::from_std(file);
    let mut pending = Vec::new();
    let mut buffer = [0; 8192];
    use tokio::io::AsyncReadExt;
    loop {
        cancel.check()?;
        let n = file
            .read(&mut buffer)
            .await
            .map_err(|e| Error::io("read launch log", path, e))?;
        if n == 0 {
            if !follow {
                break;
            }
            // File-follow is opt-in, bounded 4Hz; no task exists outside this command.
            tokio::select! {() = cancel.cancelled()=>return Err(Error::Cancelled),() = tokio::time::sleep(std::time::Duration::from_millis(250))=>{}}
            continue;
        }
        for byte in &buffer[..n] {
            if *byte == b'\n' {
                let event: LogEvent = serde_json::from_slice(&pending)
                    .map_err(|_| Error::Unsupported("corrupt launch log record"))?;
                if event.level >= minimum {
                    emit(event)?;
                }
                pending.clear();
            } else {
                pending.push(*byte);
                if pending.len() > 1024 * 1024 {
                    return Err(Error::Unsupported("log record too large"));
                }
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc(951_782_400_000), "2000-02-29 00:00 UTC");
        assert_eq!(format_utc(1_764_460_000_000), "2025-11-29 23:46 UTC");
        assert_eq!(format_utc(-1), "unknown");
        assert_eq!(format_utc(i64::MAX), "unknown");
    }
    #[tokio::test]
    async fn persisted_log_filters_follow_cancel_and_crash_discovery()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::io::Write;
        let root = tempfile::tempdir()?;
        let path = root.path().join("console.jsonl");
        let mut file = std::fs::File::create(&path)?;
        for level in [Level::Debug, Level::Info, Level::Warn, Level::Error] {
            serde_json::to_writer(
                &mut file,
                &LogEvent {
                    at_unix_ms: 1,
                    stream: "stdout".into(),
                    level,
                    text: "fixture".into(),
                },
            )?;
            file.write_all(b"\n")?;
        }
        file.flush()?;
        let token = Cancellation::default();
        let mut events = Vec::new();
        follow(&path, Level::Warn, false, &token, |e| {
            events.push(e);
            Ok(())
        })
        .await?;
        assert_eq!(events.len(), 2);
        let token = Cancellation::default();
        let followed = follow(&path, Level::Error, true, &token, |_| {
            token.cancel();
            Ok(())
        })
        .await;
        assert!(matches!(followed, Err(Error::Cancelled)));
        std::fs::create_dir(root.path().join("crash-reports"))?;
        std::fs::write(root.path().join("crash-reports/crash.txt"), "fixture")?;
        assert_eq!(crash_reports(root.path())?.len(), 1);
        Ok(())
    }
    #[tokio::test]
    async fn console_redaction_invalid_utf8_long_lines_and_partial_eof() -> Result<()> {
        let redactor = std::sync::Arc::new(Redactor::new(vec!["synthetic-secret".into()])?);
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let mut data = b"INFO access_token=synthetic-secret\nWARN \xff\n".to_vec();
        data.extend(vec![b'x'; 70000]);
        data.extend(b"\nERROR tail");
        read_stream(data.as_slice(), "stdout", redactor, tx).await?;
        let first = rx.recv().await.ok_or(Error::Unsupported("missing log"))?;
        assert!(!first.text.contains("synthetic-secret"));
        assert_eq!(
            rx.recv()
                .await
                .ok_or(Error::Unsupported("missing log"))?
                .level,
            Level::Warn
        );
        assert!(
            rx.recv()
                .await
                .ok_or(Error::Unsupported("missing log"))?
                .text
                .contains("omitted")
        );
        assert_eq!(
            rx.recv()
                .await
                .ok_or(Error::Unsupported("missing log"))?
                .level,
            Level::Error
        );
        Ok(())
    }
}
