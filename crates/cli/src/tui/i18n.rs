//! Lightweight TUI localization: flat `key = "text"` catalogs embedded at
//! compile time (`crates/cli/locales/*.toml`). Only the active catalog is
//! parsed, lazily, on first use; English is the fallback for a missing key
//! (and the key itself is shown if even English lacks it, which the tests
//! forbid). Parameters are `{name}`; plurals use `<key>.one` / `<key>.other`
//! with each language's rule. Machine-readable CLI output, JSON fields,
//! error identifiers and provider texts are never translated.
use std::{cell::Cell, collections::HashMap, sync::OnceLock};

pub struct Locale {
    /// BCP 47 tag saved in `tui.toml` (`language`).
    pub id: &'static str,
    /// The language's own name (shown in the language list).
    pub native: &'static str,
    /// Embedded catalog source.
    source: &'static str,
    /// Reviewed by a fluent speaker. Unreviewed catalogs are complete (the
    /// tests enforce every key and placeholder) but are labelled as such.
    pub reviewed: bool,
}

/// Exposed locales: only reviewed catalogs with every English key and
/// matching placeholders (enforced by tests). Other languages are not
/// shipped until a reviewed translation exists (docs/LOCALIZATION.md).
pub const LOCALES: &[Locale] = &[
    Locale {
        id: "en",
        native: "English",
        source: include_str!("../../locales/en.toml"),
        reviewed: true,
    },
    Locale {
        id: "fr",
        native: "Français",
        source: include_str!("../../locales/fr.toml"),
        reviewed: true,
    },
];

type Catalog = HashMap<String, &'static str>;
static CATALOGS: [OnceLock<Catalog>; LOCALES.len()] = [const { OnceLock::new() }; LOCALES.len()];
// The UI thread renders and switches the language; per-thread state keeps
// parallel tests (and any worker thread) on their own language.
thread_local! {
    static ACTIVE: Cell<usize> = const { Cell::new(0) };
}

/// Parse one embedded catalog. The format is deliberately flat
/// (`"key" = "text"` lines, `#` comments, `\"` `\\` `\n` escapes), so a
/// small scanner reads it without the TOML parser on the first frame; a
/// test checks that it agrees with the TOML parser on every catalog.
/// Values are leaked once per locale per process (a few KiB), so lookups
/// return `&'static str` without copying.
fn parse(source: &'static str) -> Catalog {
    let mut out = HashMap::with_capacity(512);
    for line in source.lines() {
        if let Some((k, v)) = parse_line(line) {
            out.insert(k, &*Box::leak(v.into_boxed_str()));
        }
    }
    out
}
fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    let rest = line.strip_prefix('"')?;
    let (key, rest) = rest.split_once('"')?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let body = rest.strip_prefix('"')?;
    let mut value = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some((key.to_owned(), value)),
            '\\' => match chars.next()? {
                'n' => value.push('\n'),
                't' => value.push('\t'),
                '"' => value.push('"'),
                '\\' => value.push('\\'),
                _ => return None,
            },
            c => value.push(c),
        }
    }
    None
}
fn catalog(i: usize) -> &'static Catalog {
    CATALOGS[i].get_or_init(|| parse(LOCALES[i].source))
}

/// Index of a locale id ("fr", "fr-FR", "fr_FR.UTF-8" → fr).
pub fn find(id: &str) -> Option<usize> {
    let id = id.split(['.', '@']).next().unwrap_or("").replace('_', "-");
    LOCALES
        .iter()
        .position(|l| l.id.eq_ignore_ascii_case(&id))
        .or_else(|| {
            let lang = id.split('-').next().unwrap_or("");
            LOCALES.iter().position(|l| l.id.eq_ignore_ascii_case(lang))
        })
}
/// The language of the environment (`LC_ALL`, `LC_MESSAGES`, `LANG`), used
/// only when the user has not chosen one; English otherwise.
pub fn system() -> usize {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .filter(|v| v != "C" && v != "POSIX")
        .and_then(|v| find(&v))
        .unwrap_or(0)
}
pub fn set(index: usize) {
    ACTIVE.with(|a| a.set(index.min(LOCALES.len() - 1)));
}
pub fn active() -> usize {
    ACTIVE.with(Cell::get)
}

/// The translation of a computed key, when the active language (or
/// English) has one.
pub fn t_opt(key: &str) -> Option<&'static str> {
    catalog(active())
        .get(key)
        .or_else(|| catalog(0).get(key))
        .copied()
}
/// The translation of `key` in the active language.
pub fn t(key: &'static str) -> &'static str {
    lookup(active(), key)
}
fn lookup(i: usize, key: &'static str) -> &'static str {
    if let Some(v) = catalog(i).get(key) {
        return v;
    }
    if i != 0
        && let Some(v) = catalog(0).get(key)
    {
        return v;
    }
    key
}
/// `t` with `{name}` parameters replaced.
pub fn tf(key: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    fill(t(key), args)
}
/// Substitute `{name}` placeholders in one pass: a value that itself
/// contains `{other}` (an instance name, a path) is never filled again.
fn fill(text: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').map(|close| (&after[..close], close)) {
            Some((name, close)) if let Some((_, v)) = args.iter().find(|(n, _)| *n == name) => {
                out.push_str(&v.to_string());
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
/// Plural form of `key` for `n` (`{n}` is available as a parameter).
pub fn tn(key: &'static str, n: u64, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let i = active();
    let one = match LOCALES[i].id {
        // French: 0 and 1 are singular.
        "fr" => n <= 1,
        _ => n == 1,
    };
    let base = lookup(i, key);
    let form = format!("{key}.{}", if one { "one" } else { "other" });
    let text = catalog(i)
        .get(form.as_str())
        .or_else(|| catalog(0).get(form.as_str()))
        .copied()
        .unwrap_or(base);
    let mut all: Vec<(&str, &dyn std::fmt::Display)> = vec![("n", &n)];
    all.extend_from_slice(args);
    fill(text, &all)
}

/// "5 s ago" / "3 min ago" / "2 h ago" / "4 d ago", localized.
pub fn ago(unix_ms: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let s = now.saturating_sub(unix_ms) / 1000;
    let (key, n) = match s {
        0..60 => ("time.ago.seconds", s),
        60..3600 => ("time.ago.minutes", s / 60),
        3600..86400 => ("time.ago.hours", s / 3600),
        _ => ("time.ago.days", s / 86400),
    };
    tf(key, &[("n", &n)])
}
/// "3 h 20 min" / "12 min" / "never", localized.
pub fn duration_ms(ms: u64) -> String {
    let m = ms / 60_000;
    match m {
        0 if ms == 0 => t("time.never").to_owned(),
        0 => t("time.under_minute").to_owned(),
        1..60 => tf("time.minutes", &[("m", &m)]),
        _ => tf(
            "time.hours_minutes",
            &[("h", &(m / 60)), ("m", &format!("{:02}", m % 60))],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(a) = rest.find('{') {
            let Some(b) = rest[a..].find('}') else { break };
            out.insert(rest[a + 1..a + b].to_owned());
            rest = &rest[a + b + 1..];
        }
        out
    }

    #[test]
    fn every_exposed_catalog_is_valid_complete_and_has_matching_placeholders()
    -> Result<(), Box<dyn std::error::Error>> {
        let en: toml::Table = LOCALES[0].source.parse()?;
        assert!(en.len() > 150, "English catalog unexpectedly small");
        for l in LOCALES {
            let table: toml::Table = l
                .source
                .parse()
                .unwrap_or_else(|e| panic!("{}.toml is not valid TOML: {e}", l.id));
            for (k, v) in &table {
                assert!(v.is_str(), "{}: {k} is not a string", l.id);
                assert!(en.contains_key(k), "{}: unknown key {k}", l.id);
            }
            for (k, v) in &en {
                let Some(tr) = table.get(k).and_then(|v| v.as_str()) else {
                    panic!("{}: missing key {k}", l.id);
                };
                assert!(!tr.trim().is_empty(), "{}: empty {k}", l.id);
                assert_eq!(
                    placeholders(tr),
                    placeholders(v.as_str().unwrap_or("")),
                    "{}: placeholders of {k}",
                    l.id
                );
                assert!(
                    !tr.chars().any(|c| c.is_control() && c != '\n'),
                    "{}: control character in {k}",
                    l.id
                );
            }
        }
        Ok(())
    }

    #[test]
    fn every_key_used_by_the_tui_exists_in_english() -> Result<(), Box<dyn std::error::Error>> {
        // Every t("…")/tf("…")/tn("…") literal in the TUI sources.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tui");
        let en: toml::Table = LOCALES[0].source.parse()?;
        let mut stack = vec![dir];
        let mut used = 0;
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d)?.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") || p.ends_with("i18n.rs") {
                    continue;
                }
                let src = std::fs::read_to_string(&p)?;
                for pat in ["t(", "tf(", "tn("] {
                    let mut rest = src.as_str();
                    while let Some(i) = rest.find(pat) {
                        let before = rest[..i].chars().last();
                        rest = &rest[i + pat.len()..];
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue; // e.g. `split(`; not our helper
                        }
                        let trimmed = rest.trim_start();
                        let Some(r) = trimmed.strip_prefix('"') else {
                            continue;
                        };
                        rest = r;
                        let Some(end) = rest.find('"') else { break };
                        let key = &rest[..end];
                        if key.contains('.') && !key.contains(' ') {
                            used += 1;
                            assert!(
                                en.contains_key(key)
                                    || (en.contains_key(&format!("{key}.one"))
                                        && en.contains_key(&format!("{key}.other"))),
                                "{}: key {key} missing from en.toml",
                                p.display()
                            );
                        }
                    }
                }
            }
        }
        assert!(used > 100, "only {used} keys found; scanner broken?");
        Ok(())
    }

    #[test]
    fn the_catalog_scanner_agrees_with_the_toml_parser() -> Result<(), Box<dyn std::error::Error>> {
        for l in LOCALES {
            let table: toml::Table = l.source.parse()?;
            let ours = parse(l.source);
            assert_eq!(ours.len(), table.len(), "{}: entry count", l.id);
            for (k, v) in &table {
                assert_eq!(ours.get(k).copied(), v.as_str(), "{}: {k}", l.id);
            }
        }
        Ok(())
    }

    #[test]
    fn lookup_falls_back_to_english_then_to_the_key_and_fills_parameters() {
        set(find("fr").unwrap_or(0));
        assert_eq!(LOCALES[active()].id, "fr");
        assert_eq!(t("nav.home"), "Accueil");
        assert_eq!(t("no.such.key"), "no.such.key");
        assert_eq!(tn("home.tasks_running", 1, &[]), "1 tâche en cours");
        assert_eq!(tn("home.tasks_running", 0, &[]), "0 tâche en cours");
        assert_eq!(tn("home.tasks_running", 2, &[]), "2 tâches en cours");
        set(0);
        assert_eq!(tn("home.tasks_running", 1, &[]), "1 task running");
        assert_eq!(tn("home.tasks_running", 0, &[]), "0 tasks running");
        assert_eq!(find("fr_FR.UTF-8"), find("fr"));
        assert_eq!(find("fr-CA"), find("fr"));
        assert_eq!(find("xx"), None);
    }
}
