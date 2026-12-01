//! Launch-settings editor shared by Settings › Minecraft defaults (the
//! global `[launch]` table of config.toml) and an instance's Instance
//! settings (its `launch.toml` overrides).
//!
//! Edits are staged: `a` applies them together, `d` discards them, and
//! leaving with staged edits asks first (apply / discard / stay). Saving
//! goes through `tui_mc_core::launch_edit`: the document's lock, a re-read
//! that refuses fields changed elsewhere meanwhile, the launcher's own
//! validation, then an atomic replace. Files are read and written by
//! background tasks, never while drawing.
use super::{
    App, InputFor, Level, ListNav, Output,
    draw::{block, fit},
    i18n::{t, tf},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};
use std::collections::BTreeMap;
use tui_mc_core::{
    Result,
    config::Config,
    launch::LaunchSettings,
    launch_edit::{self, FieldEdit, LaunchField, Section},
    paths::AppPaths,
    worlds::policy::Policy as BackupPolicy,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Global,
    Instance(String),
}

/// Instance-only rows below the launch fields (applied at once).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extra {
    Policy,
    BackupBeforeLaunch,
    BackupAfterSession,
    BackupInterval,
    BackupKeep,
    BackupMaxAge,
}
const EXTRAS: [Extra; 6] = [
    Extra::Policy,
    Extra::BackupBeforeLaunch,
    Extra::BackupAfterSession,
    Extra::BackupInterval,
    Extra::BackupKeep,
    Extra::BackupMaxAge,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Field(LaunchField),
    Extra(Extra),
}

pub struct LaunchEditor {
    pub scope: Scope,
    /// Effective global settings (defaults applied).
    pub global: LaunchSettings,
    /// The edited section as read (global `[launch]`, or the overrides).
    pub table: toml::Table,
    /// Staged values (`None`: remove the key: default or inherited).
    pub staged: BTreeMap<LaunchField, Option<toml::Value>>,
    pub nav: ListNav,
    pub total_mib: Option<u64>,
    /// Instance scope: backup policy as read, mod policy shown.
    pub backup: Option<BackupPolicy>,
    pub policy: Option<(
        Option<tui_mc_core::content::ChannelPolicy>,
        tui_mc_core::content::ChannelPolicy,
    )>,
}

/// Where a shown value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    Global,
    Instance,
    Automatic,
    Unsaved,
}

impl LaunchEditor {
    pub fn dirty(&self) -> bool {
        !self.staged.is_empty()
    }
    pub fn rows(&self) -> Vec<RowKind> {
        let mut r: Vec<RowKind> = LaunchField::ALL
            .iter()
            .map(|f| RowKind::Field(*f))
            .collect();
        if matches!(self.scope, Scope::Instance(_)) {
            r.extend(EXTRAS.iter().map(|e| RowKind::Extra(*e)));
        }
        r
    }
    /// The value in the edited section, staged changes included.
    fn own(&self, f: LaunchField) -> Option<toml::Value> {
        match self.staged.get(&f) {
            Some(v) => v.clone(),
            None => self.table.get(f.key()).cloned(),
        }
    }
    /// Effective value and its source.
    pub fn value(&self, f: LaunchField) -> (toml::Value, Source) {
        let staged = self.staged.contains_key(&f);
        let inherited = match self.scope {
            Scope::Global => LaunchField::value_of(f, &LaunchSettings::default()),
            Scope::Instance(_) => LaunchField::value_of(f, &self.global),
        };
        match self.own(f) {
            Some(v) => (
                v,
                if staged {
                    Source::Unsaved
                } else {
                    self.set_source()
                },
            ),
            None => {
                let src = if staged {
                    Source::Unsaved
                } else if f == LaunchField::Java && inherited.as_str() == Some("") {
                    Source::Automatic
                } else if matches!(self.scope, Scope::Global) {
                    Source::Default
                } else {
                    Source::Global
                };
                (inherited, src)
            }
        }
    }
    fn set_source(&self) -> Source {
        match self.scope {
            Scope::Global => Source::Global,
            Scope::Instance(_) => Source::Instance,
        }
    }
    /// Text shown for a field's effective value.
    pub fn shown(&self, f: LaunchField) -> String {
        let (v, _) = self.value(f);
        match f {
            LaunchField::Java if v.as_str() == Some("") => t("launch.java_automatic").to_owned(),
            LaunchField::MinRam | LaunchField::MaxRam => {
                format!("{} MiB", launch_edit::display(f, &v))
            }
            LaunchField::Fullscreen => if v.as_bool() == Some(true) {
                t("common.on")
            } else {
                t("common.off")
            }
            .to_owned(),
            LaunchField::JvmArgs | LaunchField::GameArgs => {
                let s = launch_edit::display(f, &v);
                if s.is_empty() { "—".into() } else { s }
            }
            _ => launch_edit::display(f, &v),
        }
    }
    /// Stage `value` (None: default or inherited). Staging the value the
    /// document already holds unstages the field.
    pub fn stage(&mut self, f: LaunchField, value: Option<toml::Value>) {
        if self.table.get(f.key()) == value.as_ref() {
            self.staged.remove(&f);
        } else {
            self.staged.insert(f, value);
        }
    }
    pub fn edits(&self) -> Vec<FieldEdit> {
        self.staged
            .iter()
            .map(|(f, v)| FieldEdit {
                field: *f,
                expected: self.table.get(f.key()).cloned(),
                value: v.clone(),
            })
            .collect()
    }
    /// Warnings about the effective settings (memory, Java).
    pub fn warnings(&self) -> Vec<String> {
        let int = |f| {
            self.value(f)
                .0
                .as_integer()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0)
        };
        let mut w = launch_edit::memory_warnings(
            int(LaunchField::MinRam),
            int(LaunchField::MaxRam),
            self.total_mib,
        );
        if let Some(java) = self.value(LaunchField::Java).0.as_str()
            && !java.is_empty()
            && !std::path::Path::new(java).is_file()
        {
            w.push(tf("launch.java_missing", &[("path", &java)]));
        }
        w
    }
}

/// Read the editor's documents (background task).
pub fn load(paths: &AppPaths, scope: Scope) -> Result<LaunchEditor> {
    let config_path = paths.config_file();
    let global = Config::load(&config_path)?.launch;
    let total_mib = tui_mc_core::system::SystemInfo::detect()
        .memory_total_bytes
        .map(|b| b / (1024 * 1024));
    let (table, backup, policy) = match &scope {
        Scope::Global => (
            launch_edit::read_section(&config_path, Section::GlobalLaunch)?,
            None,
            None,
        ),
        Scope::Instance(id) => {
            let store = super::work::store(paths)?;
            store.get(id)?;
            let table = launch_edit::read_section(
                &store.root().join(id).join("launch.toml"),
                Section::InstanceOverrides,
            )?;
            let backup = tui_mc_core::worlds::policy::load(&store, id).ok();
            let own = tui_mc_core::content::read_record(
                &store,
                id,
                tui_mc_core::content::ContentKind::Mod,
            )
            .ok()
            .and_then(|r| r.channel);
            let inherited = tui_mc_core::content::ChannelPolicy::effective(
                None,
                None,
                tui_mc_core::content::policy::load_default(&paths.config_dir).unwrap_or(None),
            );
            (table, backup, Some((own, inherited)))
        }
    };
    Ok(LaunchEditor {
        scope,
        global,
        table,
        staged: BTreeMap::new(),
        nav: ListNav::default(),
        total_mib,
        backup,
        policy,
    })
}

/// Save staged edits (background task); returns the message to show.
pub fn save(paths: &AppPaths, scope: &Scope, edits: &[FieldEdit]) -> Result<String> {
    let config_path = paths.config_file();
    match scope {
        Scope::Global => {
            // dev.13 review F8: a global change that would make an
            // instance's own settings invalid (for example a maximum below
            // its minimum) is refused, naming the instances.
            let store = super::work::store(paths)?;
            let applied = launch_edit::apply(
                &config_path,
                &paths.config_dir.join(".prism-config.lock"),
                Section::GlobalLaunch,
                edits,
                |text| {
                    launch_edit::validate_global(text)?;
                    let cfg: Config = toml::from_str(text).map_err(|_| {
                        tui_mc_core::Error::Invalid("the launch settings are not valid".into())
                    })?;
                    let mut broken = Vec::new();
                    for i in store.list_lenient().map(|(l, _)| l).unwrap_or_default() {
                        let own = store.root().join(&i.id).join("launch.toml");
                        if let Ok(Some(t)) = tui_mc_core::storage::read_document(&own)
                            && cfg.launch.clone().overlay(&t).is_err()
                        {
                            broken.push(i.id);
                        }
                    }
                    if broken.is_empty() {
                        Ok(())
                    } else {
                        Err(tui_mc_core::Error::Invalid(tf(
                            "launch.breaks_instances",
                            &[("ids", &broken.join(", "))],
                        )))
                    }
                },
            )?;
            Ok(with_copy(
                tf("launch.saved_global", &[("n", &edits.len())]),
                applied.kept_copy,
            ))
        }
        Scope::Instance(id) => {
            let store = super::work::store(paths)?;
            store.get(id)?;
            let root = store.root().join(id);
            // The global settings as they are now: the overrides must be
            // valid on top of them.
            let global = Config::load(&config_path)?.launch;
            let applied = launch_edit::apply(
                &root.join("launch.toml"),
                &root.join(".prism-operation.lock"),
                Section::InstanceOverrides,
                edits,
                |text| launch_edit::validate_instance(&global, text),
            )?;
            Ok(with_copy(
                tf("launch.saved_instance", &[("n", &edits.len()), ("id", id)]),
                applied.kept_copy,
            ))
        }
    }
}

/// The save message, naming the kept copy of a file whose comments the
/// rewrite could not preserve.
fn with_copy(msg: String, copy: Option<std::path::PathBuf>) -> String {
    match copy {
        Some(c) => format!(
            "{msg} · {}",
            tf("launch.comments_kept", &[("path", &c.display())])
        ),
        None => msg,
    }
}

/// Change one backup-policy value of an instance (background task) under
/// its operation lock, refusing a value changed elsewhere meanwhile.
pub fn save_backup(
    paths: &AppPaths,
    id: &str,
    expected: &BackupPolicy,
    new: &BackupPolicy,
) -> Result<String> {
    let store = super::work::store(paths)?;
    store.get(id)?;
    let root = store.root().join(id);
    let lock = tui_mc_core::storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    lock.finish((|| {
        let now = tui_mc_core::worlds::policy::load(&store, id)?;
        if &now != expected {
            return Err(tui_mc_core::Error::Invalid(
                t("launch.backup_changed_elsewhere").into(),
            ));
        }
        tui_mc_core::worlds::policy::save(&store, id, new)?;
        Ok(tf("launch.backup_saved", &[("id", &id)]))
    })())
}

impl App {
    /// Load (or reload) the editor for `scope` in the background.
    pub(super) fn open_launch_editor(&mut self, scope: Scope) {
        if self
            .launch_editor
            .as_ref()
            .is_some_and(|e| e.scope == scope && e.dirty())
        {
            return; // keep the staged edits shown
        }
        let label = match &scope {
            Scope::Global => "global".to_owned(),
            Scope::Instance(id) => id.clone(),
        };
        let instance = match &scope {
            Scope::Instance(id) => Some(id.clone()),
            Scope::Global => None,
        };
        self.spawn(
            tf("task.read_launch_settings", &[("label", &label)]),
            instance,
            false,
            true,
            move |paths, _, _| async move {
                load(&paths, scope).map(|e| Output::LaunchEditor(Box::new(e)))
            },
        );
    }
    /// Apply the staged edits now (synchronously: small files, under the
    /// documents' locks). Used by `a` and by "apply" when leaving.
    pub(super) fn apply_launch_edits(&mut self) -> bool {
        let Some(e) = self.launch_editor.as_ref() else {
            return true;
        };
        if !e.dirty() {
            return true;
        }
        let (scope, edits) = (e.scope.clone(), e.edits());
        match save(&self.paths, &scope, &edits) {
            Ok(msg) => {
                self.note(Level::Ok, msg);
                self.launch_editor = None;
                self.open_launch_editor(scope);
                if self.route == super::nav::Route::Workspace {
                    self.refresh_overview();
                }
                true
            }
            Err(err) => {
                self.note(Level::Error, format!("{}: {err}", t("leave.not_applied")));
                false
            }
        }
    }
    pub(super) fn discard_launch_edits(&mut self) {
        if let Some(e) = self.launch_editor.as_mut() {
            e.staged.clear();
        }
    }
    /// Keys of the editor (global defaults or instance settings).
    pub(super) fn launch_key(&mut self, k: KeyEvent) -> bool {
        let Some(e) = self.launch_editor.as_mut() else {
            return false;
        };
        let rows = e.rows();
        if App::nav_key(&mut e.nav, rows.len(), &k) {
            return true;
        }
        let row = rows.get(e.nav.selected).copied();
        match (k.code, row) {
            (KeyCode::Char('a'), _) => {
                self.apply_launch_edits();
            }
            (KeyCode::Char('d'), _) if e.dirty() => {
                e.staged.clear();
                self.note(Level::Info, t("launch.discarded"));
            }
            (KeyCode::Char('r'), Some(RowKind::Field(f))) => e.stage(f, None),
            (
                KeyCode::Enter | KeyCode::Char(' '),
                Some(RowKind::Field(LaunchField::Fullscreen)),
            ) => {
                let on = e.value(LaunchField::Fullscreen).0.as_bool() == Some(true);
                e.stage(LaunchField::Fullscreen, Some(toml::Value::Boolean(!on)));
            }
            (KeyCode::Enter, Some(RowKind::Field(f))) => {
                let initial = match e.own(f) {
                    Some(v) => launch_edit::display(f, &v),
                    None if f == LaunchField::Java => String::new(),
                    None => launch_edit::display(f, &e.value(f).0),
                };
                let (title, prompt) = field_prompt(f);
                self.input(title, prompt, &initial, InputFor::LaunchField(f));
            }
            (KeyCode::Enter | KeyCode::Char(' '), Some(RowKind::Extra(x))) => self.edit_extra(x),
            _ => return false,
        }
        true
    }
    /// A typed value for a field: parsed now; invalid input is explained
    /// and nothing is staged.
    pub(super) fn submit_launch_field(&mut self, f: LaunchField, text: &str) {
        match f.parse(text) {
            Ok(v) => {
                if let Some(e) = self.launch_editor.as_mut() {
                    e.stage(f, v);
                }
            }
            Err(err) => self.note(Level::Error, err.to_string()),
        }
    }
    fn edit_extra(&mut self, x: Extra) {
        let Some(e) = self.launch_editor.as_ref() else {
            return;
        };
        let Scope::Instance(id) = e.scope.clone() else {
            return;
        };
        if x == Extra::Policy {
            return self.instance_settings_key(KeyEvent::from(KeyCode::Char('p')));
        }
        let Some(old) = e.backup.clone() else {
            return self.note(Level::Error, t("launch.backup_unreadable"));
        };
        let mut new = old.clone();
        match x {
            Extra::BackupBeforeLaunch => new.before_launch = !new.before_launch,
            Extra::BackupAfterSession => new.after_session = !new.after_session,
            Extra::BackupInterval | Extra::BackupKeep | Extra::BackupMaxAge => {
                let current = match x {
                    Extra::BackupInterval => old.interval_minutes,
                    Extra::BackupKeep => old.max_count,
                    _ => old.max_age_days,
                };
                return self.input(
                    t("launch.backup_title"),
                    match x {
                        Extra::BackupInterval => t("launch.backup_interval_prompt"),
                        Extra::BackupKeep => t("launch.backup_keep_prompt"),
                        _ => t("launch.backup_age_prompt"),
                    },
                    &current.to_string(),
                    InputFor::BackupValue(id, x),
                );
            }
            Extra::Policy => {}
        }
        self.save_backup_policy(id, old, new);
    }
    pub(super) fn submit_backup_value(&mut self, id: String, x: Extra, text: &str) {
        let Ok(n) = text.trim().parse::<u32>() else {
            return self.note(Level::Error, t("launch.whole_number"));
        };
        let Some(old) = self.launch_editor.as_ref().and_then(|e| e.backup.clone()) else {
            return;
        };
        let mut new = old.clone();
        match x {
            Extra::BackupInterval => new.interval_minutes = n,
            Extra::BackupKeep => new.max_count = n,
            Extra::BackupMaxAge => new.max_age_days = n,
            _ => return,
        }
        self.save_backup_policy(id, old, new);
    }
    fn save_backup_policy(&mut self, id: String, old: BackupPolicy, new: BackupPolicy) {
        self.spawn(
            tf("task.set_backup_policy", &[("id", &id)]),
            Some(id.clone()),
            false,
            false,
            move |paths, _, _| async move {
                let msg = save_backup(&paths, &id, &old, &new)?;
                let editor = load(&paths, Scope::Instance(id))?;
                Ok(Output::LaunchEditorSaved(msg, Box::new(editor)))
            },
        );
    }
    /// A re-read editor: staged edits are kept for fields whose document
    /// value did not change meanwhile; the others are dropped (with a note),
    /// so a staged edit never overwrites a change made elsewhere.
    pub(super) fn accept_launch_editor(&mut self, mut new: LaunchEditor) {
        let shown = match &new.scope {
            Scope::Global => self.route == super::nav::Route::Settings,
            Scope::Instance(id) => self.current.as_deref() == Some(id.as_str()),
        };
        if !shown {
            return;
        }
        if let Some(old) = self.launch_editor.take().filter(|o| o.scope == new.scope) {
            new.nav = old.nav;
            let mut dropped = 0;
            for (f, v) in old.staged {
                if old.table.get(f.key()) == new.table.get(f.key()) {
                    new.stage(f, v);
                } else {
                    dropped += 1;
                }
            }
            if dropped > 0 {
                self.note(
                    Level::Warn,
                    tf("launch.dropped_changed", &[("n", &dropped)]),
                );
            }
        }
        new.nav.clamp(new.rows().len());
        self.launch_editor = Some(new);
    }
}

fn field_prompt(f: LaunchField) -> (&'static str, &'static str) {
    match f {
        LaunchField::Java => (t("launch.java"), t("launch.java_prompt")),
        LaunchField::MinRam => (t("launch.min_ram"), t("launch.ram_prompt")),
        LaunchField::MaxRam => (t("launch.max_ram"), t("launch.ram_prompt")),
        LaunchField::JvmArgs => (t("launch.jvm_args"), t("launch.args_prompt")),
        LaunchField::GameArgs => (t("launch.game_args"), t("launch.args_prompt")),
        LaunchField::Width => (t("launch.width"), t("launch.pixels_prompt")),
        LaunchField::Height => (t("launch.height"), t("launch.pixels_prompt")),
        LaunchField::Fullscreen => (t("launch.fullscreen"), t("launch.on_off_prompt")),
    }
}
pub fn field_label(f: LaunchField) -> &'static str {
    field_prompt(f).0
}
fn source_label(s: Source) -> &'static str {
    match s {
        Source::Default => t("launch.src_default"),
        Source::Global => t("launch.src_global"),
        Source::Instance => t("launch.src_instance"),
        Source::Automatic => t("launch.src_automatic"),
        Source::Unsaved => t("launch.src_unsaved"),
    }
}

/// Draw the editor in `area` (title, rows, warnings, keys).
pub fn draw(f: &mut Frame, app: &mut App, area: Rect, title: &str) {
    let Some(e) = app.launch_editor.as_ref() else {
        f.render_widget(
            Paragraph::new(t("common.loading"))
                .style(app.theme.dim())
                .block(block(app, title, true)),
            area,
        );
        return;
    };
    let width = usize::from(area.width.saturating_sub(2));
    let label_w = 22.min(width / 3);
    let src_w = 14;
    let value_w = width.saturating_sub(label_w + src_w + 4);
    let mut lines = Vec::new();
    for (i, row) in e.rows().into_iter().enumerate() {
        let on = i == e.nav.selected;
        let (label, value, src) = match row {
            RowKind::Field(fd) => {
                let (_, s) = e.value(fd);
                (
                    field_label(fd).to_owned(),
                    e.shown(fd),
                    source_label(s).to_owned(),
                )
            }
            RowKind::Extra(x) => extra_row(e, x),
        };
        if row == RowKind::Extra(Extra::Policy) {
            lines.push(Line::raw(""));
            lines.push(Line::styled(t("launch.instance_only"), app.theme.dim()));
        }
        let unsaved = matches!(row, RowKind::Field(fd) if e.staged.contains_key(&fd));
        let line = Line::from(vec![
            Span::raw(if on {
                format!("{} ", app.theme.marker())
            } else {
                "  ".into()
            }),
            Span::styled(fit(&label, label_w), app.theme.text()),
            Span::raw(" "),
            Span::styled(
                fit(&value, value_w),
                if unsaved {
                    app.theme.warn()
                } else {
                    app.theme.accent()
                },
            ),
            Span::raw(" "),
            Span::styled(fit(&src, src_w), app.theme.dim()),
        ]);
        lines.push(if on {
            line.style(app.theme.selected())
        } else {
            line
        });
    }
    lines.push(Line::raw(""));
    for w in e.warnings() {
        lines.push(Line::styled(format!("! {w}"), app.theme.warn()));
    }
    if e.dirty() {
        lines.push(Line::styled(
            tf("launch.staged", &[("n", &e.staged.len())]),
            app.theme.warn(),
        ));
    }
    lines.push(Line::styled(t("launch.keys"), app.theme.dim()));
    lines.push(Line::styled(
        match e.scope {
            Scope::Global => t("launch.global_note"),
            Scope::Instance(_) => t("launch.instance_note"),
        },
        app.theme.dim(),
    ));
    f.render_widget(
        Paragraph::new(lines)
            .block(block(app, title, true))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn extra_row(e: &LaunchEditor, x: Extra) -> (String, String, String) {
    let b = e.backup.clone().unwrap_or_default();
    let onoff = |v: bool| if v { t("common.on") } else { t("common.off") }.to_owned();
    match x {
        Extra::Policy => {
            let (own, inherited) = e.policy.unwrap_or((None, Default::default()));
            (
                t("instance.policy").to_owned(),
                own.unwrap_or(inherited).label().to_owned(),
                if own.is_some() {
                    t("launch.src_instance")
                } else {
                    t("launch.src_global")
                }
                .to_owned(),
            )
        }
        Extra::BackupBeforeLaunch => (
            t("launch.backup_before").into(),
            onoff(b.before_launch),
            String::new(),
        ),
        Extra::BackupAfterSession => (
            t("launch.backup_after").into(),
            onoff(b.after_session),
            String::new(),
        ),
        Extra::BackupInterval => (
            t("launch.backup_interval").into(),
            if b.interval_minutes == 0 {
                t("common.off").into()
            } else {
                format!("{} min", b.interval_minutes)
            },
            String::new(),
        ),
        Extra::BackupKeep => (
            t("launch.backup_keep").into(),
            b.max_count.to_string(),
            String::new(),
        ),
        Extra::BackupMaxAge => (
            t("launch.backup_age").into(),
            if b.max_age_days == 0 {
                t("common.off").into()
            } else {
                tf("launch.days", &[("n", &b.max_age_days)])
            },
            String::new(),
        ),
    }
}
