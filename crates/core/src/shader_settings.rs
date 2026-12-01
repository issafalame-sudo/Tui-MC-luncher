//! Dynamic shader-pack settings engine (Iris/OptiFine-compatible packs).
//!
//! Settings are discovered from the pack itself, never hard-coded. The rules
//! follow Iris's source (`OptionAnnotatedSource`, `ParsedString`,
//! `IncludeGraph`, `ShaderProperties`, `ProfileSet`, `LanguageMap`; branches
//! 26.1/26.3, read 2026-11-29):
//!
//! * Files: known program start files (`gbuffers_*`, `shadow*`, `dh_*`,
//!   `final`, numbered `composite`/`deferred`/…; `.vsh .tcs .tes .gsh .fsh`,
//!   plus `.csh` for compute-capable programs) in `shaders/` and each
//!   dimension folder, then transitive `#include`s. A leading `/` resolves
//!   from `shaders/`, otherwise relative to the including file; `..` cannot
//!   leave the root.
//! * Boolean option: `#define NAME` (on) / `//#define NAME` (off), optionally
//!   followed by a `//` comment, and referenced by an exact `#ifdef NAME` /
//!   `#ifndef NAME` line somewhere in the loaded graph.
//! * Value option: `#define NAME VALUE // [a b c] description`; the bracket
//!   list is required; a default missing from the list is appended.
//! * `const int|float|bool NAME = V;` only for Iris's whitelisted names;
//!   int/float need a `[..]` list.
//! * Options with conflicting defaults across files are ambiguous and Iris
//!   ignores them; they are reported, never editable.
//! * `screen`, `screen.<N>`, `*.columns`, `sliders` and `profile.*` come
//!   from the raw (non-preprocessed) `shaders.properties`, as in Iris.
//! * User values live in `shaderpacks/<pack entry name>.txt` (Java
//!   Properties, ISO-8859-1). Only non-default values are written; unknown
//!   keys are preserved here (Iris itself drops them on its next load).
//!
//! Nothing is executed or compiled. Reads are bounded (file count, size,
//! total bytes), include cycles are detected, and archive entries pass the
//! shared archive policy. Unlike Iris, writes validate values against the
//! declared list; Iris accepts any string from the file verbatim.
use crate::{Error, Result, archives, downloads::Cancellation, properties, storage};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
};

const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 96 * 1024 * 1024;
const MAX_SETTINGS_FILE: u64 = 1024 * 1024;

const SINGLE_PROGRAMS: &[&str] = &[
    "gbuffers_basic",
    "gbuffers_line",
    "gbuffers_textured",
    "gbuffers_textured_lit",
    "gbuffers_skybasic",
    "gbuffers_skytextured",
    "gbuffers_clouds",
    "gbuffers_terrain",
    "gbuffers_terrain_solid",
    "gbuffers_terrain_cutout",
    "gbuffers_damagedblock",
    "gbuffers_block",
    "gbuffers_block_translucent",
    "gbuffers_beaconbeam",
    "gbuffers_item",
    "gbuffers_entities",
    "gbuffers_entities_translucent",
    "gbuffers_lightning",
    "gbuffers_particles",
    "gbuffers_particles_translucent",
    "gbuffers_entities_glowing",
    "gbuffers_armor_glint",
    "gbuffers_spidereyes",
    "gbuffers_hand",
    "gbuffers_weather",
    "gbuffers_water",
    "gbuffers_hand_water",
    "shadow_solid",
    "shadow_cutout",
    "shadow_water",
    "shadow_entities",
    "shadow_lightning",
    "shadow_block",
    "dh_terrain",
    "dh_water",
    "dh_generic",
    "dh_shadow",
];
const COMPUTE_SINGLE: &[&str] = &["shadow", "final"];
const ARRAY_PROGRAMS: &[&str] = &[
    "setup",
    "begin",
    "shadowcomp",
    "prepare",
    "deferred",
    "composite",
];
const STAGES: &[&str] = &[".vsh", ".tcs", ".tes", ".gsh", ".fsh"];

const CONST_NAMES: &[&str] = &[
    "shadowMapResolution",
    "shadowDistance",
    "voxelDistance",
    "shadowDistanceRenderMul",
    "entityShadowDistanceMul",
    "shadowIntervalSize",
    "generateShadowMipmap",
    "generateShadowColorMipmap",
    "shadowHardwareFiltering",
    "shadowtex0Mipmap",
    "shadowtexMipmap",
    "shadowtex1Mipmap",
    "shadowtex0Nearest",
    "shadowtexNearest",
    "shadow0MinMagNearest",
    "shadowtex1Nearest",
    "shadow1MinMagNearest",
    "wetnessHalflife",
    "drynessHalflife",
    "eyeBrightnessHalflife",
    "centerDepthHalflife",
    "sunPathRotation",
    "ambientOcclusionLevel",
    "superSamplingLevel",
    "noiseTextureResolution",
];
fn const_allowed(name: &str) -> bool {
    if CONST_NAMES.contains(&name) {
        return true;
    }
    (0..8).any(|i| {
        [
            format!("shadowcolor{i}Mipmap"),
            format!("shadowColor{i}Mipmap"),
            format!("shadowcolor{i}Nearest"),
            format!("shadowColor{i}Nearest"),
            format!("shadowcolor{i}MinMagNearest"),
            format!("shadowColor{i}MinMagNearest"),
            format!("shadowHardwareFiltering{i}"),
        ]
        .iter()
        .any(|n| n == name)
    })
}

// ---- pack access --------------------------------------------------------

enum Source {
    Zip {
        archive: zip::ZipArchive<std::fs::File>,
        /// Entry-name prefix of `shaders/` (e.g. `Pack-main/shaders/`).
        root: String,
        names: BTreeSet<String>,
    },
    Dir {
        root: PathBuf,
    },
}
impl Source {
    fn open(path: &Path, cancel: &Cancellation) -> Result<Self> {
        let meta = std::fs::symlink_metadata(path)
            .map_err(|e| Error::io("inspect shader pack", path, e))?;
        if meta.file_type().is_dir() {
            let root = path.join("shaders");
            if !std::fs::symlink_metadata(&root).is_ok_and(|m| m.file_type().is_dir()) {
                return Err(Error::Invalid("pack has no shaders/ directory".into()));
            }
            return Ok(Self::Dir { root });
        }
        let file = storage::open_regular(path, false)?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("not a ZIP shader pack"))?;
        let names =
            archives::validate_archive(&mut archive, crate::shaders::SHADER_LIMITS, cancel)?;
        let root = crate::shaders::shaders_root(&names)
            .ok_or_else(|| Error::Invalid("archive contains no shaders/ folder".into()))?;
        Ok(Self::Zip {
            archive,
            root,
            names: names.into_iter().collect(),
        })
    }
    /// Read `rel` (relative to `shaders/`, `/`-separated, normalized).
    fn read(&mut self, rel: &str) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Zip {
                archive,
                root,
                names,
            } => {
                let name = format!("{root}{rel}");
                if !names.contains(&name) {
                    return Ok(None);
                }
                archives::read_entry(archive, &name, MAX_FILE_BYTES).map(Some)
            }
            Self::Dir { root } => {
                let mut path = root.clone();
                for part in rel.split('/') {
                    path.push(part);
                    // Never follow links out of the pack.
                    match std::fs::symlink_metadata(&path) {
                        Ok(m) if m.file_type().is_symlink() => {
                            return Err(Error::Invalid(format!("pack contains a symlink: {rel}")));
                        }
                        Ok(_) => {}
                        Err(_) => return Ok(None),
                    }
                }
                let mut f = match storage::open_regular(&path, false) {
                    Ok(f) => f,
                    Err(_) => return Ok(None),
                };
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(
                    &mut std::io::Read::take(&mut f, MAX_FILE_BYTES + 1),
                    &mut bytes,
                )
                .map_err(|e| Error::io("read shader file", &path, e))?;
                if bytes.len() as u64 > MAX_FILE_BYTES {
                    return Err(Error::Unsupported("shader source file exceeds 4 MiB"));
                }
                Ok(Some(bytes))
            }
        }
    }
    /// Direct files of `folder` (`""` or `world0/`), relative to `shaders/`.
    fn files_in(&self, folder: &str) -> BTreeSet<String> {
        match self {
            Self::Zip { root, names, .. } => names
                .iter()
                .filter_map(|n| n.strip_prefix(root.as_str())?.strip_prefix(folder))
                .filter(|n| !n.is_empty() && !n.contains('/'))
                .map(|n| format!("{folder}{n}"))
                .collect(),
            Self::Dir { root } => std::fs::read_dir(root.join(folder.trim_end_matches('/')))
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .map(|n| format!("{folder}{n}"))
                .collect(),
        }
    }
    /// Direct `.lang` files under `shaders/lang/`.
    fn lang_files(&self) -> Vec<String> {
        match self {
            Self::Zip { root, names, .. } => names
                .iter()
                .filter_map(|n| n.strip_prefix(root.as_str()))
                .filter_map(|n| n.strip_prefix("lang/"))
                .filter(|n| !n.contains('/') && n.to_ascii_lowercase().ends_with(".lang"))
                .map(|n| format!("lang/{n}"))
                .collect(),
            Self::Dir { root } => std::fs::read_dir(root.join("lang"))
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.to_ascii_lowercase().ends_with(".lang"))
                .map(|n| format!("lang/{n}"))
                .collect(),
        }
    }
}

/// Normalize an include target against the including file's directory.
fn resolve_include(from: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        let dir = from.rsplit_once('/').map_or("", |(d, _)| d);
        dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for p in target.split(['/', '\\']) {
        match p {
            "" | "." => {}
            // Iris clamps `..` at the root.
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
fn include_target(line: &str) -> Option<String> {
    let t = line.trim();
    let rest = t.strip_prefix("#include")?;
    // Iris: substring("#include ".length()), trimmed, one quote each side.
    let rest = rest.get(1..).unwrap_or("").trim();
    let rest = rest.strip_prefix('"').unwrap_or(rest);
    let rest = rest.strip_suffix('"').unwrap_or(rest);
    (!rest.is_empty()).then(|| rest.to_owned())
}

// ---- line parsing (OptionAnnotatedSource / ParsedString) ----------------

struct Cursor<'a> {
    s: &'a str,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, prefix: &str) -> bool {
        match self.s.strip_prefix(prefix) {
            Some(r) => {
                self.s = r;
                true
            }
            None => false,
        }
    }
    fn whitespace(&mut self) -> bool {
        if self.s.starts_with(char::is_whitespace) {
            self.s = self.s.trim_start();
            true
        } else {
            false
        }
    }
    fn word(&mut self) -> Option<&'a str> {
        let end = self
            .s
            .find(|c: char| !(c.is_ascii_digit() || c.is_alphabetic() || c == '_'))
            .unwrap_or(self.s.len());
        if end == 0 {
            return None;
        }
        let (w, r) = self.s.split_at(end);
        self.s = r;
        Some(w)
    }
    fn number(&mut self) -> Option<&'a str> {
        let b = self.s.as_bytes();
        let mut i = 0;
        if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        let start_digits = i;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
            i += 1;
        }
        if i < b.len() && (b[i] == b'e' || b[i] == b'E') && i > start_digits {
            let mut j = i + 1;
            if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_digit() {
                i = j;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
        }
        let text = &self.s[..i];
        if text.parse::<f64>().is_err() {
            return None;
        }
        // A trailing f/F is taken only when more text follows.
        if i + 1 < b.len() && (b[i] == b'f' || b[i] == b'F') {
            i += 1;
        }
        let (n, r) = self.s.split_at(i);
        self.s = r;
        Some(n)
    }
    fn word_or_number(&mut self) -> Option<&'a str> {
        let save = self.s;
        if let Some(n) = self.number()
            && (self.s.is_empty()
                || self.s.starts_with(char::is_whitespace)
                || self.s.starts_with('/')
                || self.s.starts_with(';'))
        {
            return Some(n);
        }
        self.s = save;
        self.word()
    }
    fn comment(&mut self) -> Option<&'a str> {
        if !self.s.starts_with("//") {
            return None;
        }
        let r = self.s.trim_start_matches('/');
        self.s = "";
        Some(r.trim())
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Parsed {
    Reference(String),
    Bool {
        name: String,
        default: bool,
        comment: Option<String>,
        constant: bool,
    },
    Value {
        name: String,
        default: String,
        values: Vec<String>,
        comment: Option<String>,
        constant: Option<&'static str>,
    },
    Rejected(String),
}

fn bracket_list(comment: &str) -> Option<(Vec<String>, String)> {
    let open = comment.find('[')?;
    let close = open + comment[open..].find(']')?;
    let values = comment[open + 1..close]
        .split(' ')
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect();
    let rest = format!("{}{}", &comment[..open], &comment[close + 1..]);
    Some((values, rest.trim().to_owned()))
}
fn non_empty(s: &str) -> Option<String> {
    (!s.trim().is_empty()).then(|| s.trim().to_owned())
}

fn parse_line(raw: &str) -> Option<Parsed> {
    if !(raw.contains("#define")
        || raw.contains("const")
        || raw.contains("#ifdef")
        || raw.contains("#ifndef"))
    {
        return None;
    }
    let line = raw.trim();
    for kw in ["#ifdef", "#ifndef"] {
        if let Some(rest) = line.strip_prefix(kw) {
            let mut c = Cursor { s: rest };
            if !c.whitespace() {
                return None;
            }
            let name = c.word()?;
            c.s = c.s.trim_end();
            return c.s.is_empty().then(|| Parsed::Reference(name.into()));
        }
    }
    if let Some(rest) = line.strip_prefix("const") {
        return Some(parse_const(rest));
    }
    if !line.contains("#define") {
        return None;
    }
    let mut c = Cursor { s: line };
    let commented = c.s.starts_with("//");
    if commented {
        c.s = c.s.trim_start_matches('/');
        c.whitespace();
    }
    if !c.take("#define") {
        return None;
    }
    if !c.whitespace() {
        return Some(Parsed::Rejected("#define without whitespace".into()));
    }
    let Some(name) = c.word() else {
        return Some(Parsed::Rejected("#define without a name".into()));
    };
    let name = name.to_owned();
    if c.s.is_empty() {
        return Some(Parsed::Bool {
            name,
            default: !commented,
            comment: None,
            constant: false,
        });
    }
    let had_space = c.whitespace();
    if let Some(comment) = c.comment() {
        return Some(Parsed::Bool {
            name,
            default: !commented,
            comment: non_empty(comment),
            constant: false,
        });
    }
    if commented {
        return Some(Parsed::Rejected(format!(
            "{name}: commented value define is not an option"
        )));
    }
    if !had_space {
        return Some(Parsed::Rejected(format!("{name}: malformed define")));
    }
    let Some(value) = c.word_or_number() else {
        return Some(Parsed::Rejected(format!(
            "{name}: value is not a word or number"
        )));
    };
    let value = value.to_owned();
    c.whitespace();
    let Some(comment) = c.comment() else {
        return Some(Parsed::Rejected(format!(
            "{name}: value define without // [values] comment"
        )));
    };
    let Some((mut values, desc)) = bracket_list(comment) else {
        return Some(Parsed::Rejected(format!(
            "{name}: no [allowed values] list"
        )));
    };
    if !values.contains(&value) {
        values.push(value.clone());
    }
    Some(Parsed::Value {
        name,
        default: value,
        values,
        comment: non_empty(&desc),
        constant: None,
    })
}

fn parse_const(rest: &str) -> Parsed {
    let mut c = Cursor { s: rest };
    if !c.whitespace() {
        return Parsed::Rejected("const without whitespace".into());
    }
    let ty: &'static str = if c.take("int") {
        "int"
    } else if c.take("float") {
        "float"
    } else if c.take("bool") {
        "bool"
    } else {
        return Parsed::Rejected("unsupported const type".into());
    };
    if !c.whitespace() {
        return Parsed::Rejected("const type without whitespace".into());
    }
    let Some(name) = c.word() else {
        return Parsed::Rejected("const without a name".into());
    };
    let name = name.to_owned();
    c.whitespace();
    if !c.take("=") {
        return Parsed::Rejected(format!("{name}: const without ="));
    }
    c.whitespace();
    let Some(value) = c.word_or_number() else {
        return Parsed::Rejected(format!("{name}: const value is not a literal"));
    };
    let value = value.to_owned();
    c.whitespace();
    if !c.take(";") {
        return Parsed::Rejected(format!("{name}: const without ;"));
    }
    c.whitespace();
    let comment = if c.s.is_empty() {
        None
    } else {
        match c.comment() {
            Some(x) => Some(x.to_owned()),
            None => return Parsed::Rejected(format!("{name}: trailing text after const")),
        }
    };
    if !const_allowed(&name) {
        return Parsed::Rejected(format!("{name}: const is not an Iris-configurable name"));
    }
    if ty == "bool" {
        return match value.as_str() {
            "true" | "false" => Parsed::Bool {
                name,
                default: value == "true",
                comment: comment.as_deref().and_then(non_empty),
                constant: true,
            },
            _ => Parsed::Rejected(format!("{name}: bool const is not true/false")),
        };
    }
    let Some((mut values, desc)) = comment.as_deref().and_then(bracket_list) else {
        return Parsed::Rejected(format!("{name}: const without [allowed values]"));
    };
    if !values.contains(&value) {
        values.push(value.clone());
    }
    Parsed::Value {
        name,
        default: value,
        values,
        comment: non_empty(&desc),
        constant: Some(ty),
    }
}

// ---- model --------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub file: String,
    pub line: usize,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingType {
    Boolean,
    /// Value option whose allowed values are all numbers.
    Number,
    /// Value option with non-numeric allowed values.
    Enum,
}
#[derive(Debug, Clone, Serialize)]
pub struct ProfileUse {
    pub profile: String,
    pub value: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct Setting {
    pub id: String,
    pub display_name: String,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub kind: SettingType,
    pub default: String,
    pub current: String,
    pub modified: bool,
    pub values: Vec<String>,
    pub value_labels: BTreeMap<String, String>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    pub slider: bool,
    /// Screens from the main screen to the one that shows this option
    /// (empty for the main screen); `None` if no screen shows it.
    pub menu_path: Option<Vec<String>>,
    pub source: &'static str,
    pub locations: Vec<Location>,
    pub profiles: Vec<ProfileUse>,
    /// Problems with the stored override (e.g. not an allowed value).
    pub override_issue: Option<String>,
    pub class: SettingClass,
    /// False for internal macros and informational entries.
    pub editable: bool,
}

/// How a discovered option should be presented. Iris itself registers every
/// option it discovers (and applies `.txt` values to them), but only screen
/// entries are shown in its menu. The classes separate genuine settings from
/// per-program technical macros using evidence from the pack itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingClass {
    /// Placed on a screen (directly, through a sub-screen or `*`).
    Visible,
    /// Not on any screen but documented (translation, comment), listed as a
    /// slider or used by a profile: a genuine option the menu omits.
    Hidden,
    /// Not on any screen, undocumented, unused by profiles, and defined only
    /// in program start files (e.g. `#define FRAGMENT_SHADER` at the top of
    /// each `.fsh`) or inside preprocessor conditionals (include guards such
    /// as `#ifndef INCLUDE_SKY` / `#define INCLUDE_SKY`, or capability
    /// defines like `HAS_F16`): a technical macro. Read-only.
    Internal,
    /// A value option with a single allowed value (e.g. Complementary's
    /// `info0` buttons): informational. Read-only.
    Informational,
}
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Element {
    Option {
        id: String,
    },
    Screen {
        id: String,
        label: String,
    },
    Profile,
    Empty,
    /// A name that is not a discovered option (Iris shows an empty slot).
    Missing {
        name: String,
    },
}
#[derive(Debug, Clone, Serialize)]
pub struct Screen {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub columns: u32,
    pub elements: Vec<Element>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub id: String,
    pub label: String,
    /// Effective option values after inheritance (known options only).
    pub values: BTreeMap<String, String>,
    pub disabled_programs: Vec<String>,
    pub unknown_entries: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Ambiguous {
    pub id: String,
    pub defaults: Vec<String>,
    pub locations: Vec<Location>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ShaderSettings {
    pub pack: String,
    pub locale: String,
    pub files_scanned: usize,
    pub settings: Vec<Setting>,
    pub screens: Vec<Screen>,
    pub profiles: Vec<Profile>,
    pub current_profile: Option<String>,
    pub ambiguous: Vec<Ambiguous>,
    /// Boolean defines never referenced by `#ifdef`/`#ifndef` (not options).
    pub unreferenced: Vec<String>,
    /// Keys in the override file that are not discovered options (kept).
    pub unknown_overrides: Vec<String>,
    /// Problems that would make Iris refuse the pack, or parse deviations.
    pub diagnostics: Vec<String>,
}
impl ShaderSettings {
    pub fn get(&self, id: &str) -> Option<&Setting> {
        self.settings.iter().find(|s| s.id == id)
    }
}

#[derive(Clone)]
enum Raw {
    Bool {
        default: bool,
        comment: Option<String>,
        constant: bool,
    },
    Value {
        default: String,
        values: Vec<String>,
        comment: Option<String>,
        constant: Option<&'static str>,
    },
}

/// Analyze a pack (ZIP or directory) plus its override file.
pub fn analyze(
    pack: &Path,
    overrides: Option<&Path>,
    locale: &str,
    cancel: &Cancellation,
) -> Result<ShaderSettings> {
    let mut source = Source::open(pack, cancel)?;
    let mut diagnostics = Vec::new();
    // Dimension folders.
    let dim_props = source.read("dimension.properties")?;
    let mut folders = vec![String::new()];
    match dim_props {
        Some(bytes) => {
            for e in properties::parse(&properties::latin1(&bytes)) {
                if let Some(f) = e.key.strip_prefix("dimension.")
                    && !f.is_empty()
                    && !f.contains("..")
                    && !folders.contains(&format!("{f}/"))
                {
                    folders.push(format!("{f}/"));
                }
            }
        }
        None => folders.extend(["world0/", "world-1/", "world1/"].map(String::from)),
    }
    let mut starts = Vec::new();
    for folder in &folders {
        let present = source.files_in(folder);
        if present.is_empty() {
            continue;
        }
        let mut programs: Vec<(String, bool)> = SINGLE_PROGRAMS
            .iter()
            .map(|p| ((*p).to_owned(), false))
            .collect();
        programs.extend(COMPUTE_SINGLE.iter().map(|p| ((*p).to_owned(), true)));
        for a in ARRAY_PROGRAMS {
            programs.push(((*a).to_owned(), true));
            programs.extend((1..100).map(|i| (format!("{a}{i}"), true)));
        }
        for (p, compute) in programs {
            for ext in STAGES {
                starts.push(format!("{folder}{p}{ext}"));
            }
            if compute {
                starts.push(format!("{folder}{p}.csh"));
                starts.extend(('a'..='z').map(|c| format!("{folder}{p}_{c}.csh")));
            }
        }
        starts.retain(|s| !s.starts_with(folder.as_str()) || present.contains(s));
    }
    // Load the include graph breadth-first; each file is read once.
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut total = 0u64;
    for s in starts.iter().cloned() {
        cancel.check()?;
        if let Some(bytes) = source.read(&s)? {
            total += bytes.len() as u64;
            if total > MAX_TOTAL_BYTES || files.len() >= MAX_FILES {
                return Err(Error::Unsupported(
                    "shader sources exceed the parsing limits",
                ));
            }
            files.insert(s.clone(), split_lines(&bytes, &s, &mut diagnostics));
            queue.push_back(s);
        }
    }
    if files.is_empty() {
        diagnostics.push("no known program files were found; Iris would load no programs".into());
    }
    while let Some(file) = queue.pop_front() {
        cancel.check()?;
        let targets: Vec<String> = files[&file]
            .iter()
            .filter_map(|l| include_target(l))
            .collect();
        for t in targets {
            let Some(resolved) = resolve_include(&file, &t) else {
                diagnostics.push(format!("{file}: empty #include target"));
                continue;
            };
            edges
                .entry(file.clone())
                .or_default()
                .push(resolved.clone());
            if resolved == file {
                diagnostics.push(format!("{file} includes itself (Iris refuses the pack)"));
                continue;
            }
            if files.contains_key(&resolved) {
                continue;
            }
            if files.len() >= MAX_FILES {
                return Err(Error::Unsupported(
                    "shader pack include graph exceeds 4096 files",
                ));
            }
            match source.read(&resolved)? {
                Some(bytes) => {
                    total += bytes.len() as u64;
                    if total > MAX_TOTAL_BYTES {
                        return Err(Error::Unsupported("shader sources exceed 96 MiB"));
                    }
                    files.insert(
                        resolved.clone(),
                        split_lines(&bytes, &resolved, &mut diagnostics),
                    );
                    queue.push_back(resolved);
                }
                None => diagnostics.push(format!(
                    "{file}: missing include {resolved} (Iris refuses the pack)"
                )),
            }
        }
    }
    if let Some(cycle) = find_cycle(&edges) {
        diagnostics.push(format!(
            "include cycle {} (Iris refuses the pack)",
            cycle.join(" -> ")
        ));
    }
    // Options.
    let mut references = BTreeSet::new();
    let mut found: BTreeMap<(bool, String), Vec<(Raw, Location)>> = BTreeMap::new();
    let mut order: Vec<(bool, String)> = Vec::new();
    // Locations of defines inside a preprocessor conditional (including
    // include guards): environment-dependent, used for classification only.
    let mut conditional: BTreeSet<(String, usize)> = BTreeSet::new();
    for (file, lines) in &files {
        let mut depth = 0usize;
        for (i, line) in lines.iter().enumerate() {
            let loc = Location {
                file: file.clone(),
                line: i + 1,
            };
            let trimmed = line.trim_start();
            if trimmed.starts_with("#if") {
                depth += 1;
            } else if trimmed.starts_with("#endif") {
                depth = depth.saturating_sub(1);
            } else if depth > 0 && trimmed.contains("#define") {
                conditional.insert((file.clone(), i + 1));
            }
            match parse_line(line) {
                Some(Parsed::Reference(n)) => {
                    references.insert(n);
                }
                Some(Parsed::Bool {
                    name,
                    default,
                    comment,
                    constant,
                }) => {
                    let key = (true, name);
                    if !found.contains_key(&key) {
                        order.push(key.clone());
                    }
                    found.entry(key).or_default().push((
                        Raw::Bool {
                            default,
                            comment,
                            constant,
                        },
                        loc,
                    ));
                }
                Some(Parsed::Value {
                    name,
                    default,
                    values,
                    comment,
                    constant,
                }) => {
                    let key = (false, name);
                    if !found.contains_key(&key) {
                        order.push(key.clone());
                    }
                    found.entry(key).or_default().push((
                        Raw::Value {
                            default,
                            values,
                            comment,
                            constant,
                        },
                        loc,
                    ));
                }
                Some(Parsed::Rejected(_)) | None => {}
            }
        }
    }
    let mut ambiguous = Vec::new();
    let mut unreferenced = Vec::new();
    let mut merged: Vec<(String, Raw, Vec<Location>)> = Vec::new();
    for key in &order {
        let occurrences = &found[key];
        let defaults: BTreeSet<String> = occurrences
            .iter()
            .map(|(r, _)| match r {
                Raw::Bool { default, .. } => default.to_string(),
                Raw::Value { default, .. } => default.clone(),
            })
            .collect();
        let locations: Vec<Location> = occurrences.iter().map(|(_, l)| l.clone()).collect();
        if defaults.len() > 1 {
            ambiguous.push(Ambiguous {
                id: key.1.clone(),
                defaults: defaults.into_iter().collect(),
                locations,
            });
            continue;
        }
        if key.0 && !references.contains(&key.1) {
            unreferenced.push(key.1.clone());
            continue;
        }
        // First non-empty comment wins; value lists merge in order.
        let mut raw = occurrences[0].0.clone();
        for (r, _) in &occurrences[1..] {
            match (&mut raw, r) {
                (Raw::Bool { comment, .. }, Raw::Bool { comment: c, .. }) if comment.is_none() => {
                    *comment = c.clone()
                }
                (
                    Raw::Value {
                        comment, values, ..
                    },
                    Raw::Value {
                        comment: c,
                        values: v,
                        ..
                    },
                ) => {
                    if comment.is_none() {
                        *comment = c.clone();
                    }
                    for x in v {
                        if !values.contains(x) {
                            values.push(x.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        merged.push((key.1.clone(), raw, locations));
    }
    let names: BTreeSet<String> = merged.iter().map(|m| m.0.clone()).collect();
    let both: Vec<&String> = names
        .iter()
        .filter(|n| merged.iter().filter(|m| &m.0 == *n).count() > 1)
        .collect();
    for n in both {
        diagnostics.push(format!(
            "{n} is both a boolean and a value option; only the first is editable here"
        ));
    }
    // shaders.properties (raw, non-preprocessed) and lang.
    let props = source
        .read("shaders.properties")?
        .map(|b| properties::effective(&properties::latin1(&b)))
        .unwrap_or_default();
    let lang = load_lang(&mut source, locale, &mut diagnostics)?;
    let tr = |k: &str| lang.get(k).map(|v| sanitize(v)).filter(|v| !v.is_empty());
    let sliders: BTreeSet<String> = props
        .iter()
        .find(|(k, _)| k == "sliders")
        .map(|(_, v)| {
            v.split(' ')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    // Overrides.
    let (overrides_map, unknown_overrides) = match overrides {
        Some(path) => read_overrides(path, &names)?,
        None => (BTreeMap::new(), Vec::new()),
    };
    let mut settings = Vec::new();
    let mut seen = BTreeSet::new();
    for (id, raw, locations) in merged {
        if !seen.insert(id.clone()) {
            continue;
        }
        let (kind, default, values, comment, source_kind) = match raw {
            Raw::Bool {
                default,
                comment,
                constant,
            } => (
                SettingType::Boolean,
                default.to_string(),
                vec!["true".to_owned(), "false".to_owned()],
                comment,
                if constant { "const" } else { "define" },
            ),
            Raw::Value {
                default,
                values,
                comment,
                constant,
            } => {
                let numeric = values
                    .iter()
                    .all(|v| v.trim_end_matches(['f', 'F']).parse::<f64>().is_ok());
                (
                    if numeric {
                        SettingType::Number
                    } else {
                        SettingType::Enum
                    },
                    default,
                    values,
                    comment,
                    if constant.is_some() {
                        "const"
                    } else {
                        "define"
                    },
                )
            }
        };
        let mut override_issue = None;
        let current = match overrides_map.get(&id) {
            Some(v) if kind == SettingType::Boolean => {
                if v == "true" || v == "false" {
                    v.clone()
                } else {
                    override_issue = Some(format!(
                        "stored value {v:?} is not true/false; Iris uses the default"
                    ));
                    default.clone()
                }
            }
            Some(v) => {
                if !values.contains(v) {
                    override_issue = Some(format!(
                        "stored value {v:?} is not an allowed value (Iris applies it verbatim)"
                    ));
                }
                v.clone()
            }
            None => default.clone(),
        };
        let value_labels = values
            .iter()
            .filter_map(|v| tr(&format!("value.{id}.{v}")).map(|l| (v.clone(), l)))
            .collect();
        settings.push(Setting {
            display_name: tr(&format!("option.{id}")).unwrap_or_else(|| id.clone()),
            description: tr(&format!("option.{id}.comment"))
                .or(comment.map(|c| sanitize(&c)))
                .filter(|c| !c.is_empty()),
            modified: current != default,
            kind,
            default,
            current,
            values,
            value_labels,
            prefix: tr(&format!("prefix.{id}")),
            suffix: tr(&format!("suffix.{id}")),
            slider: sliders.contains(&id),
            menu_path: None,
            source: source_kind,
            locations,
            profiles: Vec::new(),
            override_issue,
            class: SettingClass::Visible,
            editable: true,
            id,
        });
    }
    // Screens.
    let mut screens = Vec::new();
    let get = |k: &str| props.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    let mut screen_names: Vec<String> = props
        .iter()
        .filter_map(|(k, _)| k.strip_prefix("screen."))
        .filter(|n| !n.is_empty() && !n.ends_with(".columns") && *n != "columns")
        .map(str::to_owned)
        .collect();
    screen_names.dedup();
    let mut placed = BTreeSet::new();
    for (id, spec) in std::iter::once((String::new(), get("screen").unwrap_or_else(|| "*".into())))
        .chain(
            screen_names
                .iter()
                .map(|n| (n.clone(), get(&format!("screen.{n}")).unwrap_or_default())),
        )
    {
        let elements: Vec<Element> = spec
            .split(' ')
            .filter(|t| !t.is_empty())
            .map(|t| match t {
                "<empty>" => Element::Empty,
                "<profile>" => Element::Profile,
                // Position marker, expanded below.
                "*" => Element::Missing { name: "*".into() },
                t if t.starts_with('[') && t.ends_with(']') && t.len() > 2 => {
                    let n = &t[1..t.len() - 1];
                    Element::Screen {
                        id: n.into(),
                        label: tr(&format!("screen.{n}")).unwrap_or_else(|| n.into()),
                    }
                }
                t if names.contains(t) => {
                    placed.insert(t.to_owned());
                    Element::Option { id: t.into() }
                }
                t => Element::Missing { name: t.into() },
            })
            .collect();
        let columns_key = if id.is_empty() {
            "screen.columns".to_owned()
        } else {
            format!("screen.{id}.columns")
        };
        let count = elements.len();
        let columns = match get(&columns_key) {
            Some(c) => c.trim().parse().unwrap_or_else(|_| {
                diagnostics.push(format!("{columns_key} is not an integer; default used"));
                if count > 18 { 3 } else { 2 }
            }),
            None => {
                if count > 18 {
                    3
                } else {
                    2
                }
            }
        };
        screens.push(Screen {
            label: if id.is_empty() {
                tr("screen").unwrap_or_else(|| "Shader options".into())
            } else {
                tr(&format!("screen.{id}")).unwrap_or_else(|| id.clone())
            },
            description: if id.is_empty() {
                None
            } else {
                tr(&format!("screen.{id}.comment"))
            },
            id,
            columns,
            elements,
        });
    }
    // Expand `*` with options not placed on any screen (declaration order).
    let rest: Vec<String> = settings
        .iter()
        .map(|s| s.id.clone())
        .filter(|i| !placed.contains(i))
        .collect();
    for screen in &mut screens {
        let mut out = Vec::new();
        for e in screen.elements.drain(..) {
            match e {
                Element::Missing { name } if name == "*" => {
                    out.extend(rest.iter().map(|i| Element::Option { id: i.clone() }));
                }
                e => out.push(e),
            }
        }
        screen.elements = out;
    }
    for s in &screens {
        for e in &s.elements {
            if let Element::Screen { id, .. } = e
                && !screens.iter().any(|x| &x.id == id)
            {
                diagnostics.push(format!("screen link [{id}] has no screen.{id} definition"));
            }
            if let Element::Missing { name } = e {
                diagnostics.push(format!("screen {:?} names {name}, which is not a discovered option (shown as an empty slot)", s.id));
            }
        }
    }
    // Menu paths: breadth-first from the main screen.
    let mut visit: VecDeque<(String, Vec<String>)> = VecDeque::from([(String::new(), Vec::new())]);
    let mut visited = BTreeSet::new();
    while let Some((sid, path)) = visit.pop_front() {
        if !visited.insert(sid.clone()) {
            continue;
        }
        let Some(screen) = screens.iter().find(|s| s.id == sid) else {
            continue;
        };
        for e in &screen.elements {
            match e {
                Element::Option { id } => {
                    if let Some(s) = settings.iter_mut().find(|s| &s.id == id)
                        && s.menu_path.is_none()
                    {
                        s.menu_path = Some(path.clone());
                    }
                }
                Element::Screen { id, .. } => {
                    let mut p = path.clone();
                    p.push(id.clone());
                    visit.push_back((id.clone(), p));
                }
                _ => {}
            }
        }
    }
    // Profiles.
    let profile_defs: BTreeMap<String, String> = props
        .iter()
        .filter_map(|(k, v)| {
            k.strip_prefix("profile.")
                .map(|n| (n.to_owned(), v.clone()))
        })
        .filter(|(n, _)| !n.is_empty())
        .collect();
    let profile_order: Vec<String> = props
        .iter()
        .filter_map(|(k, _)| k.strip_prefix("profile."))
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .collect();
    let mut profiles = Vec::new();
    for name in &profile_order {
        let mut stack = Vec::new();
        match expand_profile(name, &profile_defs, &settings, &mut stack, 0) {
            Ok((values, disabled, unknown)) => profiles.push(Profile {
                label: tr(&format!("profile.{name}")).unwrap_or_else(|| name.clone()),
                id: name.clone(),
                values,
                disabled_programs: disabled,
                unknown_entries: unknown,
            }),
            Err(e) => diagnostics.push(format!("profile.{name}: {e} (Iris refuses the pack)")),
        }
    }
    for p in &profiles {
        for (k, v) in &p.values {
            if let Some(s) = settings.iter_mut().find(|s| &s.id == k) {
                s.profiles.push(ProfileUse {
                    profile: p.id.clone(),
                    value: v.clone(),
                });
            }
        }
    }
    let start_files: BTreeSet<&str> = starts.iter().map(String::as_str).collect();
    for s in &mut settings {
        let documented = s.display_name != s.id || s.description.is_some();
        s.class = if s.kind != SettingType::Boolean && s.values.len() == 1 {
            SettingClass::Informational
        } else if s.menu_path.is_some() {
            SettingClass::Visible
        } else if !documented
            && !s.slider
            && s.profiles.is_empty()
            && s.locations.iter().all(|l| {
                start_files.contains(l.file.as_str())
                    || conditional.contains(&(l.file.clone(), l.line))
            })
        {
            SettingClass::Internal
        } else {
            SettingClass::Hidden
        };
        s.editable = matches!(s.class, SettingClass::Visible | SettingClass::Hidden);
    }
    let current_profile = current_profile(&profiles, &settings);
    Ok(ShaderSettings {
        pack: pack
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        locale: locale.into(),
        files_scanned: files.len(),
        settings,
        screens,
        profiles,
        current_profile,
        ambiguous,
        unreferenced,
        unknown_overrides,
        diagnostics,
    })
}

/// Display-safe text: Minecraft formatting codes (`§` + one character) and
/// control characters (including ESC, so no terminal sequences) removed;
/// bounded length.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(512));
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{a7}' {
            chars.next();
        } else if !c.is_control() || c == '\n' {
            out.push(c);
        }
        if out.len() >= 2048 {
            break;
        }
    }
    out.trim().to_owned()
}

fn split_lines(bytes: &[u8], name: &str, diagnostics: &mut Vec<String>) -> Vec<String> {
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t.to_owned(),
        Err(_) => {
            diagnostics.push(format!(
                "{name} is not UTF-8 (Iris refuses the pack); decoded lossily"
            ));
            String::from_utf8_lossy(bytes).into_owned()
        }
    };
    text.split(['\n'])
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect()
}

fn find_cycle(edges: &BTreeMap<String, Vec<String>>) -> Option<Vec<String>> {
    fn dfs(
        n: &str,
        edges: &BTreeMap<String, Vec<String>>,
        state: &mut BTreeMap<String, u8>,
        path: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        state.insert(n.to_owned(), 1);
        path.push(n.to_owned());
        for m in edges.get(n).into_iter().flatten() {
            if m == n {
                continue;
            }
            match state.get(m.as_str()) {
                Some(1) => {
                    let start = path.iter().position(|p| p == m).unwrap_or(0);
                    let mut c = path[start..].to_vec();
                    c.push(m.clone());
                    return Some(c);
                }
                Some(_) => {}
                None => {
                    if let Some(c) = dfs(m, edges, state, path) {
                        return Some(c);
                    }
                }
            }
        }
        path.pop();
        state.insert(n.to_owned(), 2);
        None
    }
    let mut state = BTreeMap::new();
    for n in edges.keys() {
        if !state.contains_key(n.as_str())
            && let Some(c) = dfs(n, edges, &mut state, &mut Vec::new())
        {
            return Some(c);
        }
    }
    None
}

fn load_lang(
    source: &mut Source,
    locale: &str,
    diagnostics: &mut Vec<String>,
) -> Result<BTreeMap<String, String>> {
    let wanted = locale.to_ascii_lowercase();
    let mut by_code: BTreeMap<String, String> = BTreeMap::new();
    for f in source.lang_files() {
        let code = f
            .trim_start_matches("lang/")
            .rsplit_once('.')
            .map(|(c, _)| c.to_ascii_lowercase())
            .unwrap_or_default();
        if by_code.contains_key(&code) {
            diagnostics.push(format!("several lang files map to {code}; one is used"));
        }
        by_code.insert(code, f);
    }
    let mut map = BTreeMap::new();
    for code in [wanted.as_str(), "en_us"] {
        if let Some(file) = by_code.get(code).cloned()
            && let Some(bytes) = source.read(&file)?
        {
            let text = String::from_utf8_lossy(&bytes);
            for e in properties::parse(&text) {
                map.entry(e.key).or_insert(e.value);
            }
        }
    }
    Ok(map)
}

fn read_overrides(
    path: &Path,
    names: &BTreeSet<String>,
) -> Result<(BTreeMap<String, String>, Vec<String>)> {
    let f = match storage::open_regular(path, false) {
        Ok(f) => f,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok((BTreeMap::new(), Vec::new()));
        }
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(f, MAX_SETTINGS_FILE + 1),
        &mut bytes,
    )
    .map_err(|e| Error::io("read shader settings", path, e))?;
    if bytes.len() as u64 > MAX_SETTINGS_FILE {
        return Err(Error::Invalid("shader settings file exceeds 1 MiB".into()));
    }
    let mut map = BTreeMap::new();
    let mut unknown = Vec::new();
    for (k, v) in properties::effective(&properties::latin1(&bytes)) {
        if names.contains(&k) {
            map.insert(k, v);
        } else {
            unknown.push(k);
        }
    }
    Ok((map, unknown))
}

type Expanded = (BTreeMap<String, String>, Vec<String>, Vec<String>);
fn expand_profile(
    name: &str,
    defs: &BTreeMap<String, String>,
    settings: &[Setting],
    stack: &mut Vec<String>,
    depth: usize,
) -> std::result::Result<Expanded, String> {
    if stack.iter().any(|s| s == name) {
        return Err(format!(
            "recursive inheritance through {}",
            stack.join(" -> ")
        ));
    }
    if depth > 32 {
        return Err("profile inheritance too deep".into());
    }
    let spec = defs
        .get(name)
        .ok_or_else(|| format!("unknown parent profile {name}"))?;
    stack.push(name.to_owned());
    let mut values = BTreeMap::new();
    let mut disabled = Vec::new();
    let mut unknown = Vec::new();
    for token in spec.split(' ').filter(|t| !t.is_empty()) {
        let is_bool = |n: &str| {
            settings
                .iter()
                .any(|s| s.id == n && s.kind == SettingType::Boolean)
        };
        let known = |n: &str| settings.iter().any(|s| s.id == n);
        if let Some(p) = token.strip_prefix("!program.") {
            disabled.push(p.to_owned());
        } else if let Some(parent) = token.strip_prefix("profile.") {
            let (v, d, u) = expand_profile(parent, defs, settings, stack, depth + 1)?;
            values.extend(v);
            disabled.extend(d);
            unknown.extend(u);
        } else if let Some(o) = token.strip_prefix('!') {
            if known(o) {
                values.insert(o.to_owned(), "false".into());
            } else {
                unknown.push(token.to_owned());
            }
        } else if let Some((k, v)) = token.split_once('=').or_else(|| token.split_once(':')) {
            if known(k) {
                values.insert(k.to_owned(), v.to_owned());
            } else {
                unknown.push(token.to_owned());
            }
        } else if is_bool(token) {
            values.insert(token.to_owned(), "true".into());
        } else {
            unknown.push(token.to_owned());
        }
    }
    stack.pop();
    Ok((values, disabled, unknown))
}

/// Iris: profiles sorted by entry count (stable), first fully matching wins.
fn current_profile(profiles: &[Profile], settings: &[Setting]) -> Option<String> {
    let mut order: Vec<&Profile> = profiles.iter().collect();
    order.sort_by_key(|p| std::cmp::Reverse(p.values.len() + p.unknown_entries.len()));
    order
        .into_iter()
        .find(|p| {
            p.values.iter().all(|(k, v)| {
                settings
                    .iter()
                    .find(|s| &s.id == k)
                    .is_some_and(|s| &s.current == v)
            })
        })
        .map(|p| p.id.clone())
}

// ---- changes ------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub id: String,
    pub from: String,
    pub to: String,
}
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub set: Vec<(String, String)>,
    pub reset: Vec<String>,
    pub reset_all: bool,
    pub profile: Option<String>,
}

/// Validate a change request against the discovered settings. Values must
/// be declared allowed values (booleans: true/false/on/off).
pub fn plan(settings: &ShaderSettings, request: &Request) -> Result<Vec<Change>> {
    let mut next: BTreeMap<String, String> = settings
        .settings
        .iter()
        .map(|s| (s.id.clone(), s.current.clone()))
        .collect();
    let lookup = |id: &str| -> Result<&Setting> {
        let found = settings.get(id).ok_or_else(|| {
            if settings.ambiguous.iter().any(|a| a.id == id) {
                Error::Invalid(format!(
                    "{id} is ambiguous (conflicting defaults); Iris ignores it"
                ))
            } else {
                Error::Invalid(format!("{id} is not a setting of this shader pack"))
            }
        })?;
        if !found.editable {
            return Err(Error::Invalid(format!(
                "{id} is {} and read-only; it is not a user setting of this pack",
                match found.class {
                    SettingClass::Internal => "an internal preprocessor macro",
                    _ => "informational",
                }
            )));
        }
        Ok(found)
    };
    if request.reset_all {
        for s in settings.settings.iter().filter(|s| s.editable) {
            next.insert(s.id.clone(), s.default.clone());
        }
    }
    if let Some(p) = &request.profile {
        let profile = settings
            .profiles
            .iter()
            .find(|x| &x.id == p)
            .ok_or_else(|| Error::Invalid(format!("profile {p} is not defined by this pack")))?;
        for (k, v) in &profile.values {
            if settings.get(k).is_some_and(|s| s.editable) {
                next.insert(k.clone(), v.clone());
            }
        }
    }
    for id in &request.reset {
        let s = lookup(id)?;
        next.insert(id.clone(), s.default.clone());
    }
    for (id, value) in &request.set {
        let s = lookup(id)?;
        let value = match (s.kind, value.as_str()) {
            (SettingType::Boolean, "true" | "on" | "1") => "true".to_owned(),
            (SettingType::Boolean, "false" | "off" | "0") => "false".to_owned(),
            (SettingType::Boolean, v) => {
                return Err(Error::Invalid(format!(
                    "{id} is a toggle; {v:?} is not true/false"
                )));
            }
            (_, v) if s.values.iter().any(|a| a == v) => v.to_owned(),
            (_, v) => {
                return Err(Error::Invalid(format!(
                    "{v:?} is not an allowed value of {id} (allowed: {})",
                    s.values.join(" ")
                )));
            }
        };
        next.insert(id.clone(), value);
    }
    Ok(settings
        .settings
        .iter()
        .filter_map(|s| {
            let to = &next[&s.id];
            (to != &s.current).then(|| Change {
                id: s.id.clone(),
                from: s.current.clone(),
                to: to.clone(),
            })
        })
        .collect())
}

/// Write the override file: non-default values for discovered settings,
/// unknown keys and comments preserved, defaults removed. Atomic.
pub fn write(path: &Path, settings: &ShaderSettings, changes: &[Change]) -> Result<()> {
    let existing = match storage::open_regular(path, false) {
        Ok(f) => {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(
                &mut std::io::Read::take(f, MAX_SETTINGS_FILE + 1),
                &mut bytes,
            )
            .map_err(|e| Error::io("read shader settings", path, e))?;
            if bytes.len() as u64 > MAX_SETTINGS_FILE {
                return Err(Error::Invalid("shader settings file exceeds 1 MiB".into()));
            }
            properties::latin1(&bytes)
        }
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            String::new()
        }
        Err(e) => return Err(e),
    };
    let mut doc = properties::Document::new(&existing);
    for c in changes {
        let s = settings
            .get(&c.id)
            .ok_or_else(|| Error::Invalid(format!("{} is not a setting", c.id)))?;
        if c.to == s.default {
            doc.remove(&c.id);
        } else {
            doc.set(&c.id, &c.to);
        }
    }
    crate::shaders::write_properties(path, &doc.render())
}

/// Export the non-default values as Properties text (Iris import format).
pub fn export(settings: &ShaderSettings) -> String {
    let mut out = String::from("# Exported by TUI MC Launcher; Iris shader pack options\n");
    for s in settings.settings.iter().filter(|s| s.modified) {
        out.push_str(&properties::format_entry(&s.id, &s.current));
        out.push('\n');
    }
    out
}
/// Parse an exported/imported options file into a request; unknown keys
/// are returned separately and not applied.
pub fn import(settings: &ShaderSettings, text: &str) -> (Request, Vec<String>) {
    let mut request = Request {
        reset_all: true,
        ..Request::default()
    };
    let mut unknown = Vec::new();
    for (k, v) in properties::effective(text) {
        if settings.get(&k).is_some() {
            request.set.push((k, v));
        } else {
            unknown.push(k);
        }
    }
    (request, unknown)
}

#[cfg(test)]
mod tests;
