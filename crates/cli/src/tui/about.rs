//! About: identity, build, platform, disclaimer, credits and dependency
//! licenses. Nothing is opened automatically; the repository opens in a
//! browser only after an explicit key and confirmation, and only when a
//! repository URL was configured at build time (none is invented).
use super::{App, Dialog, Pending, home, i18n::t};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Alignment, Rect},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

/// Direct dependencies of TUI MC Launcher and tui-mc-core with their declared
/// licenses (`cargo metadata`, Cargo.lock of this version). A test checks
/// that every direct dependency is listed.
pub const DEPENDENCIES: &[(&str, &str, &str)] = &[
    ("base64", "0.23", "MIT OR Apache-2.0"),
    ("clap", "4.6", "MIT OR Apache-2.0"),
    ("clap_complete", "4.6", "MIT OR Apache-2.0"),
    ("flate2", "1.1", "MIT OR Apache-2.0"),
    ("ratatui", "0.30", "MIT"),
    ("regex", "1.13", "MIT OR Apache-2.0"),
    ("reqwest", "0.13", "MIT OR Apache-2.0"),
    ("ring", "0.17", "Apache-2.0 AND ISC"),
    (
        "rustix",
        "1.1",
        "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    ),
    ("rustls", "0.23", "Apache-2.0 OR ISC OR MIT"),
    ("serde", "1.0", "MIT OR Apache-2.0"),
    ("serde_json", "1.0", "MIT OR Apache-2.0"),
    ("sha1", "0.11", "MIT OR Apache-2.0"),
    ("tempfile", "3.27", "MIT OR Apache-2.0"),
    ("thiserror", "2.0", "MIT OR Apache-2.0"),
    ("tokio", "1.54", "MIT"),
    ("toml", "1.2", "MIT OR Apache-2.0"),
    ("tracing", "0.1", "MIT"),
    ("tracing-subscriber", "0.3", "MIT"),
    ("zeroize", "1.9", "Apache-2.0 OR MIT"),
    ("zip", "9.9", "MIT"),
];

/// The repository URL if one was configured at build time
/// (`TUI_MC_REPOSITORY_URL` or Cargo's `repository`), sanitized: https only,
/// credentials, queries and fragments removed. `None` when unknown.
pub fn repository() -> Option<String> {
    let raw = option_env!("TUI_MC_REPOSITORY_URL")
        .filter(|s| !s.is_empty())
        .or(Some(env!("CARGO_PKG_REPOSITORY")).filter(|s| !s.is_empty()))?;
    sanitize_url(raw)
}
pub fn sanitize_url(raw: &str) -> Option<String> {
    let rest = raw.trim().strip_prefix("https://")?;
    let rest = rest.split(['?', '#']).next()?;
    let (auth, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let ok = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._~/:%".contains(c))
    };
    (!host.is_empty() && ok(host) && ok(path) && raw.len() < 300).then(|| {
        if path.is_empty() {
            format!("https://{host}")
        } else {
            format!("https://{host}/{path}")
        }
    })
}

impl App {
    pub(super) fn about_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Backspace => self.close_about(),
            KeyCode::Down | KeyCode::Char('j') => {
                self.about_scroll = self.about_scroll.saturating_add(1)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.about_scroll = self.about_scroll.saturating_sub(1)
            }
            KeyCode::PageDown => self.about_scroll = self.about_scroll.saturating_add(10),
            KeyCode::PageUp => self.about_scroll = self.about_scroll.saturating_sub(10),
            KeyCode::Char('l') => self.about_licenses = !self.about_licenses,
            KeyCode::Char('r') => self.open_bug_report(Default::default()),
            KeyCode::Char('o') => match repository() {
                Some(url) => {
                    self.dialog = Some(Dialog::Confirm {
                        title: t("about.open_title").into(),
                        body: vec![url.clone(), t("about.open_body").into()],
                        pending: Pending::OpenUrl(url),
                        danger: false,
                    })
                }
                None => self.note(super::Level::Info, t("about.no_repository")),
            },
            KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
            _ => {}
        }
    }
}

pub fn lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let dim = app.theme.dim();
    let kv = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("{k:<18}"), dim),
            Span::styled(v, app.theme.text()),
        ])
    };
    let mut out = home::title_lines(app, width, true);
    out.push(Line::raw(""));
    out.push(Line::styled(t("about.description"), app.theme.text()));
    out.push(Line::raw(""));
    out.push(kv(t("about.project"), "TUI MC Launcher".into()));
    out.push(kv(t("about.version"), env!("CARGO_PKG_VERSION").into()));
    out.push(kv(t("about.commit"), env!("TUI_MC_BUILD_COMMIT").into()));
    out.push(kv(t("about.rust"), env!("TUI_MC_RUSTC_VERSION").into()));
    out.push(kv(
        t("about.platform"),
        format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    ));
    out.push(kv(t("about.features"), t("about.features_value").into()));
    out.push(kv(
        t("about.repository"),
        repository().unwrap_or_else(|| t("about.repository_unavailable").into()),
    ));
    out.push(Line::raw(""));
    out.push(Line::styled(t("about.disclaimer"), app.theme.warn()));
    out.push(Line::styled(t("about.disclaimer_prism"), dim));
    out.push(Line::styled(t("about.no_license"), dim));
    out.push(Line::raw(""));
    out.push(Line::styled(t("about.credits"), app.theme.title()));
    out.push(Line::styled(t("about.credits_body"), dim));
    if app.about_licenses {
        out.push(Line::raw(""));
        out.push(Line::styled(t("about.licenses"), app.theme.title()));
        for (name, version, license) in DEPENDENCIES {
            out.push(Line::raw(format!("  {name:<20} {version:<6} {license}")));
        }
        out.push(Line::styled(t("about.licenses_more"), dim));
    }
    out.push(Line::raw(""));
    out.push(Line::styled(t("about.keys"), dim));
    out
}

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let width = area.width.min(90);
    let r = Rect {
        x: area.x + (area.width - width) / 2,
        width,
        ..area
    };
    let lines = lines(app, width);
    let max = (lines.len() as u16).saturating_sub(area.height / 2);
    app.about_scroll = app.about_scroll.min(max);
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Left)
            .wrap(Wrap { trim: false })
            .scroll((app.about_scroll, 0)),
        r,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_sanitized_and_never_invented() {
        assert_eq!(
            sanitize_url("https://user:secret@example.org/a/b?token=1#x").as_deref(),
            Some("https://example.org/a/b")
        );
        assert_eq!(sanitize_url("http://example.org/a"), None);
        assert_eq!(sanitize_url("https://exa mple.org"), None);
        assert_eq!(sanitize_url("javascript:alert(1)"), None);
        // This checkout declares no repository; nothing is made up.
        if option_env!("TUI_MC_REPOSITORY_URL").is_none() && env!("CARGO_PKG_REPOSITORY").is_empty()
        {
            assert_eq!(repository(), None);
        }
    }

    #[test]
    fn every_direct_dependency_is_acknowledged() -> Result<(), Box<dyn std::error::Error>> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for manifest in [root.join("Cargo.toml"), root.join("../core/Cargo.toml")] {
            let text = std::fs::read_to_string(&manifest)?;
            let doc: toml::Table = text.parse()?;
            let deps = doc
                .get("dependencies")
                .and_then(|d| d.as_table())
                .cloned()
                .unwrap_or_default();
            for name in deps.keys() {
                if name == "tui-mc-core" {
                    continue;
                }
                assert!(
                    DEPENDENCIES.iter().any(|(n, _, _)| n == name),
                    "{name} ({}) missing from About acknowledgments",
                    manifest.display()
                );
            }
        }
        Ok(())
    }
}
