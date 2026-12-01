//! TUI rendering: Dialogs, help, the console and the resource-pack order editor.
#![allow(clippy::wildcard_imports)]
use super::*;
use crate::tui::i18n::{tf, tn};

pub(super) fn draw_pack_order(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(p) = &app.pack_order else { return };
    f.render_widget(Clear, area);
    let [head, lists, bar] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(4),
        Constraint::Length(1),
    ])
    .areas(area);
    let staged = if p.changed() {
        format!(" · {}", t("overlay.pack_order.staged"))
    } else {
        String::new()
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::styled(
                format!(
                    "{}{staged}",
                    tf("overlay.pack_order.title", &[("id", &p.instance)])
                ),
                app.theme.title(),
            ),
            Line::styled(t("overlay.pack_order.rule"), app.theme.dim()),
        ]),
        head,
    );
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(lists);
    let row = |app: &App, i: Option<usize>, r: &crate::tui::packs::PackRow| {
        let warn = match r.compatibility {
            tui_mc_core::resourcepacks::Compatibility::Compatible => String::new(),
            tui_mc_core::resourcepacks::Compatibility::Unknown => {
                format!(" · {}", t("overlay.pack_order.format_unknown"))
            }
            c => format!(" · {c:?}"),
        };
        let main = Line::from(vec![
            Span::styled(
                i.map_or(String::new(), |i| format!("{:>2}. ", i + 1)),
                app.theme.dim(),
            ),
            Span::styled(fit(&r.name, 40), app.theme.text()),
            Span::styled(warn, app.theme.warn()),
        ]);
        let sub = Line::from(r.problem.clone().unwrap_or_else(|| fit(&r.description, 60)));
        Item::new(main, sub)
    };
    let active: Vec<Item> = p
        .active
        .iter()
        .enumerate()
        .map(|(i, r)| row(app, Some(i), r))
        .collect();
    let inactive: Vec<Item> = p.inactive.iter().map(|r| row(app, None, r)).collect();
    let on_active = p.on_active;
    // The focused list is drawn last so mouse hits map to it.
    if on_active {
        list(
            f,
            app,
            right,
            t("overlay.pack_order.available"),
            false,
            inactive,
            Nav::PackInactive,
            t("overlay.pack_order.no_other"),
        );
        list(
            f,
            app,
            left,
            t("overlay.pack_order.enabled"),
            true,
            active,
            Nav::PackActive,
            t("overlay.pack_order.no_enabled"),
        );
    } else {
        list(
            f,
            app,
            left,
            t("overlay.pack_order.enabled"),
            false,
            active,
            Nav::PackActive,
            t("overlay.pack_order.no_enabled"),
        );
        list(
            f,
            app,
            right,
            t("overlay.pack_order.available"),
            true,
            inactive,
            Nav::PackInactive,
            t("overlay.pack_order.no_other"),
        );
    }
    let hints = t("overlay.pack_order.hints");
    f.render_widget(
        Paragraph::new(Line::styled(
            fit(hints, usize::from(bar.width)),
            app.theme.dim(),
        )),
        bar,
    );
}

pub(super) fn draw_console(f: &mut Frame, app: &App, area: Rect) {
    let Some(c) = &app.console else { return };
    f.render_widget(Clear, area);
    let [main, bar] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
    let visible = c.visible();
    let height = usize::from(main.height.saturating_sub(2)).max(1);
    let end = visible
        .len()
        .saturating_sub(if c.follow { 0 } else { c.scroll });
    let start = end.saturating_sub(height);
    let lines: Vec<Line> = visible[start..end]
        .iter()
        .map(|e| {
            let style = match e.level {
                tui_mc_core::console::Level::Error => app.theme.error(),
                tui_mc_core::console::Level::Warn => app.theme.warn(),
                tui_mc_core::console::Level::Debug => app.theme.dim(),
                tui_mc_core::console::Level::Info => app.theme.text(),
            };
            Line::styled(
                fit(&e.text, usize::from(main.width.saturating_sub(2))),
                style,
            )
        })
        .collect();
    let state = if c.live {
        t("overlay.console.live")
    } else {
        t("overlay.console.historical")
    };
    let title = format!(
        "{} · {}{} · {state} · {}",
        c.title,
        tn("overlay.console.lines", visible.len() as u64, &[]),
        if c.dropped > 0 {
            format!(" · {}", t("overlay.console.dropped"))
        } else {
            String::new()
        },
        if c.follow {
            t("overlay.console.following")
        } else {
            t("overlay.console.paused")
        }
    );
    let empty = visible.is_empty();
    f.render_widget(Paragraph::new(lines).block(block(app, &title, true)), main);
    if empty {
        let inner = Rect {
            x: main.x + 2,
            y: main.y + 1,
            width: main.width.saturating_sub(4),
            height: 1,
        };
        f.render_widget(
            Paragraph::new(t("overlay.console.no_match")).style(app.theme.dim()),
            inner,
        );
    }
    let search = match (&c.search, c.typing) {
        (Some(q), true) => tf("overlay.console.search_typing", &[("query", q)]),
        (Some(q), false) if !q.is_empty() => {
            format!("{} · ", tf("overlay.console.search", &[("query", q)]))
        }
        _ => String::new(),
    };
    let hints = format!(
        "{search}{}",
        tf(
            "overlay.console.hints",
            &[
                ("level", &format!("{:?}", c.min_level)),
                (
                    "stop",
                    &if c.live {
                        format!(" · {}", t("overlay.console.stop"))
                    } else {
                        String::new()
                    }
                ),
            ]
        )
    );
    f.render_widget(
        Paragraph::new(Line::styled(
            fit(&hints, usize::from(bar.width)),
            app.theme.dim(),
        )),
        bar,
    );
}

pub(super) fn draw_dialog(f: &mut Frame, app: &App, area: Rect) {
    let Some(d) = &app.dialog else { return };
    match d {
        // Drawn by `review::draw` (it records mouse hit areas).
        Dialog::Review(_) => {}
        Dialog::BugReport { body } => {
            let r = centered(area, 80, 80);
            f.render_widget(Clear, r);
            let lines: Vec<Line> = body.iter().map(|l| Line::raw(l.clone())).collect();
            f.render_widget(
                Paragraph::new(lines)
                    .block(block(app, t("bug.title"), true))
                    .wrap(Wrap { trim: false })
                    .scroll((app.dialog_scroll, 0)),
                r,
            );
        }
        Dialog::Message { title, body } | Dialog::Confirm { title, body, .. } => {
            let danger = matches!(d, Dialog::Confirm { danger: true, .. });
            let r = centered(area, 70, 60);
            f.render_widget(Clear, r);
            let mut lines: Vec<Line> = body.iter().map(|l| Line::raw(l.clone())).collect();
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                match d {
                    Dialog::Message { .. } => t("overlay.dialog.any_key"),
                    _ if danger => t("overlay.dialog.confirm_danger"),
                    _ => t("overlay.dialog.confirm"),
                },
                if danger {
                    app.theme.warn()
                } else {
                    app.theme.dim()
                },
            ));
            f.render_widget(
                Paragraph::new(lines)
                    .block(block(
                        app,
                        &tf("overlay.dialog.title_scroll", &[("title", title)]),
                        true,
                    ))
                    .wrap(Wrap { trim: false })
                    .scroll((app.dialog_scroll, 0)),
                r,
            );
        }
        Dialog::Versions { names, nav, .. } | Dialog::PackVersions { names, nav, .. } => {
            let pack = matches!(d, Dialog::PackVersions { .. });
            let r = centered(area, 60, 60);
            f.render_widget(Clear, r);
            let height = usize::from(r.height.saturating_sub(2)).max(1);
            let start = nav.selected.saturating_sub(height - 1);
            let lines: Vec<Line> = names
                .iter()
                .enumerate()
                .skip(start)
                .take(height)
                .map(|(i, (_, label))| {
                    if i == nav.selected {
                        Line::styled(
                            format!("{} {label}", app.theme.marker()),
                            app.theme.selected(),
                        )
                    } else {
                        Line::raw(format!("  {label}"))
                    }
                })
                .collect();
            f.render_widget(
                Paragraph::new(lines).block(block(
                    app,
                    if pack {
                        super::super::i18n::t("pack.versions_title")
                    } else {
                        t("overlay.versions_title")
                    },
                    true,
                )),
                r,
            );
        }
        Dialog::Input {
            title,
            prompt,
            input,
            ..
        } => {
            let r = centered(area, 60, 30);
            f.render_widget(Clear, r);
            let b = block(app, title, true);
            let inner = b.inner(r);
            f.render_widget(b, r);
            let [p, field, hint] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .areas(inner);
            f.render_widget(Paragraph::new(prompt.clone()).wrap(Wrap { trim: true }), p);
            let (shown, col) = input.view(usize::from(field.width.saturating_sub(1)));
            f.render_widget(
                Paragraph::new(shown).style(Style::new().add_modifier(Modifier::UNDERLINED)),
                field,
            );
            f.set_cursor_position((field.x + col, field.y));
            f.render_widget(
                Paragraph::new(t("overlay.input_hint")).style(app.theme.dim()),
                hint,
            );
        }
        Dialog::Leave { body, .. } => {
            let r = centered(area, 60, 40);
            f.render_widget(Clear, r);
            let mut lines: Vec<Line> = body.iter().map(|l| Line::raw(l.clone())).collect();
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                crate::tui::i18n::t("leave.keys"),
                app.theme.warn(),
            ));
            f.render_widget(
                Paragraph::new(lines)
                    .block(block(app, crate::tui::i18n::t("leave.title"), true))
                    .wrap(Wrap { trim: false }),
                r,
            );
        }
        Dialog::Profiles { names, nav } => {
            let r = centered(area, 40, 50);
            f.render_widget(Clear, r);
            let lines: Vec<Line> = names
                .iter()
                .enumerate()
                .map(|(i, (_, label))| {
                    if i == nav.selected {
                        Line::styled(
                            format!("{} {label}", app.theme.marker()),
                            app.theme.selected(),
                        )
                    } else {
                        Line::raw(format!("  {label}"))
                    }
                })
                .collect();
            f.render_widget(
                Paragraph::new(lines).block(block(app, t("overlay.profiles_title"), true)),
                r,
            );
        }
    }
}

pub(super) fn draw_help(f: &mut Frame, app: &App, area: Rect) {
    let r = centered(area, 86, 88);
    f.render_widget(Clear, r);
    let q = app.help_query.text().to_lowercase();
    let mut lines: Vec<Line> = vec![
        Line::raw(t("overlay.help.always")),
        Line::raw(t("overlay.help.screens")),
        Line::raw(tf(
            "overlay.help.search",
            &[(
                "query",
                &format!(
                    "{}{}",
                    if q.is_empty() {
                        t("overlay.help.search_prompt")
                    } else {
                        app.help_query.text()
                    },
                    if app.help_typing { "_" } else { "" }
                ),
            )],
        )),
    ];
    let mut context = "";
    for a in crate::tui::keys::ACTIONS {
        let keys = app
            .bindings
            .effective
            .get(a.id)
            .map(|k| k.join(", "))
            .unwrap_or_default();
        if !q.is_empty()
            && ![
                a.id,
                a.context,
                super::super::keys::help_text(a),
                keys.as_str(),
            ]
            .iter()
            .any(|t| t.to_lowercase().contains(&q))
        {
            continue;
        }
        if a.context != context {
            context = a.context;
            lines.push(Line::styled(context.to_owned(), app.theme.title()));
        }
        lines.push(Line::from(vec![
            Span::styled(format!("  {:<22}", fit(&keys, 22)), app.theme.accent()),
            Span::raw(super::super::keys::help_text(a)),
            Span::styled(format!("  ({})", a.id), app.theme.dim()),
        ]));
    }
    lines.push(Line::raw(""));
    lines.push(Line::raw(t("overlay.help.customize")));
    for w in &app.bindings.warnings {
        lines.push(Line::styled(
            tf("overlay.help.warning", &[("warning", w)]),
            app.theme.warn(),
        ));
    }
    f.render_widget(
        Paragraph::new(lines)
            .block(block(app, t("overlay.help.title"), true))
            .scroll((app.help_scroll, 0)),
        r,
    );
}
