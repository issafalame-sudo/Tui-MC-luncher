//! TUI: the datapack screen of one world (Worlds & servers → `P`).
//!
//! Datapacks belong to a world, not an instance. Lists the world's packs
//! (file or folder, description, format compatibility, enabled state from
//! level.dat) next to the world's metadata, and manages them through the
//! core `datapacks` module: enable/disable (level.dat backed up first,
//! refused while the world is open), recoverable removal, local import
//! (ZIP or folder, validated), opening the folder, and Modrinth search and
//! verified install. Nothing is executed; "enabled" means listed as enabled
//! in level.dat, not validated in game.
//!
//! Keys: ↑↓ move · Space/e enable or disable · x remove · i import ·
//! o open folder · / search Modrinth (Enter searches, ↑↓ results, Enter
//! installs, Tab back) · r refresh · Esc close.
#![allow(clippy::wildcard_imports)]
use super::i18n::{t, tf, tn};
use super::*;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Wrap},
};
use tui_mc_core::{
    datapacks::{self, DatapackInfo, State},
    modrinth::ContentProvider,
};

pub struct DatapackScreen {
    pub instance: String,
    pub world: String,
    pub world_info: Option<tui_mc_core::worlds::WorldInfo>,
    pub locked: bool,
    pub packs: Vec<DatapackInfo>,
    pub nav: ListNav,
    /// Modrinth search: query, typing, results, selection.
    pub searching: bool,
    pub query: TextInput,
    pub typing: bool,
    pub hits: Vec<ProjectSummary>,
    pub hit_nav: ListNav,
    pub loading: bool,
}

/// One world's listing, read on the worker pool.
pub struct Listing {
    pub instance: String,
    pub world: String,
    pub info: Option<tui_mc_core::worlds::WorldInfo>,
    pub locked: bool,
    pub packs: Vec<DatapackInfo>,
}

pub fn read(paths: &AppPaths, id: &str, world: &str, cancel: &Cancellation) -> Result<Listing> {
    let store = work::store(paths)?;
    let packs = datapacks::list(&store, id, world, cancel)?;
    let info = tui_mc_core::worlds::list(&store, id, cancel)?
        .into_iter()
        .find(|w| w.folder == world);
    let dir = store.root().join(id).join("minecraft/saves").join(world);
    let locked = tui_mc_core::worlds::session_locked(&dir).unwrap_or(false);
    Ok(Listing {
        instance: id.to_owned(),
        world: world.to_owned(),
        info,
        locked,
        packs,
    })
}

impl App {
    pub(super) fn open_datapacks(&mut self, id: String, world: String) {
        self.spawn(
            tf("task.datapacks_of", &[("world", &world)]),
            Some(id.clone()),
            false,
            true,
            move |paths, _, c| async move {
                Ok(Output::Datapacks(Box::new(datapacks_ui::read(
                    &paths, &id, &world, &c,
                )?)))
            },
        );
    }
    /// A listing opens the screen only for the instance whose workspace is
    /// shown (a slower answer for another instance or a closed screen is
    /// dropped); a refresh only updates the same world's screen.
    pub(super) fn show_datapacks(&mut self, l: Listing) {
        if self.route != super::nav::Route::Workspace
            || self.current.as_deref() != Some(l.instance.as_str())
            || self.datapacks.as_ref().is_some_and(|s| s.world != l.world)
        {
            return;
        }
        match self.datapacks.as_mut() {
            Some(s) if s.instance == l.instance && s.world == l.world => {
                s.packs = l.packs;
                s.world_info = l.info;
                s.locked = l.locked;
                s.nav.clamp(s.packs.len());
            }
            _ => {
                self.datapacks = Some(DatapackScreen {
                    instance: l.instance,
                    world: l.world,
                    world_info: l.info,
                    locked: l.locked,
                    packs: l.packs,
                    nav: ListNav::default(),
                    searching: false,
                    query: TextInput::default(),
                    typing: false,
                    hits: Vec::new(),
                    hit_nav: ListNav::default(),
                    loading: false,
                })
            }
        }
    }
    fn datapack_action<F>(&mut self, title: String, work_fn: F)
    where
        F: FnOnce(&tui_mc_core::instances::InstanceStore) -> Result<String> + Send + 'static,
    {
        let Some(s) = self.datapacks.as_ref() else {
            return;
        };
        let (id, world) = (s.instance.clone(), s.world.clone());
        self.spawn(
            title,
            Some(id.clone()),
            false,
            false,
            move |paths, _, c| async move {
                let msg = work_fn(&work::store(&paths)?)?;
                // Report, then refresh the listing.
                let l = datapacks_ui::read(&paths, &id, &world, &c)?;
                Ok(Output::DatapacksDone(msg, Box::new(l)))
            },
        );
    }
    pub(super) fn datapacks_key(&mut self, k: KeyEvent) {
        let Some(s) = self.datapacks.as_mut() else {
            return;
        };
        if s.searching {
            return self.datapack_search_key(k);
        }
        let len = s.packs.len();
        if Self::nav_key(&mut s.nav, len, &k) {
            return;
        }
        let current = s.packs.get(s.nav.selected).cloned();
        let (id, world) = (s.instance.clone(), s.world.clone());
        let locked = s.locked;
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => self.datapacks = None,
            KeyCode::Char('r') => self.open_datapacks(id, world),
            KeyCode::Char(' ') | KeyCode::Char('e') => {
                let Some(p) = current else { return };
                if locked {
                    return self.note(
                        Level::Warn,
                        tf("datapacks.world_open", &[("world", &world)]),
                    );
                }
                let enable = match p.state {
                    State::Enabled => false,
                    State::Disabled | State::New => true,
                    State::Unknown => {
                        return self.note(Level::Info, t("datapacks.no_record_note"));
                    }
                };
                let name = p.name.clone();
                self.datapack_action(
                    if enable {
                        tf(
                            "task.enable_datapack",
                            &[("name", &name), ("world", &world)],
                        )
                    } else {
                        tf(
                            "task.disable_datapack",
                            &[("name", &name), ("world", &world)],
                        )
                    },
                    move |store| {
                        datapacks::set_enabled(store, &id, &world, &name, enable)?;
                        Ok(if enable {
                            tf("datapacks.enabled_done", &[("name", &name)])
                        } else {
                            tf("datapacks.disabled_done", &[("name", &name)])
                        })
                    },
                );
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                if let Some(p) = current {
                    self.dialog = Some(Dialog::Confirm {
                        title: t("datapacks.remove_title").into(),
                        body: vec![tf(
                            "datapacks.remove_body",
                            &[("name", &p.name), ("world", &world)],
                        )],
                        pending: Pending::RemoveDatapack(id, world, p.name),
                        danger: true,
                    });
                }
            }
            KeyCode::Char('i') => self.input(
                t("datapacks.import"),
                t("datapacks.import_prompt"),
                "",
                InputFor::DatapackImport(id, world),
            ),
            KeyCode::Char('o') => {
                // Validated path; nothing is created (the world may be open).
                let dir = work::store(&self.paths)
                    .and_then(|store| tui_mc_core::datapacks::world_dir(&store, &id, &world));
                if let Err(e) = &dir {
                    self.note(Level::Error, e.to_string());
                }
                if let Ok(world_dir) = dir {
                    let packs = world_dir.join("datapacks");
                    let dir = if packs.is_dir() { packs } else { world_dir };
                    match std::process::Command::new(super::opener())
                        .arg(&dir)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        Ok(_) => self.note(
                            Level::Info,
                            tf("console.opened", &[("path", &dir.display())]),
                        ),
                        Err(e) => self.note(
                            Level::Error,
                            tf(
                                "console.cannot_open",
                                &[("path", &dir.display()), ("error", &e)],
                            ),
                        ),
                    }
                }
            }
            KeyCode::Char('/') | KeyCode::Char('s') => {
                if let Some(s) = self.datapacks.as_mut() {
                    s.searching = true;
                    s.typing = true;
                }
            }
            _ => {}
        }
    }
    fn datapack_search_key(&mut self, k: KeyEvent) {
        let Some(s) = self.datapacks.as_mut() else {
            return;
        };
        if s.typing {
            match k.code {
                KeyCode::Esc => s.typing = false,
                KeyCode::Enter => {
                    s.typing = false;
                    s.loading = true;
                    let q = s.query.text().to_owned();
                    let key = (s.world.clone(), q.clone());
                    let mc = self
                        .instances
                        .iter()
                        .find(|i| i.id == s.instance)
                        .map(|i| i.minecraft.clone());
                    self.spawn(
                        t("task.search_datapacks"),
                        None,
                        false,
                        true,
                        move |_, d, c| async move {
                            let p = work::provider(d);
                            let hits = p
                                .search(
                                    &tui_mc_core::modrinth::SearchQuery {
                                        text: q,
                                        project_type: None,
                                        minecraft: mc,
                                        loader: Some("datapack".into()),
                                        category: None,
                                        sort: tui_mc_core::modrinth::Sort::Downloads,
                                        limit: 25,
                                        offset: 0,
                                    },
                                    &c,
                                )
                                .await?;
                            Ok(Output::DatapackSearch(key.0, key.1, hits))
                        },
                    );
                }
                KeyCode::Backspace => s.query.backspace(),
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                    s.query.insert(c)
                }
                _ => {}
            }
            return;
        }
        let len = s.hits.len();
        if Self::nav_key(&mut s.hit_nav, len, &k) {
            return;
        }
        match k.code {
            KeyCode::Tab | KeyCode::Esc => s.searching = false,
            KeyCode::Char('/') => s.typing = true,
            KeyCode::Enter => {
                let Some(hit) = s.hits.get(s.hit_nav.selected).cloned() else {
                    return;
                };
                if s.locked {
                    let w = s.world.clone();
                    return self.note(
                        Level::Warn,
                        tf("datapacks.world_open_close", &[("world", &w)]),
                    );
                }
                self.dialog = Some(Dialog::Confirm {
                    title: t("datapacks.install_title").into(),
                    body: vec![
                        tf(
                            "datapacks.install_body",
                            &[
                                ("title", &hit.title),
                                ("world", &s.world),
                                ("instance", &s.instance),
                            ],
                        ),
                        t("datapacks.install_note").into(),
                    ],
                    pending: Pending::InstallDatapack(
                        s.instance.clone(),
                        s.world.clone(),
                        hit.project_id.clone(),
                        hit.title.clone(),
                    ),
                    danger: false,
                });
            }
            _ => {}
        }
    }
    pub(super) fn install_datapack(
        &mut self,
        id: String,
        world: String,
        project: String,
        title: String,
    ) {
        self.spawn(
            tf(
                "task.install_datapack",
                &[("title", &title), ("world", &world)],
            ),
            Some(id.clone()),
            true,
            false,
            move |paths, d, c| async move {
                let store = work::store(&paths)?;
                let p = work::provider(d.clone());
                let info = datapacks::install_from_modrinth(
                    &store,
                    datapacks::Source {
                        provider: &p,
                        downloads: &d,
                    },
                    (&id, &world),
                    &project,
                    None,
                    &c,
                )
                .await?;
                let l = datapacks_ui::read(&paths, &id, &world, &c)?;
                Ok(Output::DatapacksDone(
                    tf(
                        "datapacks.installed",
                        &[("name", &info.name), ("world", &world)],
                    ),
                    Box::new(l),
                ))
            },
        );
    }
    pub(super) fn remove_datapack(&mut self, id: String, world: String, name: String) {
        if self.datapacks.is_none() {
            return;
        }
        self.datapack_action(
            tf(
                "task.remove_datapack",
                &[("name", &name), ("world", &world)],
            ),
            move |store| {
                let kept = datapacks::remove(store, &id, &world, &name)?;
                Ok(tf(
                    "datapacks.removed",
                    &[("name", &name), ("path", &kept.display())],
                ))
            },
        );
    }
    pub(super) fn import_datapack(&mut self, id: String, world: String, path: String) {
        if self.datapacks.is_none() || path.is_empty() {
            return;
        }
        self.spawn(
            tf("task.import_datapack", &[("world", &world)]),
            Some(id.clone()),
            false,
            false,
            move |paths, _, c| async move {
                let store = work::store(&paths)?;
                let info = datapacks::import(&store, &id, &world, std::path::Path::new(&path), &c)?;
                let l = datapacks_ui::read(&paths, &id, &world, &c)?;
                Ok(Output::DatapacksDone(
                    tf(
                        "datapacks.imported",
                        &[("name", &info.name), ("world", &world)],
                    ),
                    Box::new(l),
                ))
            },
        );
    }
}

pub fn draw(f: &mut Frame, app: &App, area: Rect) {
    let Some(s) = app.datapacks.as_ref() else {
        return;
    };
    let th = &app.theme;
    f.render_widget(Clear, area);
    let title = tf(
        "datapacks.title",
        &[("world", &s.world), ("instance", &s.instance)],
    );
    let b = draw::block(app, &title, true);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let [top, body, foot] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(inner);
    let w = s.world_info.as_ref();
    f.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    w.and_then(|w| w.name.clone())
                        .unwrap_or_else(|| s.world.clone()),
                    th.title(),
                ),
                Span::styled(
                    format!(
                        " · {} · {} · {}",
                        w.and_then(|w| w.version.clone())
                            .unwrap_or_else(|| t("datapacks.version_unknown").into()),
                        w.and_then(|w| w.game_mode.clone())
                            .unwrap_or_else(|| t("datapacks.mode_unknown").into()),
                        mib(w.map_or(0, |w| w.size_bytes))
                    ),
                    th.dim(),
                ),
            ]),
            if s.locked {
                Line::styled(t("datapacks.locked"), th.warn())
            } else {
                Line::styled(tn("datapacks.count", s.packs.len() as u64, &[]), th.dim())
            },
        ]),
        top,
    );
    let [list_area, side] = if s.searching {
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(body)
    } else {
        Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(body)
    };
    let two = th.density != theme::Density::Compact;
    let mut lines = Vec::new();
    if s.packs.is_empty() {
        lines.push(Line::styled(t("datapacks.empty"), th.dim()));
    }
    let per = if two { 2 } else { 1 };
    let height = usize::from(list_area.height).max(1) / per;
    let start = s.nav.selected.saturating_sub(height.saturating_sub(1));
    for (i, p) in s.packs.iter().enumerate().skip(start).take(height) {
        let selected = i == s.nav.selected && !s.searching;
        let (state, st) = match p.state {
            State::Enabled => (t("datapacks.state.enabled"), th.ok()),
            State::Disabled => (t("datapacks.state.disabled"), th.dim()),
            State::New => (t("datapacks.state.new"), th.accent()),
            State::Unknown => (t("datapacks.state.no_record"), th.dim()),
        };
        lines.push(Line::from(vec![
            Span::raw(if selected {
                format!("{} ", th.marker())
            } else {
                "  ".into()
            }),
            Span::styled(format!("{state:<9} "), st),
            Span::styled(
                draw::fit(&p.name, usize::from(list_area.width).saturating_sub(14)),
                if selected { th.selected() } else { th.text() },
            ),
        ]));
        if two {
            lines.push(Line::styled(
                format!(
                    "             {}{}{}",
                    if p.directory {
                        t("datapacks.kind_folder")
                    } else {
                        t("datapacks.kind_zip")
                    },
                    format!("{:?}", p.compatibility).to_lowercase(),
                    p.problem
                        .as_ref()
                        .map_or(String::new(), |e| tf("datapacks.problem", &[("error", e)]))
                ),
                if p.problem.is_some() {
                    th.warn()
                } else {
                    th.dim()
                },
            ));
        }
    }
    f.render_widget(
        Paragraph::new(lines).block(draw::block(
            app,
            t("datapacks.installed_title"),
            !s.searching,
        )),
        list_area,
    );
    if s.searching {
        let mut l = vec![Line::from(vec![
            Span::styled(t("datapacks.search_label"), th.dim()),
            Span::raw(s.query.text().to_owned()),
            Span::styled(
                if s.typing {
                    t("datapacks.search_typing")
                } else {
                    ""
                },
                th.dim(),
            ),
        ])];
        if s.loading && s.hits.is_empty() {
            l.push(Line::styled(t("create.searching"), th.dim()));
        }
        for (i, h) in s
            .hits
            .iter()
            .enumerate()
            .take(usize::from(side.height.saturating_sub(3)))
        {
            let sel = i == s.hit_nav.selected && !s.typing;
            l.push(Line::styled(
                format!(
                    "{}{}  {} {}",
                    if sel {
                        format!("{} ", th.marker())
                    } else {
                        "  ".into()
                    },
                    draw::fit(&h.title, usize::from(side.width).saturating_sub(18)),
                    h.downloads,
                    t("datapacks.dl")
                ),
                if sel { th.selected() } else { th.text() },
            ));
        }
        f.render_widget(
            Paragraph::new(l).block(draw::block(app, t("datapacks.search_title"), true)),
            side,
        );
    } else {
        let detail = s.packs.get(s.nav.selected).map_or_else(Vec::new, |p| {
            vec![
                Line::styled(p.name.clone(), th.title()),
                Line::raw(p.description.clone()),
                Line::styled(
                    tf(
                        "datapacks.detail",
                        &[("id", &p.id), ("format", &format!("{:?}", p.compatibility))],
                    ),
                    th.dim(),
                ),
            ]
        });
        f.render_widget(
            Paragraph::new(detail)
                .wrap(Wrap { trim: true })
                .block(draw::block(app, t("datapacks.details"), false)),
            side,
        );
    }
    f.render_widget(
        Paragraph::new(if s.searching {
            t("datapacks.hint_search")
        } else {
            t("datapacks.hint")
        })
        .style(th.dim()),
        foot,
    );
}
