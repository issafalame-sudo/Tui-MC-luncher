//! Privacy-sanitized diagnostic reports for bug reports (`tui-mc doctor
//! report`, TUI "Report a bug").
//!
//! A report is built locally and only ever written to a file or shown; it is
//! never sent anywhere. Every string goes through [`Sanitizer`]: secrets
//! and credentials (the console redactor), URL queries and user info, the
//! home directory, the user and host names, email and IP addresses and
//! control characters are removed, and every field and list is bounded.
//! Nothing is collected from environment variables except the names of
//! terminal programs, and no machine identifier is read. Instance names are
//! included only when explicitly requested. The result is a *redacted*
//! report: people should still read it before posting it publicly.
use serde::Serialize;

use crate::{Result, console::Redactor, java::JavaInventory, system::SystemInfo};

/// Report format version (bump when fields change meaning).
pub const FORMAT: u32 = 1;
/// Longest string kept in any field.
pub const MAX_FIELD: usize = 600;
/// Most entries kept in any list.
pub const MAX_ITEMS: usize = 20;

/// Removes personal and secret data from free text.
pub struct Sanitizer {
    redactor: Redactor,
    /// (needle, replacement), longest first.
    replace: Vec<(String, &'static str)>,
    ip4: regex::Regex,
    ip6: regex::Regex,
    email: regex::Regex,
    url: regex::Regex,
}
impl Sanitizer {
    /// `home`, `user` and `host` are replaced wherever they appear.
    pub fn new(home: Option<&str>, user: Option<&str>, host: Option<&str>) -> Result<Self> {
        let mut replace: Vec<(String, &'static str)> = Vec::new();
        if let Some(h) = home
            .map(|h| h.trim_end_matches('/'))
            .filter(|h| h.len() > 1)
        {
            replace.push((h.to_owned(), "~"));
        }
        // Short or generic names would destroy ordinary words; only names
        // of 3+ characters are replaced.
        if let Some(u) = user.filter(|u| u.len() >= 3) {
            replace.push((u.to_owned(), "<user>"));
        }
        if let Some(h) = host.filter(|h| {
            h.len() >= 3 && !["localhost", "fedora"].contains(&h.to_ascii_lowercase().as_str())
        }) {
            replace.push((h.to_owned(), "<host>"));
        }
        replace.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        let re = |p: &str| {
            regex::Regex::new(p)
                .map_err(|_| crate::Error::Unsupported("cannot initialize sanitizer"))
        };
        Ok(Self {
            redactor: Redactor::new(Vec::new())?,
            replace,
            ip4: re(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b")?,
            ip6: re(r"\b(?:[0-9A-Fa-f]{1,4}:){2,7}[0-9A-Fa-f]{1,4}\b")?,
            email: re(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b")?,
            url: re(
                r#"\b([A-Za-z][A-Za-z0-9+.-]*://)(?:[^/\s@"'<>]+@)?([^\s?#"'<>]*)(?:[?#][^\s"'<>]*)?"#,
            )?,
        })
    }
    /// For the current process: `$HOME`, `$USER`/`$LOGNAME` and the host
    /// name (from `/etc/hostname` or `/proc/sys/kernel/hostname`).
    pub fn for_current_user() -> Result<Self> {
        let home = std::env::var("HOME").ok();
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .ok();
        let host = ["/proc/sys/kernel/hostname", "/etc/hostname"]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map(|h| h.trim().to_owned())
            .filter(|h| !h.is_empty());
        Self::new(home.as_deref(), user.as_deref(), host.as_deref())
    }
    /// Free text: everything below, including IP addresses.
    pub fn clean(&self, text: &str) -> String {
        self.clean_with(text, true)
    }
    /// Versions and other structured values: as `clean`, but dotted numbers
    /// (`26.3.0.12`) are kept: they are versions, not addresses.
    pub fn clean_version(&self, text: &str) -> String {
        self.clean_with(text, false)
    }
    fn clean_with(&self, text: &str, ips: bool) -> String {
        // Control characters (escape sequences) go first, so nothing can
        // hide a secret from the patterns below.
        let text: String = text
            .chars()
            .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        let text = self.redactor.redact(&text);
        let text = self.url.replace_all(&text, "$1$2");
        let mut text = self.email.replace_all(&text, "<email>").into_owned();
        for (needle, with) in &self.replace {
            text = text.replace(needle.as_str(), with);
        }
        let text = if ips {
            let t = self.ip4.replace_all(&text, "<ip>");
            self.ip6.replace_all(&t, "<ip>").into_owned()
        } else {
            text
        };
        let mut out: String = text.chars().take(MAX_FIELD).collect();
        if text.chars().count() > MAX_FIELD {
            out.push('…');
        }
        out
    }
    fn opt(&self, v: Option<&str>) -> Option<String> {
        v.map(|s| self.clean(s))
    }
}

#[derive(Debug, Default)]
pub struct Options {
    /// Detected Java runtimes (versions and vendors; paths shortened).
    pub java: Option<JavaInventory>,
    /// Instance names and ids (off by default: they can be personal).
    pub instance_names: bool,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub format: u32,
    pub generated_utc: String,
    pub notice: &'static str,
    pub launcher: Launcher,
    pub platform: Platform,
    pub terminal: Terminal,
    pub sandbox: Sandbox,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub java: Vec<Java>,
    pub checks: Vec<Check>,
    pub instances: Instances,
    pub recent_errors: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct Launcher {
    pub version: String,
    pub commit: String,
    pub features: String,
    pub rustc: String,
    pub authentication: &'static str,
}
#[derive(Debug, Serialize)]
pub struct Platform {
    pub os: String,
    pub architecture: String,
    pub distribution: Option<String>,
    pub kernel: Option<String>,
    pub desktop: Option<String>,
    pub session_type: Option<String>,
    pub logical_cpus: Option<usize>,
    pub memory_total_mib: Option<u64>,
    pub data_free_mib: Option<u64>,
    pub gpus: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct Terminal {
    /// `TERM`, `COLORTERM` and the names of known terminal programs only.
    pub term: Option<String>,
    pub colorterm: Option<String>,
    pub program: Option<String>,
    pub size: Option<(u16, u16)>,
}
#[derive(Debug, Serialize)]
pub struct Sandbox {
    pub bwrap: bool,
    pub prlimit: bool,
    pub user_namespaces: Option<bool>,
}
#[derive(Debug, Serialize)]
pub struct Java {
    pub major: u16,
    pub version: String,
    pub vendor: String,
    pub architecture: String,
    pub managed: bool,
}
#[derive(Debug, Serialize)]
pub struct Check {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}
#[derive(Debug, Default, Serialize)]
pub struct Instances {
    pub count: usize,
    pub unreadable: usize,
    /// "Minecraft version · loader" → count.
    pub by_target: std::collections::BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
}

/// What the caller knows that the core does not.
pub struct Build<'a> {
    pub version: &'a str,
    pub commit: &'a str,
    pub features: &'a str,
    pub rustc: &'a str,
    pub terminal_size: Option<(u16, u16)>,
}

/// Build a report. `errors` are recent failure messages (sanitized again
/// here); `info` is the platform detection result.
pub fn build(
    paths: &crate::paths::AppPaths,
    b: &Build,
    info: &SystemInfo,
    errors: &[String],
    opts: &Options,
    s: &Sanitizer,
) -> Report {
    let known_terms = [
        ("KONSOLE_VERSION", "Konsole"),
        ("KITTY_WINDOW_ID", "kitty"),
        ("ALACRITTY_WINDOW_ID", "Alacritty"),
        ("WEZTERM_EXECUTABLE", "WezTerm"),
        ("GNOME_TERMINAL_SCREEN", "GNOME Terminal"),
        ("VTE_VERSION", "VTE-based terminal"),
        ("TMUX", "tmux"),
        ("STY", "screen"),
    ];
    let program = known_terms
        .iter()
        .find(|(k, _)| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
        .map(|(_, n)| (*n).to_owned())
        .or_else(|| s.opt(std::env::var("TERM_PROGRAM").ok().as_deref()));
    let store = crate::config::Config::load(&paths.config_file())
        .map(|c| crate::instances::InstanceStore::new(c.instances_path(paths)));
    let mut instances = Instances::default();
    if let Ok(store) = &store
        && let Ok((list, bad)) = store.list_lenient()
    {
        instances.count = list.len();
        instances.unreadable = bad.len();
        for i in &list {
            let loader = crate::installation::loader(&store.root().join(&i.id))
                .ok()
                .flatten()
                .map_or("vanilla".to_owned(), |l| {
                    format!("{} {}", l.kind, l.version)
                });
            *instances
                .by_target
                .entry(s.clean_version(&format!("{} · {loader}", i.minecraft_version)))
                .or_default() += 1;
            if opts.instance_names && instances.names.len() < MAX_ITEMS {
                instances
                    .names
                    .push(s.clean(&format!("{} ({})", i.name, i.id)));
            }
        }
    }
    // Instance names and ids are personal unless the user includes them:
    // they are replaced in every free-text field that may mention them.
    let mut hide: Vec<String> = Vec::new();
    if !opts.instance_names
        && let Ok(store) = &store
        && let Ok((list, _)) = store.list_lenient()
    {
        for i in list {
            hide.push(i.id);
            hide.push(i.name);
        }
        hide.retain(|h| h.chars().count() >= 3);
        hide.sort_by_key(|h| std::cmp::Reverse(h.len()));
        hide.dedup();
    }
    let unname = |text: String| {
        hide.iter()
            .fold(text, |t, h| t.replace(h.as_str(), "<instance>"))
    };
    let managed = paths.data_dir.join("runtimes");
    Report {
        format: FORMAT,
        generated_utc: crate::console::format_utc(
            i64::try_from(crate::console::now_ms().unwrap_or(0)).unwrap_or(0),
        ),
        notice: "Privacy-sanitized diagnostic report generated locally; review it before sharing. It contains no credentials by design, but free-text fields come from your system.",
        launcher: Launcher {
            version: s.clean_version(b.version),
            commit: s.clean_version(b.commit),
            features: s.clean_version(b.features),
            rustc: s.clean_version(b.rustc),
            authentication: "disabled (Minecraft API approval pending)",
        },
        platform: Platform {
            os: info.os.into(),
            architecture: info.architecture.into(),
            distribution: s.opt(info.distribution.as_deref()),
            kernel: info.kernel.as_deref().map(|k| s.clean_version(k)),
            desktop: s.opt(info.desktop.as_deref()),
            session_type: s.opt(info.session_type.as_deref()),
            logical_cpus: info.logical_cpus,
            memory_total_mib: info.memory_total_bytes.map(|b| b / 1_048_576),
            data_free_mib: crate::system::free_space(&paths.data_dir).map(|b| b / 1_048_576),
            gpus: info
                .gpus
                .iter()
                .take(MAX_ITEMS)
                .map(|g| {
                    s.clean_version(&format!(
                        "{} {} (driver {} {})",
                        g.vendor_name
                            .as_deref()
                            .or(g.vendor)
                            .unwrap_or("unknown vendor"),
                        g.device_name.as_deref().unwrap_or("unknown device"),
                        g.driver.as_deref().unwrap_or("?"),
                        g.driver_version.as_deref().unwrap_or("")
                    ))
                })
                .collect(),
        },
        terminal: Terminal {
            term: s.opt(std::env::var("TERM").ok().as_deref()),
            colorterm: s.opt(std::env::var("COLORTERM").ok().as_deref()),
            program,
            size: b.terminal_size,
        },
        sandbox: Sandbox {
            bwrap: info.sandbox.bwrap,
            prlimit: info.sandbox.prlimit,
            user_namespaces: info.sandbox.user_namespaces,
        },
        java: opts
            .java
            .as_ref()
            .map(|j| {
                j.runtimes
                    .iter()
                    .take(MAX_ITEMS)
                    .map(|r| Java {
                        major: r.major_version,
                        version: s.clean_version(&r.version),
                        vendor: s.clean(&r.vendor),
                        architecture: s.clean(&r.architecture),
                        managed: r.executable.starts_with(&managed),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        checks: crate::diagnostics::doctor(paths)
            .into_iter()
            .map(|c| Check {
                name: c.name.into(),
                passed: c.passed,
                detail: unname(s.clean(&c.detail)),
            })
            .collect(),
        instances,
        recent_errors: errors
            .iter()
            .take(MAX_ITEMS)
            .map(|e| unname(s.clean(e)))
            .collect(),
    }
}

/// A readable plain-text rendering (the preview).
pub fn text(r: &Report) -> String {
    let mut o = String::new();
    let mut line = |k: &str, v: String| o.push_str(&format!("{k:<22} {v}\n"));
    line("Report format", r.format.to_string());
    line("Generated (UTC)", r.generated_utc.clone());
    line(
        "Launcher",
        format!("{} ({})", r.launcher.version, r.launcher.commit),
    );
    line("Features", r.launcher.features.clone());
    line("Compiler", r.launcher.rustc.clone());
    line("Authentication", r.launcher.authentication.into());
    line(
        "OS",
        format!("{} {}", r.platform.os, r.platform.architecture),
    );
    line(
        "Distribution",
        r.platform
            .distribution
            .clone()
            .unwrap_or_else(|| "unknown".into()),
    );
    line(
        "Kernel",
        r.platform
            .kernel
            .clone()
            .unwrap_or_else(|| "unknown".into()),
    );
    line(
        "Desktop / session",
        format!(
            "{} / {}",
            r.platform.desktop.as_deref().unwrap_or("unknown"),
            r.platform.session_type.as_deref().unwrap_or("unknown")
        ),
    );
    line(
        "CPUs / memory",
        format!(
            "{} / {} MiB",
            r.platform
                .logical_cpus
                .map_or("?".into(), |n| n.to_string()),
            r.platform
                .memory_total_mib
                .map_or("?".into(), |n| n.to_string())
        ),
    );
    line(
        "Free space (data)",
        r.platform
            .data_free_mib
            .map_or("?".into(), |n| format!("{n} MiB")),
    );
    for g in &r.platform.gpus {
        line("GPU", g.clone());
    }
    line(
        "Terminal",
        format!(
            "{} · {} · {}{}",
            r.terminal.program.as_deref().unwrap_or("unknown program"),
            r.terminal.term.as_deref().unwrap_or("TERM unset"),
            r.terminal.colorterm.as_deref().unwrap_or("no COLORTERM"),
            r.terminal
                .size
                .map_or(String::new(), |(w, h)| format!(" · {w}x{h}"))
        ),
    );
    line(
        "Sandbox",
        format!(
            "bwrap {} · prlimit {} · user namespaces {}",
            r.sandbox.bwrap,
            r.sandbox.prlimit,
            r.sandbox
                .user_namespaces
                .map_or("unknown".into(), |b| b.to_string())
        ),
    );
    for j in &r.java {
        line(
            "Java",
            format!(
                "{} ({}, {}, {}{})",
                j.major,
                j.version,
                j.vendor,
                j.architecture,
                if j.managed { ", managed" } else { "" }
            ),
        );
    }
    for c in &r.checks {
        line(
            "Check",
            format!(
                "{} {}: {}",
                if c.passed { "PASS" } else { "FAIL" },
                c.name,
                c.detail
            ),
        );
    }
    line(
        "Instances",
        format!(
            "{} ({} unreadable)",
            r.instances.count, r.instances.unreadable
        ),
    );
    for (t, n) in &r.instances.by_target {
        line("  target", format!("{t}: {n}"));
    }
    for n in &r.instances.names {
        line("  instance", n.clone());
    }
    for e in &r.recent_errors {
        line("Recent error", e.clone());
    }
    o.push('\n');
    o.push_str(r.notice);
    o.push('\n');
    o
}

/// Write `text` to a new file at `path` (never replacing an existing file
/// or following a link), readable only by the user.
pub fn write_new(path: &std::path::Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            crate::Error::Invalid(format!(
                "{} already exists; choose another file name (nothing was overwritten)",
                path.display()
            ))
        } else {
            crate::Error::io("create report", path, e)
        }
    })?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| crate::Error::io("write report", path, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;

    fn sanitizer() -> Result<Sanitizer> {
        Sanitizer::new(Some("/home/alice"), Some("alice"), Some("alice-laptop"))
    }

    #[test]
    fn adversarial_inputs_are_redacted() -> R {
        let s = sanitizer()?;
        let cases = [
            (
                "GET https://api.example/x?access_token=SECRET1&y=2",
                "SECRET1",
            ),
            ("Authorization: Bearer SECRET2abc", "SECRET2abc"),
            ("https://bob:SECRET3pw@host.example/path", "SECRET3pw"),
            ("refresh_token=SECRET4 next", "SECRET4"),
            ("--accessToken SECRET5zz", "SECRET5zz"),
            ("password: SECRET6", "SECRET6"),
            ("api_key=SECRET7", "SECRET7"),
            ("open /home/alice/.minecraft/x failed", "/home/alice"),
            ("user alice on alice-laptop", "alice"),
            ("contact alice.smith@example.org", "alice.smith@example.org"),
            ("server 192.168.1.20:25565 refused", "192.168.1.20"),
            (
                "peer fe80::1ff:fe23:4567:890a lost",
                "fe80::1ff:fe23:4567:890a",
            ),
            ("token=SECRET8\nsecond line", "SECRET8"),
            ("\u{1b}]52;c;SECRET9\u{7}clip \u{1b}[31mred", "\u{1b}"),
        ];
        for (input, secret) in cases {
            let out = s.clean(input);
            assert!(!out.contains(secret), "{input:?} -> {out:?}");
            assert!(!out.chars().any(char::is_control), "{out:?}");
        }
        // Multi-line errors become one line; very long input is bounded.
        let long = "x".repeat(10_000);
        assert!(s.clean(&long).chars().count() <= MAX_FIELD + 1);
        assert!(s.clean("a\nb").contains("a b"));
        // Versions are not addresses.
        assert_eq!(s.clean_version("NeoForge 26.3.0.12"), "NeoForge 26.3.0.12");
        assert_eq!(
            s.clean("NeoForge 26.3.0.12"),
            "NeoForge <ip>",
            "free text is strict"
        );
        // Ordinary words survive (short or generic names are not replaced).
        let t = Sanitizer::new(Some("/home/al"), Some("al"), Some("fedora"))?;
        assert_eq!(t.clean("install fabric loader"), "install fabric loader");
        Ok(())
    }

    #[test]
    fn report_has_no_personal_data_by_default_and_files_are_never_overwritten() -> R {
        let t = tempfile::tempdir()?;
        let paths = crate::paths::AppPaths::discover(Some(&t.path().join("root")))?;
        let store = crate::instances::InstanceStore::new(paths.instances_dir());
        store.create(&store.plan("alices-world", Some("Alice Private SMP"), "1.21.1")?)?;
        let s = sanitizer()?;
        let info = SystemInfo::detect_with(&[paths.data_dir.as_path()]);
        let b = Build {
            version: "0.0.0-test",
            commit: "abc1234",
            features: "tui",
            rustc: "rustc test",
            terminal_size: Some((80, 24)),
        };
        let errors = [
            "Install failed: https://x.example/a?token=SECRET10 at /home/alice/i".to_owned(),
            "Prepare/repair alices-world: Alice Private SMP is busy".to_owned(),
        ];
        let r = build(&paths, &b, &info, &errors, &Options::default(), &s);
        let json = serde_json::to_string(&r)?;
        let txt = text(&r);
        for leak in [
            "Alice Private SMP",
            "alices-world",
            "SECRET10",
            "/home/alice",
        ] {
            assert!(!json.contains(leak) && !txt.contains(leak), "{leak} leaked");
        }
        assert_eq!(r.instances.count, 1);
        assert_eq!(r.instances.by_target.get("1.21.1 · vanilla"), Some(&1));
        // Instance names only when asked.
        let named = build(
            &paths,
            &b,
            &info,
            &[],
            &Options {
                instance_names: true,
                ..Options::default()
            },
            &s,
        );
        assert!(
            named
                .instances
                .names
                .iter()
                .any(|n| n.contains("Alice Private SMP"))
        );
        // New files only; links are refused too.
        let out = t.path().join("report.json");
        write_new(&out, &json)?;
        assert!(write_new(&out, "other").is_err());
        assert_eq!(std::fs::read_to_string(&out)?, json);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&out)?.permissions().mode() & 0o777, 0o600);
            let link = t.path().join("link.json");
            std::os::unix::fs::symlink(t.path().join("target-file"), &link)?;
            assert!(write_new(&link, "x").is_err());
            assert!(!t.path().join("target-file").exists());
        }
        Ok(())
    }
}
