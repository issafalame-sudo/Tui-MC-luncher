//! TUI: batch (split from mod.rs; behaviour unchanged).
#![allow(clippy::wildcard_imports)]
use super::*;

impl App {
    pub(super) fn confirm_plan(&mut self, plan: Plan) {
        if plan.items.is_empty() {
            let mut body = vec![i18n::t("batch.nothing_to_change").to_owned()];
            body.extend(
                plan.notes
                    .iter()
                    .map(|n| i18n::tf("review.note", &[("text", n)])),
            );
            body.extend(
                plan.up_to_date
                    .iter()
                    .map(|u| i18n::tf("batch.up_to_date", &[("name", u)])),
            );
            self.show(Dialog::Message {
                title: i18n::t("batch.plan_title").into(),
                body,
            });
            return;
        }
        let mut body = plan_lines(&plan);
        body.push(i18n::t("batch.verified").into());
        // Pre-releases the user did not choose need explicit approval: this
        // one confirmation approves exactly these (bound to this plan's
        // fingerprint), and `y` is required (Enter does not confirm).
        let pending: Vec<String> = plan
            .pending_exceptions()
            .iter()
            .map(|i| format!("  {} {} ({})", i.title, i.version_number, i.version_type))
            .collect();
        let approval = !pending.is_empty();
        if approval {
            body.push(String::new());
            body.push(i18n::tf(
                "batch.prereleases_need_approval",
                &[("n", &pending.len())],
            ));
            body.extend(pending);
            body.push(i18n::t("batch.approve_hint").into());
        }
        self.show(Dialog::Confirm {
            title: if approval {
                i18n::t("batch.approve_title").into()
            } else {
                i18n::t("batch.apply_title").into()
            },
            body,
            pending: Pending::ApplyPlan(Box::new(plan)),
            danger: approval,
        });
    }

    /// The failure report for a batch: the error, its category, the
    /// instance target and channel, the selection, and what to do next. The
    /// selection is never changed by a failure.
    pub(super) fn batch_failure(&self, instance: &str, e: &Error, planning: bool) -> Vec<String> {
        let ex = tui_mc_core::content::explain(e);
        let mut body = vec![
            i18n::tf("batch.problem", &[("summary", &ex.summary)]),
            i18n::tf("batch.error", &[("error", e)]),
            String::new(),
        ];
        if let Some(row) = self.instances.iter().find(|i| i.id == instance) {
            body.push(i18n::tf(
                "batch.instance_line",
                &[
                    ("id", &instance),
                    ("version", &row.minecraft),
                    (
                        "loader",
                        &row.loader.as_ref().map_or_else(
                            || i18n::t("batch.vanilla_no_loader").to_owned(),
                            |(k, v)| format!("{k} {v}"),
                        ),
                    ),
                    (
                        "policy",
                        &self
                            .batch_how
                            .get(instance)
                            .and_then(|h| h.policy)
                            .map_or(i18n::t("batch.policy_instance"), |p| p.label()),
                    ),
                ],
            ));
        }
        let items = self.selection.items(instance);
        body.push(i18n::tf("batch.selection_header", &[("n", &items.len())]));
        for i in items.iter().take(12) {
            body.push(format!(
                "  {} ({}) · {}{}",
                i.title,
                i.slug,
                match &i.version {
                    Some((_, number)) => i18n::tf("batch.exact_version", &[("version", number)]),
                    None => i18n::t("batch.newest_in_channel").into(),
                },
                if i.kind == ContentKind::Mod {
                    String::new()
                } else {
                    format!(" · {}", i.kind.label())
                }
            ));
        }
        if items.len() > 12 {
            body.push(i18n::tf("batch.and_more", &[("n", &(items.len() - 12))]));
        }
        body.push(String::new());
        body.push(i18n::t("batch.what_you_can_do").into());
        body.extend(ex.advice.iter().map(|a| format!("  - {a}")));
        use tui_mc_core::content::Problem as P;
        let keys: &[&str] = match ex.problem {
            P::ChannelExcluded => &[
                i18n::t("batch.key.channel"),
                i18n::t("batch.key.exact"),
                i18n::t("batch.key.remove"),
            ],
            P::Incompatible | P::NotFound | P::DuplicateSelection => {
                &[i18n::t("batch.key.remove_replan")]
            }
            P::DependencyConflict => &[i18n::t("batch.key.dependency_conflict")],
            P::Timeout
            | P::Connection
            | P::Network
            | P::RateLimited
            | P::ServiceError
            | P::Http
            | P::InvalidResponse
            | P::Integrity
            | P::StalePlan => &[i18n::t("batch.key.retry")],
            _ => &[],
        };
        body.extend(keys.iter().map(|k| format!("  - {k}")));
        body.push(String::new());
        body.push(if planning {
            i18n::t("batch.planning_failed").into()
        } else {
            i18n::t("batch.install_failed").into()
        });
        body.push(i18n::t("batch.report_available").into());
        body
    }
    /// Plan the selection of the selected instance (no downloads).
    pub(super) fn start_batch(&mut self) {
        let Some(inst) = self.selected_instance().map(|i| i.id.clone()) else {
            return self.note(Level::Warn, i18n::t("batch.open_instance_first"));
        };
        self.start_batch_for(inst);
    }
    /// Plan the selection of `inst` (the open workspace, or the instance a
    /// review belongs to when its review asks to plan again).
    pub(super) fn start_batch_for(&mut self, inst: String) {
        if self.selection.count(&inst) == 0 {
            return self.note(Level::Info, i18n::t("batch.nothing_selected"));
        }
        if let Some(b) = &self.batch_busy {
            return self.note(Level::Warn, i18n::tf("batch.busy", &[("id", b)]));
        }
        let groups: Vec<work::BatchGroup> = self
            .selection
            .kinds(&inst)
            .into_iter()
            .map(|k| (k, self.selection.requests(&inst, k)))
            .collect();
        let ids: Vec<String> = self
            .selection
            .items(&inst)
            .iter()
            .map(|i| i.project_id.clone())
            .collect();
        // The installation policy is the instance's (or the launcher
        // default), unless this batch's review changed it; the browse
        // channel filter never changes it.
        let how = self.batch_how.get(&inst).cloned().unwrap_or_default();
        self.batch_busy = Some(inst.clone());
        let n = ids.len();
        self.spawn(
            i18n::tf("task.plan_batch", &[("n", &n), ("inst", &inst)]),
            Some(inst.clone()),
            false,
            false,
            move |paths, d, c| async move {
                let mut out = work::plan_batch(&paths, d, &inst, &groups, how, &c).await?;
                out.ids = ids;
                Ok(Output::Batch(Box::new(out)))
            },
        );
        self.task_kind(super::TaskKind::PlanBatch);
        self.batch_task = self.last_spawned;
        if self.batch_task.is_none() {
            self.batch_busy = None;
        }
    }
    pub(super) fn refresh_installed(&mut self) {
        let Some(inst) = self.selected_instance().map(|i| i.id.clone()) else {
            self.installed = None;
            return;
        };
        let kind = match BROWSE_KINDS[self.browse.kind].0 {
            "shader" => ContentKind::Shader,
            "resourcepack" => ContentKind::ResourcePack,
            "mod" => ContentKind::Mod,
            _ => return,
        };
        self.installed_seq += 1;
        let seq = self.installed_seq;
        self.spawn(
            i18n::tf(
                "task.read_installed",
                &[("dir", &kind.dir()), ("inst", &inst)],
            ),
            Some(inst.clone()),
            false,
            true,
            move |paths, d, _| async move {
                let ids = work::installed_ids(&paths, d, &inst, kind)?;
                Ok(Output::Installed(seq, inst, kind, ids))
            },
        );
    }
    pub fn browse_content_kind(&self) -> Option<ContentKind> {
        match BROWSE_KINDS[self.browse.kind].0 {
            "mod" => Some(ContentKind::Mod),
            "shader" => Some(ContentKind::Shader),
            "resourcepack" => Some(ContentKind::ResourcePack),
            _ => None,
        }
    }
    pub fn is_installed(&self, project: &str) -> bool {
        match (
            &self.installed,
            self.selected_instance(),
            self.browse_content_kind(),
        ) {
            (Some((i, k, ids)), Some(sel), Some(kind)) => {
                *i == sel.id && *k == kind && ids.contains(project)
            }
            _ => false,
        }
    }
    /// Space on a result: select or deselect it (never downloads). In the
    /// details panel, the highlighted version becomes the exact version.
    /// While an instance's batch is planning or installing, its selection
    /// is frozen: the batch acts on exactly what was previewed.
    pub(super) fn selection_locked(&mut self, inst: &str) -> bool {
        if self.batch_busy.as_deref() == Some(inst) {
            self.note(Level::Warn, i18n::tf("batch.locked", &[("id", &inst)]));
            return true;
        }
        false
    }
    pub(super) fn browse_toggle(&mut self) {
        if let Some(i) = self.selected_instance().map(|i| i.id.clone())
            && self.selection_locked(&i)
        {
            return;
        }
        let Some(hit) = self.browse.hits.get(self.browse.nav.selected).cloned() else {
            return;
        };
        let Some(kind) = self.browse_content_kind() else {
            return self.note(Level::Info, i18n::t("batch.modpacks_one_at_a_time"));
        };
        let Some(inst) = self.selected_instance().map(|i| i.id.clone()) else {
            return self.note(Level::Warn, i18n::t("batch.open_instance_first"));
        };
        let version = self
            .browse
            .detail
            .as_ref()
            .filter(|d| d.0.id == hit.project_id && self.focus == Focus::Detail)
            .and_then(|d| d.1.get(self.browse.version_nav.selected))
            .map(|v| (v.id.clone(), v.version_number.clone()));
        if let Some(v) = version {
            let item = selection::QueueItem {
                project_id: hit.project_id.clone(),
                slug: hit.slug.clone(),
                title: hit.title.clone(),
                kind,
                version: Some(v.clone()),
                added: 0,
                stale: None,
            };
            match self.selection.add(&inst, item) {
                Ok(_) => {
                    self.selection
                        .set_version(&inst, &hit.project_id, Some(v.clone()));
                    self.note(
                        Level::Info,
                        i18n::tf(
                            "batch.selected_exact",
                            &[
                                ("name", &hit.title),
                                ("version", &v.1),
                                ("n", &self.selection.count(&inst)),
                            ],
                        ),
                    );
                }
                Err(e) => self.note(Level::Warn, e),
            }
            return;
        }
        let item = selection::QueueItem {
            project_id: hit.project_id.clone(),
            slug: hit.slug,
            title: hit.title.clone(),
            kind,
            version: None,
            added: 0,
            stale: None,
        };
        match self.selection.toggle(&inst, item) {
            Ok(added) => {
                let n = self.selection.count(&inst);
                let extra = if added && self.is_installed(&hit.project_id) {
                    i18n::t("batch.will_be_skipped")
                } else {
                    ""
                };
                self.note(
                    Level::Info,
                    i18n::tf(
                        if added {
                            "batch.selected"
                        } else {
                            "batch.deselected"
                        },
                        &[
                            ("name", &hit.title),
                            ("extra", &extra),
                            ("n", &n),
                            ("id", &inst),
                        ],
                    ),
                );
            }
            Err(e) => self.note(Level::Warn, e),
        }
    }
    /// Explicit action: select every visible result that is compatible with
    /// the instance (only when the instance filter is on) and not installed.
    pub(super) fn browse_select_all(&mut self) {
        if let Some(i) = self.selected_instance().map(|i| i.id.clone())
            && self.selection_locked(&i)
        {
            return;
        }
        let Some(kind) = self.browse_content_kind() else {
            return self.note(Level::Info, i18n::t("batch.modpacks_not_batch"));
        };
        let Some(inst) = self.selected_instance().map(|i| i.id.clone()) else {
            return self.note(Level::Warn, i18n::t("batch.open_instance_first"));
        };
        if !self.browse.use_instance {
            return self.note(Level::Warn, i18n::t("batch.filter_first"));
        }
        let (mut added, mut skipped) = (0, 0);
        for h in self.browse.hits.clone() {
            if self.is_installed(&h.project_id) {
                skipped += 1;
                continue;
            }
            match self.selection.add(
                &inst,
                selection::QueueItem {
                    project_id: h.project_id,
                    slug: h.slug,
                    title: h.title,
                    kind,
                    version: None,
                    added: 0,
                    stale: None,
                },
            ) {
                Ok(true) => added += 1,
                Ok(false) => {}
                Err(e) => {
                    self.note(Level::Warn, e);
                    break;
                }
            }
        }
        self.note(
            Level::Info,
            i18n::tf(
                "batch.selected_all",
                &[
                    ("added", &added),
                    ("skipped", &skipped),
                    ("n", &self.selection.count(&inst)),
                ],
            ),
        );
    }
    pub(super) fn queue_key(&mut self, k: KeyEvent) {
        let Some(inst) = self.selected_instance().map(|i| i.id.clone()) else {
            return;
        };
        let len = self.selection.count(&inst);
        if Self::nav_key(&mut self.queue_nav, len, &k) {
            return;
        }
        let current = self
            .selection
            .items(&inst)
            .get(self.queue_nav.selected)
            .cloned();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let edits = matches!(
            k.code,
            KeyCode::Char('x') | KeyCode::Delete | KeyCode::Char('C')
        ) || (k.code == KeyCode::Enter && !ctrl);
        if edits && self.selection_locked(&inst) {
            return;
        }
        match k.code {
            KeyCode::Enter if ctrl => self.start_batch(),
            KeyCode::Char('i') => self.start_batch(),
            KeyCode::Char('x') | KeyCode::Delete => {
                if let Some(c) = current {
                    self.selection.remove(&inst, &c.project_id);
                    self.queue_nav.clamp(self.selection.count(&inst));
                    self.note(
                        Level::Info,
                        i18n::tf("batch.removed", &[("name", &c.title)]),
                    );
                }
            }
            KeyCode::Char('C') if len > 0 => {
                self.dialog = Some(Dialog::Confirm {
                    title: i18n::t("batch.clear_title").into(),
                    body: vec![i18n::tf("batch.clear_body", &[("n", &len), ("id", &inst)])],
                    pending: Pending::ClearQueue(inst),
                    danger: false,
                });
            }
            KeyCode::Enter => {
                if let Some(c) = current {
                    let (i, p) = (inst.clone(), c.project_id.clone());
                    let target = self.browse_target_for(c.kind);
                    self.spawn(
                        i18n::tf("task.versions_of", &[("title", &c.title)]),
                        Some(inst),
                        false,
                        true,
                        move |_, d, cancel| async move {
                            let (_, versions) = work::project(d, &p, target, &cancel).await?;
                            Ok(Output::Versions(i, p, versions))
                        },
                    );
                }
            }
            _ => {}
        }
    }
}
