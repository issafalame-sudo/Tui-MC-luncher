//! Modrinth modpack updates and rollback for a modpack instance (Overview
//! `u` and `b`). Everything goes through the core engine used by
//! `tui-mc modpack update/rollback`: the update is planned against the
//! installed pack (files added, updated, removed; overrides; the user's own
//! changes and mods, which are kept), shown in full, and applied only after
//! `y`. The core refuses a plan made from another pack version or files
//! changed since the preview (stale previews), and journals the change so an
//! interruption is rolled back.
use super::{App, Dialog, Level, ListNav, Output, Pending, i18n::t, i18n::tf, touch};
use tui_mc_core::{content::ChannelPolicy, mrpack, paths::AppPaths};

/// The pack facts shown on the Overview.
#[derive(Debug, Clone)]
pub struct PackInfo {
    pub name: String,
    pub version: String,
    /// Modrinth project (None: installed from a local file).
    pub project: Option<String>,
    pub minecraft: String,
    /// A previous version can be restored (its archive is in the cache).
    pub rollback: bool,
}

pub fn info(paths: &AppPaths, id: &str) -> Option<PackInfo> {
    let store = super::work::store(paths).ok()?;
    let r = mrpack::record(&store, id).ok()??;
    let rollback = r.previous_archive.as_ref().is_some_and(|a| {
        tui_mc_core::downloads::DownloadManager::new(paths.cache_dir.clone(), 1)
            .ok()
            .and_then(|d| d.object_path(&a.sha1).ok())
            .is_some_and(|p| p.is_file())
    });
    Some(PackInfo {
        name: r.name,
        version: r.modrinth_version.clone().unwrap_or(r.version_id),
        project: r.project_id,
        minecraft: r.minecraft,
        rollback,
    })
}

/// A planned change ready for confirmation.
pub struct PackPreview {
    pub instance: String,
    pub update: Box<mrpack::PackUpdate>,
    pub rollback: bool,
}

impl App {
    pub(super) fn pack_info(&self) -> Option<&PackInfo> {
        self.overview
            .as_ref()
            .filter(|o| self.current.as_deref() == Some(o.instance.as_str()))
            .and_then(|o| o.pack.as_ref())
    }
    /// `u`: list the pack's versions for the instance's Minecraft version.
    pub(super) fn pack_versions(&mut self) {
        let Some(id) = self.current.clone() else {
            return;
        };
        let Some(p) = self.pack_info().cloned() else {
            return self.note(Level::Info, t("pack.not_modpack"));
        };
        let Some(project) = p.project.clone() else {
            return self.note(Level::Info, t("pack.local_file"));
        };
        self.spawn(
            tf("task.modpack_versions", &[("id", &id)]),
            Some(id.clone()),
            false,
            false,
            move |_, d, c| async move {
                use tui_mc_core::modrinth::ContentProvider;
                let provider = super::work::provider(d);
                let mut versions = provider
                    .versions(&project, Some(&p.minecraft), &[], &c)
                    .await?;
                tui_mc_core::content::sort_newest_first(&mut versions);
                let names = versions
                    .into_iter()
                    .take(50)
                    .map(|v| {
                        let current = v.id == p.version || v.version_number == p.version;
                        (
                            v.id,
                            format!(
                                "{}{} ({}, {})",
                                v.version_number,
                                if current {
                                    format!(" · {}", t("pack.installed"))
                                } else {
                                    String::new()
                                },
                                v.version_type,
                                v.date_published.get(..10).unwrap_or("")
                            ),
                        )
                    })
                    .collect();
                Ok(Output::PackVersions(id, project, names))
            },
        );
    }
    /// Plan the update to `version` (or the rollback) in the background.
    pub(super) fn pack_preview(
        &mut self,
        id: String,
        project: Option<String>,
        version: Option<String>,
    ) {
        let rollback = project.is_none();
        self.spawn(
            if rollback {
                tf("task.preview_pack_rollback", &[("id", &id)])
            } else {
                tf("task.preview_pack_update", &[("id", &id)])
            },
            Some(id.clone()),
            true,
            false,
            move |paths, d, c| async move {
                let store = super::work::store(&paths)?;
                let archive = match &project {
                    None => mrpack::previous_archive(&store, &d, &id)?,
                    Some(p) => {
                        let provider = super::work::provider(d.clone());
                        let minecraft = mrpack::record(&store, &id)?
                            .map(|r| r.minecraft)
                            .unwrap_or_default();
                        crate::content::resolve_pack(
                            &provider,
                            p,
                            version.as_deref(),
                            ChannelPolicy::default(),
                            Some(&minecraft),
                            &c,
                        )
                        .await?
                        .0
                    }
                };
                let update = mrpack::plan_update(&store, &id, &archive, &[], &c)?;
                Ok(Output::PackPreview(Box::new(PackPreview {
                    instance: id,
                    update: Box::new(update),
                    rollback,
                })))
            },
        );
    }
    /// `b`: preview a rollback to the previous pack version.
    pub(super) fn pack_rollback(&mut self) {
        let Some(id) = self.current.clone() else {
            return;
        };
        match self.pack_info() {
            None => self.note(Level::Info, t("pack.not_modpack")),
            Some(p) if !p.rollback => self.note(Level::Info, t("pack.no_previous")),
            Some(_) => self.pack_preview(id, None, None),
        }
    }
    /// Show a planned change with every consequence; `y` applies it.
    pub(super) fn show_pack_preview(&mut self, p: PackPreview) {
        let up = &p.update;
        let mut body = crate::content::pack_update_lines(up);
        let nothing = up.from_version == up.to_version
            && !up.destructive
            && up.added.is_empty()
            && up.overrides_added.is_empty();
        if nothing {
            return self.show(Dialog::Message {
                title: t("pack.up_to_date_title").into(),
                body: vec![tf("pack.up_to_date", &[("version", &up.to_version)])],
            });
        }
        if up.minecraft_change.is_some() || up.loader_change.is_some() {
            // The loader is installed first by the CLI flow (with its own
            // rollback); not offered here rather than half-supported.
            body.push(String::new());
            body.push(tf("pack.use_cli", &[("id", &p.instance)]));
            return self.show(Dialog::Message {
                title: t("pack.preview_title").into(),
                body,
            });
        }
        body.push(String::new());
        if up.destructive {
            body.push(t("pack.destructive").into());
        }
        body.push(t("pack.kept").into());
        body.push(t("pack.recovery").into());
        let title = if p.rollback {
            t("pack.rollback_title")
        } else {
            t("pack.update_title")
        };
        let danger = up.destructive;
        self.show(Dialog::Confirm {
            title: title.into(),
            body,
            pending: Pending::ApplyPack(Box::new(p)),
            danger,
        });
    }
    pub(super) fn apply_pack(&mut self, p: PackPreview) {
        let id = p.instance.clone();
        let update = p.update;
        self.spawn(
            if p.rollback {
                tf("task.rollback_pack", &[("id", &id)])
            } else {
                tf("task.update_pack", &[("id", &id)])
            },
            Some(id.clone()),
            true,
            false,
            move |paths, d, c| async move {
                let store = super::work::store(&paths)?;
                let r = mrpack::apply_update(&store, &d, &id, &update, true, &c).await?;
                Ok(Output::Done(tf(
                    "pack.applied",
                    &[
                        ("id", &id),
                        ("version", &r.modrinth_version.unwrap_or(r.version_id)),
                    ],
                )))
            },
        );
        // Mods, resource packs and shader packs may all change.
        self.touches(touch::MODS | touch::PACKS | touch::SHADERS);
    }
    /// The version list dialog: Enter previews that version.
    pub(super) fn pack_versions_key(
        &mut self,
        instance: String,
        project: String,
        names: Vec<(String, String)>,
        mut nav: ListNav,
        code: ratatui::crossterm::event::KeyCode,
    ) {
        use ratatui::crossterm::event::KeyCode;
        match code {
            KeyCode::Enter => {
                if let Some((v, _)) = names.get(nav.selected) {
                    self.pack_preview(instance, Some(project), Some(v.clone()));
                }
            }
            KeyCode::Esc => {}
            KeyCode::Up | KeyCode::Char('k') => {
                nav.up(names.len());
                self.dialog = Some(Dialog::PackVersions {
                    instance,
                    project,
                    names,
                    nav,
                });
            }
            KeyCode::Down | KeyCode::Char('j') => {
                nav.down(names.len());
                self.dialog = Some(Dialog::PackVersions {
                    instance,
                    project,
                    names,
                    nav,
                });
            }
            _ => {
                self.dialog = Some(Dialog::PackVersions {
                    instance,
                    project,
                    names,
                    nav,
                })
            }
        }
    }
}
