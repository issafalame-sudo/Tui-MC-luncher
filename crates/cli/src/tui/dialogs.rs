//! TUI: dialogs (split from mod.rs; behaviour unchanged).
#![allow(clippy::wildcard_imports)]
use super::*;

impl App {
    pub(super) fn dialog_key(&mut self, k: KeyEvent) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let scroll = match k.code {
            KeyCode::Down | KeyCode::Char('j') => Some(1i32),
            KeyCode::Up | KeyCode::Char('k') => Some(-1),
            KeyCode::PageDown => Some(10),
            KeyCode::PageUp => Some(-10),
            _ => None,
        };
        if let (
            Some(d),
            Dialog::Message { .. } | Dialog::Confirm { .. } | Dialog::BugReport { .. },
        ) = (scroll, &dialog)
        {
            self.dialog_scroll = (i32::from(self.dialog_scroll) + d).clamp(0, 2000) as u16;
            self.dialog = Some(dialog);
            return;
        }
        self.dialog_scroll = 0;
        match dialog {
            Dialog::Review(r) => self.review_key(r, k),
            Dialog::Message { .. } => {}
            Dialog::BugReport { body } => {
                if k.code != KeyCode::Esc && !self.bug_report_key(k.code) {
                    self.dialog = Some(Dialog::BugReport { body });
                }
            }
            Dialog::Leave { body, then } => match k.code {
                KeyCode::Char('a') | KeyCode::Char('A') => self.continue_leave(*then, true),
                KeyCode::Char('d') | KeyCode::Char('D') => self.continue_leave(*then, false),
                KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('n') => {} // stay; edits kept
                _ => self.dialog = Some(Dialog::Leave { body, then }),
            },
            Dialog::Confirm {
                title,
                body,
                pending,
                danger,
            } => match k.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.run_pending(pending),
                KeyCode::Enter if !danger => self.run_pending(pending),
                KeyCode::Char('n') | KeyCode::Esc => {}
                _ => {
                    self.dialog = Some(Dialog::Confirm {
                        title,
                        body,
                        pending,
                        danger,
                    })
                }
            },
            Dialog::PackVersions {
                instance,
                project,
                names,
                nav,
            } => self.pack_versions_key(instance, project, names, nav, k.code),
            Dialog::Versions {
                instance,
                project,
                names,
                mut nav,
            } => match k.code {
                KeyCode::Enter => {
                    if self.batch_busy.as_deref() == Some(instance.as_str()) {
                        self.note(Level::Warn, i18n::t("dialog.selection_locked_version"));
                    } else if let Some((id, label)) = names.get(nav.selected).cloned() {
                        let v = (!id.is_empty())
                            .then(|| (id, label.split(' ').next().unwrap_or("").to_owned()));
                        self.selection.set_version(&instance, &project, v);
                        self.note(Level::Info, i18n::t("dialog.version_saved"));
                    }
                }
                KeyCode::Esc => {}
                _ => {
                    Self::nav_key(&mut nav, names.len(), &k);
                    self.dialog = Some(Dialog::Versions {
                        instance,
                        project,
                        names,
                        nav,
                    });
                }
            },
            Dialog::Profiles { names, mut nav } => match k.code {
                KeyCode::Enter => {
                    if let Some((id, _)) = names.get(nav.selected).cloned()
                        && let Some(e) = self.editor.as_mut()
                    {
                        match e.apply_profile(&id) {
                            Ok(n) => self.note(
                                Level::Info,
                                i18n::tf("dialog.profile_staged", &[("id", &id), ("n", &n)]),
                            ),
                            Err(err) => self.note(Level::Error, err),
                        }
                    }
                }
                KeyCode::Esc => {}
                _ => {
                    Self::nav_key(&mut nav, names.len(), &k);
                    self.dialog = Some(Dialog::Profiles { names, nav });
                }
            },
            Dialog::Input {
                title,
                prompt,
                mut input,
                purpose,
            } => match k.code {
                KeyCode::Esc => {}
                // Never submit text that was cut silently (dev.13 review F6).
                KeyCode::Enter if input.truncated() => {
                    self.note(Level::Warn, i18n::t("dialog.input_truncated"));
                    self.dialog = Some(Dialog::Input {
                        title,
                        prompt,
                        input,
                        purpose,
                    });
                }
                KeyCode::Enter => self.submit_input(purpose, input.text().trim().to_owned()),
                code => {
                    match code {
                        KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                            input.insert(c)
                        }
                        KeyCode::Backspace => input.backspace(),
                        KeyCode::Delete => input.delete(),
                        KeyCode::Left => input.left(),
                        KeyCode::Right => input.right(),
                        KeyCode::Home => input.home(),
                        KeyCode::End => input.end(),
                        _ => {}
                    }
                    self.dialog = Some(Dialog::Input {
                        title,
                        prompt,
                        input,
                        purpose,
                    });
                }
            },
        }
    }
    pub(super) fn submit_input(&mut self, purpose: InputFor, text: String) {
        match purpose {
            InputFor::DatapackImport(id, world) => self.import_datapack(id, world, text),
            InputFor::Rename(id) => self.spawn(
                i18n::tf("task.rename", &[("id", &id)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, _| async move {
                    let i = work::store(&paths)?.rename(&id, &text)?;
                    Ok(Output::Done(i18n::tf(
                        "dialog.done.renamed",
                        &[("id", &i.id), ("name", &i.name)],
                    )))
                },
            ),
            InputFor::Duplicate(id) => self.spawn(
                i18n::tf("task.duplicate", &[("id", &id)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, c| async move {
                    let i = work::store(&paths)?.duplicate(&id, &text, None, &c)?;
                    Ok(Output::Done(i18n::tf(
                        "dialog.done.duplicated",
                        &[("id", &id), ("new", &i.id)],
                    )))
                },
            ),
            InputFor::WorldDuplicate(id, w) => self.spawn(
                i18n::tf("task.duplicate_world", &[("w", &w)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, c| async move {
                    let r =
                        tui_mc_core::worlds::duplicate(&work::store(&paths)?, &id, &w, &text, &c)?;
                    Ok(Output::Done(i18n::tf(
                        "dialog.done.world_copied",
                        &[("world", &w), ("folder", &r.folder)],
                    )))
                },
            ),
            InputFor::WorldRename(id, w) => self.spawn(
                i18n::tf("task.rename_world", &[("w", &w)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, _| async move {
                    let r = tui_mc_core::worlds::rename(
                        &work::store(&paths)?,
                        &id,
                        &w,
                        Some(&text),
                        None,
                    )?;
                    Ok(Output::Done(i18n::tf(
                        "dialog.done.world_renamed",
                        &[("world", &w), ("folder", &r.folder)],
                    )))
                },
            ),
            InputFor::WorldRestore(id, b) => self.spawn(
                i18n::t("task.restore_world_backup").to_owned(),
                Some(id.clone()),
                false,
                false,
                move |paths, _, c| async move {
                    let r =
                        tui_mc_core::worlds::restore(&work::store(&paths)?, &id, &b, &text, &c)?;
                    Ok(Output::Done(i18n::tf(
                        "dialog.done.world_restored",
                        &[("folder", &r.folder)],
                    )))
                },
            ),
            InputFor::WorldExport(id, w) => self.spawn(
                i18n::tf("task.export_world", &[("w", &w)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, c| async move {
                    let n = tui_mc_core::worlds::export(
                        &work::store(&paths)?,
                        &id,
                        &w,
                        std::path::Path::new(&text),
                        &c,
                    )?;
                    Ok(Output::Done(i18n::tf(
                        "dialog.done.world_exported",
                        &[("world", &w), ("path", &text), ("n", &n)],
                    )))
                },
            ),
            InputFor::WorldImport(id) => {
                let path = std::path::PathBuf::from(&text);
                let folder = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.spawn(
                    i18n::t("task.import_world").to_owned(),
                    Some(id.clone()),
                    false,
                    false,
                    move |paths, _, c| async move {
                        let r = tui_mc_core::worlds::import(
                            &work::store(&paths)?,
                            &id,
                            &path,
                            &folder,
                            &c,
                        )?;
                        Ok(Output::Done(i18n::tf(
                            "dialog.done.world_imported",
                            &[("folder", &r.folder)],
                        )))
                    },
                );
            }
            InputFor::WorldDelete(id, w) => {
                if text == w {
                    self.spawn(
                        i18n::tf("task.delete_world", &[("w", &w)]),
                        Some(id.clone()),
                        false,
                        false,
                        move |paths, _, c| async move {
                            let b = tui_mc_core::worlds::delete(
                                &work::store(&paths)?,
                                &id,
                                &w,
                                true,
                                &c,
                            )?;
                            Ok(Output::Done(i18n::tf(
                                "dialog.done.world_deleted",
                                &[("world", &w), ("path", &b.path.display())],
                            )))
                        },
                    );
                } else {
                    self.note(Level::Info, i18n::t("dialog.delete_cancelled_name"));
                }
            }
            InputFor::ServerAdd(id) => match text.rsplit_once(" @ ") {
                Some((name, addr)) => {
                    let (name, addr) = (name.trim().to_owned(), addr.trim().to_owned());
                    self.spawn(
                        i18n::tf("task.add_server", &[("id", &id)]),
                        None,
                        false,
                        false,
                        move |paths, _, _| async move {
                            tui_mc_core::servers::add(&work::store(&paths)?, &id, &name, &addr)?;
                            Ok(Output::Done(i18n::tf(
                                "dialog.done.server_added",
                                &[("name", &name), ("address", &addr)],
                            )))
                        },
                    );
                }
                None => self.note(Level::Warn, i18n::t("dialog.server_form")),
            },
            InputFor::WorldTransfer(src, w) => {
                // "dest", "dest as Name" or "move dest [as Name]".
                let t = text.trim();
                let (mode, rest) = match t.strip_prefix("move ") {
                    Some(r) => (tui_mc_core::worlds::transfer::Mode::Move, r.trim()),
                    None => (tui_mc_core::worlds::transfer::Mode::Copy, t),
                };
                let (dest, folder) = match rest.split_once(" as ") {
                    Some((d, f)) => (d.trim().to_owned(), f.trim().to_owned()),
                    None => (rest.to_owned(), w.clone()),
                };
                if dest.is_empty() {
                    self.note(Level::Info, i18n::t("dialog.transfer_cancelled"));
                } else {
                    self.spawn(
                        i18n::tf("task.preview_transfer", &[("w", &w)]),
                        Some(src.clone()),
                        false,
                        false,
                        move |paths, _, c| async move {
                            let p = tui_mc_core::worlds::transfer::preview(
                                &work::store(&paths)?,
                                &src,
                                &w,
                                &dest,
                                &folder,
                                mode,
                                &c,
                            )?;
                            Ok(Output::TransferPreview(Box::new(p)))
                        },
                    );
                }
            }
            InputFor::LaunchField(f) => self.submit_launch_field(f, &text),
            InputFor::BugReportExport => self.export_bug_report(&text),
            InputFor::Group(id) => {
                let group = super::organize::clean_group(&text);
                self.organize(|o| {
                    if group.is_empty() {
                        o.groups.remove(&id);
                    } else {
                        o.groups.insert(id.clone(), group.clone());
                    }
                });
                if let Some(p) = self
                    .home_rows()
                    .iter()
                    .position(|&i| self.instances[i].id == id)
                {
                    self.home_nav.selected = p;
                }
            }
            InputFor::InstallRuntime => {
                let version = text.trim().to_owned();
                if version.is_empty() {
                    return;
                }
                self.spawn(
                    i18n::tf("task.install_java", &[("version", &version)]),
                    None,
                    true,
                    false,
                    move |paths, d, c| async move {
                        let rt = work::install_runtime(&paths, d, &version, &c).await?;
                        Ok(Output::Done(i18n::tf(
                            "dialog.done.java_installed",
                            &[("version", &rt.version), ("path", &rt.executable.display())],
                        )))
                    },
                );
            }
            InputFor::BackupValue(id, x) => self.submit_backup_value(id, x, &text),
            InputFor::ExportInstance(id) => {
                let dest = std::path::PathBuf::from(&text);
                if text.is_empty() || !dest.is_absolute() {
                    return self.note(Level::Error, i18n::t("dialog.absolute_destination"));
                }
                self.spawn(
                    i18n::tf("task.export", &[("id", &id)]),
                    Some(id.clone()),
                    false,
                    false,
                    move |paths, _, c| async move {
                        let store = work::store(&paths)?;
                        let r =
                            tui_mc_core::prism_export::export(&store, &id, &dest, true, false, &c)?;
                        Ok(Output::Done(i18n::tf(
                            "dialog.done.instance_exported",
                            &[
                                ("id", &id),
                                ("path", &r.destination.display()),
                                ("n", &r.files),
                            ],
                        )))
                    },
                );
            }
            InputFor::DeleteConfirm(id) => {
                if text == id {
                    self.run_pending(Pending::Delete(id));
                } else {
                    self.note(Level::Info, i18n::t("dialog.delete_cancelled_id"));
                }
            }
            InputFor::ImportFile => {
                if let Some(v) = &self.content {
                    let (id, kind, key) = (v.instance.clone(), v.kind, String::new());
                    let path = std::path::PathBuf::from(text);
                    self.spawn(
                        i18n::tf("task.import_into", &[("id", &id)]),
                        Some(id.clone()),
                        false,
                        false,
                        move |paths, d, c| async move {
                            work::mod_action(
                                &paths,
                                d,
                                &id,
                                kind,
                                &key,
                                work::ModAction::Import(path),
                                &c,
                            )
                            .await
                            .map(Output::Done)
                        },
                    );
                    self.touches(super::touch::of(kind));
                }
            }
            InputFor::ShaderExport => {
                if let Some(e) = &self.editor {
                    match work::export_shader(e, std::path::Path::new(&text)) {
                        Ok(()) => self.note(
                            Level::Ok,
                            i18n::tf("dialog.exported_to", &[("path", &text)]),
                        ),
                        Err(err) => self.note(Level::Error, err.to_string()),
                    }
                }
            }
            InputFor::ShaderImport => {
                if let Some(e) = &self.editor {
                    match work::import_shader(e, std::path::Path::new(&text)) {
                        Ok((set, unknown)) => {
                            self.apply_output(Output::ShaderImport(set, unknown), false, "")
                        }
                        Err(err) => self.note(Level::Error, err.to_string()),
                    }
                }
            }
            InputFor::PrismImport(src, exclude) => {
                let tx = self.tx.clone();
                self.spawn(
                    i18n::tf("task.import_prism", &[("name", &src.name), ("text", &text)]),
                    Some(text.clone()),
                    true,
                    false,
                    move |paths, d, c| async move {
                        let warn = move |w: String| {
                            let _ = tx.try_send(Msg::Note(Level::Warn, w));
                        };
                        let msg =
                            work::import_prism(&paths, d, &src, &text, exclude, &warn, &c).await?;
                        Ok(Output::Created(text, msg))
                    },
                );
            }
            InputFor::ModpackId(project, version) => {
                if let Err(e) = tui_mc_core::instances::validate_id(&text) {
                    return self.note(Level::Error, e.to_string());
                }
                if self.instances.iter().any(|i| i.id == text) {
                    return self.note(
                        Level::Error,
                        i18n::tf("create.error.duplicate", &[("id", &text)]),
                    );
                }
                let local = project.ends_with(".mrpack");
                self.dialog = Some(Dialog::Confirm {
                    title: i18n::t("dialog.install_modpack.title").into(),
                    body: vec![
                        if local {
                            i18n::tf(
                                "dialog.install_modpack.local",
                                &[("id", &text), ("pack", &project)],
                            )
                        } else {
                            i18n::tf(
                                "dialog.install_modpack.remote",
                                &[
                                    ("id", &text),
                                    (
                                        "version",
                                        &version
                                            .as_deref()
                                            .unwrap_or(i18n::t("dialog.newest_release")),
                                    ),
                                ],
                            )
                        },
                        i18n::t("dialog.install_modpack.verified").into(),
                    ],
                    pending: Pending::InstallModpack {
                        project,
                        version,
                        id: text,
                    },
                    danger: false,
                });
            }
        }
    }
    pub(super) fn run_pending(&mut self, p: Pending) {
        match p {
            Pending::Quit => self.quit = true,
            Pending::Delete(id) => {
                // The selection is cleared only once the delete succeeded
                // (Output::Deleted), so a refused delete keeps it.
                self.spawn(
                    i18n::tf("task.delete", &[("id", &id)]),
                    Some(id.clone()),
                    false,
                    false,
                    move |paths, _, _| async move {
                        work::store(&paths)?.delete(&id, true)?;
                        Ok(Output::Deleted(id))
                    },
                )
            }
            Pending::Stop(id) => self.spawn(
                i18n::tf("task.stop", &[("id", &id)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, _| async move {
                    let root = work::store(&paths)?.root().join(&id);
                    tui_mc_core::process::stop(&root, false, true).await?;
                    Ok(Output::Done(i18n::tf(
                        "dialog.done.stop_requested",
                        &[("id", &id)],
                    )))
                },
            ),
            Pending::ApplyPlan(mut plan) => {
                // The confirmation listed every pending pre-release.
                plan.approve_all();
                self.start_resumable(Resume::Plan(plan), false)
            }
            Pending::ApplyPackOrder {
                instance,
                active,
                expected,
                force,
            } => {
                self.pack_order = None;
                self.spawn(
                    i18n::tf("task.apply_pack_order", &[("instance", &instance)]),
                    Some(instance.clone()),
                    false,
                    false,
                    move |paths, _, c| async move {
                        let order = tui_mc_core::resourcepacks::set_order(
                            &work::store(&paths)?,
                            &instance,
                            &active,
                            &expected,
                            force,
                            &c,
                        )?;
                        Ok(Output::Done(i18n::tf(
                            "dialog.done.pack_order",
                            &[(
                                "n",
                                &order.iter().filter(|p| p.starts_with("file/")).count(),
                            )],
                        )))
                    },
                );
                self.task_kind(super::TaskKind::Apply);
                self.touches(super::touch::PACKS);
            }
            Pending::TransferWorld {
                source,
                world,
                destination,
                folder,
                mode,
            } => {
                self.spawn(
                    i18n::tf(
                        "task.transfer",
                        &[("world", &world), ("destination", &destination)],
                    ),
                    Some(source.clone()),
                    false,
                    false,
                    move |paths, _, c| async move {
                        let o = tui_mc_core::worlds::transfer::transfer(
                            &work::store(&paths)?,
                            tui_mc_core::worlds::transfer::Request {
                                source: &source,
                                world: &world,
                                destination: &destination,
                                folder: &folder,
                                mode,
                            },
                            true,
                            &c,
                        )?;
                        Ok(Output::Done(format!(
                            "{}{}",
                            i18n::tf(
                                "dialog.done.transferred",
                                &[
                                    ("world", &world),
                                    ("destination", &destination),
                                    ("folder", &o.destination.folder)
                                ]
                            ),
                            o.source_backup
                                .as_ref()
                                .map(|b| i18n::tf(
                                    "dialog.done.transfer_moved",
                                    &[("path", &b.path.display())]
                                ))
                                .unwrap_or_default()
                        )))
                    },
                );
            }
            Pending::RemoveDatapack(id, world, name) => self.remove_datapack(id, world, name),
            Pending::InstallDatapack(id, world, project, title) => {
                self.install_datapack(id, world, project, title)
            }
            Pending::ClearHistory => match self.history.clear() {
                Ok(()) => self.note(Level::Ok, i18n::t("dialog.history_cleared")),
                Err(e) => self.note(
                    Level::Error,
                    i18n::tf("dialog.history_not_cleared", &[("error", &e)]),
                ),
            },
            Pending::ClearAllQueues => {
                self.selection.clear_all();
                self.queue_nav = ListNav::default();
                self.note(Level::Info, i18n::t("dialog.selections_cleared"));
            }
            Pending::ClearQueue(inst) => {
                self.selection.clear(&inst);
                self.queue_nav = ListNav::default();
                self.note(
                    Level::Info,
                    i18n::tf("dialog.selection_cleared", &[("id", &inst)]),
                );
            }
            Pending::RemoveContent {
                instance,
                kind,
                key,
                prune,
            } => {
                // The instance captured when the dialog opened, never the
                // view shown now (it may have switched meanwhile).
                if !instance.is_empty() {
                    let id = instance;
                    self.spawn(
                        i18n::tf("task.remove", &[("key", &key)]),
                        Some(id.clone()),
                        false,
                        false,
                        move |paths, d, c| async move {
                            work::mod_action(
                                &paths,
                                d,
                                &id,
                                kind,
                                &key,
                                work::ModAction::Remove { prune },
                                &c,
                            )
                            .await
                            .map(Output::Done)
                        },
                    );
                    self.touches(super::touch::of(kind));
                }
            }
            Pending::Identify => {
                if let Some(v) = &self.content {
                    let (id, kind) = (v.instance.clone(), v.kind);
                    self.spawn(
                        i18n::tf("task.identify_files", &[("id", &id)]),
                        Some(id.clone()),
                        false,
                        false,
                        move |paths, d, c| async move {
                            work::mod_action(
                                &paths,
                                d,
                                &id,
                                kind,
                                "",
                                work::ModAction::Identify,
                                &c,
                            )
                            .await
                            .map(Output::Done)
                        },
                    );
                    self.touches(super::touch::of(kind));
                }
            }
            Pending::ApplyShader => {
                if let Some(e) = &self.editor {
                    let result = work::apply_shader(&self.paths, e);
                    match result {
                        Ok(n) => self.apply_output(Output::ShaderApplied(n), false, ""),
                        Err(err) => self.note(Level::Error, err.to_string()),
                    }
                }
            }
            Pending::DiscardShader => {
                if let Some(e) = self.editor.as_mut() {
                    e.discard();
                }
            }
            Pending::ResetAllShader => {
                if let Some(e) = self.editor.as_mut() {
                    e.reset_all();
                    let n = e.staged_count();
                    self.note(
                        Level::Info,
                        i18n::tn("dialog.defaults_staged", n as u64, &[]),
                    );
                }
            }
            Pending::LeaveEditor => {
                self.editor = None;
            }
            Pending::InstallModpack {
                project,
                version,
                id,
            } => {
                let tx = self.tx.clone();
                if self.route == super::nav::Route::Create {
                    self.create.submitted = Some(id.clone());
                }
                self.spawn(
                    i18n::tf("task.install_modpack", &[("id", &id)]),
                    Some(id.clone()),
                    true,
                    false,
                    move |paths, d, c| async move {
                        let warn = move |w: String| {
                            let _ = tx.try_send(Msg::Note(Level::Warn, w));
                        };
                        let i = id.clone();
                        crate::content::install_pack_task(
                            &paths,
                            d,
                            &project,
                            version.as_deref(),
                            &id,
                            &warn,
                            &c,
                        )
                        .await
                        .map(|m| Output::Created(i, m))
                    },
                );
            }
            Pending::CreateInstance(req) => self.run_create(*req),
            Pending::OpenUrl(url) => {
                // Only a URL that passed `about::sanitize_url`; no shell.
                match about::sanitize_url(&url) {
                    Some(u) => match std::process::Command::new(opener())
                        .arg(&u)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        Ok(_) => self.note(Level::Info, i18n::tf("dialog.opened", &[("url", &u)])),
                        Err(e) => self.note(
                            Level::Error,
                            i18n::tf("dialog.open_failed", &[("url", &u), ("error", &e)]),
                        ),
                    },
                    None => self.note(Level::Error, i18n::t("dialog.unsafe_url")),
                }
            }
            Pending::CloseSettings => self.close_settings(),
            Pending::CleanCache(kinds) => self.run_clean(kinds),
            Pending::ApplyPack(p) => self.apply_pack(*p),
            Pending::BugReportNames => {
                let include = self
                    .bug_report
                    .as_ref()
                    .map(|p| p.include)
                    .unwrap_or_default();
                self.open_bug_report(super::bugreport::Include {
                    instance_names: true,
                    ..include
                });
            }
            x @ (Pending::LeaveToHome | Pending::LeaveToSettings(_) | Pending::LeaveToEntry(_)) => {
                self.continue_leave(x, false)
            }
            Pending::RestoreDefaults(id) => self.spawn(
                i18n::tf("task.restore_defaults", &[("id", &id)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, _| async move {
                    workspace::restore_defaults(&paths, &id).map(Output::Done)
                },
            ),
            Pending::DiscardPackOrder => {
                self.pack_order = None;
                self.note(Level::Info, i18n::t("dialog.pack_order_discarded"));
            }
        }
    }
}
