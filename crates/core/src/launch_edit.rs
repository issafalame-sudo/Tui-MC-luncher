//! Typed edits of launch settings documents: the global `[launch]` table of
//! `config.toml` and an instance's `launch.toml` overrides.
//!
//! An edit names a field, the value it was made from (`expected`, as read
//! when editing began) and the new value (`None` removes the key: the
//! global default, or for an instance the inherited value). Saving takes the
//! document's lock, re-reads it, refuses edits whose field changed in the
//! meantime (another launcher process, a text editor), validates the whole
//! result with the same parser the launcher uses, then replaces the file
//! atomically. Keys the edits do not name are preserved.
use std::path::{Path, PathBuf};

use crate::{Error, Result, storage};

/// The editable launch settings (environment variables stay file-only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LaunchField {
    Java,
    MinRam,
    MaxRam,
    JvmArgs,
    GameArgs,
    Width,
    Height,
    Fullscreen,
}
impl LaunchField {
    pub const ALL: [LaunchField; 8] = [
        Self::Java,
        Self::MinRam,
        Self::MaxRam,
        Self::JvmArgs,
        Self::GameArgs,
        Self::Width,
        Self::Height,
        Self::Fullscreen,
    ];
    /// The TOML key (shared by `config.toml [launch]` and `launch.toml`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Java => "java_executable",
            Self::MinRam => "min_ram_mib",
            Self::MaxRam => "max_ram_mib",
            Self::JvmArgs => "jvm_args",
            Self::GameArgs => "game_args",
            Self::Width => "width",
            Self::Height => "height",
            Self::Fullscreen => "fullscreen",
        }
    }
    /// The field's value in effective settings, as TOML.
    pub fn value_of(self, s: &crate::launch::LaunchSettings) -> toml::Value {
        let int = |v: u64| toml::Value::Integer(i64::try_from(v).unwrap_or(i64::MAX));
        let list = |v: &[String]| {
            toml::Value::Array(v.iter().map(|a| toml::Value::String(a.clone())).collect())
        };
        match self {
            Self::Java => toml::Value::String(
                s.java_executable
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ),
            Self::MinRam => int(u64::from(s.min_ram_mib)),
            Self::MaxRam => int(u64::from(s.max_ram_mib)),
            Self::JvmArgs => list(&s.jvm_args),
            Self::GameArgs => list(&s.game_args),
            Self::Width => int(u64::from(s.width)),
            Self::Height => int(u64::from(s.height)),
            Self::Fullscreen => toml::Value::Boolean(s.fullscreen),
        }
    }
    /// Parse what a person typed for this field (sizes accept `4G`,
    /// `4096M` or MiB; arguments are split like a shell, with quotes;
    /// Java accepts an absolute path, or nothing for automatic).
    pub fn parse(self, text: &str) -> Result<Option<toml::Value>> {
        let text = text.trim();
        let int = |v: u64| toml::Value::Integer(i64::try_from(v).unwrap_or(i64::MAX));
        Ok(Some(match self {
            Self::Java => {
                if text.is_empty() {
                    return Ok(None);
                }
                let path = PathBuf::from(text);
                if !path.is_absolute() {
                    return Err(Error::Invalid(
                        "the Java executable must be an absolute path".into(),
                    ));
                }
                toml::Value::String(text.to_owned())
            }
            Self::MinRam | Self::MaxRam => int(u64::from(parse_mib(text)?)),
            Self::JvmArgs | Self::GameArgs => toml::Value::Array(
                split_args(text)?
                    .into_iter()
                    .map(toml::Value::String)
                    .collect(),
            ),
            Self::Width | Self::Height => {
                let v: u16 = text.parse().map_err(|_| {
                    Error::Invalid("enter a whole number of pixels (320 to 65535)".into())
                })?;
                int(u64::from(v))
            }
            Self::Fullscreen => match text {
                "true" | "yes" | "on" | "1" => toml::Value::Boolean(true),
                "false" | "no" | "off" | "0" => toml::Value::Boolean(false),
                _ => return Err(Error::Invalid("enter on or off".into())),
            },
        }))
    }
}

/// Display a TOML value of a field for people (arguments quoted as needed).
pub fn display(field: LaunchField, value: &toml::Value) -> String {
    match (field, value) {
        (LaunchField::JvmArgs | LaunchField::GameArgs, toml::Value::Array(a)) => join_args(
            &a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect::<Vec<_>>(),
        ),
        (_, toml::Value::String(s)) => s.clone(),
        (_, v) => v.to_string(),
    }
}

/// `4G`, `4g`, `4096M`, `4096` (MiB).
pub fn parse_mib(text: &str) -> Result<u32> {
    let t = text.trim().to_ascii_lowercase();
    let t = t.strip_suffix("ib").unwrap_or(&t).trim_end_matches('b');
    let (num, mult) = if let Some(n) = t.strip_suffix('g') {
        (n, 1024u64)
    } else if let Some(n) = t.strip_suffix('m') {
        (n, 1)
    } else {
        (t, 1)
    };
    let value: u64 = num
        .trim()
        .parse()
        .map_err(|_| Error::Invalid("enter a size such as 4096, 4096M or 4G".into()))?;
    u32::try_from(value.saturating_mul(mult))
        .map_err(|_| Error::Invalid("the size is too large".into()))
}

/// Split launch arguments like a POSIX shell word list: whitespace
/// separates, single and double quotes group, backslash escapes inside
/// double quotes and unquoted text. Nothing is expanded or executed.
pub fn split_args(text: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(x) => cur.push(x),
                        None => return Err(Error::Invalid("unclosed single quote".into())),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(x) => cur.push(x),
                            None => return Err(Error::Invalid("unclosed double quote".into())),
                        },
                        Some(x) => cur.push(x),
                        None => return Err(Error::Invalid("unclosed double quote".into())),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(x) = chars.next() {
                    cur.push(x);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}
/// The inverse of `split_args` for display and editing.
pub fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if !a.is_empty()
                && a.chars()
                    .all(|c| !c.is_whitespace() && !matches!(c, '\'' | '"' | '\\'))
            {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One staged change of a field.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldEdit {
    pub field: LaunchField,
    /// The key's value in the document when editing began (`None`: absent).
    pub expected: Option<toml::Value>,
    /// The new value (`None`: remove the key).
    pub value: Option<toml::Value>,
}

/// Where the edited table lives.
#[derive(Debug, Clone, Copy)]
pub enum Section {
    /// `config.toml`: the `[launch]` table.
    GlobalLaunch,
    /// An instance's `launch.toml`: the top-level table.
    InstanceOverrides,
}

/// The raw table of the edited section (absent file or section: empty).
pub fn read_section(path: &Path, section: Section) -> Result<toml::Table> {
    let Some(text) = storage::read_document(path)? else {
        return Ok(toml::Table::new());
    };
    let table: toml::Table = text.parse().map_err(|_| Error::Document {
        path: path.into(),
        reason: "malformed TOML; fix it before editing",
    })?;
    Ok(match section {
        Section::InstanceOverrides => table,
        Section::GlobalLaunch => match table.get("launch") {
            Some(toml::Value::Table(t)) => t.clone(),
            Some(_) => {
                return Err(Error::Document {
                    path: path.into(),
                    reason: "[launch] is not a table",
                });
            }
            None => toml::Table::new(),
        },
    })
}

/// The result of a save.
#[derive(Debug)]
pub struct Applied {
    /// The new section table.
    pub table: toml::Table,
    /// Where the previous file was kept, when it had comments the rewrite
    /// cannot preserve (only the leading header comment is kept).
    pub kept_copy: Option<PathBuf>,
}

/// Comment lines after the leading header (not preserved by a rewrite).
fn has_inner_comments(text: &str) -> bool {
    text.lines()
        .skip_while(|l| l.trim_start().starts_with('#'))
        .any(|l| {
            let t = l.trim_start();
            t.starts_with('#') || (!t.starts_with('[') && t.contains(" #"))
        })
}

/// Apply `edits` to the document at `path` under `lock` (a lock file path;
/// for instances, the instance operation lock). `validate` receives the
/// complete new document text and must accept it before anything is
/// written. Returns the new section table.
pub fn apply(
    path: &Path,
    lock: &Path,
    section: Section,
    edits: &[FieldEdit],
    validate: impl FnOnce(&str) -> Result<()>,
) -> Result<Applied> {
    if let Some(dir) = lock.parent() {
        storage::ensure_directory(dir)?;
    }
    let guard = storage::FileLock::acquire(lock)?;
    guard.finish((|| {
        let original = storage::read_document(path)?;
        let mut doc: toml::Table = match &original {
            Some(text) => text.parse().map_err(|_| Error::Document {
                path: path.into(),
                reason: "malformed TOML; fix it before editing",
            })?,
            None => toml::Table::new(),
        };
        if matches!(section, Section::GlobalLaunch) && !doc.contains_key("schema_version") {
            // A first edit creates the configuration file.
            doc.insert(
                "schema_version".into(),
                toml::Value::Integer(i64::from(crate::config::SCHEMA_VERSION)),
            );
        }
        let table = match section {
            Section::InstanceOverrides => &mut doc,
            Section::GlobalLaunch => match doc
                .entry("launch")
                .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            {
                toml::Value::Table(t) => t,
                _ => {
                    return Err(Error::Document {
                        path: path.into(),
                        reason: "[launch] is not a table",
                    });
                }
            },
        };
        for e in edits {
            let key = e.field.key();
            if table.get(key) != e.expected.as_ref() {
                return Err(Error::Invalid(format!(
                    "{key} was changed elsewhere since you started editing (now {}); reload and edit again; nothing was saved",
                    table
                        .get(key)
                        .map_or("not set".to_owned(), |v| display(e.field, v))
                )));
            }
            match &e.value {
                Some(v) => {
                    table.insert(key.to_owned(), v.clone());
                }
                None => {
                    table.remove(key);
                }
            }
        }
        let result = table.clone();
        if matches!(section, Section::GlobalLaunch) && result.is_empty() {
            doc.remove("launch");
        }
        let body = toml::to_string(&doc)
            .map_err(|_| Error::Unsupported("cannot serialize launch settings"))?;
        // Keep the leading comment block (the file's header) when present.
        let header: String = original
            .as_deref()
            .unwrap_or(match section {
                Section::GlobalLaunch => {
                    "# TUI MC Launcher configuration; schema 1. No credentials belong in this file.\n"
                }
                Section::InstanceOverrides => {
                    "# Launch settings of this instance; keys absent here are inherited.\n"
                }
            })
            .lines()
            .take_while(|l| l.trim_start().starts_with('#'))
            .map(|l| format!("{l}\n"))
            .collect();
        let text = format!("{header}{body}");
        validate(&text)?;
        let dir = path
            .parent()
            .ok_or(Error::Unsupported("settings file has no directory"))?;
        storage::ensure_directory(dir)?;
        // dev.13 review F5: comments other than the header cannot be kept by
        // the rewrite; the previous file is kept beside it first.
        let kept_copy = match &original {
            Some(old) if has_inner_comments(old) => {
                let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("settings");
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let mut n = 0;
                let copy = loop {
                    let c = dir.join(format!("{stem}.before-edit-{now}-{n}"));
                    if !c.exists() {
                        break c;
                    }
                    n += 1;
                };
                storage::create_document(&copy, old)?;
                Some(copy)
            }
            _ => None,
        };
        let mut temp = tempfile::NamedTempFile::new_in(dir)
            .map_err(|e| Error::io("create temporary file", path, e))?;
        std::io::Write::write_all(&mut temp, text.as_bytes())
            .map_err(|e| Error::io("write settings", path, e))?;
        temp.as_file()
            .sync_all()
            .map_err(|e| Error::io("sync settings", path, e))?;
        temp.persist(path)
            .map_err(|e| Error::io("publish settings", path, e.error))?;
        storage::sync_directory(dir)?;
        Ok(Applied {
            table: result,
            kept_copy,
        })
    })())
}

/// Validation of a global `config.toml` text.
pub fn validate_global(text: &str) -> Result<()> {
    let config: crate::config::Config = toml::from_str(text)
        .map_err(|_| Error::Invalid("the launch settings are not valid".into()))?;
    config.validate()
}
/// Validation of an instance `launch.toml` text against the global
/// settings it overlays.
pub fn validate_instance(global: &crate::launch::LaunchSettings, text: &str) -> Result<()> {
    global.clone().overlay(text).map(|_| ())
}

/// Advice about a memory allocation (never a refusal: only `validate`
/// refuses, and only impossible values).
pub fn memory_warnings(min_mib: u32, max_mib: u32, total_mib: Option<u64>) -> Vec<String> {
    let mut out = Vec::new();
    if max_mib < 1024 {
        out.push(format!(
            "{max_mib} MiB is little for current Minecraft versions (2048 MiB or more is typical)"
        ));
    }
    if let Some(total) = total_mib {
        if u64::from(max_mib) > total {
            out.push(format!(
                "{max_mib} MiB is more than this computer's memory ({total} MiB)"
            ));
        } else if u64::from(max_mib) * 4 > total * 3 {
            out.push(format!(
                "{max_mib} MiB leaves less than a quarter of this computer's {total} MiB to the system"
            ));
        }
    }
    if min_mib > max_mib {
        out.push("the minimum is above the maximum".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn arguments_split_and_join_round_trip() -> R {
        let args = split_args(r#"-XX:+UseG1GC -Dname="a b" 'it''s' -Dx=\"y\""#)?;
        assert_eq!(args, ["-XX:+UseG1GC", "-Dname=a b", "its", "-Dx=\"y\""]);
        assert_eq!(split_args(&join_args(&args))?, args);
        assert!(split_args("'unclosed").is_err());
        assert_eq!(split_args("  ")?, Vec::<String>::new());
        assert_eq!(parse_mib("4G")?, 4096);
        assert_eq!(parse_mib("3072 MiB")?, 3072);
        assert_eq!(parse_mib("512")?, 512);
        assert!(parse_mib("lots").is_err());
        Ok(())
    }

    #[test]
    fn edits_preserve_other_keys_refuse_stale_values_and_validate() -> R {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        let lock = dir.path().join(".config.lock");
        std::fs::write(
            &path,
            "# header kept\nschema_version = 1\n\n[launch]\nmax_ram_mib = 4096\n[launch.environment]\nKEEP = \"1\"\n",
        )?;
        let table = read_section(&path, Section::GlobalLaunch)?;
        let edit = FieldEdit {
            field: LaunchField::MaxRam,
            expected: table.get("max_ram_mib").cloned(),
            value: LaunchField::MaxRam.parse("6G")?,
        };
        apply(
            &path,
            &lock,
            Section::GlobalLaunch,
            std::slice::from_ref(&edit),
            validate_global,
        )?;
        let text = std::fs::read_to_string(&path)?;
        assert!(text.starts_with("# header kept\n"), "{text}");
        let c: crate::config::Config = toml::from_str(&text)?;
        assert_eq!(c.launch.max_ram_mib, 6144);
        assert_eq!(
            c.launch.environment.get("KEEP").map(String::as_str),
            Some("1")
        );
        // The same edit again: its expected value is stale now.
        let err = apply(
            &path,
            &lock,
            Section::GlobalLaunch,
            &[edit],
            validate_global,
        )
        .err()
        .ok_or("stale edit accepted")?;
        assert!(err.to_string().contains("changed elsewhere"), "{err}");
        // An invalid result (min above max) is refused; the file is unchanged.
        let before = std::fs::read_to_string(&path)?;
        let bad = FieldEdit {
            field: LaunchField::MinRam,
            expected: None,
            value: LaunchField::MinRam.parse("8G")?,
        };
        assert!(apply(&path, &lock, Section::GlobalLaunch, &[bad], validate_global).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, before);
        // Removing the key restores the default.
        let reset = FieldEdit {
            field: LaunchField::MaxRam,
            expected: Some(toml::Value::Integer(6144)),
            value: None,
        };
        apply(
            &path,
            &lock,
            Section::GlobalLaunch,
            &[reset],
            validate_global,
        )?;
        let c: crate::config::Config = toml::from_str(&std::fs::read_to_string(&path)?)?;
        assert_eq!(c.launch.max_ram_mib, 2048);
        // A first edit creates the configuration file (schema and header).
        let fresh = dir.path().join("new/config.toml");
        let first = FieldEdit {
            field: LaunchField::Fullscreen,
            expected: None,
            value: LaunchField::Fullscreen.parse("on")?,
        };
        apply(
            &fresh,
            &lock,
            Section::GlobalLaunch,
            &[first],
            validate_global,
        )?;
        let c = crate::config::Config::load(&fresh)?;
        assert!(c.launch.fullscreen);
        assert!(std::fs::read_to_string(&fresh)?.starts_with("# TUI MC Launcher configuration"));
        // Comments other than the header: the previous file is kept aside.
        let commented = dir.path().join("commented/config.toml");
        std::fs::create_dir_all(commented.parent().ok_or("dir")?)?;
        std::fs::write(
            &commented,
            "schema_version = 1\n# my note\n[launch]\nwidth = 1000 # wide\n",
        )?;
        let w = FieldEdit {
            field: LaunchField::Width,
            expected: Some(toml::Value::Integer(1000)),
            value: LaunchField::Width.parse("1200")?,
        };
        let applied = apply(
            &commented,
            &lock,
            Section::GlobalLaunch,
            &[w],
            validate_global,
        )?;
        let copy = applied.kept_copy.ok_or("copy kept")?;
        assert!(std::fs::read_to_string(&copy)?.contains("# my note"));
        assert!(std::fs::read_to_string(&commented)?.contains("width = 1200"));
        // Held lock: busy, nothing written.
        let held = storage::FileLock::acquire(&lock)?;
        assert!(matches!(
            apply(&path, &lock, Section::GlobalLaunch, &[], validate_global),
            Err(Error::Busy { .. })
        ));
        drop(held);
        Ok(())
    }

    #[test]
    fn instance_overrides_overlay_the_global_settings() -> R {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("launch.toml");
        let lock = dir.path().join(".prism-operation.lock");
        let global = crate::launch::LaunchSettings {
            max_ram_mib: 4096,
            ..Default::default()
        };
        let edits = [
            FieldEdit {
                field: LaunchField::JvmArgs,
                expected: None,
                value: LaunchField::JvmArgs.parse("-XX:+UseZGC -Dsign='a b'")?,
            },
            FieldEdit {
                field: LaunchField::Width,
                expected: None,
                value: LaunchField::Width.parse("1280")?,
            },
        ];
        apply(&path, &lock, Section::InstanceOverrides, &edits, |t| {
            validate_instance(&global, t)
        })?;
        let text = std::fs::read_to_string(&path)?;
        let s = global.clone().overlay(&text)?;
        assert_eq!(s.jvm_args, ["-XX:+UseZGC", "-Dsign=a b"]);
        assert_eq!((s.width, s.max_ram_mib), (1280, 4096), "inherited max");
        // Forbidden JVM arguments are refused by the launcher's own rules.
        let bad = [FieldEdit {
            field: LaunchField::JvmArgs,
            expected: Some(toml::Value::Array(vec![
                toml::Value::String("-XX:+UseZGC".into()),
                toml::Value::String("-Dsign=a b".into()),
            ])),
            value: LaunchField::JvmArgs.parse("-Xmx99G")?,
        }];
        assert!(
            apply(&path, &lock, Section::InstanceOverrides, &bad, |t| {
                validate_instance(&global, t)
            })
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path)?, text, "unchanged");
        assert!(LaunchField::Java.parse("relative/java").is_err());
        assert_eq!(LaunchField::Java.parse("")?, None, "automatic");
        assert!(!memory_warnings(512, 1024 * 64, Some(16384)).is_empty());
        assert!(memory_warnings(1024, 4096, Some(16384)).is_empty());
        Ok(())
    }

    /// Saved global settings and instance overrides produce exactly the
    /// arguments the launcher builds (controlled fixture with the test-only
    /// session; nothing is launched).
    #[tokio::test]
    async fn saved_settings_reach_the_built_launch_arguments() -> R {
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("config.toml");
        let lock = dir.path().join(".lock");
        let set = |f: LaunchField, text: &str| -> Result<FieldEdit> {
            Ok(FieldEdit {
                field: f,
                expected: None,
                value: f.parse(text)?,
            })
        };
        apply(
            &config,
            &lock,
            Section::GlobalLaunch,
            &[
                set(LaunchField::MaxRam, "6G")?,
                set(LaunchField::GameArgs, "--demo-free 'two words'")?,
            ],
            validate_global,
        )?;
        let global = crate::config::Config::load(&config)?.launch;
        let instance = dir.path().join("launch.toml");
        apply(
            &instance,
            &lock,
            Section::InstanceOverrides,
            &[
                set(LaunchField::MinRam, "1G")?,
                set(LaunchField::JvmArgs, "-XX:+UseG1GC -Dprism.note='a b'")?,
                set(LaunchField::Width, "1600")?,
                set(LaunchField::Height, "900")?,
            ],
            |t| validate_instance(&global, t),
        )?;
        let settings = global.overlay(&std::fs::read_to_string(&instance)?)?;
        let metadata = crate::minecraft::VersionMetadata::parse(
            br#"{"id":"fixture","type":"release","mainClass":"Main","arguments":{"jvm":["-cp","${classpath}"],"game":["--width","${resolution_width}","--height","${resolution_height}"]}}"#,
            "fixture",
        )?;
        let prepared = crate::vanilla::Prepared {
            schema: 1,
            instance_id: "fixture".into(),
            game_directory: dir.path().join("game"),
            metadata,
            classpath: vec![dir.path().join("client.jar")],
            natives_directory: dir.path().join("natives"),
            assets_root: dir.path().join("assets"),
            legacy_assets: dir.path().join("assets"),
            logging_file: None,
            files: vec![],
            native_files: vec![],
        };
        let session = crate::auth::VerifiedSession::acquire(
            &crate::auth::SyntheticProvider { owns: true },
            &crate::downloads::Cancellation::default(),
        )
        .await?;
        let command =
            crate::launch::build(&prepared, dir.path().join("java"), &settings, &session)?;
        let args = command.preview().args;
        for want in [
            "-Xms1024M",
            "-Xmx6144M",
            "-XX:+UseG1GC",
            "-Dprism.note=a b",
            "1600",
            "900",
            "--demo-free",
            "two words",
        ] {
            assert!(args.iter().any(|a| a == want), "missing {want}: {args:?}");
        }
        Ok(())
    }
}
