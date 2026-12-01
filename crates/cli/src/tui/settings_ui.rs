//! Global settings (Home → `s`): categories on the left, the selected
//! category's settings on the right. Only settings that work are shown;
//! informational rows say where a value comes from. Every preference is
//! saved together with the others (`tui.toml`), so changing one never
//! resets another; environment overrides stay session-only.
use super::{
    App, Dialog, Level, ListNav, Output, Pending, TextInput,
    draw::{self, block, fit},
    history,
    i18n::{self, t, tf},
    keys,
    nav::Route,
    persist, theme, work,
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::Paragraph,
};
use tui_mc_core::content::ChannelPolicy;

pub const CATEGORIES: [&str; 13] = [
    "settings.cat.general",
    "settings.cat.appearance",
    "settings.cat.language",
    "settings.cat.controls",
    "settings.cat.java",
    "settings.cat.defaults",
    "settings.cat.downloads",
    "settings.cat.content",
    "settings.cat.accounts",
    "settings.cat.storage",
    "settings.cat.privacy",
    "settings.cat.advanced",
    "settings.cat.about",
];
pub const CAT_LANGUAGE: usize = 2;
pub const CAT_CONTROLS: usize = 3;
pub const CAT_JAVA: usize = 4;
pub const CAT_DEFAULTS: usize = 5;
pub const CAT_STORAGE: usize = 9;
pub const CAT_ACCOUNTS: usize = 8;
pub const CAT_ADVANCED: usize = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Theme,
    Borders,
    Density,
    Language(usize),
    Policy,
    Selections,
    History,
    ClearSelections,
    ExportHistory,
    ClearHistory,
    OpenHistory,
    KeysTemplate,
    ResetKeys,
    EditKey(&'static str),
    Probe,
    /// Use automatic Java selection (no default executable).
    JavaAuto,
    /// Use the n-th probed runtime as the default Java.
    UseJava(usize),
    /// Probe the configured default Java.
    VerifyJava,
    /// Install or repair the official runtime a Minecraft version needs.
    InstallRuntime,
    /// Measure storage and preview a cleanup (nothing is removed).
    StoragePlan,
    /// Report a bug: the diagnostic report preview.
    BugReport,
    /// Include or exclude a cleanup category.
    ToggleClean(tui_mc_core::cache_clean::CleanKind),
    /// Clean the selected categories (after a confirmation).
    CleanRun,
    Connections,
    ClearMetadata,
    About,
}
pub struct Row {
    pub label: String,
    pub value: String,
    pub act: Option<Act>,
    pub warn: bool,
}
fn row(label: impl Into<String>, value: impl Into<String>, act: Option<Act>) -> Row {
    Row {
        label: label.into(),
        value: value.into(),
        act,
        warn: false,
    }
}
fn info(text: impl Into<String>) -> Row {
    row("", text, None)
}

/// Where the launcher's terminal session runs, for the text-size help (from
/// the environment only; nothing is sent to the terminal).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TerminalEnv {
    pub konsole: bool,
    pub tmux: bool,
    pub ssh: bool,
}
impl TerminalEnv {
    pub fn current() -> Self {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        Self {
            konsole: set("KONSOLE_VERSION"),
            tmux: set("TMUX"),
            ssh: set("SSH_CONNECTION") || set("SSH_TTY"),
        }
    }
}
/// Text size is the terminal's font: no documented interface lets a program
/// change it for its own running session in Konsole (its D-Bus session
/// interface has no font method; the profile-property escape does not
/// change the font, KDE bug 446734, checked on Konsole 26.08), so Appearance
/// explains the terminal's own zoom instead of offering a setting that
/// would not work. Density changes rows per entry, never the font.
pub fn text_size_help(env: &TerminalEnv) -> Vec<&'static str> {
    let mut out = vec![t("settings.text_size.title")];
    if env.tmux {
        out.push(t("settings.text_size.tmux"));
    } else if env.ssh {
        out.push(t("settings.text_size.ssh"));
    } else if env.konsole {
        out.push(t("settings.text_size.konsole_keys"));
        out.push(t("settings.text_size.konsole_profile"));
    } else {
        out.push(t("settings.text_size.other"));
    }
    out.push(t("settings.text_size.why"));
    out.push(t("settings.text_size.density"));
    out.push(t("settings.text_size.layout"));
    out
}

pub struct SettingsState {
    pub category: usize,
    pub rows_focus: bool,
    pub nav: ListNav,
    pub back: Route,
    /// Controls: search text and typing state.
    pub query: TextInput,
    pub typing: bool,
    /// Controls: the action waiting for its new key.
    pub capture: Option<&'static str>,
}
impl Default for SettingsState {
    fn default() -> Self {
        Self {
            category: 0,
            rows_focus: false,
            nav: ListNav::default(),
            back: Route::Home,
            query: TextInput::default(),
            typing: false,
            capture: None,
        }
    }
}

impl App {
    /// Data a category needs, read when it is shown (never at startup).
    pub(super) fn settings_entered(&mut self) {
        self.settings.nav = ListNav::default();
        if matches!(self.settings.category, CAT_DEFAULTS | CAT_JAVA) {
            self.open_launch_editor(super::launch_ui::Scope::Global);
        }
        match self.settings.category {
            CAT_ACCOUNTS => self.spawn(
                t("task.read_accounts"),
                None,
                false,
                true,
                |paths, _, _| async move { work::accounts(&paths).map(Output::Accounts) },
            ),
            CAT_JAVA | CAT_ADVANCED if self.system.is_none() => self.spawn(
                t("task.read_system"),
                None,
                false,
                true,
                |paths, _, c| async move {
                    work::system(&paths, false, &c)
                        .await
                        .map(|s| Output::System(Box::new(s)))
                },
            ),
            _ => {}
        }
    }

    pub fn settings_rows(&self) -> Vec<Row> {
        let p = &self.prefs;
        let on = |b: bool| if b { t("common.on") } else { t("common.off") };
        match self.settings.category {
            0 => vec![
                info(t("settings.general.startup")),
                row(
                    t("settings.selections"),
                    on(p.selections),
                    Some(Act::Selections),
                ),
                row(
                    t("settings.history"),
                    if p.history == 0 {
                        t("common.off").to_owned()
                    } else {
                        tf("settings.history_value", &[("n", &p.history)])
                    },
                    Some(Act::History),
                ),
                row(
                    t("settings.language"),
                    i18n::LOCALES[i18n::active()].native,
                    Some(Act::Language(usize::MAX)),
                ),
            ],
            1 => {
                let mut r = vec![
                    row(
                        t("settings.theme"),
                        format!(
                            "{}{}",
                            p.theme.id(),
                            if self.overrides.mono {
                                format!(" ({})", t("settings.no_color_session"))
                            } else {
                                String::new()
                            }
                        ),
                        Some(Act::Theme),
                    ),
                    row(
                        t("settings.borders"),
                        format!(
                            "{}{}",
                            p.borders.id(),
                            if self.overrides.ascii {
                                format!(" ({})", t("settings.ascii_session"))
                            } else {
                                String::new()
                            }
                        ),
                        Some(Act::Borders),
                    ),
                    row(
                        t("settings.density"),
                        format!(
                            "{} · {}",
                            p.density.id(),
                            tf("settings.density_rows", &[("n", &p.density.rows())])
                        ),
                        Some(Act::Density),
                    ),
                ];
                r.push(info(""));
                r.push(info(t("settings.appearance.saved")));
                r.push(info(""));
                r.extend(
                    text_size_help(&TerminalEnv::current())
                        .into_iter()
                        .map(info),
                );
                r
            }
            CAT_LANGUAGE => {
                let mut r: Vec<Row> = i18n::LOCALES
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        row(
                            format!(
                                "{} {}",
                                if i == i18n::active() { "●" } else { "○" },
                                l.native
                            ),
                            if l.reviewed {
                                l.id.to_owned()
                            } else {
                                format!("{} · {}", l.id, t("settings.language.unreviewed"))
                            },
                            Some(Act::Language(i)),
                        )
                    })
                    .collect();
                r.push(info(""));
                r.push(info(match p.language {
                    Some(_) => t("settings.language.explicit").to_owned(),
                    None => t("settings.language.system").to_owned(),
                }));
                r.push(info(t("settings.language.scope")));
                r.push(info(t("settings.language.more")));
                r
            }
            CAT_CONTROLS => {
                let mut r = vec![
                    row(
                        t("settings.keys.template"),
                        self.paths
                            .config_dir
                            .join("tui-keys.toml")
                            .display()
                            .to_string(),
                        Some(Act::KeysTemplate),
                    ),
                    row(
                        t("settings.keys.reset"),
                        t("settings.keys.reset_value"),
                        Some(Act::ResetKeys),
                    ),
                ];
                for w in &self.bindings.warnings {
                    let mut x = info(w.clone());
                    x.warn = true;
                    r.push(x);
                }
                let q = self.settings.query.text().to_lowercase();
                for a in keys::ACTIONS {
                    let keys = self
                        .bindings
                        .effective
                        .get(a.id)
                        .map(|k| k.join(", "))
                        .unwrap_or_default();
                    let label = format!("{} · {}", a.context, keys::help_text(a));
                    if !q.is_empty()
                        && !(label.to_lowercase().contains(&q)
                            || keys.contains(&q)
                            || a.id.contains(&q))
                    {
                        continue;
                    }
                    let waiting = self.settings.capture == Some(a.id);
                    r.push(row(
                        label,
                        if waiting {
                            t("settings.keys.press").to_owned()
                        } else {
                            keys
                        },
                        Some(Act::EditKey(a.id)),
                    ));
                }
                r
            }
            CAT_JAVA => self.java_rows(),
            5 => {
                let mut r = Vec::new();
                match tui_mc_core::config::Config::load(&self.paths.config_file()) {
                    Ok(c) => {
                        let s = &c.launch;
                        r.push(row(
                            t("settings.defaults.memory"),
                            format!("{} – {} MiB", s.min_ram_mib, s.max_ram_mib),
                            None,
                        ));
                        r.push(row(
                            t("settings.defaults.java"),
                            s.java_executable
                                .as_ref()
                                .map_or(t("settings.defaults.java_auto").to_owned(), |p| {
                                    p.display().to_string()
                                }),
                            None,
                        ));
                        r.push(row(
                            t("settings.defaults.jvm"),
                            if s.jvm_args.is_empty() {
                                "—".into()
                            } else {
                                s.jvm_args.join(" ")
                            },
                            None,
                        ));
                        r.push(row(
                            t("settings.defaults.game"),
                            if s.game_args.is_empty() {
                                "—".into()
                            } else {
                                s.game_args.join(" ")
                            },
                            None,
                        ));
                        r.push(row(
                            t("settings.defaults.resolution"),
                            format!(
                                "{}×{}{}",
                                s.width,
                                s.height,
                                if s.fullscreen {
                                    format!(", {}", t("settings.defaults.fullscreen"))
                                } else {
                                    String::new()
                                }
                            ),
                            None,
                        ));
                    }
                    Err(e) => {
                        let mut x = info(format!("{}: {e}", self.paths.config_file().display()));
                        x.warn = true;
                        r.push(x);
                    }
                }
                r.push(info(""));
                r.push(info(tf(
                    "settings.defaults.where",
                    &[("path", &self.paths.config_file().display())],
                )));
                r.push(info(t("settings.defaults.instance")));
                r
            }
            6 => vec![
                row(
                    t("settings.downloads.connections"),
                    p.connections.to_string(),
                    Some(Act::Connections),
                ),
                info(t("settings.downloads.connections_note")),
                info(t("settings.downloads.verified")),
                info(tf(
                    "settings.downloads.cache",
                    &[("path", &self.paths.cache_dir.display())],
                )),
                info(t("settings.downloads.pause")),
            ],
            7 => {
                let default = tui_mc_core::content::policy::load_default(&self.paths.config_dir);
                let mut r = vec![row(
                    t("settings.content.policy"),
                    match &default {
                        Ok(d) => ChannelPolicy::effective(None, None, *d).label().to_owned(),
                        Err(e) => e.to_string(),
                    },
                    Some(Act::Policy),
                )];
                r.push(info(t("settings.content.policy_note")));
                r.push(info(t("settings.content.exceptions")));
                r.push(info(t("settings.content.browse_filter")));
                let stats = self.metadata.stats();
                r.push(row(
                    t("settings.content.cache"),
                    tf(
                        "settings.content.cache_value",
                        &[
                            ("entries", &stats.entries),
                            ("hits", &stats.hits),
                            ("misses", &stats.misses),
                            ("ttl", &(stats.ttl_secs / 60)),
                        ],
                    ),
                    Some(Act::ClearMetadata),
                ));
                r.push(info(t("settings.content.cache_note")));
                r.push(info(t("settings.content.provider")));
                r
            }
            CAT_ACCOUNTS => {
                let mut r = vec![
                    {
                        let mut x = info(t("settings.accounts.disabled"));
                        x.warn = true;
                        x
                    },
                    info(t("settings.accounts.why")),
                    info(t("settings.accounts.no_bypass")),
                    info(""),
                ];
                match &self.accounts {
                    Some(a) if !a.is_empty() => r.extend(a.iter().map(|(name, uuid, sel)| {
                        row(
                            format!("{} {name}", if *sel { "●" } else { "○" }),
                            uuid.clone(),
                            None,
                        )
                    })),
                    Some(_) => r.push(info(t("settings.accounts.none"))),
                    None => r.push(info(t("common.loading"))),
                }
                r
            }
            CAT_STORAGE => self.storage_rows(),
            10 => vec![
                row(
                    t("settings.selections"),
                    on(p.selections),
                    Some(Act::Selections),
                ),
                row(
                    t("settings.clear_selections"),
                    "",
                    Some(Act::ClearSelections),
                ),
                row(
                    t("settings.history"),
                    if p.history == 0 {
                        t("common.off").to_owned()
                    } else {
                        tf("settings.history_value", &[("n", &p.history)])
                    },
                    Some(Act::History),
                ),
                row(t("settings.history_view"), "", Some(Act::OpenHistory)),
                row(
                    t("settings.history_export"),
                    self.paths.data_dir.join("tui").display().to_string(),
                    Some(Act::ExportHistory),
                ),
                row(t("settings.history_clear"), "", Some(Act::ClearHistory)),
                info(""),
                info(t("settings.privacy.sanitized")),
                info(t("settings.privacy.telemetry")),
            ],
            CAT_ADVANCED => {
                let mut r = vec![
                    row(
                        t("settings.advanced.report"),
                        t("settings.advanced.report_value"),
                        Some(Act::BugReport),
                    ),
                    row(
                        t("settings.advanced.probe"),
                        t("settings.java.probe_value"),
                        Some(Act::Probe),
                    ),
                ];
                r.push(row(t("about.version"), env!("CARGO_PKG_VERSION"), None));
                r.extend(diagnostic_rows(self));
                r
            }
            _ => vec![row(t("settings.about.open"), "", Some(Act::About))],
        }
    }

    pub(super) fn global_settings_key(&mut self, k: KeyEvent) {
        let s = &mut self.settings;
        // Waiting for a new key: any key except the reserved ones binds it.
        if let Some(id) = s.capture {
            s.capture = None;
            if k.code != KeyCode::Esc {
                self.rebind(id, &k);
            }
            return;
        }
        if s.typing {
            match k.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Down => s.typing = false,
                KeyCode::Backspace => s.query.backspace(),
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                    s.query.insert(c)
                }
                _ => {}
            }
            s.nav = ListNav::default();
            return;
        }
        if !s.rows_focus {
            let n = CATEGORIES.len();
            match k.code {
                KeyCode::Up | KeyCode::Char('k') | KeyCode::Down | KeyCode::Char('j') => {
                    let up = matches!(k.code, KeyCode::Up | KeyCode::Char('k'));
                    let next = if up {
                        (s.category + n - 1) % n
                    } else {
                        (s.category + 1) % n
                    };
                    // Staged global launch edits are settled before leaving.
                    if s.category == CAT_DEFAULTS && self.global_launch_dirty() {
                        return self.confirm_leave(Pending::LeaveToSettings(next));
                    }
                    self.settings.category = next;
                    return self.settings_entered();
                }
                KeyCode::Enter | KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                    if s.category == CATEGORIES.len() - 1 {
                        return self.open_about();
                    }
                    s.rows_focus = true;
                    return;
                }
                KeyCode::Esc if self.global_launch_dirty() => {
                    return self.confirm_leave(Pending::CloseSettings);
                }
                KeyCode::Esc => return self.close_settings(),
                _ => {}
            }
        } else if s.category == CAT_DEFAULTS {
            // The launch-settings editor owns the rows.
            match k.code {
                KeyCode::Left | KeyCode::BackTab | KeyCode::Esc => s.rows_focus = false,
                _ => {
                    self.launch_key(k);
                }
            }
            return;
        } else {
            let len = self.settings_rows().len();
            let s = &mut self.settings;
            match k.code {
                KeyCode::Up | KeyCode::Char('k') if s.nav.selected == 0 => {}
                KeyCode::Up | KeyCode::Char('k') => return s.nav.up(len),
                KeyCode::Down | KeyCode::Char('j') => return s.nav.down(len),
                KeyCode::PageUp => return s.nav.page_up(len, 10),
                KeyCode::PageDown => return s.nav.page_down(len, 10),
                KeyCode::Left | KeyCode::BackTab | KeyCode::Esc => {
                    s.rows_focus = false;
                    return;
                }
                KeyCode::Char('/') if s.category == CAT_CONTROLS => {
                    s.typing = true;
                    return;
                }
                KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Right => {
                    let rows = self.settings_rows();
                    if let Some(act) = rows.get(self.settings.nav.selected).and_then(|r| r.act) {
                        self.settings_act(act);
                    }
                    return;
                }
                _ => {}
            }
        }
        // The single-letter shortcuts of earlier versions keep working
        // (and keep their configurable bindings).
        if let Some(k) = self.bindings.translate("settings", k) {
            self.settings_key(k);
        }
    }
    /// Settings › Java: the default runtime (automatic or fixed), every
    /// probed runtime (managed ones marked), verification and the official
    /// managed runtimes. Discovery and installation are the core's.
    fn java_rows(&self) -> Vec<Row> {
        let global = self
            .launch_editor
            .as_ref()
            .filter(|e| e.scope == super::launch_ui::Scope::Global);
        let current = global.and_then(|e| e.global.java_executable.clone());
        let mut r = vec![row(
            t("settings.java.default"),
            current.as_ref().map_or_else(
                || t("launch.java_automatic").to_owned(),
                |p| p.display().to_string(),
            ),
            None,
        )];
        r.push(row(
            format!(
                "{} {}",
                if current.is_none() { "●" } else { "○" },
                t("settings.java.use_auto")
            ),
            t("settings.java.auto_value"),
            Some(Act::JavaAuto),
        ));
        let managed = self.paths.data_dir.join("runtimes");
        match self.system.as_ref().and_then(|s| s.1.as_ref()) {
            Some(j) if j.runtimes.is_empty() => r.push(info(t("settings.java.none"))),
            Some(j) => {
                for (i, rt) in j.runtimes.iter().enumerate() {
                    let chosen = current.as_ref() == Some(&rt.executable);
                    r.push(row(
                        format!(
                            "{} Java {} · {}",
                            if chosen { "●" } else { "○" },
                            rt.major_version,
                            rt.architecture
                        ),
                        format!(
                            "{}{} · {}",
                            rt.vendor,
                            if rt.executable.starts_with(&managed) {
                                format!(" ({})", t("settings.java.managed"))
                            } else {
                                String::new()
                            },
                            rt.executable.display()
                        ),
                        Some(Act::UseJava(i)),
                    ));
                }
                for issue in j.issues.iter().take(3) {
                    let mut x = info(format!("{}: {}", issue.path.display(), issue.detail));
                    x.warn = true;
                    r.push(x);
                }
            }
            None => r.push(info(t("settings.java.not_probed_yet"))),
        }
        r.push(row(
            t("settings.java.probe"),
            t("settings.java.probe_value"),
            Some(Act::Probe),
        ));
        r.push(row(
            t("settings.java.verify"),
            t("settings.java.verify_value"),
            Some(Act::VerifyJava),
        ));
        r.push(row(
            t("settings.java.install"),
            t("settings.java.install_value"),
            Some(Act::InstallRuntime),
        ));
        r.push(info(""));
        if current.is_some() {
            let mut w = info(t("settings.java.fixed_warning"));
            w.warn = true;
            r.push(w);
        }
        r.push(info(t("settings.java.auto")));
        r.push(info(t("settings.java.instance_note")));
        r
    }
    /// Set (or clear) the global default Java at once, with the same stale
    /// protection as staged edits.
    fn set_default_java(&mut self, path: Option<String>) {
        let Some(e) = self
            .launch_editor
            .as_ref()
            .filter(|e| e.scope == super::launch_ui::Scope::Global)
        else {
            return self.note(Level::Info, t("common.loading"));
        };
        let field = tui_mc_core::launch_edit::LaunchField::Java;
        let edit = tui_mc_core::launch_edit::FieldEdit {
            field,
            expected: e.table.get(field.key()).cloned(),
            value: path.map(toml::Value::String),
        };
        if edit.expected == edit.value {
            return;
        }
        self.spawn(
            t("task.set_default_java"),
            None,
            false,
            false,
            move |paths, _, _| async move {
                let scope = super::launch_ui::Scope::Global;
                let msg = super::launch_ui::save(&paths, &scope, &[edit])?;
                let editor = super::launch_ui::load(&paths, scope)?;
                Ok(Output::LaunchEditorSaved(msg, Box::new(editor)))
            },
        );
    }
    /// Settings › Storage: locations, measured sizes by kind of data, and
    /// the cleanup preview (categories, files, space, consequences).
    fn storage_rows(&self) -> Vec<Row> {
        use tui_mc_core::cache_clean::{AreaKind, CleanKind};
        let mib = super::mib;
        let mut r = vec![
            row(
                t("settings.storage.data"),
                self.paths.data_dir.display().to_string(),
                None,
            ),
            row(
                t("settings.storage.config"),
                self.paths.config_dir.display().to_string(),
                None,
            ),
            row(
                t("settings.storage.cache"),
                self.paths.cache_dir.display().to_string(),
                None,
            ),
        ];
        let Some(rep) = &self.storage_report else {
            r.push(row(
                t("settings.storage.measure"),
                t("settings.storage.measure_value"),
                Some(Act::StoragePlan),
            ));
            r.push(info(""));
            r.push(info(t("settings.storage.user_data")));
            return r;
        };
        r.push(info(""));
        for a in &rep.areas {
            let (label, class) = match a.kind {
                AreaKind::DownloadCache => (
                    t("settings.storage.cache"),
                    t("settings.storage.class_cache"),
                ),
                AreaKind::SharedAssets => (
                    t("settings.storage.assets"),
                    t("settings.storage.class_shared"),
                ),
                AreaKind::SharedLibraries => (
                    t("settings.storage.libraries"),
                    t("settings.storage.class_shared"),
                ),
                AreaKind::SharedVersions => (
                    t("settings.storage.versions"),
                    t("settings.storage.class_shared"),
                ),
                AreaKind::JavaRuntimes => (
                    t("settings.storage.java"),
                    t("settings.storage.class_shared"),
                ),
                AreaKind::Instances => (
                    t("settings.storage.instances"),
                    t("settings.storage.class_user"),
                ),
                AreaKind::WorldBackups => (
                    t("settings.storage.backups"),
                    t("settings.storage.class_user"),
                ),
            };
            r.push(row(
                label,
                tf(
                    "settings.storage.area_value",
                    &[
                        ("size", &mib(a.bytes)),
                        ("files", &a.files),
                        ("class", &class),
                    ],
                ),
                None,
            ));
        }
        let stats = self.metadata.stats();
        r.push(row(
            t("settings.storage.metadata_memory"),
            tf(
                "settings.storage.metadata_memory_value",
                &[("entries", &stats.entries)],
            ),
            None,
        ));
        r.push(row(
            t("settings.storage.free"),
            tui_mc_core::system::free_space(&self.paths.data_dir)
                .map_or_else(|| t("common.unavailable").to_owned(), mib),
            None,
        ));
        r.push(info(""));
        r.push(info(t("settings.storage.clean_title")));
        let mut total = 0;
        for c in &rep.categories {
            let on = self.clean_kinds.contains(&c.kind);
            if on {
                total += c.bytes;
            }
            let (label, effect) = match c.kind {
                CleanKind::Partial => (
                    t("settings.storage.k_partial"),
                    t("settings.storage.e_partial"),
                ),
                CleanKind::Unreferenced => (
                    t("settings.storage.k_unreferenced"),
                    t("settings.storage.e_unreferenced"),
                ),
                CleanKind::InstalledCopies => (
                    t("settings.storage.k_installed"),
                    t("settings.storage.e_installed"),
                ),
                CleanKind::Metadata => (
                    t("settings.storage.k_metadata"),
                    t("settings.storage.e_metadata"),
                ),
            };
            r.push(row(
                format!("{} {label}", self.theme.check(on).trim()),
                tf(
                    "settings.storage.cat_value",
                    &[("files", &c.files.len()), ("size", &mib(c.bytes))],
                ),
                Some(Act::ToggleClean(c.kind)),
            ));
            r.push(info(format!("    {effect}")));
            if c.skipped_recent > 0 {
                r.push(info(format!(
                    "    {}",
                    tf("settings.storage.recent", &[("n", &c.skipped_recent)])
                )));
            }
        }
        if !rep.unreadable.is_empty() {
            let mut w = info(tf(
                "settings.storage.unreadable",
                &[("ids", &rep.unreadable.join(", "))],
            ));
            w.warn = true;
            r.push(w);
        }
        r.push(row(
            t("settings.storage.clean"),
            tf("settings.storage.clean_value", &[("size", &mib(total))]),
            Some(Act::CleanRun),
        ));
        r.push(row(
            t("settings.storage.measure"),
            t("settings.storage.remeasure_value"),
            Some(Act::StoragePlan),
        ));
        r.push(info(t("settings.storage.user_data")));
        r
    }
    fn plan_storage(&mut self) {
        self.spawn(
            t("task.measure_storage"),
            None,
            false,
            false,
            |paths, _, c| async move {
                let store = work::store(&paths)?;
                let shared = paths.data_dir.join("minecraft");
                let runtimes = paths.data_dir.join("runtimes");
                let roots = tui_mc_core::cache_clean::Roots {
                    cache: &paths.cache_dir,
                    shared: &shared,
                    runtimes: &runtimes,
                    instances: &store,
                };
                let report =
                    tui_mc_core::cache_clean::plan(&roots, std::time::SystemTime::now(), &c)?;
                Ok(Output::StorageReport(Box::new(report)))
            },
        );
    }
    /// Confirm with the exact consequences; refused while launcher tasks
    /// run or are paused (their downloads may need the files).
    fn confirm_clean(&mut self) {
        use tui_mc_core::cache_clean::CleanKind;
        let busy = self.tasks.iter().any(|t| {
            !t.silent
                && matches!(
                    t.state,
                    super::TaskState::Running
                        | super::TaskState::Pausing
                        | super::TaskState::Paused
                )
        });
        if busy {
            return self.note(Level::Warn, t("settings.storage.busy"));
        }
        let Some(rep) = &self.storage_report else {
            return;
        };
        let chosen: Vec<CleanKind> = rep
            .categories
            .iter()
            .filter(|c| self.clean_kinds.contains(&c.kind) && !c.files.is_empty())
            .map(|c| c.kind)
            .collect();
        if chosen.is_empty() {
            return self.note(Level::Info, t("settings.storage.nothing"));
        }
        let (files, bytes) = rep
            .categories
            .iter()
            .filter(|c| chosen.contains(&c.kind))
            .fold((0, 0), |(f, b), c| (f + c.files.len(), b + c.bytes));
        let mut body = vec![tf(
            "settings.storage.confirm_body",
            &[("files", &files), ("size", &super::mib(bytes))],
        )];
        if chosen.contains(&CleanKind::Unreferenced) {
            body.push(t("settings.storage.e_unreferenced").into());
        }
        if chosen.contains(&CleanKind::InstalledCopies) {
            body.push(t("settings.storage.e_installed").into());
        }
        if chosen.contains(&CleanKind::Metadata) {
            body.push(t("settings.storage.e_metadata").into());
        }
        body.push(t("settings.storage.confirm_never").into());
        self.dialog = Some(super::Dialog::Confirm {
            title: t("settings.storage.confirm_title").into(),
            body,
            pending: Pending::CleanCache(chosen),
            danger: true,
        });
    }
    pub(super) fn run_clean(&mut self, kinds: Vec<tui_mc_core::cache_clean::CleanKind>) {
        let Some(report) = self.storage_report.clone() else {
            return;
        };
        self.spawn(
            t("task.clean_cache"),
            None,
            true,
            false,
            move |paths, _, c| async move {
                let store = work::store(&paths)?;
                let shared = paths.data_dir.join("minecraft");
                let runtimes = paths.data_dir.join("runtimes");
                let roots = tui_mc_core::cache_clean::Roots {
                    cache: &paths.cache_dir,
                    shared: &shared,
                    runtimes: &runtimes,
                    instances: &store,
                };
                let now = std::time::SystemTime::now();
                let out = tui_mc_core::cache_clean::apply(&roots, &report, &kinds, now, &c)?;
                let after = tui_mc_core::cache_clean::plan(&roots, now, &c)?;
                Ok(Output::Cleaned(Box::new(out), Box::new(after)))
            },
        );
    }
    pub(super) fn global_launch_dirty(&self) -> bool {
        self.launch_editor
            .as_ref()
            .is_some_and(|e| e.scope == super::launch_ui::Scope::Global && e.dirty())
    }
    pub(super) fn close_settings(&mut self) {
        self.settings.capture = None;
        self.settings.typing = false;
        self.route = match self.settings.back {
            Route::Workspace if self.current.is_some() => Route::Workspace,
            Route::Tasks => Route::Tasks,
            _ => Route::Home,
        };
        if self.route == Route::Workspace {
            let tab = self.tab;
            self.enter_tab(tab);
        }
        self.dirty = true;
    }

    pub(super) fn settings_act(&mut self, act: Act) {
        let code = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        match act {
            Act::Theme => self.settings_key(code('t')),
            Act::Borders => self.settings_key(code('a')),
            Act::Density => self.settings_key(code('d')),
            Act::Policy => self.settings_key(code('i')),
            Act::Selections => self.settings_key(code('s')),
            Act::History => self.settings_key(code('h')),
            Act::ClearSelections => self.settings_key(code('X')),
            Act::KeysTemplate => self.settings_key(code('w')),
            Act::ResetKeys => self.settings_key(code('K')),
            Act::Language(usize::MAX) => {
                self.settings.category = CAT_LANGUAGE;
                self.settings.nav = ListNav::default();
            }
            Act::Language(i) => self.set_language(i),
            Act::EditKey(id) => self.settings.capture = Some(id),
            Act::Probe => self.spawn(
                t("task.probe"),
                None,
                false,
                false,
                |paths, _, c| async move {
                    work::system(&paths, true, &c)
                        .await
                        .map(|s| Output::System(Box::new(s)))
                },
            ),
            Act::StoragePlan => self.plan_storage(),
            Act::BugReport => self.open_bug_report(Default::default()),
            Act::ToggleClean(k) => {
                if !self.clean_kinds.remove(&k) {
                    self.clean_kinds.insert(k);
                }
            }
            Act::CleanRun => self.confirm_clean(),
            Act::JavaAuto => self.set_default_java(None),
            Act::UseJava(i) => {
                let path = self
                    .system
                    .as_ref()
                    .and_then(|s| s.1.as_ref())
                    .and_then(|j| j.runtimes.get(i))
                    .map(|r| r.executable.display().to_string());
                if let Some(p) = path {
                    self.set_default_java(Some(p));
                }
            }
            Act::VerifyJava => {
                let Some(path) = self
                    .launch_editor
                    .as_ref()
                    .filter(|e| e.scope == super::launch_ui::Scope::Global)
                    .and_then(|e| e.global.java_executable.clone())
                else {
                    return self.note(Level::Info, t("settings.java.verify_auto"));
                };
                self.spawn(
                    tf("task.verify_java", &[("path", &path.display())]),
                    None,
                    false,
                    false,
                    move |_, _, c| async move {
                        let rt = tui_mc_core::java::probe(&path, &c).await?;
                        Ok(Output::Done(tf(
                            "settings.java.verified",
                            &[
                                ("major", &rt.major_version),
                                ("vendor", &rt.vendor),
                                ("arch", &rt.architecture),
                                ("path", &rt.executable.display()),
                            ],
                        )))
                    },
                );
            }
            Act::InstallRuntime => self.input(
                t("settings.java.install_title"),
                t("settings.java.install_prompt"),
                "",
                super::InputFor::InstallRuntime,
            ),
            Act::Connections => {
                let mut p = self.prefs;
                p.connections = match p.connections {
                    4 => 6,
                    6 => 8,
                    8 => 2,
                    _ => 4,
                };
                self.set_prefs(p, tf("settings.downloads.set", &[("n", &p.connections)]));
            }
            Act::ClearMetadata => {
                self.metadata.clear();
                self.note(Level::Ok, t("settings.content.cache_cleared"));
            }
            Act::OpenHistory => {
                self.open_global_tasks();
                self.hist_view = true;
                self.hist_nav = ListNav::default();
            }
            Act::ExportHistory => self.export_history(),
            Act::ClearHistory => {
                self.dialog = Some(Dialog::Confirm {
                    title: t("settings.history_clear").into(),
                    body: vec![t("settings.history_clear_body").into()],
                    pending: Pending::ClearHistory,
                    danger: true,
                })
            }
            Act::About => self.open_about(),
        }
    }
    pub(super) fn set_language(&mut self, i: usize) {
        if i >= i18n::LOCALES.len() {
            return;
        }
        i18n::set(i);
        let mut p = self.prefs;
        p.language = Some(i18n::LOCALES[i].id);
        self.set_prefs(
            p,
            tf(
                "settings.language.set",
                &[("name", &i18n::LOCALES[i].native)],
            ),
        );
    }
    /// Bind `id` to the pressed key in `tui-keys.toml` after checking the
    /// whole set for conflicts (a conflicting binding is refused and the
    /// file is left unchanged).
    fn rebind(&mut self, id: &'static str, k: &KeyEvent) {
        let spec = keys::spec(k);
        match keys::save_override(&self.paths.config_dir, id, &spec) {
            Ok(b) => {
                self.bindings = b;
                self.note(
                    Level::Ok,
                    tf("settings.keys.bound", &[("action", &id), ("key", &spec)]),
                );
            }
            Err(e) => self.note(Level::Error, tf("settings.keys.refused", &[("error", &e)])),
        }
    }
    pub(super) fn export_history(&mut self) {
        let rows: Vec<&history::Record> = self.history.records.iter().collect();
        if rows.is_empty() {
            return self.note(Level::Info, t("settings.history_empty"));
        }
        let text = history::History::report(&rows);
        let n = rows.len();
        let path = persist::state_path(
            &self.paths.data_dir,
            &format!("history-report-{}.txt", super::now_secs()),
        );
        match persist::write(&path, text.as_bytes()) {
            Ok(()) => self.note(
                Level::Ok,
                tf(
                    "settings.history_exported",
                    &[("n", &n), ("path", &path.display())],
                ),
            ),
            Err(e) => self.note(Level::Error, e.to_string()),
        }
    }
}

fn diagnostic_rows(app: &App) -> Vec<Row> {
    let Some(s) = app.system.as_ref() else {
        return vec![info(t("common.loading"))];
    };
    let i = &s.0;
    let na = || t("common.unavailable").to_owned();
    let gib =
        |b: Option<u64>| b.map_or_else(na, |b| format!("{:.1} GiB", b as f64 / 1_073_741_824.0));
    let mut r = vec![
        row(
            t("settings.advanced.os"),
            i.distribution.clone().unwrap_or_else(na),
            None,
        ),
        row(
            t("settings.advanced.kernel"),
            i.kernel.clone().unwrap_or_else(na),
            None,
        ),
        row(
            t("settings.advanced.cpu"),
            format!(
                "{} ({} / {})",
                i.cpu_model.clone().unwrap_or_else(na),
                i.logical_cpus.map_or_else(na, |n| n.to_string()),
                i.physical_cores.map_or_else(na, |n| n.to_string())
            ),
            None,
        ),
        row(
            t("settings.advanced.memory"),
            format!(
                "{} / {}",
                gib(i.memory_available_bytes),
                gib(i.memory_total_bytes)
            ),
            None,
        ),
        row(
            t("settings.advanced.session"),
            format!(
                "{} / {}",
                i.session_type.clone().unwrap_or_else(na),
                i.desktop.clone().unwrap_or_else(na)
            ),
            None,
        ),
    ];
    for g in &i.gpus {
        r.push(row(
            t("settings.advanced.gpu"),
            format!(
                "{} {} · {} {}",
                g.vendor_name
                    .clone()
                    .or(g.vendor.map(String::from))
                    .unwrap_or_else(na),
                g.device_name
                    .clone()
                    .or(g.device_id.clone())
                    .unwrap_or_default(),
                g.driver.clone().unwrap_or_else(na),
                g.driver_version.clone().unwrap_or_default()
            ),
            None,
        ));
    }
    for d in &i.disks {
        r.push(row(
            t("settings.advanced.disk"),
            format!(
                "{} / {} ({})",
                gib(d.available_bytes),
                gib(d.total_bytes),
                d.path
            ),
            None,
        ));
    }
    r.push(row(
        t("settings.advanced.sandbox"),
        format!(
            "bwrap {}, prlimit {}, userns {}{}",
            yes(i.sandbox.bwrap),
            yes(i.sandbox.prlimit),
            i.sandbox.user_namespaces.map_or_else(na, |b| yes(b).into()),
            match &i.sandbox.probe {
                Some(Ok(())) => format!(", {}", t("settings.advanced.probe_ok")),
                Some(Err(e)) => format!(", {}: {e}", t("settings.advanced.probe_failed")),
                None => String::new(),
            }
        ),
        None,
    ));
    if let Some(z) = &i.zlib_ng {
        let mut x = info(tf("settings.advanced.zlib", &[("version", z)]));
        x.warn = true;
        r.push(x);
    }
    match &s.1 {
        Some(j) => r.extend(j.runtimes.iter().map(|rt| {
            row(
                t("settings.defaults.java"),
                format!(
                    "{} {} {}",
                    rt.major_version,
                    rt.vendor,
                    rt.executable.display()
                ),
                None,
            )
        })),
        None => r.push(info(t("settings.java.not_probed"))),
    }
    r.push(row(
        t("settings.storage.config"),
        app.paths.config_dir.display().to_string(),
        None,
    ));
    r
}
fn yes(b: bool) -> &'static str {
    if b { t("common.yes") } else { t("common.no") }
}

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let [header, body, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(2),
    ])
    .areas(area);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {} ", t("settings.title")), app.theme.title()),
            Span::styled(t("settings.subtitle"), app.theme.dim()),
        ])),
        header,
    );
    let side_w = if body.width >= 70 { 30 } else { 0 };
    let [side, main] =
        Layout::horizontal([Constraint::Length(side_w), Constraint::Min(20)]).areas(body);
    if side_w > 0 {
        let lines: Vec<Line> = CATEGORIES
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let on = i == app.settings.category;
                let style = if on && !app.settings.rows_focus {
                    app.theme.selected()
                } else if on {
                    app.theme.accent().add_modifier(Modifier::BOLD)
                } else {
                    app.theme.text()
                };
                Line::styled(
                    fit(
                        &format!(" {} {}", if on { app.theme.marker() } else { " " }, t(c)),
                        usize::from(side_w.saturating_sub(2)),
                    ),
                    style,
                )
            })
            .collect();
        f.render_widget(
            Paragraph::new(lines).block(block(
                app,
                t("settings.categories"),
                !app.settings.rows_focus,
            )),
            side,
        );
    }
    let title = t(CATEGORIES[app.settings.category]);
    if app.settings.category == CAT_DEFAULTS {
        super::launch_ui::draw(f, app, main, title);
        return draw_settings_footer(f, app, status);
    }
    let rows = app.settings_rows();
    let b = block(app, title, app.settings.rows_focus);
    let inner = b.inner(main);
    f.render_widget(b, main);
    let mut y0 = inner;
    if app.settings.category == CAT_CONTROLS {
        let search = Line::from(vec![
            Span::styled(format!("{} ", t("create.search")), app.theme.dim()),
            Span::styled(app.settings.query.text().to_owned(), app.theme.text()),
            Span::styled(
                if app.settings.typing { "▏" } else { "  (/)" },
                app.theme.accent(),
            ),
        ]);
        f.render_widget(Paragraph::new(search), Rect { height: 1, ..inner });
        y0 = Rect {
            y: inner.y + 1,
            height: inner.height.saturating_sub(1),
            ..inner
        };
    }
    let per = usize::from(y0.height).max(1);
    let mut nav = app.settings.nav;
    nav.clamp(rows.len());
    let off = nav.scroll(per);
    app.settings.nav = nav;
    let label_w = 36.min(usize::from(y0.width) / 2);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(off)
        .take(per)
        .map(|(i, r)| {
            let on = app.settings.rows_focus && i == nav.selected;
            let value_style = if r.warn {
                app.theme.warn()
            } else if r.act.is_some() {
                app.theme.accent()
            } else {
                app.theme.text()
            };
            let line = if r.label.is_empty() {
                Line::styled(
                    fit(&r.value, usize::from(y0.width)),
                    if r.warn {
                        app.theme.warn()
                    } else {
                        app.theme.dim()
                    },
                )
            } else {
                Line::from(vec![
                    Span::raw(if on {
                        format!("{} ", app.theme.marker())
                    } else {
                        "  ".into()
                    }),
                    Span::styled(fit(&r.label, label_w), app.theme.text()),
                    Span::raw(" "),
                    Span::styled(
                        fit(&r.value, usize::from(y0.width).saturating_sub(label_w + 3)),
                        value_style,
                    ),
                ])
            };
            if on {
                line.style(app.theme.selected())
            } else {
                line
            }
        })
        .collect();
    f.render_widget(Paragraph::new(lines), y0);
    draw_settings_footer(f, app, status);
    let _ = (draw::contains, theme::Density::Compact);
}

fn draw_settings_footer(f: &mut Frame, app: &App, status: Rect) {
    let hint = if app.settings.capture.is_some() {
        t("settings.hint.capture")
    } else if app.settings.typing {
        t("settings.hint.typing")
    } else if app.settings.rows_focus {
        t("settings.hint.rows")
    } else {
        t("settings.hint.categories")
    };
    let note = app.notes.back().map_or(Line::raw(""), |n| {
        Line::styled(
            n.text.clone(),
            match n.level {
                Level::Error => app.theme.error(),
                Level::Warn => app.theme.warn(),
                Level::Ok => app.theme.ok(),
                Level::Info => app.theme.text(),
            },
        )
    });
    f.render_widget(
        Paragraph::new(vec![note, Line::styled(hint, app.theme.dim())]),
        status,
    );
}
