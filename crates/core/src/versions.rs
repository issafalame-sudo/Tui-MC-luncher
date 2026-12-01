//! Loader version ordering and release-channel classification.
//!
//! Upstream listings (Quilt meta, Forge/NeoForge `maven-metadata.xml`) are not
//! guaranteed to be ordered, so callers must never treat the first or last
//! element as "latest". Classification uses exact pre-release label tokens,
//! never substrings, so a label such as `craftmine` is not mistaken for `rc`.
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Release channel derived from version syntax only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// Targets a Minecraft snapshot/pre-release (`+snapshot-N`, `+pre-N`, `+rc-N`).
    Snapshot,
    /// Unknown or `alpha` pre-release label; conservatively the least stable.
    Alpha,
    Beta,
    ReleaseCandidate,
    Release,
}
impl Channel {
    pub fn is_stable(self) -> bool {
        self == Self::Release
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Alpha => "alpha",
            Self::Beta => "beta",
            Self::ReleaseCandidate => "release_candidate",
            Self::Release => "release",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Number(u64),
    Text(String),
}
fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut numeric = None;
    let flush = |current: &mut String, out: &mut Vec<Token>, numeric: bool| {
        if current.is_empty() {
            return;
        }
        out.push(if numeric {
            // Oversized numeric components saturate instead of failing.
            Token::Number(current.parse().unwrap_or(u64::MAX))
        } else {
            Token::Text(current.to_ascii_lowercase())
        });
        current.clear();
    };
    for c in text.chars() {
        if matches!(c, '.' | '-' | '_' | '+') {
            flush(&mut current, &mut out, numeric.unwrap_or(false));
            numeric = None;
            continue;
        }
        let digit = c.is_ascii_digit();
        if numeric.is_some_and(|n| n != digit) {
            flush(&mut current, &mut out, numeric.unwrap_or(false));
        }
        numeric = Some(digit);
        current.push(c);
    }
    flush(&mut current, &mut out, numeric.unwrap_or(false));
    out
}

struct Parsed {
    core: Vec<Token>,
    pre: Vec<Token>,
    build: Vec<Token>,
}
fn parse(version: &str) -> Parsed {
    let (main, build) = version.split_once('+').unwrap_or((version, ""));
    let (core, pre) = main.split_once('-').unwrap_or((main, ""));
    Parsed {
        core: tokens(core),
        pre: tokens(pre),
        build: tokens(build),
    }
}
fn label_rank(text: &str) -> Option<u8> {
    match text {
        "alpha" | "a" => Some(0),
        "beta" | "b" => Some(1),
        "pre" | "rc" => Some(2),
        _ => None,
    }
}

/// Classify by exact label tokens. A non-numeric core component is treated as
/// an unknown pre-release (alpha), never as a stable release.
pub fn channel(version: &str) -> Channel {
    let parsed = parse(version);
    if parsed
        .build
        .iter()
        .any(|t| matches!(t, Token::Text(s) if matches!(s.as_str(), "snapshot" | "pre" | "rc")))
    {
        return Channel::Snapshot;
    }
    if parsed.core.iter().any(|t| matches!(t, Token::Text(_))) {
        return Channel::Alpha;
    }
    let mut lowest: Option<u8> = None;
    let mut unknown_label = false;
    for token in &parsed.pre {
        if let Token::Text(s) = token {
            match label_rank(s) {
                Some(rank) => lowest = Some(lowest.map_or(rank, |l| l.min(rank))),
                None => unknown_label = true,
            }
        }
    }
    if parsed.pre.is_empty() {
        return Channel::Release;
    }
    if unknown_label {
        return Channel::Alpha;
    }
    match lowest {
        Some(0) | None => Channel::Alpha,
        Some(1) => Channel::Beta,
        _ => Channel::ReleaseCandidate,
    }
}

fn compare_tokens(a: &[Token], b: &[Token], missing_is_zero: bool) -> Ordering {
    let len = a.len().max(b.len());
    for i in 0..len {
        let ordering = match (a.get(i), b.get(i)) {
            (Some(Token::Number(x)), Some(Token::Number(y))) => x.cmp(y),
            (Some(Token::Text(x)), Some(Token::Text(y))) => match (label_rank(x), label_rank(y)) {
                (Some(rx), Some(ry)) => rx.cmp(&ry),
                _ => x.cmp(y),
            },
            // Numeric identifiers sort below textual ones (SemVer convention).
            (Some(Token::Number(_)), Some(Token::Text(_))) => Ordering::Less,
            (Some(Token::Text(_)), Some(Token::Number(_))) => Ordering::Greater,
            (Some(Token::Number(x)), None) if missing_is_zero => x.cmp(&0),
            (None, Some(Token::Number(y))) if missing_is_zero => 0.cmp(y),
            (Some(_), None) => Ordering::Greater,
            (None, Some(_)) => Ordering::Less,
            (None, None) => Ordering::Equal,
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

/// Total order: numeric core, then release above pre-release, then pre-release
/// labels (alpha < beta < pre/rc) and numbers, then build metadata, then text.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (pa, pb) = (parse(a), parse(b));
    compare_tokens(&pa.core, &pb.core, true)
        .then_with(|| match (pa.pre.is_empty(), pb.pre.is_empty()) {
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => compare_tokens(&pa.pre, &pb.pre, false),
        })
        .then_with(|| compare_tokens(&pa.build, &pb.build, false))
        .then_with(|| a.cmp(b))
}

/// Sort newest first.
pub fn sort_newest_first<T>(items: &mut [T], key: impl Fn(&T) -> &str) {
    items.sort_by(|a, b| compare(key(b), key(a)));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classification_uses_exact_labels() {
        for (v, c) in [
            ("21.1.268", Channel::Release),
            ("0.29.2", Channel::Release),
            ("20.2.3-beta", Channel::Beta),
            ("0.20.0-beta.9", Channel::Beta),
            ("0.30.0-rc.1", Channel::ReleaseCandidate),
            ("1.0.0-pre.2", Channel::ReleaseCandidate),
            ("0.17.0-alpha.3", Channel::Alpha),
            ("26.1.0.0-alpha.15+pre-3", Channel::Snapshot),
            ("26.1.0.0-alpha.1+snapshot-1", Channel::Snapshot),
            // Substring "rc"/"craft" must not imply a release candidate.
            ("0.25w14craftmine.3-beta", Channel::Alpha),
            ("1.2.3-source", Channel::Alpha),
            ("0.29.0+build.4", Channel::Release),
        ] {
            assert_eq!(channel(v), c, "{v}");
        }
    }
    #[test]
    fn ordering_is_numeric_and_prerelease_aware() {
        let mut v = vec![
            "47.4.5",
            "47.4.10",
            "47.4.4",
            "47.4.29",
            "0.20.0-beta.9",
            "0.20.0",
            "0.20.0-beta.10",
            "0.20.0-rc.1",
            "26.1.0.0-alpha.1+snapshot-1",
            "26.1.0.0-alpha.10+snapshot-6",
            "26.1.0.0-alpha.2+snapshot-1",
            "26.1.2.130",
            "26.1.2.129",
        ];
        sort_newest_first(&mut v, |s| s);
        assert_eq!(
            v,
            [
                "47.4.29",
                "47.4.10",
                "47.4.5",
                "47.4.4",
                "26.1.2.130",
                "26.1.2.129",
                "26.1.0.0-alpha.10+snapshot-6",
                "26.1.0.0-alpha.2+snapshot-1",
                "26.1.0.0-alpha.1+snapshot-1",
                "0.20.0",
                "0.20.0-rc.1",
                "0.20.0-beta.10",
                "0.20.0-beta.9",
            ]
        );
        // Numerically equal spellings still have a deterministic, total order.
        assert_eq!(compare("1.0", "1.0.0"), Ordering::Less);
        assert_eq!(compare("1.0.0", "1.0"), Ordering::Greater);
        assert_eq!(compare("47.4.10", "47.4.10"), Ordering::Equal);
    }
}
