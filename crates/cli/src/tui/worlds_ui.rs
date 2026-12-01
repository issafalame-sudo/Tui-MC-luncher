//! TUI: worlds ui (split from mod.rs; behaviour unchanged).
#![allow(clippy::wildcard_imports)]
use super::i18n::{t, tf};
use super::*;

impl App {
    /// Direct join: shared preflight, then the real authentication check,
    /// then (only when authenticated) a detached, supervised launch — the
    /// same path as `tui-mc launch --detach --world/--server`.
    pub(super) fn join(
        &mut self,
        id: String,
        label: String,
        target: tui_mc_core::quickplay::Target,
    ) {
        if self.tasks.iter().any(|t| {
            t.state == TaskState::Running
                && t.kind == super::TaskKind::Join
                && t.instance.as_deref() == Some(id.as_str())
        }) {
            return self.note(Level::Warn, tf("worlds.join_running", &[("id", &id)]));
        }
        let root = self.portable_root.clone();
        self.spawn(
            tf("task.join", &[("label", &label), ("id", &id)]),
            Some(id.clone()),
            false,
            false,
            move |paths, _, c| async move {
                let store = work::store(&paths)?;
                let join =
                    tui_mc_core::quickplay::preflight(&store, &id, target.clone(), None, true, &c)
                        .await?;
                let how = match join.method {
                    tui_mc_core::quickplay::Method::QuickPlaySingleplayer => {
                        t("worlds.method_single")
                    }
                    tui_mc_core::quickplay::Method::QuickPlayMultiplayer => {
                        t("worlds.method_multi")
                    }
                    tui_mc_core::quickplay::Method::LegacyServer => "--server/--port",
                };
                if let Err(e) = tui_mc_core::auth::VerifiedSession::acquire(
                    &tui_mc_core::auth::MicrosoftProvider,
                    &c,
                )
                .await
                {
                    let mut lines = vec![
                        tf(
                            "worlds.join_ready",
                            &[("label", &label), ("id", &id), ("how", &how)],
                        ),
                        String::new(),
                        tf("worlds.not_launched", &[("error", &e)]),
                        t("worlds.auth_required").into(),
                        t("worlds.api_pending").into(),
                    ];
                    lines.extend(
                        join.notes
                            .iter()
                            .map(|n| tf("worlds.join_note", &[("note", n)])),
                    );
                    return Ok(Output::Text(t("worlds.join_title").into(), lines));
                }
                let exe =
                    std::env::current_exe().map_err(|e| Error::io("locate prism", "prism", e))?;
                let mut cmd = std::process::Command::new(exe);
                if let Some(r) = &root {
                    cmd.arg("--root").arg(r);
                }
                cmd.args(["--quiet", "launch", &id, "--detach"]);
                match &target {
                    tui_mc_core::quickplay::Target::World { folder } => {
                        cmd.arg("--world").arg(folder)
                    }
                    tui_mc_core::quickplay::Target::Server { address } => {
                        cmd.arg("--server").arg(address)
                    }
                };
                let out = cmd
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map_err(|e| Error::io("start launch", "prism", e))?;
                if !out.status.success() {
                    let msg = String::from_utf8_lossy(&out.stderr)
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(300)
                        .collect::<String>();
                    return Err(Error::Invalid(tf("worlds.launch_failed", &[("msg", &msg)])));
                }
                Ok(Output::Done(tf(
                    "worlds.started",
                    &[("id", &id), ("how", &how)],
                )))
            },
        );
        self.task_kind(super::TaskKind::Join);
    }
    pub(super) fn refresh_worlds(&mut self) {
        if let Some(i) = self.selected_instance().map(|i| i.id.clone()) {
            self.spawn(
                tf("task.read_worlds", &[("i", &i)]),
                Some(i.clone()),
                false,
                true,
                move |paths, _, c| async move {
                    let store = work::store(&paths)?;
                    let worlds = tui_mc_core::worlds::list(&store, &i, &c)?;
                    let servers = tui_mc_core::servers::list(&store, &i).unwrap_or_default();
                    let backups = tui_mc_core::worlds::backups(&store, &i, None)?.len();
                    Ok(Output::Worlds(Box::new(WorldsView {
                        instance: i,
                        worlds,
                        servers,
                        backups,
                    })))
                },
            );
        }
    }
    pub(super) fn worlds_key(&mut self, k: KeyEvent) {
        let Some(v) = &self.worlds else { return };
        let id = v.instance.clone();
        if k.code == KeyCode::Char('v') {
            self.servers_mode = !self.servers_mode;
            return;
        }
        // `j` is Join on these screens (↓ still moves; see keybindings).
        if k.code == KeyCode::Char('j') && k.modifiers.is_empty() {
            let target = if self.servers_mode {
                v.servers.get(self.servers_nav.selected).map(|s| {
                    (
                        s.name.clone(),
                        tui_mc_core::quickplay::Target::Server {
                            address: s.address.clone(),
                        },
                    )
                })
            } else {
                v.worlds.get(self.worlds_nav.selected).map(|w| {
                    (
                        w.name.clone().unwrap_or_else(|| w.folder.clone()),
                        tui_mc_core::quickplay::Target::World {
                            folder: w.folder.clone(),
                        },
                    )
                })
            };
            match target {
                Some((label, t)) => self.join(id, label, t),
                None => self.note(
                    Level::Info,
                    if self.servers_mode {
                        t("worlds.no_server_selected")
                    } else {
                        t("worlds.no_world_selected")
                    },
                ),
            }
            return;
        }
        if self.servers_mode {
            let len = v.servers.len();
            if Self::nav_key(&mut self.servers_nav, len, &k) {
                return;
            }
            let i = self.servers_nav.selected;
            let server = v.servers.get(i).cloned();
            let op = |app: &mut App, title: String, f: ServerEdit| {
                app.spawn(title, None, false, false, move |paths, _, _| async move {
                    f(&work::store(&paths)?)?;
                    Ok(Output::Done(t("worlds.servers_saved").into()))
                });
            };
            match k.code {
                KeyCode::Char('n') => self.input(
                    t("worlds.add_server"),
                    t("worlds.add_server_prompt"),
                    "",
                    InputFor::ServerAdd(id),
                ),
                KeyCode::Char('x') | KeyCode::Delete if server.is_some() => {
                    let pos = (i + 1).to_string();
                    op(
                        self,
                        tf("task.remove_server", &[("id", &id)]),
                        Box::new(move |s| tui_mc_core::servers::remove(s, &id, &pos).map(|_| ())),
                    );
                }
                KeyCode::Char('K') if i > 0 => {
                    let pos = (i + 1).to_string();
                    self.servers_nav.selected -= 1;
                    op(
                        self,
                        tf("task.move_server", &[("id", &id)]),
                        Box::new(move |s| {
                            tui_mc_core::servers::move_to(s, &id, &pos, i).map(|_| ())
                        }),
                    );
                }
                KeyCode::Char('J') if i + 1 < len => {
                    let pos = (i + 1).to_string();
                    self.servers_nav.selected += 1;
                    op(
                        self,
                        tf("task.move_server", &[("id", &id)]),
                        Box::new(move |s| {
                            tui_mc_core::servers::move_to(s, &id, &pos, i + 2).map(|_| ())
                        }),
                    );
                }
                KeyCode::Char('p') => {
                    if let Some(sv) = server {
                        let a = sv.address.clone();
                        self.spawn(
                            tf("task.server_status", &[("name", &sv.name)]),
                            None,
                            false,
                            false,
                            move |_, _, c| async move {
                                let r =
                                    tui_mc_core::servers::status(&a, Duration::from_secs(5), &c)
                                        .await
                                        .map_err(|e| e.to_string());
                                Ok(Output::Status(a, r))
                            },
                        );
                    }
                }
                _ => {}
            }
            return;
        }
        let len = v.worlds.len();
        if Self::nav_key(&mut self.worlds_nav, len, &k) {
            return;
        }
        let world = v
            .worlds
            .get(self.worlds_nav.selected)
            .map(|w| w.folder.clone());
        match (k.code, world) {
            (KeyCode::Char('P'), Some(w)) => self.open_datapacks(id, w),
            (KeyCode::Char('t'), Some(w)) => self.input(
                t("worlds.transfer"),
                t("worlds.transfer_prompt"),
                "",
                InputFor::WorldTransfer(id, w),
            ),
            (KeyCode::Char('i'), _) => self.input(
                t("worlds.import"),
                t("worlds.import_prompt"),
                "",
                InputFor::WorldImport(id),
            ),
            (KeyCode::Char('b'), Some(w)) => self.spawn(
                tf("task.backup_world", &[("w", &w)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, c| async move {
                    let b = tui_mc_core::worlds::backup(&work::store(&paths)?, &id, &w, &c)?;
                    Ok(Output::Done(tf(
                        "worlds.backed_up",
                        &[("world", &w), ("path", &b.path.display())],
                    )))
                },
            ),
            (KeyCode::Char('r'), Some(w)) => match work::store(&self.paths)
                .and_then(|s| tui_mc_core::worlds::backups(&s, &id, Some(&w)))
            {
                Ok(b) if !b.is_empty() => {
                    let name = format!("{w} (restored)");
                    self.input(
                        t("worlds.restore"),
                        &tf("worlds.restore_prompt", &[("path", &b[0].path.display())]),
                        &name,
                        InputFor::WorldRestore(id, b[0].path.clone()),
                    );
                }
                Ok(_) => self.note(Level::Info, tf("worlds.no_backup", &[("world", &w)])),
                Err(e) => self.note(Level::Error, e.to_string()),
            },
            (KeyCode::Char('D'), Some(w)) => self.input(
                t("worlds.duplicate"),
                t("worlds.new_folder_name"),
                &format!("{w} copy"),
                InputFor::WorldDuplicate(id, w),
            ),
            (KeyCode::Char('R'), Some(w)) => self.input(
                t("worlds.rename"),
                t("worlds.new_folder_name"),
                &w.clone(),
                InputFor::WorldRename(id, w),
            ),
            (KeyCode::Char('e'), Some(w)) => self.input(
                t("worlds.export"),
                t("worlds.export_prompt"),
                &format!("{w}.zip"),
                InputFor::WorldExport(id, w),
            ),
            (KeyCode::Char('x') | KeyCode::Delete, Some(w)) => self.input(
                t("worlds.delete"),
                &tf("worlds.delete_prompt", &[("world", &w)]),
                "",
                InputFor::WorldDelete(id, w),
            ),
            (KeyCode::Char('o'), Some(w)) => {
                if let Ok(s) = work::store(&self.paths) {
                    let dir = s.root().join(&id).join("minecraft/saves").join(&w);
                    match std::process::Command::new("xdg-open")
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
            _ => {}
        }
    }
}
