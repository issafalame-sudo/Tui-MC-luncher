//! Themes. Backgrounds are never forced (the terminal's own background is
//! kept); only the 16 ANSI colors are used, so 16/256/true-color terminals
//! render the same palette. `mono` uses bold/reverse only (`NO_COLOR`).
use ratatui::{
    style::{Color, Modifier, Style},
    symbols::border,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeName {
    Dark,
    Light,
    HighContrast,
    Mono,
}
impl ThemeName {
    pub const ALL: [ThemeName; 4] = [Self::Dark, Self::Light, Self::HighContrast, Self::Mono];
    pub fn id(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::HighContrast => "high-contrast",
            Self::Mono => "mono",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == s)
    }
}

/// Display density: terminal rows per list item (no pixel assumptions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Density {
    /// One row per item.
    Compact,
    /// Two rows: the primary line and a secondary detail line (default).
    #[default]
    Comfortable,
    /// Three rows: primary, detail and a blank separator.
    Spacious,
}
impl Density {
    pub const ALL: [Density; 3] = [Self::Compact, Self::Comfortable, Self::Spacious];
    pub fn id(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Comfortable => "comfortable",
            Self::Spacious => "spacious",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.id() == s)
    }
    pub fn rows(self) -> u16 {
        match self {
            Self::Compact => 1,
            Self::Comfortable => 2,
            Self::Spacious => 3,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Compact => Self::Comfortable,
            Self::Comfortable => Self::Spacious,
            Self::Spacious => Self::Compact,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub name: ThemeName,
    pub ascii: bool,
    pub density: Density,
    accent: Color,
    text: Color,
    dim: Color,
    ok: Color,
    warn: Color,
    error: Color,
}
impl Theme {
    pub fn new(name: ThemeName, ascii: bool) -> Self {
        let (accent, text, dim, ok, warn, error) = match name {
            ThemeName::Dark => (
                Color::Cyan,
                Color::Reset,
                Color::DarkGray,
                Color::Green,
                Color::Yellow,
                Color::LightRed,
            ),
            ThemeName::Light => (
                Color::Blue,
                Color::Reset,
                Color::Gray,
                Color::Green,
                Color::Magenta,
                Color::Red,
            ),
            ThemeName::HighContrast => (
                Color::LightYellow,
                Color::White,
                Color::Gray,
                Color::LightGreen,
                Color::LightYellow,
                Color::LightRed,
            ),
            ThemeName::Mono => (
                Color::Reset,
                Color::Reset,
                Color::Reset,
                Color::Reset,
                Color::Reset,
                Color::Reset,
            ),
        };
        Self {
            name,
            ascii,
            density: Density::default(),
            accent,
            text,
            dim,
            ok,
            warn,
            error,
        }
    }
    fn mono(&self) -> bool {
        self.name == ThemeName::Mono
    }
    pub fn text(&self) -> Style {
        Style::new().fg(self.text)
    }
    pub fn dim(&self) -> Style {
        if self.mono() {
            Style::new()
        } else {
            Style::new().fg(self.dim)
        }
    }
    pub fn accent(&self) -> Style {
        if self.mono() {
            Style::new().add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(self.accent)
        }
    }
    pub fn title(&self) -> Style {
        self.accent().add_modifier(Modifier::BOLD)
    }
    pub fn ok(&self) -> Style {
        Style::new().fg(self.ok)
    }
    pub fn warn(&self) -> Style {
        if self.mono() {
            Style::new().add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(self.warn)
        }
    }
    pub fn error(&self) -> Style {
        if self.mono() {
            Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::new().fg(self.error)
        }
    }
    pub fn selected(&self) -> Style {
        if self.mono() {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new().fg(Color::Black).bg(self.accent)
        }
    }
    pub fn selected_unfocused(&self) -> Style {
        Style::new().add_modifier(Modifier::REVERSED)
    }
    pub fn border(&self, focused: bool) -> Style {
        if focused { self.accent() } else { self.dim() }
    }
    pub fn border_set(&self) -> border::Set<'static> {
        if self.ascii {
            border::Set {
                top_left: "+",
                top_right: "+",
                bottom_left: "+",
                bottom_right: "+",
                vertical_left: "|",
                vertical_right: "|",
                horizontal_top: "-",
                horizontal_bottom: "-",
            }
        } else {
            border::ROUNDED
        }
    }
    /// Selection mark: checked / unchecked (ASCII fallback `[x]`).
    pub fn check(&self, on: bool) -> &'static str {
        match (self.ascii, on) {
            (true, true) => "[x]",
            (true, false) => "[ ]",
            (false, true) => " ✓ ",
            (false, false) => "   ",
        }
    }
    pub fn marker(&self) -> &'static str {
        if self.ascii { ">" } else { "▸" }
    }
}

/// Border glyphs: rounded Unicode box drawing or plain ASCII (`+-|`). ASCII
/// also replaces the other non-ASCII marks (selection, markers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Borders {
    #[default]
    Unicode,
    Ascii,
}
impl Borders {
    pub const ALL: [Borders; 2] = [Self::Unicode, Self::Ascii];
    pub fn id(self) -> &'static str {
        match self {
            Self::Unicode => "unicode",
            Self::Ascii => "ascii",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == s)
    }
}

/// The preferences the user chose, exactly as saved in `<config>/tui.toml`.
/// Environment overrides are never folded into these: running once with
/// `NO_COLOR` or `TUI_MC_ASCII=1` must not change what is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefs {
    pub theme: ThemeName,
    pub borders: Borders,
    pub density: Density,
    /// Keep selection queues across restarts (`selections`).
    pub selections: bool,
    /// Finished tasks kept in the persistent history (`history`; 0 = off).
    pub history: u32,
    /// Interface language (`language`); `None`: the system language.
    pub language: Option<&'static str>,
    /// Parallel download connections of TUI tasks (`connections`).
    pub connections: u8,
}
/// Download connection choices (Settings → Downloads).
pub const CONNECTION_CHOICES: [u8; 4] = [2, 4, 6, 8];
/// Retention choices offered on the Settings screen.
pub const HISTORY_CHOICES: [u32; 4] = [200, 1000, 50, 0];
impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: ThemeName::Dark,
            borders: Borders::Unicode,
            density: Density::default(),
            selections: true,
            history: 200,
            language: None,
            connections: 4,
        }
    }
}

/// Session-only overrides from the environment (never saved).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Overrides {
    /// `NO_COLOR` set and non-empty: the mono theme.
    pub mono: bool,
    /// `TUI_MC_ASCII=1`, `TERM=linux` or `TERM=vt100`: ASCII glyphs.
    pub ascii: bool,
}
impl Overrides {
    pub fn from_env() -> Self {
        Self {
            mono: std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
            ascii: ["TUI_MC_ASCII", "PRISM_TUI_ASCII"]
                .iter()
                .any(|k| std::env::var(k).is_ok_and(|v| v == "1"))
                || std::env::var("TERM").is_ok_and(|t| t == "linux" || t == "vt100"),
        }
    }
}

/// The theme actually drawn: saved preferences plus session overrides.
pub fn effective(p: Prefs, o: Overrides) -> Theme {
    let name = if o.mono { ThemeName::Mono } else { p.theme };
    let mut t = Theme::new(name, o.ascii || p.borders == Borders::Ascii);
    t.density = p.density;
    t
}

const FILE: &str = "tui.toml";

/// Read the saved preferences. A missing file gives the defaults; an
/// unreadable or invalid file, or an unknown value, gives the defaults for
/// what could not be read plus a warning for the user (never a crash).
pub fn load_prefs(config_dir: &std::path::Path) -> (Prefs, Option<String>) {
    let path = config_dir.join(FILE);
    match tui_mc_core::storage::read_document(&path) {
        Ok(None) => (Prefs::default(), None),
        Ok(Some(t)) => parse_prefs(&t, &path),
        Err(e) => (
            Prefs::default(),
            Some(super::i18n::tf("theme.not_loaded", &[("error", &e)])),
        ),
    }
}
fn parse_prefs(text: &str, path: &std::path::Path) -> (Prefs, Option<String>) {
    let (p, w, _) = parse_prefs_keys(text, path);
    (p, w)
}
/// `parse_prefs`, also naming the keys whose values this version does not
/// recognise (written by a newer version, or by hand).
fn parse_prefs_keys(
    text: &str,
    path: &std::path::Path,
) -> (Prefs, Option<String>, Vec<&'static str>) {
    let mut prefs = Prefs::default();
    let table = match toml::from_str::<toml::Table>(text) {
        Ok(t) => t,
        Err(_) => {
            return (
                prefs,
                Some(super::i18n::tf(
                    "theme.invalid_toml",
                    &[("path", &path.display())],
                )),
                Vec::new(),
            );
        }
    };
    let mut bad = Vec::new();
    let text = |k: &str| table.get(k).map(|v| v.as_str().unwrap_or("").to_owned());
    if let Some(v) = text("theme") {
        match ThemeName::parse(&v) {
            Some(t) => prefs.theme = t,
            None => bad.push("theme"),
        }
    }
    if let Some(v) = text("borders") {
        match Borders::parse(&v) {
            Some(b) => prefs.borders = b,
            None => bad.push("borders"),
        }
    }
    if let Some(v) = text("density") {
        match Density::parse(&v) {
            Some(d) => prefs.density = d,
            None => bad.push("density"),
        }
    }
    if let Some(v) = table.get("selections") {
        match v.as_bool() {
            Some(b) => prefs.selections = b,
            None => bad.push("selections"),
        }
    }
    if let Some(v) = table.get("history") {
        match v
            .as_integer()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n <= 10_000)
        {
            Some(n) => prefs.history = n,
            None => bad.push("history"),
        }
    }
    if let Some(v) = text("language") {
        match super::i18n::find(&v) {
            Some(i) => prefs.language = Some(super::i18n::LOCALES[i].id),
            None => bad.push("language"),
        }
    }
    if let Some(v) = table.get("connections") {
        match v
            .as_integer()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| CONNECTION_CHOICES.contains(n))
        {
            Some(n) => prefs.connections = n,
            None => bad.push("connections"),
        }
    }
    let warning = (!bad.is_empty()).then(|| {
        super::i18n::tf(
            "theme.unknown_value",
            &[("path", &path.display()), ("keys", &bad.join(", "))],
        )
    });
    (prefs, warning, bad)
}

/// Persist the preferences atomically (temporary file, fsync, rename). The
/// file is updated, not regenerated: keys this version does not know are
/// kept. An existing file that is not valid TOML is first kept aside as
/// `tui.toml.invalid-<time>-<n>`, never silently discarded.
/// Save `p` under the preferences lock. With `before` (the preferences
/// this process last knew), only the values this process changed are
/// written: a value another launcher process saved meanwhile is kept, and
/// the merged result is returned. Unknown keys are preserved.
pub fn save_changes(
    config_dir: &std::path::Path,
    p: Prefs,
    before: Option<Prefs>,
) -> tui_mc_core::Result<Prefs> {
    tui_mc_core::storage::ensure_directory(config_dir)?;
    let path = config_dir.join(FILE);
    let _lock = super::persist::lock(&path)?;
    let (mut rest, disk, unknown) = match tui_mc_core::storage::read_document(&path)? {
        None => (toml::Table::new(), None, Vec::new()),
        Some(t) => match toml::from_str::<toml::Table>(&t) {
            Ok(table) => {
                let (d, _, bad) = parse_prefs_keys(&t, &path);
                (table, Some(d), bad)
            }
            Err(_) => {
                // A unique name: an earlier kept copy is never overwritten.
                super::persist::keep_aside(&path)?;
                (toml::Table::new(), None, Vec::new())
            }
        },
    };
    // dev.12 review F10: a value this version does not recognise (a newer
    // version's theme or language) is kept unless this process changed
    // that preference.
    let changed = |key: &str| {
        before.is_some_and(|b| match key {
            "theme" => p.theme != b.theme,
            "borders" => p.borders != b.borders,
            "density" => p.density != b.density,
            "selections" => p.selections != b.selections,
            "history" => p.history != b.history,
            "language" => p.language != b.language,
            "connections" => p.connections != b.connections,
            _ => false,
        })
    };
    let keep_raw: Vec<(&str, toml::Value)> = unknown
        .iter()
        .filter(|k| !changed(k))
        .filter_map(|k| rest.get(*k).map(|v| (*k, v.clone())))
        .collect();
    let p = match (before, disk) {
        (Some(b), Some(d)) => Prefs {
            theme: if p.theme != b.theme { p.theme } else { d.theme },
            borders: if p.borders != b.borders {
                p.borders
            } else {
                d.borders
            },
            density: if p.density != b.density {
                p.density
            } else {
                d.density
            },
            selections: if p.selections != b.selections {
                p.selections
            } else {
                d.selections
            },
            history: if p.history != b.history {
                p.history
            } else {
                d.history
            },
            language: if p.language != b.language {
                p.language
            } else {
                d.language
            },
            connections: if p.connections != b.connections {
                p.connections
            } else {
                d.connections
            },
        },
        _ => p,
    };
    for k in [
        "theme",
        "borders",
        "density",
        "selections",
        "history",
        "language",
        "connections",
    ] {
        rest.remove(k);
    }
    let extra = toml::to_string(&rest)
        .map_err(|_| tui_mc_core::Error::Unsupported("serialize tui.toml"))?;
    let language = match p.language {
        Some(l) => format!("language = \"{l}\"\n"),
        None => "# language = \"en\"  (unset: the system language)\n".to_owned(),
    };
    let text = format!(
        "# TUI MC Launcher TUI preferences (Settings screen). Environment overrides\n# (NO_COLOR, TUI_MC_ASCII, TERM=linux) apply per session and are not saved.\n# dark | light | high-contrast | mono\ntheme = \"{}\"\n# unicode | ascii\nborders = \"{}\"\n# compact | comfortable | spacious\ndensity = \"{}\"\n# keep selection queues across restarts\nselections = {}\n# finished tasks kept in the task history (0 = off)\nhistory = {}\n# interface language: en | fr\n{language}# parallel download connections of TUI tasks: 2 | 4 | 6 | 8\nconnections = {}\n{extra}",
        p.theme.id(),
        p.borders.id(),
        p.density.id(),
        p.selections,
        p.history,
        p.connections
    );
    let text = text
        .lines()
        .map(|line| {
            let kept = keep_raw.iter().find(|(k, _)| {
                line.starts_with(&format!("{k} = ")) || line.starts_with(&format!("# {k} = "))
            });
            match kept {
                Some((k, v)) => format!("{k} = {v}\n"),
                None => format!("{line}\n"),
            }
        })
        .collect::<String>();
    let mut temp = tempfile_in(config_dir)?;
    std::io::Write::write_all(&mut temp, text.as_bytes())
        .map_err(|e| tui_mc_core::Error::io("write tui.toml", &path, e))?;
    temp.as_file()
        .sync_all()
        .map_err(|e| tui_mc_core::Error::io("sync tui.toml", &path, e))?;
    temp.persist(&path)
        .map_err(|e| tui_mc_core::Error::io("publish tui.toml", &path, e.error))?;
    if let Err(e) = tui_mc_core::storage::sync_directory(config_dir) {
        tracing::warn!(error = %e, "tui.toml published; directory sync failed");
    }
    Ok(p)
}
fn tempfile_in(dir: &std::path::Path) -> tui_mc_core::Result<tempfile::NamedTempFile> {
    tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| tui_mc_core::Error::io("create temporary file", dir, e))
}
