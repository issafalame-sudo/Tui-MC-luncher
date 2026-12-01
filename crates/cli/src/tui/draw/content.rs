//! TUI rendering: Mods & content, Browse Modrinth and the Selection screen.
#![allow(clippy::wildcard_imports)]
use super::*;
use crate::tui::i18n::{tf, tn};

/// Localized label of a Browse kind (`BROWSE_KINDS` id).
fn kind_label(id: &str) -> &'static str {
    match id {
        "mod" => t("nav.mods"),
        "modpack" => t("content.kind.modpacks"),
        "shader" => t("nav.shaders"),
        _ => t("nav.resource_packs"),
    }
}

pub(super) fn draw_content(f: &mut Frame, app: &mut App, area: Rect) {
    let (main, detail) = split_detail(area);
    let Some(view) = app.content.clone() else {
        let msg = if app.selected_instance().is_none() {
            t("content.open_instance_first")
        } else {
            t("content.scanning")
        };
        para(
            app,
            f,
            area,
            t("overview.content"),
            vec![Line::styled(msg, app.theme.dim())],
            true,
        );
        return;
    };
    let updates = view.updates.as_ref();
    let flag_w = Span::raw(t("content.flag_on"))
        .width()
        .max(Span::raw(t("content.flag_off")).width());
    let items: Vec<Item> = view
        .rows
        .iter()
        .map(|r| {
            let state = match r.state {
                Some(AuditState::Ok) | None => None,
                Some(AuditState::Missing) => Some((t("content.state.missing"), app.theme.error())),
                Some(AuditState::Modified) => {
                    Some((t("content.state.modified"), app.theme.error()))
                }
                Some(_) => Some((t("content.state.inconsistent"), app.theme.warn())),
            };
            let update = updates
                .and_then(|u| {
                    u.items
                        .iter()
                        .find(|i| i.slug == r.key || i.project_id == r.key || i.title == r.title)
                })
                .map(|i| format!(" → {}", i.version_number));
            let mut spans = vec![
                Span::styled(
                    fit(&r.title, 26),
                    if r.enabled {
                        app.theme.text()
                    } else {
                        app.theme.dim()
                    },
                ),
                Span::styled(format!(" {}", fit(&r.version, 20)), app.theme.dim()),
                Span::raw(format!(
                    " {}",
                    fit(
                        if r.enabled {
                            t("content.flag_on")
                        } else {
                            t("content.flag_off")
                        },
                        flag_w
                    )
                )),
                Span::styled(
                    if r.managed {
                        String::new()
                    } else {
                        format!(" [{}]", t("content.tag.unmanaged"))
                    },
                    app.theme.warn(),
                ),
                Span::raw(if r.pinned {
                    format!(" [{}]", t("content.tag.pinned"))
                } else {
                    String::new()
                }),
                Span::styled(
                    if r.dependency {
                        format!(" [{}]", t("content.tag.dep"))
                    } else {
                        String::new()
                    },
                    app.theme.dim(),
                ),
            ];
            if let Some((s, st)) = state {
                spans.push(Span::styled(format!(" [{s}]"), st));
            }
            if let Some(u) = update {
                spans.push(Span::styled(u, app.theme.accent()));
            }
            let mut sub = vec![Span::raw(fit(&r.filename, 40))];
            if !r.required_by.is_empty() {
                sub.push(Span::raw(format!(
                    " · {}",
                    tf(
                        "content.needed_by",
                        &[("list", &fit(&r.required_by.join(", "), 30))]
                    )
                )));
            } else if !r.requires.is_empty() {
                sub.push(Span::raw(format!(
                    " · {}",
                    tf(
                        "content.needs",
                        &[("list", &fit(&r.requires.join(", "), 30))]
                    )
                )));
            }
            Item::new(Line::from(spans), Line::from(sub))
        })
        .collect();
    let title = format!(
        "{}{}",
        tf(
            "content.title",
            &[
                ("kind", &view.kind.dir()),
                ("instance", &view.instance),
                ("policy", &view.channel.label()),
            ]
        ),
        if view.channel_set {
            String::new()
        } else {
            format!(" ({})", t("content.policy_inherited"))
        }
    );
    let focused = app.focus == Focus::Main;
    list(
        f,
        app,
        main,
        &title,
        focused,
        items,
        Nav::Content,
        t("content.empty"),
    );
    if let Some(d) = detail {
        let mut lines = Vec::new();
        if let Some(r) = view.rows.get(app.content_nav.selected) {
            lines.push(kv(app, t("overview.name"), r.title.clone()));
            lines.push(kv(app, t("content.file"), r.filename.clone()));
            lines.push(kv(app, t("about.version"), r.version.clone()));
            lines.push(kv(
                app,
                t("content.status"),
                format!(
                    "{}, {}",
                    if r.enabled {
                        t("content.enabled")
                    } else {
                        t("content.disabled")
                    },
                    if r.managed {
                        t("settings.java.managed")
                    } else {
                        t("content.manual")
                    }
                ),
            ));
            if let Some(m) = &r.metadata {
                lines.push(kv(app, t("content.loader_meta"), m.clone()));
            }
            if !r.requires.is_empty() {
                lines.push(kv(app, t("content.requires"), r.requires.join(", ")));
            }
            if !r.required_by.is_empty() {
                lines.push(kv(app, t("content.required_by"), r.required_by.join(", ")));
            }
        }
        if let Some(u) = updates {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                tf(
                    "content.updates",
                    &[
                        ("channel", &format!("{:?}", u.channel)),
                        ("n", &u.items.len()),
                    ],
                ),
                app.theme.accent(),
            ));
            for n in &u.notes {
                lines.push(Line::styled(
                    tf("content.blocked_held", &[("note", n)]),
                    app.theme.warn(),
                ));
            }
        }
        for d in &view.duplicates {
            lines.push(Line::styled(
                tf("content.duplicate", &[("id", d)]),
                app.theme.error(),
            ));
        }
        for n in view.notes.iter().take(5) {
            lines.push(Line::styled(
                tf("content.note", &[("note", n)]),
                app.theme.dim(),
            ));
        }
        para(
            app,
            f,
            d,
            t("content.details"),
            lines,
            app.focus == Focus::Detail,
        );
    }
}

pub(super) fn draw_queue(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(inst) = app.selected_instance().map(|i| i.id.clone()) else {
        f.render_widget(
            Paragraph::new(t("content.queue.no_instance")).style(app.theme.dim()),
            area,
        );
        return;
    };
    let (main, detail) = split_detail(area);
    let items: Vec<Item> = app
        .selection
        .items(&inst)
        .iter()
        .map(|q| {
            let installed = app.installed.as_ref().is_some_and(|(i, k, ids)| {
                *i == inst && *k == q.kind && ids.contains(&q.project_id)
            });
            let main = Line::from(vec![
                Span::styled(fit(&q.title, 28), app.theme.text()),
                Span::styled(format!(" {:<14}", q.kind.label()), app.theme.dim()),
                Span::raw(match &q.version {
                    Some((_, n)) => format!(" {}", tf("content.queue.exact", &[("version", n)])),
                    None => format!(" {}", t("content.queue.newest")),
                }),
                Span::styled(
                    if q.stale.is_some() {
                        format!(" · {}", t("content.queue.attention"))
                    } else {
                        String::new()
                    },
                    app.theme.warn(),
                ),
                Span::styled(
                    if installed {
                        format!(" · {}", t("content.queue.installed_skipped"))
                    } else {
                        String::new()
                    },
                    app.theme.dim(),
                ),
            ]);
            let sub = match &q.stale {
                Some(why) => Line::styled(format!("! {why}"), app.theme.warn()),
                None => Line::from(format!(
                    "{} · {}",
                    q.slug,
                    tf(
                        "content.queue.selected",
                        &[(
                            "when",
                            &if q.added == 0 {
                                t("content.queue.earlier").to_owned()
                            } else {
                                crate::tui::i18n::ago(q.added.saturating_mul(1000))
                            }
                        )]
                    )
                )),
            };
            Item::new(main, sub)
        })
        .collect();
    let busy = app.batch_busy.as_deref() == Some(inst.as_str());
    let title = format!(
        "{}{}",
        tn("content.queue.title", items.len() as u64, &[("id", &inst)]),
        if busy {
            format!(" · {}", t("content.queue.busy"))
        } else {
            String::new()
        }
    );
    let focused = app.focus == Focus::Main;
    list(
        f,
        app,
        main,
        &title,
        focused,
        items,
        Nav::Queue,
        t("content.queue.empty"),
    );
    if let Some(d) = detail {
        let mut lines = vec![
            Line::styled(t("content.queue.batch_title"), app.theme.title()),
            Line::raw(t("content.queue.batch_plan")),
            Line::raw(""),
            Line::raw(t("content.queue.batch_safety")),
        ];
        let others: Vec<String> = app
            .instances
            .iter()
            .filter(|i| i.id != inst && app.selection.count(&i.id) > 0)
            .map(|i| format!("{} ({})", i.id, app.selection.count(&i.id)))
            .collect();
        if !others.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                tf("content.queue.others", &[("list", &others.join(", "))]),
                app.theme.dim(),
            ));
        }
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(block(app, t("home.key_about"), app.focus == Focus::Detail)),
            d,
        );
    }
}

pub(super) fn draw_browse(f: &mut Frame, app: &mut App, area: Rect) {
    let [bar, rest] = Layout::vertical([Constraint::Length(3), Constraint::Min(3)]).areas(area);
    let target = if app.browse.use_instance && BROWSE_KINDS[app.browse.kind].0 != "modpack" {
        app.selected_instance()
            .map_or(t("content.browse.any").into(), |i| {
                format!(
                    "{} {}",
                    i.minecraft,
                    i.loader
                        .as_ref()
                        .map_or(t("loader.vanilla").into(), |(k, _)| k.to_string())
                )
            })
    } else {
        t("content.browse.any").into()
    };
    let title = tf(
        "content.browse.title",
        &[
            ("kind", &kind_label(BROWSE_KINDS[app.browse.kind].0)),
            ("target", &target),
            (
                "channel",
                &match app.browse.channel {
                    tui_mc_core::content::ChannelPolicy::Beta => t("content.browse.ch_beta"),
                    tui_mc_core::content::ChannelPolicy::Alpha => t("content.browse.ch_all"),
                    _ => t("content.browse.ch_release"),
                },
            ),
            (
                "sort",
                &format!("{:?}", crate::tui::work::sort_for(app.browse.sort)),
            ),
            ("page", &(app.browse.offset / 25 + 1)),
        ],
    );
    let b = block(app, &title, app.browse.typing);
    let inner = b.inner(bar);
    f.render_widget(b, bar);
    let (shown, col) = app
        .browse
        .query
        .view(usize::from(inner.width.saturating_sub(1)));
    let text = if shown.is_empty() && !app.browse.typing {
        Span::styled(t("content.browse.prompt"), app.theme.dim())
    } else {
        Span::raw(shown)
    };
    f.render_widget(Paragraph::new(Line::from(text)), inner);
    if app.browse.typing && app.dialog.is_none() {
        f.set_cursor_position((inner.x + col, inner.y));
    }
    let (main, detail) = split_detail(rest);
    let inst = app.selected_instance().map(|i| i.id.clone());
    let items: Vec<Item> = app
        .browse
        .hits
        .iter()
        .map(|h| {
            let selected = inst
                .as_ref()
                .is_some_and(|i| app.selection.contains(i, &h.project_id));
            let installed = app.is_installed(&h.project_id);
            let main = Line::from(vec![
                Span::styled(app.theme.check(selected).to_owned(), app.theme.ok()),
                Span::styled(
                    fit(&h.title, 28),
                    if installed {
                        app.theme.dim()
                    } else {
                        app.theme.text()
                    },
                ),
                Span::styled(
                    if installed {
                        format!(" {}", fit(t("content.browse.installed"), 9))
                    } else {
                        " ".repeat(10)
                    },
                    app.theme.dim(),
                ),
                Span::styled(
                    format!(
                        " {}",
                        tf(
                            "content.browse.downloads",
                            &[("n", &format!("{:>10}", h.downloads))]
                        )
                    ),
                    app.theme.dim(),
                ),
                Span::raw(format!(
                    " {}",
                    h.author.chars().take(16).collect::<String>()
                )),
            ]);
            // Pack text is sanitized (formatting codes, control characters).
            let desc = tui_mc_core::shader_settings::sanitize(&h.description);
            let mut sub = vec![Span::raw(fit(&desc, 70))];
            if !h.categories.is_empty() {
                sub.push(Span::raw(format!(
                    " · {}",
                    fit(&h.categories.join(", "), 30)
                )));
            }
            Item::new(main, Line::from(sub))
        })
        .collect();
    let empty = if app.browse.loading {
        t("create.searching").to_owned()
    } else if let Some(e) = &app.browse.error {
        tf("content.browse.failed", &[("error", e)])
    } else {
        t("content.browse.no_results").into()
    };
    let focused = app.focus == Focus::Main;
    let count = inst.as_ref().map_or(0, |i| app.selection.count(i));
    let results = match &inst {
        Some(i) if count > 0 => tf(
            "content.browse.results_selected",
            &[("n", &count), ("id", i)],
        ),
        Some(i) => tf("content.browse.results_target", &[("id", i)]),
        None => t("content.browse.results_none").into(),
    };
    list(f, app, main, &results, focused, items, Nav::Browse, &empty);
    if let Some(d) = detail {
        match app.browse.detail.clone() {
            Some(p)
                if app
                    .browse
                    .hits
                    .get(app.browse.nav.selected)
                    .is_some_and(|h| h.project_id == p.0.id) =>
            {
                let [info, vers] =
                    Layout::vertical([Constraint::Length(7), Constraint::Min(3)]).areas(d);
                let lines = vec![
                    Line::styled(p.0.title.clone(), app.theme.title()),
                    Line::raw(tui_mc_core::shader_settings::sanitize(&p.0.description)),
                    kv(
                        app,
                        t("content.license"),
                        p.0.license
                            .as_ref()
                            .map_or(t("common.unavailable").into(), |l| l.id.clone()),
                    ),
                    kv(
                        app,
                        t("content.sides"),
                        tf(
                            "content.sides_value",
                            &[("client", &p.0.client_side), ("server", &p.0.server_side)],
                        ),
                    ),
                    kv(app, t("content.loaders"), p.0.loaders.join(", ")),
                ];
                para(app, f, info, t("about.project"), lines, false);
                let items: Vec<Line> = p
                    .1
                    .iter()
                    .map(|v| {
                        let allowed = app.browse.channel.allows(&v.version_type);
                        let deps = v
                            .dependencies
                            .iter()
                            .filter(|d| d.dependency_type == "required")
                            .count();
                        Line::from(vec![
                            Span::styled(
                                fit(&v.version_number, 26),
                                if allowed {
                                    app.theme.text()
                                } else {
                                    app.theme.dim()
                                },
                            ),
                            Span::raw(format!(" {}", fit(&v.version_type, 7))),
                            Span::styled(
                                format!(" {}", tf("content.browse.required_deps", &[("n", &deps)])),
                                app.theme.dim(),
                            ),
                        ])
                    })
                    .collect();
                let focused = app.focus == Focus::Detail;
                let hit = app.hit.list;
                list(
                    f,
                    app,
                    vers,
                    t("content.browse.versions_title"),
                    focused,
                    items,
                    Nav::Versions,
                    t("content.browse.no_versions"),
                );
                if !focused {
                    app.hit.list = hit;
                }
            }
            _ => para(
                app,
                f,
                d,
                t("about.project"),
                vec![Line::styled(
                    t("content.browse.press_enter"),
                    app.theme.dim(),
                )],
                false,
            ),
        }
    }
}
