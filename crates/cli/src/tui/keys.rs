//! Configurable keybindings (`<config>/tui-keys.toml`):
//!
//! ```toml
//! [keys]
//! "browse.toggle" = "x"
//! "browse.install_selected" = ["ctrl+enter", "F9"]
//! ```
//!
//! Every action has a context and default keys. A user binding is
//! translated to the action's default key before dispatch, and a rebound
//! default stops working in that context. Invalid or conflicting files are
//! ignored as a whole (defaults apply, with a warning). Escape, Ctrl-C, `?`
//! and F1 are reserved and always work, so recovery is never lost.
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeMap;

pub struct ActionDef {
    pub id: &'static str,
    pub context: &'static str,
    pub keys: &'static [&'static str],
    pub help: &'static str,
}
macro_rules! a {
    ($id:literal, $ctx:literal, [$($k:literal),*], $help:literal) => {
        ActionDef { id: $id, context: $ctx, keys: &[$($k),*], help: $help }
    };
}
/// Default bindings (the handlers' native keys). Context `global` applies
/// everywhere outside text fields.
pub const ACTIONS: &[ActionDef] = &[
    a!(
        "global.quit",
        "global",
        ["q"],
        "Quit (asks first if work would be lost)"
    ),
    a!(
        "global.focus_next",
        "global",
        ["tab"],
        "Move focus: menu → list → details"
    ),
    a!(
        "global.focus_prev",
        "global",
        ["shift+backtab"],
        "Move focus backwards"
    ),
    a!(
        "global.refresh",
        "global",
        ["f5", "ctrl+r"],
        "Refresh the current screen"
    ),
    a!("global.accounts", "global", ["f2"], "Settings › Accounts"),
    a!("global.settings", "global", ["f3"], "Global settings"),
    a!(
        "global.diagnostics",
        "global",
        ["f4"],
        "Settings › Advanced (diagnostics)"
    ),
    a!(
        "global.instance_settings",
        "global",
        [","],
        "Instance settings (workspace)"
    ),
    a!(
        "home.open",
        "home",
        ["enter"],
        "Open the instance (or create one)"
    ),
    a!("home.new", "home", ["n"], "Create an instance"),
    a!("home.settings", "home", ["s"], "Global settings"),
    a!("home.about", "home", ["a"], "About"),
    a!("home.tasks", "home", ["t"], "Every instance's tasks"),
    a!("home.search", "home", ["/"], "Filter instances"),
    a!(
        "home.report",
        "home",
        ["b"],
        "Report a bug: a privacy-sanitized diagnostic report to review and export (nothing is sent)"
    ),
    a!(
        "home.sort",
        "home",
        ["o"],
        "Change the order: name, manual, version, loader, last played, play time, created"
    ),
    a!("home.favorite", "home", ["f"], "Favorite: listed first"),
    a!("home.group", "home", ["m"], "Move to a group (empty: none)"),
    a!("home.icon", "home", ["i"], "Change the icon"),
    a!(
        "home.move_up",
        "home",
        ["shift+k"],
        "Move up (manual order)"
    ),
    a!(
        "home.move_down",
        "home",
        ["shift+j"],
        "Move down (manual order)"
    ),
    a!("list.up", "global", ["up", "k"], "Move up"),
    a!("list.down", "global", ["down", "j"], "Move down"),
    a!("list.top", "global", ["home", "g"], "First row"),
    a!("list.bottom", "global", ["end", "shift+g"], "Last row"),
    a!("instances.new", "instances", ["n"], "New instance"),
    a!(
        "instances.prepare",
        "instances",
        ["p", "r"],
        "Prepare / repair"
    ),
    a!("instances.verify", "instances", ["v"], "Verify files"),
    a!(
        "instances.export",
        "instances",
        ["shift+e"],
        "Export as a Prism instance (zip)"
    ),
    a!("instances.rename", "instances", ["shift+r"], "Rename"),
    a!("instances.duplicate", "instances", ["shift+d"], "Duplicate"),
    a!(
        "instances.delete",
        "instances",
        ["x", "delete"],
        "Delete (type the id to confirm)"
    ),
    a!("instances.open", "instances", ["o"], "Open the game folder"),
    a!(
        "instances.history",
        "instances",
        ["enter"],
        "Launch history"
    ),
    a!(
        "instances.console",
        "instances",
        ["l"],
        "Console: live or latest log"
    ),
    a!(
        "instances.launch",
        "instances",
        ["shift+l"],
        "Launch (disabled until login is approved)"
    ),
    a!(
        "instances.stop",
        "instances",
        ["s"],
        "Stop the running game"
    ),
    a!(
        "instances.mods",
        "instances",
        ["m"],
        "Mods of this instance"
    ),
    a!(
        "instances.pack_update",
        "instances",
        ["u"],
        "Modpack: list versions, preview and apply an update"
    ),
    a!(
        "instances.pack_rollback",
        "instances",
        ["b"],
        "Modpack: preview and apply a rollback to the previous version"
    ),
    a!(
        "content.toggle",
        "content",
        ["e", "space"],
        "Enable / disable"
    ),
    a!(
        "content.update",
        "content",
        ["u"],
        "Update the selected entry"
    ),
    a!(
        "content.update_all",
        "content",
        ["shift+u"],
        "Update all (preview first)"
    ),
    a!("content.check", "content", ["shift+c"], "Check for updates"),
    a!("content.rollback", "content", ["b"], "Roll back"),
    a!("content.pin", "content", ["shift+p"], "Pin / unpin"),
    a!("content.remove", "content", ["x"], "Remove"),
    a!(
        "content.remove_prune",
        "content",
        ["shift+x"],
        "Remove with unused dependencies"
    ),
    a!("content.import", "content", ["i"], "Import a local file"),
    a!(
        "content.identify",
        "content",
        ["shift+i"],
        "Identify unmanaged files by hash"
    ),
    a!("content.channel", "content", ["c"], "Cycle release channel"),
    a!(
        "content.kind",
        "content",
        ["t"],
        "Mods / shader packs / resource packs"
    ),
    a!(
        "content.pack_order",
        "content",
        ["o"],
        "Resource packs: open the order editor"
    ),
    a!(
        "packs.move_up",
        "packs",
        ["shift+k"],
        "Raise priority (staged)"
    ),
    a!(
        "packs.move_down",
        "packs",
        ["shift+j"],
        "Lower priority (staged)"
    ),
    a!(
        "packs.top",
        "packs",
        ["shift+t"],
        "Move to top (highest priority)"
    ),
    a!("packs.bottom", "packs", ["shift+b"], "Move to bottom"),
    a!(
        "packs.toggle",
        "packs",
        ["space", "e"],
        "Enable / disable (staged)"
    ),
    a!(
        "packs.switch",
        "packs",
        ["tab", "left", "right"],
        "Switch enabled / available list"
    ),
    a!("packs.apply", "packs", ["a"], "Preview and apply the order"),
    a!("packs.discard", "packs", ["d"], "Discard staged changes"),
    a!("browse.search", "browse", ["/"], "Type a search query"),
    a!(
        "browse.toggle",
        "browse",
        ["space"],
        "Select / deselect (no download)"
    ),
    a!(
        "browse.select_all",
        "browse",
        ["a"],
        "Select all visible compatible results"
    ),
    a!(
        "browse.details",
        "browse",
        ["enter"],
        "Project details and versions"
    ),
    a!(
        "browse.install_selected",
        "browse",
        ["ctrl+enter", "i"],
        "Install selected (one plan, one confirmation)"
    ),
    a!(
        "browse.queue",
        "browse",
        ["shift+s"],
        "Open the selection queue"
    ),
    a!(
        "browse.kind",
        "browse",
        ["t"],
        "Mods / modpacks / shaders / resource packs"
    ),
    a!(
        "browse.filter",
        "browse",
        ["f"],
        "Filter by the selected instance"
    ),
    a!(
        "browse.channel",
        "browse",
        ["c"],
        "Versions shown in details (a filter; the install policy is set per instance or in the review)"
    ),
    a!("browse.sort", "browse", ["s"], "Sort order"),
    a!("browse.next_page", "browse", ["n", "right"], "Next page"),
    a!("browse.prev_page", "browse", ["p", "left"], "Previous page"),
    a!(
        "queue.version",
        "queue",
        ["enter"],
        "Choose an exact version"
    ),
    a!(
        "queue.remove",
        "queue",
        ["x", "delete"],
        "Remove from the selection"
    ),
    a!("queue.clear", "queue", ["shift+c"], "Clear the selection"),
    a!(
        "queue.install",
        "queue",
        ["ctrl+enter", "i"],
        "Install selected"
    ),
    a!(
        "console.follow",
        "console",
        ["f"],
        "Follow / pause (End resumes)"
    ),
    a!("console.search", "console", ["/"], "Search"),
    a!(
        "console.level",
        "console",
        ["l"],
        "Minimum level: debug → info → warn → error"
    ),
    a!(
        "console.export",
        "console",
        ["e"],
        "Export the filtered, redacted lines"
    ),
    a!("console.open", "console", ["o"], "Open the log file"),
    a!(
        "console.analyze",
        "console",
        ["a"],
        "Crash analysis (read-only)"
    ),
    a!(
        "console.stop",
        "console",
        ["s"],
        "Stop the game (live sessions only)"
    ),
    a!(
        "instances.worlds",
        "instances",
        ["w"],
        "Worlds of this instance (also 6)"
    ),
    a!(
        "worlds.join",
        "worlds",
        ["j"],
        "Join: launch straight into this world (Quick Play; needs login)"
    ),
    a!(
        "worlds.switch",
        "worlds",
        ["v"],
        "Switch to the server list"
    ),
    a!(
        "worlds.backup",
        "worlds",
        ["b"],
        "Back up (ZIP in world-backups/)"
    ),
    a!(
        "worlds.restore",
        "worlds",
        ["r"],
        "Restore the newest backup as a new world"
    ),
    a!("worlds.duplicate", "worlds", ["shift+d"], "Duplicate"),
    a!("worlds.rename", "worlds", ["shift+r"], "Rename the folder"),
    a!(
        "worlds.delete",
        "worlds",
        ["x", "delete"],
        "Delete (backup first; type the name)"
    ),
    a!("worlds.export", "worlds", ["e"], "Export as ZIP"),
    a!("worlds.import", "worlds", ["i"], "Import a folder or ZIP"),
    a!(
        "worlds.transfer",
        "worlds",
        ["t"],
        "Copy (or move) to another instance, with a preview"
    ),
    a!(
        "worlds.datapacks",
        "worlds",
        ["shift+p"],
        "List the world's datapacks"
    ),
    a!("worlds.open", "worlds", ["o"], "Open the folder"),
    a!(
        "servers.join",
        "servers",
        ["j"],
        "Join: launch straight into this server (needs login)"
    ),
    a!(
        "servers.switch",
        "servers",
        ["v"],
        "Switch to the world list"
    ),
    a!(
        "servers.add",
        "servers",
        ["n"],
        "Add a server (Name @ address)"
    ),
    a!("servers.remove", "servers", ["x", "delete"], "Remove"),
    a!("servers.up", "servers", ["shift+k"], "Move up"),
    a!("servers.down", "servers", ["shift+j"], "Move down"),
    a!(
        "servers.ping",
        "servers",
        ["p"],
        "Status check (contacts this server only)"
    ),
    a!("shaders.edit", "shaders", ["enter"], "Edit settings"),
    a!("shaders.activate", "shaders", ["a"], "Activate pack"),
    a!("shaders.on", "shaders", ["e"], "Shaders on"),
    a!("shaders.off", "shaders", ["d"], "Shaders off"),
    a!(
        "editor.step_up",
        "editor",
        ["right", "l", "+"],
        "Next allowed value"
    ),
    a!(
        "editor.step_down",
        "editor",
        ["left", "h", "-"],
        "Previous allowed value"
    ),
    a!("editor.reset", "editor", ["r"], "Reset setting"),
    a!(
        "editor.reset_all",
        "editor",
        ["shift+r"],
        "Reset all (staged)"
    ),
    a!("editor.profile", "editor", ["p"], "Choose a profile"),
    a!("editor.search", "editor", ["/"], "Search settings"),
    a!("editor.apply", "editor", ["a"], "Preview and apply"),
    a!("editor.discard", "editor", ["d"], "Discard staged changes"),
    a!("editor.export", "editor", ["shift+e"], "Export settings"),
    a!("editor.import", "editor", ["shift+i"], "Import settings"),
    a!("tasks.cancel", "tasks", ["c", "delete"], "Cancel the task"),
    a!(
        "tasks.pause",
        "tasks",
        ["p"],
        "Pause at a safe point (downloads, installs, repairs)"
    ),
    a!("tasks.resume", "tasks", ["r"], "Resume a paused task"),
    a!(
        "tasks.all",
        "tasks",
        ["a"],
        "This instance's tasks / every task (workspace)"
    ),
    a!(
        "instance.memory",
        "instance",
        ["m"],
        "Maximum memory (instance override)"
    ),
    a!(
        "instance.policy",
        "instance",
        ["p"],
        "Mod installation policy: inherit / own"
    ),
    a!(
        "instance.restore",
        "instance",
        ["shift+r"],
        "Restore inherited launch settings"
    ),
    a!("instance.open", "instance", ["o"], "Open the game folder"),
    a!("tasks.clear", "tasks", ["shift+c"], "Clear finished tasks"),
    a!(
        "tasks.details",
        "tasks",
        ["enter"],
        "Full details of the task (errors with causes and fixes)"
    ),
    a!("import.preview", "import", ["enter"], "Preview"),
    a!("import.import", "import", ["i"], "Import"),
    a!(
        "import.import_no_saves",
        "import",
        ["shift+s"],
        "Import without saves"
    ),
    a!("settings.theme", "settings", ["t"], "Theme"),
    a!(
        "settings.install_policy",
        "settings",
        ["i"],
        "Default installation policy (instances that set none)"
    ),
    a!(
        "settings.selections",
        "settings",
        ["s"],
        "Keep selections across restarts (on/off)"
    ),
    a!(
        "settings.history",
        "settings",
        ["h"],
        "Task history retention (200 / 1000 / 50 / off)"
    ),
    a!(
        "settings.clear_selections",
        "settings",
        ["shift+x"],
        "Clear every saved selection (after confirmation)"
    ),
    a!("settings.ascii", "settings", ["a"], "ASCII borders"),
    a!(
        "settings.density",
        "settings",
        ["d"],
        "Display density: compact / comfortable / spacious"
    ),
    a!(
        "settings.reset_keys",
        "settings",
        ["shift+k"],
        "Reset keybindings to defaults (file kept as a backup)"
    ),
    a!(
        "settings.keys_template",
        "settings",
        ["w"],
        "Write a commented tui-keys.toml template"
    ),
    a!("system.probe", "system", ["p"], "Probe sandbox and Java"),
];

/// Action ids renamed in later versions: an older `tui-keys.toml` keeps
/// working (the binding moves to the new action).
const ALIASES: &[(&str, &str)] = &[("settings.memory", "instance.memory")];

/// Keys that can never be rebound (always available for recovery).
const RESERVED: &[&str] = &["esc", "ctrl+c", "?", "f1"];

/// Canonical text form of a key (`ctrl+enter`, `shift+k`, `space`, `x`).
pub fn spec(k: &KeyEvent) -> String {
    let mut parts = Vec::new();
    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        parts.push("ctrl".to_owned());
    }
    if k.modifiers.contains(KeyModifiers::ALT) {
        parts.push("alt".to_owned());
    }
    let key = match k.code {
        KeyCode::Char(' ') => "space".to_owned(),
        KeyCode::Char(c) if c.is_ascii_uppercase() => {
            parts.push("shift".to_owned());
            c.to_ascii_lowercase().to_string()
        }
        KeyCode::Char(c) => {
            // Shifted symbols arrive as their own character.
            c.to_string()
        }
        KeyCode::Enter => "enter".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::BackTab => {
            if !parts.contains(&"shift".to_owned()) {
                parts.push("shift".into());
            }
            "backtab".into()
        }
        KeyCode::Esc => "esc".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::F(n) => format!("f{n}"),
        _ => return String::new(),
    };
    if shift && !parts.contains(&"shift".to_owned()) && !matches!(k.code, KeyCode::Char(_)) {
        parts.push("shift".into());
    }
    parts.push(key);
    parts.join("+")
}
/// Parse a spec back into a key event (for translation to the default).
pub fn parse(text: &str) -> Option<KeyEvent> {
    let raw = text.trim();
    // A single uppercase letter means Shift+letter, as typed.
    if raw.len() == 1 && raw.as_bytes()[0].is_ascii_uppercase() {
        return Some(KeyEvent::new(
            KeyCode::Char(raw.as_bytes()[0] as char),
            KeyModifiers::SHIFT,
        ));
    }
    let t = raw.to_ascii_lowercase();
    let mut mods = KeyModifiers::NONE;
    let mut rest = t.as_str();
    loop {
        if let Some(r) = rest.strip_prefix("ctrl+") {
            mods |= KeyModifiers::CONTROL;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("alt+") {
            mods |= KeyModifiers::ALT;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("shift+") {
            mods |= KeyModifiers::SHIFT;
            rest = r;
        } else {
            break;
        }
    }
    let code = match rest {
        "space" => KeyCode::Char(' '),
        "enter" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "esc" => KeyCode::Esc,
        "backspace" => KeyCode::Backspace,
        "delete" => KeyCode::Delete,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        f if f.len() > 1
            && f.starts_with('f')
            && f[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            KeyCode::F(f[1..].parse().ok()?)
        }
        c if c.chars().count() == 1 => {
            let ch = c.chars().next()?;
            if mods.contains(KeyModifiers::SHIFT) && ch.is_ascii_alphabetic() {
                KeyCode::Char(ch.to_ascii_uppercase())
            } else {
                KeyCode::Char(ch)
            }
        }
        _ => return None,
    };
    Some(KeyEvent::new(code, mods))
}

#[derive(Debug, Default)]
pub struct Bindings {
    /// (context, user key spec) → default key of the action.
    remap: BTreeMap<(String, String), KeyEvent>,
    /// (context, default key spec) disabled because the action was rebound.
    disabled: BTreeMap<(String, String), ()>,
    /// action id → effective key specs (for help).
    pub effective: BTreeMap<&'static str, Vec<String>>,
    pub warnings: Vec<String>,
}

impl Bindings {
    pub fn defaults() -> Self {
        let mut b = Self::default();
        for a in ACTIONS {
            b.effective
                .insert(a.id, a.keys.iter().map(|k| (*k).to_owned()).collect());
        }
        b
    }
    /// Build from user overrides `action id → key specs`. Any problem makes
    /// the whole override set ignored (defaults stay), with warnings.
    pub fn from_overrides(overrides: &BTreeMap<String, Vec<String>>) -> Self {
        let overrides: BTreeMap<String, Vec<String>> = overrides
            .iter()
            .map(|(id, keys)| {
                let id = ALIASES
                    .iter()
                    .find(|(old, _)| old == id)
                    .map_or(id.as_str(), |(_, new)| *new);
                (id.to_owned(), keys.clone())
            })
            .collect();
        let overrides = &overrides;
        let mut b = Self::defaults();
        let mut errors = Vec::new();
        let mut eff: BTreeMap<&'static str, Vec<String>> = b.effective.clone();
        for (id, keys) in overrides {
            let Some(a) = ACTIONS.iter().find(|a| a.id == id) else {
                errors.push(format!("unknown action {id:?}"));
                continue;
            };
            let mut specs = Vec::new();
            for k in keys {
                match parse(k) {
                    Some(ev) if !RESERVED.contains(&spec(&ev).as_str()) => specs.push(spec(&ev)),
                    Some(_) => errors.push(format!("{id}: {k:?} is reserved (Esc, Ctrl-C, ?, F1)")),
                    None => errors.push(format!("{id}: cannot parse key {k:?}")),
                }
            }
            if specs.is_empty() && errors.is_empty() {
                errors.push(format!("{id}: no keys given"));
            }
            eff.insert(a.id, specs);
        }
        // Conflicts: one key → two actions in the same context, or a context
        // key shadowing a global one.
        let mut owner: BTreeMap<(String, String), &str> = BTreeMap::new();
        for a in ACTIONS {
            for k in &eff[a.id] {
                for ctx in if a.context == "global" {
                    vec!["global".to_owned()]
                } else {
                    vec![a.context.to_owned()]
                } {
                    if let Some(prev) = owner.insert((ctx.clone(), k.clone()), a.id) {
                        errors.push(format!("{k:?} is bound to both {prev} and {}", a.id));
                    }
                }
            }
        }
        // Context keys that shadow a global key by design in the defaults
        // (e.g. `j` = Join on Worlds/Servers instead of "down").
        let default_shadows: Vec<(&str, &str)> = ACTIONS
            .iter()
            .filter(|a| a.context != "global")
            .flat_map(|a| a.keys.iter().map(move |k| (a.context, *k)))
            .filter(|(_, k)| {
                ACTIONS
                    .iter()
                    .any(|g| g.context == "global" && g.keys.contains(k))
            })
            .collect();
        for a in ACTIONS.iter().filter(|a| a.context != "global") {
            for k in &eff[a.id] {
                if let Some(g) = owner.get(&("global".to_owned(), k.clone()))
                    && (overrides.contains_key(a.id) || overrides.contains_key(*g))
                    && !default_shadows.contains(&(a.context, k.as_str()))
                {
                    errors.push(format!(
                        "{k:?} for {} conflicts with global action {g}",
                        a.id
                    ));
                }
            }
        }
        if !errors.is_empty() {
            let mut d = Self::defaults();
            d.warnings = errors;
            d.warnings
                .push("custom keybindings ignored; defaults are active".into());
            return d;
        }
        for id in overrides.keys() {
            let Some(a) = ACTIONS.iter().find(|a| a.id == id) else {
                continue;
            };
            let Some(default) = a.keys.first().and_then(|k| parse(k)) else {
                continue;
            };
            for old in a.keys {
                b.disabled
                    .insert((a.context.to_owned(), (*old).to_owned()), ());
            }
            for k in &eff[a.id] {
                b.disabled.remove(&(a.context.to_owned(), k.clone()));
                b.remap.insert((a.context.to_owned(), k.clone()), default);
            }
        }
        b.effective = eff;
        b
    }
    pub fn load(config_dir: &std::path::Path) -> Self {
        let path = config_dir.join("tui-keys.toml");
        let text = match tui_mc_core::storage::read_document(&path) {
            Ok(Some(t)) => t,
            Ok(None) => return Self::defaults(),
            Err(e) => {
                let mut d = Self::defaults();
                d.warnings.push(format!(
                    "tui-keys.toml unreadable ({e}); defaults are active"
                ));
                return d;
            }
        };
        let parsed: Result<toml::Table, _> = toml::from_str(&text);
        let Some(keys) = parsed
            .ok()
            .and_then(|t| t.get("keys").and_then(|k| k.as_table().cloned()))
        else {
            let mut d = Self::defaults();
            d.warnings.push(
                "tui-keys.toml is invalid (expected a [keys] table); defaults are active".into(),
            );
            return d;
        };
        let mut overrides = BTreeMap::new();
        for (k, v) in keys {
            let list = match v {
                toml::Value::String(s) => vec![s],
                toml::Value::Array(a) => a
                    .into_iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect(),
                _ => Vec::new(),
            };
            overrides.insert(k, list);
        }
        Self::from_overrides(&overrides)
    }
    /// Translate a key in `context`: `None` drops it (rebound default).
    pub fn translate(&self, context: &str, k: KeyEvent) -> Option<KeyEvent> {
        let s = spec(&k);
        if RESERVED.contains(&s.as_str()) {
            return Some(k);
        }
        for ctx in [context, "global"] {
            if let Some(d) = self.remap.get(&(ctx.to_owned(), s.clone())) {
                return Some(*d);
            }
        }
        if self.disabled.contains_key(&(context.to_owned(), s.clone()))
            || self.disabled.contains_key(&("global".to_owned(), s))
        {
            return None;
        }
        Some(k)
    }
}

/// Bind action `id` to `spec` in `<config>/tui-keys.toml`: the whole set
/// is validated first (unknown keys, reserved keys, conflicts) and the file
/// is only replaced (atomically) when valid. Returns the new bindings.
pub fn save_override(
    config_dir: &std::path::Path,
    id: &str,
    spec: &str,
) -> Result<Bindings, String> {
    let path = config_dir.join("tui-keys.toml");
    let mut doc: toml::Table = match tui_mc_core::storage::read_document(&path) {
        Ok(Some(t)) => t
            .parse()
            .map_err(|_| "tui-keys.toml is invalid; fix it or reset the keys first".to_owned())?,
        Ok(None) => toml::Table::new(),
        Err(e) => return Err(e.to_string()),
    };
    let keys = doc
        .entry("keys")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let Some(keys) = keys.as_table_mut() else {
        return Err("tui-keys.toml: [keys] is not a table".into());
    };
    keys.insert(id.to_owned(), toml::Value::String(spec.to_owned()));
    let mut overrides = BTreeMap::new();
    for (k, v) in keys.iter() {
        let list = match v {
            toml::Value::String(s) => vec![s.clone()],
            toml::Value::Array(a) => a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        overrides.insert(k.clone(), list);
    }
    let b = Bindings::from_overrides(&overrides);
    if !b.warnings.is_empty() {
        let mut w = b.warnings.clone();
        w.retain(|x| !x.starts_with("custom keybindings ignored"));
        return Err(w.join("; "));
    }
    let body = toml::to_string(&doc).map_err(|_| "cannot serialize tui-keys.toml".to_owned())?;
    let text = format!(
        "# TUI MC Launcher TUI keybindings (edited from Settings › Controls; see docs/TUI.md).\n# Reserved (always active): Esc, Ctrl-C, ?, F1.\n{body}"
    );
    tui_mc_core::storage::ensure_directory(config_dir).map_err(|e| e.to_string())?;
    super::persist::write(&path, text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(b)
}

/// Write a commented template with the defaults (never overwrites).
pub fn template() -> String {
    // (The template's comments stay English: it is a file to edit.)
    let mut out = String::from(
        "# TUI MC Launcher TUI keybindings. Uncomment and change a line; see docs/TUI.md.\n# Reserved (always active): Esc, Ctrl-C, ?, F1.\n[keys]\n",
    );
    for a in ACTIONS {
        out.push_str(&format!(
            "# {:?} = {:?}  # {}\n",
            a.id,
            a.keys.join(", "),
            a.help
        ));
    }
    out
}

/// The description of an action in the interface language
/// (`help.<action id>`), English otherwise.
pub fn help_text(a: &ActionDef) -> &'static str {
    super::i18n::t_opt(&format!("help.{}", a.id)).unwrap_or(a.help)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(c: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(c, m)
    }
    #[test]
    fn specs_round_trip() {
        for s in [
            "ctrl+enter",
            "shift+k",
            "space",
            "x",
            "f9",
            "delete",
            "/",
            "+",
        ] {
            let ev = parse(s).unwrap_or_else(|| key(KeyCode::Null, KeyModifiers::NONE));
            assert_eq!(spec(&ev), s, "{s}");
        }
        assert_eq!(
            spec(&key(KeyCode::Char('K'), KeyModifiers::SHIFT)),
            "shift+k"
        );
        assert!(parse("hyper+q").is_none());
    }
    #[test]
    fn rebinding_translates_and_disables_the_old_default() {
        let mut o = BTreeMap::new();
        o.insert("browse.toggle".to_owned(), vec!["x".to_owned()]);
        let b = Bindings::from_overrides(&o);
        assert!(b.warnings.is_empty(), "{:?}", b.warnings);
        assert_eq!(
            b.translate("browse", key(KeyCode::Char('x'), KeyModifiers::NONE)),
            Some(key(KeyCode::Char(' '), KeyModifiers::NONE))
        );
        assert_eq!(
            b.translate("browse", key(KeyCode::Char(' '), KeyModifiers::NONE)),
            None,
            "old default disabled"
        );
        assert!(
            b.translate("content", key(KeyCode::Char(' '), KeyModifiers::NONE))
                .is_some(),
            "other contexts unaffected"
        );
        assert_eq!(
            b.translate("browse", key(KeyCode::Esc, KeyModifiers::NONE)),
            Some(key(KeyCode::Esc, KeyModifiers::NONE))
        );
    }
    #[test]
    fn renamed_actions_from_older_files_keep_working() {
        let mut o = BTreeMap::new();
        o.insert("settings.memory".to_owned(), vec!["shift+m".to_owned()]);
        let b = Bindings::from_overrides(&o);
        assert!(b.warnings.is_empty(), "{:?}", b.warnings);
        assert_eq!(b.effective["instance.memory"], vec!["shift+m".to_owned()]);
    }

    #[test]
    fn invalid_or_conflicting_configs_fall_back_to_defaults() {
        for (id, k) in [
            ("browse.toggle", "a"),
            ("nope.action", "z"),
            ("browse.toggle", "esc"),
            ("browse.toggle", "ctrl+wat"),
            ("browse.kind", "q"),
            ("global.quit", "x"),
            ("global.refresh", "r"),
        ] {
            let mut o = BTreeMap::new();
            o.insert(id.to_owned(), vec![k.to_owned()]);
            let b = Bindings::from_overrides(&o);
            assert!(!b.warnings.is_empty(), "{id}={k} must be rejected");
            assert!(
                b.translate("browse", key(KeyCode::Char(' '), KeyModifiers::NONE))
                    .is_some(),
                "defaults stay active"
            );
        }
    }
    #[test]
    fn join_shadows_down_only_on_its_screens_and_uppercase_means_shift() {
        let b = Bindings::defaults();
        let j = key(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(b.translate("worlds", j), Some(j), "Join keeps j on Worlds");
        assert_eq!(
            parse("K"),
            Some(key(KeyCode::Char('K'), KeyModifiers::SHIFT))
        );
        let mut o = BTreeMap::new();
        o.insert("worlds.join".to_owned(), vec!["enter".to_owned()]);
        let b = Bindings::from_overrides(&o);
        assert!(b.warnings.is_empty(), "{:?}", b.warnings);
        assert_eq!(
            b.translate("worlds", key(KeyCode::Enter, KeyModifiers::NONE)),
            Some(j)
        );
        assert_eq!(
            b.translate("worlds", j),
            None,
            "the old default is released"
        );
    }
}
