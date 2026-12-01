//! The instance workspace: header, sidebar of instance screens, Overview
//! and Instance settings. Everything here operates on `App::current`.
use super::{
    App, Dialog, Focus, Level, Output, Pending, Tab,
    draw::{self, block, fit, kv},
    home,
    i18n::{self, t, tf, tn},
    nav::ENTRIES,
    work,
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::Paragraph,
};
use tui_mc_core::{
    content::{ChannelPolicy, ContentKind},
    launch::LaunchSettings,
    paths::AppPaths,
};

/// Cheap per-instance facts for the Overview and Instance settings
/// (directory entry counts, not recursive scans; small record files).
pub struct Overview {
    pub instance: String,
    pub counts: Vec<(&'static str, usize)>,
    pub launch: Result<LaunchSettings, String>,
    /// The instance's own mod policy (None = inherited).
    pub policy: Option<ChannelPolicy>,
    /// Modrinth modpack facts (managed modpack instances only).
    pub pack: Option<super::modpack_ui::PackInfo>,
    pub recent: Vec<(u64, String, u64)>,
}

pub fn overview(paths: &AppPaths, id: &str) -> tui_mc_core::Result<Overview> {
    let store = work::store(paths)?;
    store.get(id)?;
    let root = store.root().join(id);
    let game = root.join("minecraft");
    let count = |dir: &str| {
        std::fs::read_dir(game.join(dir)).map_or(0, |r| {
            r.flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .count()
        })
    };
    let counts = vec![
        ("overview.count.mods", count("mods")),
        ("overview.count.resource_packs", count("resourcepacks")),
        ("overview.count.shaders", count("shaderpacks")),
        ("overview.count.worlds", count("saves")),
    ];
    let global = tui_mc_core::config::Config::load(&paths.config_file())
        .ok()
        .map(|c| c.launch);
    let text = tui_mc_core::storage::read_document(&root.join("launch.toml"))?;
    let launch = match (&global, &text) {
        (Some(g), Some(t)) => g.clone().overlay(t).map_err(|e| e.to_string()),
        (Some(g), None) => Ok(g.clone()),
        (None, _) => Err(t("overview.config_invalid").to_owned()),
    };
    let policy = tui_mc_core::content::read_record(&store, id, ContentKind::Mod)
        .ok()
        .and_then(|r| r.channel);
    let mut recent: Vec<(u64, String, u64)> = tui_mc_core::process::history(&root)
        .unwrap_or_default()
        .into_iter()
        .map(|h| (h.started_at_unix_ms, h.state, h.playtime_ms))
        .collect();
    recent.sort_by_key(|r| std::cmp::Reverse(r.0));
    recent.truncate(5);
    Ok(Overview {
        instance: id.to_owned(),
        counts,
        launch,
        policy,
        pack: super::modpack_ui::info(paths, id),
        recent,
    })
}

/// Restore inherited launch settings: the instance's launch.toml is kept
/// aside (`launch.toml.reset-<time>`), never deleted.
pub fn restore_defaults(paths: &AppPaths, id: &str) -> tui_mc_core::Result<String> {
    let store = work::store(paths)?;
    store.get(id)?;
    let root = store.root().join(id);
    let lock = tui_mc_core::storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    lock.finish((|| {
        let path = root.join("launch.toml");
        if path.is_file() {
            let aside = root.join(format!("launch.toml.reset-{}", super::now_secs()));
            std::fs::rename(&path, &aside)
                .map_err(|e| tui_mc_core::Error::io("keep launch.toml aside", &aside, e))?;
            Ok(tf(
                "ws.launch_reset",
                &[("id", &id), ("path", &aside.display())],
            ))
        } else {
            Ok(tf("ws.launch_already_inherited", &[("id", &id)]))
        }
    })())
}

impl App {
    pub(super) fn refresh_overview(&mut self) {
        if let Some(id) = self.current.clone() {
            self.spawn(
                tf("task.read_overview", &[("id", &id)]),
                Some(id.clone()),
                false,
                true,
                move |paths, _, _| async move {
                    overview(&paths, &id).map(|o| Output::Overview(Box::new(o)))
                },
            );
        }
    }
    pub(super) fn instance_settings_key(&mut self, k: KeyEvent) {
        let Some(id) = self.current.clone() else {
            return;
        };
        // `p` and `R` keep their meaning; everything else edits rows.
        if !matches!(k.code, KeyCode::Char('p' | 'R' | 'o' | 'm')) && self.launch_key(k) {
            return;
        }
        match k.code {
            KeyCode::Char('m') => {
                // The maximum-memory row (kept from earlier versions).
                if let Some(e) = self.launch_editor.as_mut() {
                    e.nav.selected = 2;
                }
                self.launch_key(KeyEvent::from(KeyCode::Enter));
            }
            KeyCode::Char('p') => {
                // Inherit → Prefer Release → Strict → Beta → Allow All → Inherit.
                let cur = self.overview.as_ref().and_then(|o| o.policy);
                let next = match cur {
                    None => Some(ChannelPolicy::ALL[0]),
                    Some(p) => {
                        let i = ChannelPolicy::ALL.iter().position(|x| *x == p).unwrap_or(0);
                        ChannelPolicy::ALL.get(i + 1).copied()
                    }
                };
                let i = id.clone();
                self.spawn(
                    tf("task.set_install_policy", &[("id", &id)]),
                    Some(id),
                    false,
                    false,
                    move |paths, d, _| async move {
                        work::set_policy(&paths, d, &i, ContentKind::Mod, next)?;
                        Ok(Output::Done(match next {
                            Some(p) => tf("ws.policy_own", &[("id", &i), ("policy", &p.label())]),
                            None => tf("ws.policy_inherit", &[("id", &i)]),
                        }))
                    },
                );
            }
            KeyCode::Char('R') => {
                self.dialog = Some(Dialog::Confirm {
                    title: t("instance.restore_title").into(),
                    body: vec![
                        tf("instance.restore_body", &[("id", &id)]),
                        t("instance.restore_kept").into(),
                    ],
                    pending: Pending::RestoreDefaults(id),
                    danger: true,
                })
            }
            KeyCode::Char('o') => self.open_instance_folder(&id),
            _ => {}
        }
    }
    pub(super) fn open_instance_folder(&mut self, id: &str) {
        match work::store(&self.paths) {
            Ok(store) => {
                let dir = store.root().join(id).join("minecraft");
                // No shell: the path is one argument to the desktop opener.
                match std::process::Command::new(super::opener())
                    .arg(&dir)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                {
                    Ok(_) => self.note(Level::Info, tf("ws.opened", &[("path", &dir.display())])),
                    Err(e) => self.note(
                        Level::Error,
                        tf("ws.open_failed", &[("path", &dir.display()), ("error", &e)]),
                    ),
                }
            }
            Err(e) => self.note(Level::Error, e.to_string()),
        }
    }
}

pub fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![Span::styled(" ◆ ", app.theme.accent())];
    match app.selected_instance() {
        Some(i) => {
            let (word, style) = home::status(app, i);
            spans.push(Span::styled(
                super::organize::safe(&i.name).into_owned(),
                app.theme.title(),
            ));
            spans.push(Span::styled(
                format!("  {} · {}  ", i.minecraft, home::loader_text(i)),
                app.theme.dim(),
            ));
            spans.push(Span::styled(format!("[{word}]"), style));
        }
        None => spans.push(Span::styled(
            app.current.clone().unwrap_or_default(),
            app.theme.title(),
        )),
    }
    let mine = app
        .tasks
        .iter()
        .filter(|t| {
            matches!(
                t.state,
                super::TaskState::Running | super::TaskState::Pausing
            ) && t.instance.is_some()
                && t.instance == app.current
                && !t.silent
        })
        .count();
    let all = app.running_tasks();
    spans.push(Span::raw("  "));
    if mine > 0 {
        spans.push(Span::styled(
            tn("ws.tasks_here", mine as u64, &[]),
            app.theme.warn(),
        ));
    }
    if all > mine {
        spans.push(Span::styled(
            format!(" {}", tn("ws.tasks_elsewhere", (all - mine) as u64, &[])),
            app.theme.dim(),
        ));
    }
    spans.push(Span::styled(
        format!("  {}", t("ws.login_disabled")),
        app.theme.dim(),
    ));
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

pub fn draw_sidebar(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Sidebar;
    let b = block(app, t("ws.menu"), focused);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let current = app.entry();
    let queued = app.current.as_ref().map_or(0, |id| app.selection.count(id));
    let mut lines = Vec::new();
    for (i, e) in ENTRIES.iter().enumerate() {
        let key = match i {
            0..9 => format!("{}", i + 1),
            9 => "0".into(),
            _ => ",".into(),
        };
        let mut label = format!("{key} {}", t(e.label));
        if e.tab == Tab::Queue && queued > 0 {
            label.push_str(&format!(" ({queued})"));
        }
        let style = if i == current {
            if focused {
                app.theme.selected()
            } else {
                app.theme.accent().add_modifier(Modifier::BOLD)
            }
        } else {
            app.theme.text()
        };
        let y = inner.y + lines.len() as u16;
        if y < inner.y + inner.height {
            app.hit.entries.push((
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
                i,
            ));
        }
        lines.push(Line::styled(fit(&label, usize::from(inner.width)), style));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        fit(&format!("Esc {}", t("nav.home")), usize::from(inner.width)),
        app.theme.dim(),
    ));
    f.render_widget(Paragraph::new(lines), inner);
}

pub fn draw_overview(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(i) = app.selected_instance().cloned() else {
        return draw::para_pub(
            app,
            f,
            area,
            t("nav.overview"),
            vec![Line::styled(t("common.loading"), app.theme.dim())],
            true,
        );
    };
    let wide = area.width >= 100;
    let (left, right) = if wide {
        let [a, b] = Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
            .areas(area);
        (a, Some(b))
    } else {
        (area, None)
    };
    let mut lines = vec![
        kv(
            app,
            t("overview.name"),
            super::organize::safe(&i.name).into_owned(),
        ),
        kv(app, t("overview.id"), i.id.clone()),
        kv(app, t("overview.minecraft"), i.minecraft.clone()),
        kv(app, t("overview.loader"), home::loader_text(&i)),
        kv(
            app,
            t("overview.installation"),
            if i.prepared {
                t("overview.prepared").to_owned()
            } else {
                t("overview.not_prepared").to_owned()
            },
        ),
        kv(
            app,
            t("overview.verified"),
            i.last_verified_ms.map_or(t("time.never").to_owned(), |m| {
                tf(
                    "overview.verified_value",
                    &[("ago", &i18n::ago(m)), ("n", &i.damaged.unwrap_or(0))],
                )
            }),
        ),
        kv(
            app,
            t("overview.playtime"),
            tf(
                "overview.playtime_value",
                &[
                    ("time", &i18n::duration_ms(i.playtime_ms)),
                    ("n", &i.launches),
                ],
            ),
        ),
        kv(
            app,
            t("overview.running"),
            if i.running {
                t("overview.running_yes")
            } else {
                t("common.no")
            },
        ),
        kv(app, t("overview.account"), t("ws.login_disabled")),
    ];
    let ov = app.overview.as_ref().filter(|o| o.instance == i.id);
    match ov.and_then(|o| o.pack.as_ref()) {
        Some(p) => {
            lines.push(kv(
                app,
                t("overview.modpack"),
                tf(
                    "pack.overview_value",
                    &[("name", &p.name), ("version", &p.version)],
                ),
            ));
            lines.push(Line::styled(
                if p.project.is_none() && p.rollback {
                    t("pack.overview_local_rollback")
                } else if p.project.is_none() {
                    t("pack.overview_local")
                } else if p.rollback {
                    t("pack.overview_keys_rollback")
                } else {
                    t("pack.overview_keys")
                },
                app.theme.dim(),
            ));
        }
        None => {
            if let Some(m) = &i.modpack {
                lines.push(kv(app, t("overview.modpack"), m.clone()));
            }
        }
    }
    if let Some(o) = ov {
        if let Ok(l) = &o.launch {
            lines.push(kv(
                app,
                t("overview.memory"),
                format!("{} – {} MiB", l.min_ram_mib, l.max_ram_mib),
            ));
            lines.push(kv(
                app,
                t("overview.java"),
                l.java_executable
                    .as_ref()
                    .map_or(t("settings.defaults.java_auto").to_owned(), |p| {
                        p.display().to_string()
                    }),
            ));
        }
        let counts: Vec<String> = o
            .counts
            .iter()
            .map(|(k, n)| format!("{n} {}", t(k)))
            .collect();
        lines.push(kv(app, t("overview.content"), counts.join(" · ")));
    }
    for w in &i.warnings {
        lines.push(Line::styled(format!("[!] {w}"), app.theme.warn()));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(t("overview.actions"), app.theme.title()));
    lines.push(Line::styled(t("overview.actions_1"), app.theme.text()));
    lines.push(Line::styled(t("overview.actions_2"), app.theme.text()));
    draw::para_pub(
        app,
        f,
        left,
        &super::organize::safe(&i.name),
        lines,
        app.focus != Focus::Sidebar,
    );
    if let Some(r) = right {
        let mut lines = vec![Line::styled(t("overview.recent"), app.theme.title())];
        match ov {
            Some(o) if o.recent.is_empty() => {
                lines.push(Line::styled(t("overview.no_launches"), app.theme.dim()))
            }
            Some(o) => lines.extend(o.recent.iter().map(|(at, state, play)| {
                Line::raw(format!(
                    "{} · {state} · {}",
                    i18n::ago(*at),
                    i18n::duration_ms(*play)
                ))
            })),
            None => lines.push(Line::styled(t("common.loading"), app.theme.dim())),
        }
        lines.push(Line::raw(""));
        let instance_tasks: Vec<&super::Task> = app
            .tasks
            .iter()
            .rev()
            .filter(|t| t.instance.as_deref() == Some(i.id.as_str()) && !t.silent)
            .take(5)
            .collect();
        lines.push(Line::styled(t("overview.tasks"), app.theme.title()));
        if instance_tasks.is_empty() {
            lines.push(Line::styled(t("overview.no_tasks"), app.theme.dim()));
        }
        for task in instance_tasks {
            lines.push(Line::raw(fit(
                &format!("{} · {}", draw::task_state(task), task.title),
                usize::from(r.width.saturating_sub(2)),
            )));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(t("overview.launch_note"), app.theme.dim()));
        draw::para_pub(app, f, r, t("overview.activity"), lines, false);
    }
}

pub fn draw_instance_settings(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(id) = app.current.clone() else {
        return;
    };
    let title = tf("instance.settings_title", &[("id", &id)]);
    super::launch_ui::draw(f, app, area, &title);
}
