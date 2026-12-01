//! Resource packs: `pack.mcmeta` inspection, format compatibility and the
//! selection order in `options.txt`.
//!
//! * The game's own resource-pack format is read from `version.json` inside
//!   the instance's verified client JAR. Three shapes exist (checked on real
//!   client JARs): an integer (≤1.16.x), `{resource, data}` (1.17–1.21.8)
//!   and `{resource_major, resource_minor, …}` (1.21.9+).
//! * `pack.mcmeta` supports `pack_format`, `supported_formats` (integer,
//!   `[min,max]` or `{min_inclusive,max_inclusive}`) and the 1.21.9+
//!   `min_format`/`max_format` (integer or `[major, minor]`).
//! * `options.txt` `resourcePacks` is a JSON list from lowest to highest
//!   priority (`"vanilla"` first; the last entry wins). Only that line and
//!   `incompatibleResourcePacks` are rewritten; every other line is kept.
//!   Format compatibility is not a visual validation.
use crate::{
    Error, Result,
    archives::{self, ArchiveLimits},
    content::{self, ContentKind},
    downloads::Cancellation,
    instances::InstanceStore,
    storage,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const PACK_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 100_000,
    max_entry_bytes: 256 * 1024 * 1024,
    max_total_bytes: 2048 * 1024 * 1024,
    max_ratio: 200,
};
const MAX_MCMETA: u64 = 256 * 1024;

/// A pack format version `major.minor` (minor 0 before 1.21.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Format(pub u32, pub u32);

#[derive(Debug, Clone, Serialize)]
pub struct PackMeta {
    pub description: String,
    /// Inclusive supported range.
    pub min: Format,
    /// `None` minor means any minor of `max.0`.
    pub max: Format,
}

fn component_text(v: &serde_json::Value, out: &mut String, depth: u8) {
    if depth > 8 || out.len() > 512 {
        return;
    }
    match v {
        serde_json::Value::String(s) => out.push_str(s),
        serde_json::Value::Array(a) => a.iter().for_each(|x| component_text(x, out, depth + 1)),
        serde_json::Value::Object(o) => {
            if let Some(t) = o.get("text") {
                component_text(t, out, depth + 1);
            } else if let Some(t) = o.get("translate") {
                component_text(t, out, depth + 1);
            }
            if let Some(extra) = o.get("extra") {
                component_text(extra, out, depth + 1);
            }
        }
        serde_json::Value::Number(n) => out.push_str(&n.to_string()),
        _ => {}
    }
}
fn format_value(v: &serde_json::Value, max: bool) -> Option<Format> {
    match v {
        serde_json::Value::Number(n) => {
            let n = u32::try_from(n.as_u64()?).ok()?;
            Some(Format(n, if max { u32::MAX } else { 0 }))
        }
        serde_json::Value::Array(a) if a.len() == 2 => Some(Format(
            u32::try_from(a[0].as_u64()?).ok()?,
            u32::try_from(a[1].as_u64()?).ok()?,
        )),
        serde_json::Value::Array(a) if a.len() == 1 => format_value(&a[0], max),
        _ => None,
    }
}

pub fn parse_mcmeta(bytes: &[u8]) -> Result<PackMeta> {
    let v: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|_| Error::Invalid("pack.mcmeta is not valid JSON".into()))?;
    let pack = v
        .get("pack")
        .ok_or_else(|| Error::Invalid("pack.mcmeta has no \"pack\" section".into()))?;
    let mut description = String::new();
    if let Some(d) = pack.get("description") {
        component_text(d, &mut description, 0);
    }
    let description: String = description
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect();
    let (min, max) = if let (Some(a), Some(b)) = (pack.get("min_format"), pack.get("max_format")) {
        (format_value(a, false), format_value(b, true))
    } else if let Some(s) = pack.get("supported_formats") {
        match s {
            serde_json::Value::Object(o) => (
                o.get("min_inclusive").and_then(|x| format_value(x, false)),
                o.get("max_inclusive").and_then(|x| format_value(x, true)),
            ),
            serde_json::Value::Array(a) if a.len() == 2 => {
                (format_value(&a[0], false), format_value(&a[1], true))
            }
            other => (format_value(other, false), format_value(other, true)),
        }
    } else {
        let f = pack.get("pack_format");
        (
            f.and_then(|x| format_value(x, false)),
            f.and_then(|x| format_value(x, true)),
        )
    };
    match (min, max) {
        (Some(min), Some(max)) if min <= max => Ok(PackMeta {
            description,
            min,
            max,
        }),
        _ => Err(Error::Invalid(
            "pack.mcmeta declares no valid pack_format/supported_formats/min_format range".into(),
        )),
    }
}

/// The game's resource pack format from a client `version.json`.
pub fn game_format(version_json: &[u8]) -> Result<Format> {
    let v: serde_json::Value = serde_json::from_slice(version_json)
        .map_err(|_| Error::Unsupported("client version.json is not JSON"))?;
    let p = v.get("pack_version").ok_or(Error::Unsupported(
        "client version.json has no pack_version",
    ))?;
    let num = |k: &str| {
        p.get(k)
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    };
    if let Some(major) = num("resource_major") {
        return Ok(Format(major, num("resource_minor").unwrap_or(0)));
    }
    if let Some(r) = num("resource") {
        return Ok(Format(r, 0));
    }
    p.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .map(|n| Format(n, 0))
        .ok_or(Error::Unsupported("unrecognized pack_version shape"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Compatibility {
    Compatible,
    TooOld,
    TooNew,
    Unknown,
}
pub fn compatibility(meta: &PackMeta, game: Option<Format>) -> Compatibility {
    let Some(g) = game else {
        return Compatibility::Unknown;
    };
    if g < meta.min {
        Compatibility::TooNew
    } else if g > meta.max {
        Compatibility::TooOld
    } else {
        Compatibility::Compatible
    }
}

/// `version.json` from the instance's prepared, verified client JAR
/// (`world_version`, `pack_version`, …); `None` when not prepared.
pub fn client_version_json(store: &InstanceStore, id: &str) -> Result<Option<Vec<u8>>> {
    let Some(installation) = crate::installation::current(&store.root().join(id))? else {
        return Ok(None);
    };
    let Some(client) = installation.prepared.metadata.downloads.get("client") else {
        return Ok(None);
    };
    let Some(file) = installation
        .prepared
        .files
        .iter()
        .find(|f| f.artifact.sha1 == client.sha1)
    else {
        return Ok(None);
    };
    let jar = storage::open_regular(&file.path, false)?;
    let mut archive =
        zip::ZipArchive::new(jar).map_err(|_| Error::Unsupported("client JAR unreadable"))?;
    archives::read_entry(&mut archive, "version.json", MAX_MCMETA).map(Some)
}
/// Read the instance's resource-pack format from its client JAR.
pub fn instance_format(store: &InstanceStore, id: &str) -> Result<Option<Format>> {
    match client_version_json(store, id)? {
        Some(b) => game_format(&b).map(Some),
        None => Ok(None),
    }
}
/// The world data version (`world_version`) the instance's game writes.
pub fn instance_world_version(store: &InstanceStore, id: &str) -> Result<Option<i64>> {
    Ok(client_version_json(store, id)?
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("world_version").and_then(serde_json::Value::as_i64)))
}

/// Read `pack.mcmeta` from a pack ZIP or directory (validated, bounded).
pub fn read_pack(path: &Path, cancel: &Cancellation) -> Result<PackMeta> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| Error::io("inspect pack", path, e))?;
    let bytes = if meta.file_type().is_dir() {
        let p = path.join("pack.mcmeta");
        let mut f = storage::open_regular(&p, false)?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(&mut f, MAX_MCMETA + 1), &mut bytes)
            .map_err(|e| Error::io("read pack.mcmeta", &p, e))?;
        if bytes.len() as u64 > MAX_MCMETA {
            return Err(Error::Invalid("pack.mcmeta too large".into()));
        }
        bytes
    } else {
        let file = storage::open_regular(path, false)?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|_| Error::Unsupported("not a ZIP resource pack"))?;
        let names = archives::validate_archive(&mut archive, PACK_LIMITS, cancel)?;
        if !names.iter().any(|n| n == "pack.mcmeta") {
            return Err(Error::Invalid(
                "archive has no pack.mcmeta at its root; not a resource pack".into(),
            ));
        }
        archives::read_entry(&mut archive, "pack.mcmeta", MAX_MCMETA)?
    };
    // A UTF-8 BOM is tolerated by the game's JSON reader.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    parse_mcmeta(bytes)
}

// ---- options.txt --------------------------------------------------------

fn options_path(store: &InstanceStore, id: &str) -> PathBuf {
    store.root().join(id).join("minecraft/options.txt")
}
fn parse_list(value: &str) -> Result<Vec<String>> {
    serde_json::from_str(value).map_err(|_| {
        Error::Invalid(
            "options.txt resourcePacks is not a JSON string list; nothing changed".into(),
        )
    })
}
struct Options {
    lines: Vec<String>,
}
impl Options {
    fn read(path: &Path) -> Result<Self> {
        Ok(Self {
            lines: match storage::read_document(path)? {
                Some(t) => t.lines().map(str::to_owned).collect(),
                None => Vec::new(),
            },
        })
    }
    fn get(&self, key: &str) -> Result<Vec<String>> {
        let prefix = format!("{key}:");
        match self.lines.iter().rev().find(|l| l.starts_with(&prefix)) {
            Some(l) => parse_list(&l[prefix.len()..]),
            None => Ok(Vec::new()),
        }
    }
    fn has(&self, key: &str) -> bool {
        let prefix = format!("{key}:");
        self.lines.iter().any(|l| l.starts_with(&prefix))
    }
    fn set(&mut self, key: &str, list: &[String]) -> Result<()> {
        let prefix = format!("{key}:");
        let line = format!(
            "{prefix}{}",
            serde_json::to_string(list).map_err(|_| Error::Unsupported("list serialization"))?
        );
        match self.lines.iter().rposition(|l| l.starts_with(&prefix)) {
            Some(i) => self.lines[i] = line,
            None => self.lines.push(line),
        }
        Ok(())
    }
    fn render(&self) -> String {
        let mut s = self.lines.join("\n");
        s.push('\n');
        s
    }
}

pub fn pack_id(name: &str) -> String {
    format!("file/{name}")
}

#[derive(Debug, Clone, Serialize)]
pub struct PackInfo {
    pub name: String,
    pub directory: bool,
    pub managed: Option<String>,
    /// Position in the enabled list, 0 = lowest priority.
    pub position: Option<usize>,
    pub description: String,
    pub compatibility: Compatibility,
    pub problem: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub game_format: Option<Format>,
    /// Enabled ids from lowest to highest priority (includes built-ins).
    pub order: Vec<String>,
    pub packs: Vec<PackInfo>,
}

pub fn list(store: &InstanceStore, id: &str, cancel: &Cancellation) -> Result<Listing> {
    store.get(id)?;
    let game = instance_format(store, id).unwrap_or(None);
    let order = Options::read(&options_path(store, id))?.get("resourcePacks")?;
    let record = content::read_record(store, id, ContentKind::ResourcePack)?;
    let dir = content::content_dir(store, id, ContentKind::ResourcePack);
    let mut packs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries {
            let entry = entry.map_err(|e| Error::io("read resourcepacks", &dir, e))?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let kind = entry
                .file_type()
                .map_err(|e| Error::io("inspect entry", entry.path(), e))?;
            if name.starts_with('.')
                || !(kind.is_dir()
                    || (kind.is_file() && name.to_ascii_lowercase().ends_with(".zip")))
            {
                continue;
            }
            let (description, compatibility, problem) = match read_pack(&entry.path(), cancel) {
                Ok(m) => (m.description.clone(), compatibility(&m, game), None),
                Err(e) => (String::new(), Compatibility::Unknown, Some(e.to_string())),
            };
            packs.push(PackInfo {
                position: order.iter().position(|o| *o == pack_id(&name)),
                managed: record
                    .entries
                    .iter()
                    .find(|e| e.filename == name)
                    .map(|e| e.display().to_owned()),
                directory: kind.is_dir(),
                name,
                description,
                compatibility,
                problem,
            });
        }
    }
    packs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Listing {
        game_format: game,
        order,
        packs,
    })
}

#[derive(Debug, Clone, Copy)]
pub enum Placement {
    /// Highest priority (end of the list).
    Top,
    Bottom,
    /// 0-based index from the lowest priority.
    At(usize),
}

/// Enable (or move) a pack. Incompatible packs are refused unless `force`,
/// in which case they are also listed in `incompatibleResourcePacks`, the
/// game's own acknowledgement list.
pub fn enable(
    store: &InstanceStore,
    id: &str,
    name: &str,
    placement: Placement,
    force: bool,
    cancel: &Cancellation,
) -> Result<Vec<String>> {
    edit(store, id, |dir, options| {
        let path = pack_entry(dir, name)?;
        let meta = read_pack(&path, cancel)?;
        let compat = compatibility(&meta, instance_format(store, id).unwrap_or(None));
        let pid = pack_id(name);
        let mut incompatible = options.get("incompatibleResourcePacks")?;
        match compat {
            Compatibility::Compatible | Compatibility::Unknown => {
                incompatible.retain(|p| *p != pid)
            }
            _ if force => {
                if !incompatible.contains(&pid) {
                    incompatible.push(pid.clone());
                }
            }
            other => {
                return Err(Error::Invalid(format!(
                    "{name} declares formats {:?}–{:?}, which are {other:?} for this game; use --force to enable anyway",
                    meta.min, meta.max
                )));
            }
        }
        let mut order = options.get("resourcePacks")?;
        if !options.has("resourcePacks") {
            // A fresh list starts like the game's own: vanilla at the bottom.
            order.push("vanilla".into());
        }
        order.retain(|p| *p != pid);
        // Built-in packs at the bottom stay below user packs.
        let floor = order.iter().take_while(|p| !p.starts_with("file/")).count();
        let index = match placement {
            Placement::Top => order.len(),
            Placement::Bottom => floor,
            Placement::At(i) => i.clamp(floor, order.len()),
        };
        order.insert(index, pid);
        options.set("resourcePacks", &order)?;
        options.set("incompatibleResourcePacks", &incompatible)?;
        Ok(order)
    })
}
pub fn disable(store: &InstanceStore, id: &str, name: &str) -> Result<Vec<String>> {
    edit(store, id, |_, options| {
        let pid = pack_id(name);
        let mut order = options.get("resourcePacks")?;
        if !order.contains(&pid) {
            return Err(Error::Invalid(format!("{name} is not enabled")));
        }
        order.retain(|p| *p != pid);
        let mut incompatible = options.get("incompatibleResourcePacks")?;
        incompatible.retain(|p| *p != pid);
        options.set("resourcePacks", &order)?;
        options.set("incompatibleResourcePacks", &incompatible)?;
        Ok(order)
    })
}
/// Replace the user pack order in one atomic edit of `options.txt`.
///
/// `active` lists pack names from **highest to lowest** priority (the
/// in-game list's top-down order). Minecraft stores `resourcePacks` from
/// lowest to highest priority: the last entry wins where packs overlap
/// (documented in the game's options format; not validated in-game by
/// TUI MC Launcher). Built-in entries (`vanilla`, `fabric`, `programmer_art`, …)
/// keep their relative order below user packs. `expected` is the order the
/// caller read: if `options.txt` changed since (e.g. the game rewrote it),
/// nothing is written. Incompatible packs are refused unless `force`, which
/// records them in `incompatibleResourcePacks` (the game's own
/// acknowledgement list). Every other option line is preserved.
pub fn set_order(
    store: &InstanceStore,
    id: &str,
    active: &[String],
    expected: &[String],
    force: bool,
    cancel: &Cancellation,
) -> Result<Vec<String>> {
    let game = instance_format(store, id).unwrap_or(None);
    edit(store, id, |dir, options| {
        let current = options.get("resourcePacks")?;
        if current != expected {
            return Err(Error::Invalid(
                "options.txt changed since the order was read; review it again (nothing written)"
                    .into(),
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut incompatible = options.get("incompatibleResourcePacks")?;
        let mut user = Vec::new();
        for name in active.iter().rev() {
            if !seen.insert(name.clone()) {
                return Err(Error::Invalid(format!("{name} is listed twice")));
            }
            let path = pack_entry(dir, name)?;
            let meta = read_pack(&path, cancel)?;
            let pid = pack_id(name);
            match compatibility(&meta, game) {
                Compatibility::Compatible | Compatibility::Unknown => {
                    incompatible.retain(|p| *p != pid)
                }
                _ if force => {
                    if !incompatible.contains(&pid) {
                        incompatible.push(pid.clone());
                    }
                }
                other => {
                    return Err(Error::Invalid(format!(
                        "{name} is {other:?} for this game version; confirm to enable it anyway"
                    )));
                }
            }
            user.push(pid);
        }
        let builtins: Vec<String> = if current.is_empty() && !options.has("resourcePacks") {
            vec!["vanilla".into()]
        } else {
            current
                .iter()
                .filter(|p| !p.starts_with("file/"))
                .cloned()
                .collect()
        };
        let disabled: Vec<String> = current
            .iter()
            .filter(|p| p.starts_with("file/") && !user.contains(p))
            .cloned()
            .collect();
        incompatible.retain(|p| !disabled.contains(p));
        let mut order = builtins;
        order.extend(user);
        options.set("resourcePacks", &order)?;
        options.set("incompatibleResourcePacks", &incompatible)?;
        Ok(order)
    })
}
/// Drop a removed pack from the selection (called after removal commits).
pub(crate) fn forget(store: &InstanceStore, id: &str, name: &str) -> Result<()> {
    let path = options_path(store, id);
    let mut options = Options::read(&path)?;
    let pid = pack_id(name);
    let mut changed = false;
    for key in ["resourcePacks", "incompatibleResourcePacks"] {
        let mut list = options.get(key)?;
        if list.contains(&pid) {
            list.retain(|p| *p != pid);
            options.set(key, &list)?;
            changed = true;
        }
    }
    if changed {
        crate::shaders::write_text(&path, &options.render())?;
    }
    Ok(())
}
fn pack_entry(dir: &Path, name: &str) -> Result<PathBuf> {
    crate::minecraft::safe_relative_path(name)?;
    if name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return Err(Error::Invalid("pack name must be a single entry".into()));
    }
    let p = dir.join(name);
    if std::fs::symlink_metadata(&p).is_err() {
        return Err(Error::Invalid(format!(
            "resource pack '{name}' is not installed"
        )));
    }
    Ok(p)
}
fn edit<T>(
    store: &InstanceStore,
    id: &str,
    f: impl FnOnce(&Path, &mut Options) -> Result<T>,
) -> Result<T> {
    store.get(id)?;
    let root = store.root().join(id);
    // The launch supervisor holds this lock while the game runs, so options
    // are never edited under a running game started by TUI MC Launcher.
    let lock = storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    let result = (|| {
        crate::content::recover_instance(&root)?;
        let path = options_path(store, id);
        let mut options = Options::read(&path)?;
        let dir = content::content_dir(store, id, ContentKind::ResourcePack);
        let value = f(&dir, &mut options)?;
        crate::shaders::write_text(&path, &options.render())?;
        Ok(value)
    })();
    lock.finish(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcmeta_forms_and_game_formats() -> Result<()> {
        let m = parse_mcmeta(br#"{"pack":{"pack_format":15,"description":"Old"}}"#)?;
        assert_eq!((m.min, m.max.0), (Format(15, 0), 15));
        let m = parse_mcmeta(br#"{"pack":{"pack_format":18,"supported_formats":[15,34],"description":{"text":"A","extra":[{"text":"B"}]}}}"#)?;
        assert_eq!((m.min.0, m.max.0, m.description.as_str()), (15, 34, "AB"));
        let m = parse_mcmeta(br#"{"pack":{"pack_format":18,"supported_formats":{"min_inclusive":16,"max_inclusive":20}}}"#)?;
        assert_eq!((m.min.0, m.max.0), (16, 20));
        let m =
            parse_mcmeta(br#"{"pack":{"min_format":[69,0],"max_format":97,"description":"new"}}"#)?;
        assert_eq!(
            compatibility(&m, Some(Format(97, 1))),
            Compatibility::Compatible
        );
        assert_eq!(
            compatibility(&m, Some(Format(15, 0))),
            Compatibility::TooNew
        );
        assert_eq!(
            compatibility(&m, Some(Format(98, 0))),
            Compatibility::TooOld
        );
        assert_eq!(compatibility(&m, None), Compatibility::Unknown);
        assert!(parse_mcmeta(br#"{"pack":{"min_format":9,"max_format":3}}"#).is_err());
        assert!(parse_mcmeta(b"{}").is_err());
        assert_eq!(game_format(br#"{"pack_version":6}"#)?, Format(6, 0));
        assert_eq!(
            game_format(br#"{"pack_version":{"resource":15,"data":15}}"#)?,
            Format(15, 0)
        );
        assert_eq!(
            game_format(br#"{"pack_version":{"resource_major":97,"resource_minor":1,"data_major":121,"data_minor":0}}"#)?,
            Format(97, 1)
        );
        Ok(())
    }
    #[test]
    fn options_edits_preserve_other_lines_and_order()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("rp", None, "1.20.1")?)?;
        let dir = content::content_dir(&store, "rp", ContentKind::ResourcePack);
        std::fs::create_dir_all(dir.join("A"))?;
        std::fs::write(
            dir.join("A/pack.mcmeta"),
            br#"{"pack":{"pack_format":15,"description":"a"}}"#,
        )?;
        std::fs::create_dir_all(dir.join("B"))?;
        std::fs::write(
            dir.join("B/pack.mcmeta"),
            br#"{"pack":{"pack_format":15,"description":"b"}}"#,
        )?;
        let opts = t.path().join("i/rp/minecraft/options.txt");
        std::fs::write(
            &opts,
            "version:3465\nfov:0.5\nresourcePacks:[\"vanilla\",\"fabric\"]\nkey_key.jump:key.keyboard.space\n",
        )?;
        let c = Cancellation::default();
        enable(&store, "rp", "A", Placement::Top, false, &c)?;
        let order = enable(&store, "rp", "B", Placement::Bottom, false, &c)?;
        assert_eq!(order, ["vanilla", "fabric", "file/B", "file/A"]);
        let order = enable(&store, "rp", "B", Placement::Top, false, &c)?;
        assert_eq!(order, ["vanilla", "fabric", "file/A", "file/B"]);
        disable(&store, "rp", "A")?;
        let text = std::fs::read_to_string(&opts)?;
        assert!(text.starts_with("version:3465\nfov:0.5\nresourcePacks:[\"vanilla\",\"fabric\",\"file/B\"]\nkey_key.jump:key.keyboard.space\nincompatibleResourcePacks:[]\n"), "{text}");
        assert!(enable(&store, "rp", "../x", Placement::Top, false, &c).is_err());
        assert!(enable(&store, "rp", "missing", Placement::Top, false, &c).is_err());
        std::fs::write(&opts, "resourcePacks:not json\n")?;
        assert!(disable(&store, "rp", "B").is_err());
        assert_eq!(
            std::fs::read_to_string(&opts)?,
            "resourcePacks:not json\n",
            "invalid options are never rewritten"
        );
        Ok(())
    }
    #[test]
    fn set_order_is_atomic_checked_and_keeps_builtins()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("rp", None, "1.20.1")?)?;
        let dir = content::content_dir(&store, "rp", ContentKind::ResourcePack);
        for (n, f) in [("A", 15), ("B", 15), ("C", 15), ("Old", 1)] {
            std::fs::create_dir_all(dir.join(n))?;
            std::fs::write(
                dir.join(n).join("pack.mcmeta"),
                format!(r#"{{"pack":{{"pack_format":{f},"description":"{n}"}}}}"#),
            )?;
        }
        let opts = t.path().join("i/rp/minecraft/options.txt");
        std::fs::write(
            &opts,
            "fov:0.5\nresourcePacks:[\"vanilla\",\"fabric\",\"file/A\"]\nlang:fr_fr\n",
        )?;
        let c = Cancellation::default();
        let cur = list(&store, "rp", &c)?.order;
        // Highest first: C over B over A; built-ins stay at the bottom.
        let order = set_order(
            &store,
            "rp",
            &["C".into(), "B".into(), "A".into()],
            &cur,
            false,
            &c,
        )?;
        assert_eq!(order, ["vanilla", "fabric", "file/A", "file/B", "file/C"]);
        let text = std::fs::read_to_string(&opts)?;
        assert!(
            text.contains("fov:0.5") && text.contains("lang:fr_fr"),
            "other options preserved: {text}"
        );
        // A stale expected order writes nothing.
        assert!(set_order(&store, "rp", &["A".into()], &cur, false, &c).is_err());
        assert_eq!(std::fs::read_to_string(&opts)?, text);
        let cur = list(&store, "rp", &c)?.order;
        // Disabling = leaving out; incompatible needs force; duplicates refused.
        assert_eq!(
            set_order(&store, "rp", &["B".into()], &cur, false, &c)?,
            ["vanilla", "fabric", "file/B"]
        );
        let cur = list(&store, "rp", &c)?.order;
        assert!(set_order(&store, "rp", &["B".into(), "B".into()], &cur, false, &c).is_err());
        assert!(set_order(&store, "rp", &["../x".into()], &cur, false, &c).is_err());
        // Without a prepared game the format is unknown: accepted, never
        // recorded as an acknowledged incompatibility (compatibility() rules
        // are covered by mcmeta_forms_and_game_formats).
        let order = set_order(&store, "rp", &["Old".into(), "B".into()], &cur, false, &c)?;
        assert_eq!(order, ["vanilla", "fabric", "file/B", "file/Old"]);
        assert!(std::fs::read_to_string(&opts)?.contains("incompatibleResourcePacks:[]"));
        Ok(())
    }
}
