//! Home organization: sort mode, manual order, groups, favorites and icons
//! (`<data>/tui/organization.json`, keyed by the stable instance id, so
//! renaming an instance keeps its place, group and icon).
//!
//! Each change is an operation applied under the state lock to the file as
//! it is now (another launcher's changes are kept), then written atomically.
//! A newer-schema file is never overwritten: organization is then read-only
//! for the session. Nothing here is shown without its instance: an id with
//! no instance is ignored, and every instance is always listed.
use super::{
    i18n::{t, tf},
    persist,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use tui_mc_core::{Error, Result};

pub const FILE: &str = "organization.json";
const SCHEMA: u32 = 1;
/// Group names: printable, bounded.
pub const MAX_GROUP: usize = 32;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortMode {
    #[default]
    Name,
    Manual,
    Version,
    Loader,
    LastPlayed,
    Playtime,
    Created,
}
impl SortMode {
    pub const ALL: [SortMode; 7] = [
        Self::Name,
        Self::Manual,
        Self::Version,
        Self::Loader,
        Self::LastPlayed,
        Self::Playtime,
        Self::Created,
    ];
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|m| *m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "home.sort.name",
            Self::Manual => "home.sort.manual",
            Self::Version => "home.sort.version",
            Self::Loader => "home.sort.loader",
            Self::LastPlayed => "home.sort.last_played",
            Self::Playtime => "home.sort.playtime",
            Self::Created => "home.sort.created",
        }
    }
}

/// Built-in icons (Unicode, ASCII fallback). Never user text.
pub const ICONS: [(&str, &str); 8] = [
    ("◆", "*"),
    ("●", "o"),
    ("▲", "^"),
    ("■", "#"),
    ("◇", "+"),
    ("○", "@"),
    ("△", "%"),
    ("□", "="),
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Organization {
    #[serde(default)]
    pub sort: SortMode,
    /// Manual order (ids; instances not listed follow by name).
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub groups: BTreeMap<String, String>,
    #[serde(default)]
    pub favorites: BTreeSet<String>,
    /// Icon index into `ICONS`.
    #[serde(default)]
    pub icons: BTreeMap<String, u8>,
}

#[derive(Serialize, Deserialize)]
struct OrgFile {
    schema: u32,
    #[serde(flatten)]
    org: Organization,
}

/// Printable group name (control characters removed), bounded; empty
/// removes the group.
pub fn clean_group(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_GROUP)
        .collect()
}

/// Text safe to draw: control characters (escape sequences) replaced.
pub fn safe(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().any(char::is_control) {
        text.chars()
            .map(|c| if c.is_control() { '?' } else { c })
            .collect::<String>()
            .into()
    } else {
        text.into()
    }
}

fn parse(bytes: &[u8]) -> std::result::Result<Organization, &'static str> {
    match serde_json::from_slice::<OrgFile>(bytes) {
        Ok(f) if f.schema == SCHEMA => {
            let mut o = f.org;
            o.groups = o
                .groups
                .into_iter()
                .map(|(k, v)| (k, clean_group(&v)))
                .filter(|(_, v)| !v.is_empty())
                .collect();
            o.icons.retain(|_, i| usize::from(*i) < ICONS.len());
            o.order.truncate(10_000);
            Ok(o)
        }
        Ok(_) => Err("newer"),
        Err(_) => Err("invalid"),
    }
}

/// Read the organization: (state, writable path, warning).
pub fn load(path: &Path) -> (Organization, Option<PathBuf>, Option<String>) {
    match persist::read(path) {
        Ok(None) => (Organization::default(), Some(path.into()), None),
        Ok(Some(b)) => match parse(&b) {
            Ok(o) => (o, Some(path.into()), None),
            Err("newer") => (
                Organization::default(),
                None,
                Some(t("org.newer_schema_readonly").into()),
            ),
            Err(_) => (
                Organization::default(),
                Some(path.into()),
                Some(t("org.unreadable").into()),
            ),
        },
        Err(e) => (
            Organization::default(),
            None,
            Some(tf("org.not_loaded", &[("error", &e)])),
        ),
    }
}

/// Apply `change` to the file as it is now (under the lock) and write it;
/// returns the merged state.
pub fn update(path: &Path, change: impl FnOnce(&mut Organization)) -> Result<Organization> {
    let lock = persist::lock(path)?;
    let result = (|| {
        let mut org = match persist::read(path)? {
            None => Organization::default(),
            Some(b) => match parse(&b) {
                Ok(o) => o,
                Err("newer") => {
                    return Err(Error::Invalid(t("org.newer_schema").into()));
                }
                Err(_) => {
                    persist::keep_aside(path)?;
                    Organization::default()
                }
            },
        };
        change(&mut org);
        let bytes = serde_json::to_vec_pretty(&OrgFile {
            schema: SCHEMA,
            org: org.clone(),
        })
        .map_err(|_| Error::Unsupported("serialize Home organization"))?;
        persist::write(path, &bytes)?;
        Ok(org)
    })();
    lock.finish(result)
}

/// One part of a natural sort key: numbers compare numerically and sort
/// before text at the same position.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Num(u64),
    Text(String),
}
/// The natural sort key of a version id ("1.10" after "1.9").
pub fn natural_key(s: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut digits = false;
    let push = |cur: &mut String, digits: bool, out: &mut Vec<Part>| {
        if cur.is_empty() {
            return;
        }
        let p = std::mem::take(cur);
        out.push(match (digits, p.parse::<u64>()) {
            (true, Ok(n)) => Part::Num(n),
            _ => Part::Text(p),
        });
    };
    for c in s.chars() {
        let d = c.is_ascii_digit();
        if d != digits {
            push(&mut cur, digits, &mut out);
            digits = d;
        }
        cur.push(c);
    }
    push(&mut cur, digits, &mut out);
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn concurrent_changes_merge_and_newer_files_are_kept() -> R {
        let t = tempfile::tempdir()?;
        let path = t.path().join("tui").join(FILE);
        update(&path, |o| {
            o.favorites.insert("a".into());
        })?;
        // Another process: its change is applied to the current file.
        update(&path, |o| {
            o.groups.insert("b".into(), "Survival".into());
        })?;
        let (o, writable, warn) = load(&path);
        assert!(o.favorites.contains("a") && o.groups.get("b").is_some_and(|g| g == "Survival"));
        assert!(writable.is_some() && warn.is_none());
        std::fs::write(&path, br#"{"schema":9}"#)?;
        let (_, writable, warn) = load(&path);
        assert!(writable.is_none() && warn.is_some());
        assert!(update(&path, |o| o.sort = SortMode::Created).is_err());
        assert_eq!(std::fs::read(&path)?, br#"{"schema":9}"#);
        assert_eq!(clean_group("  A\u{1b}[31mB\n "), "A[31mB");
        assert_eq!(safe("x\u{1b}[2Jy"), "x?[2Jy");
        assert!(natural_key("1.9") < natural_key("1.10"));
        assert!(natural_key("1.21") < natural_key("1.21.1"));
        Ok(())
    }
}
