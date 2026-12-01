//! TUI rendering: Shader packs and the shader settings editor.
#![allow(clippy::wildcard_imports)]
use super::*;
use crate::tui::i18n::{tf, tn};

pub(super) fn draw_shaders(f: &mut Frame, app: &mut App, area: Rect) {
    if app.editor.is_some() {
        return draw_editor(f, app, area);
    }
    let (main, detail) = split_detail(area);
    let Some(view) = app.shaders.as_ref().map(|v| {
        (
            v.packs.clone(),
            v.infrastructure.clone(),
            v.selection.clone(),
            v.instance.clone(),
        )
    }) else {
        para(
            app,
            f,
            area,
            t("shaders.title"),
            vec![Line::styled(
                if app.selected_instance().is_none() {
                    t("shaders.select_instance")
                } else {
                    t("content.scanning")
                },
                app.theme.dim(),
            )],
            true,
        );
        return;
    };
    let items: Vec<Item> = view
        .0
        .iter()
        .map(|p| {
            let main = Line::from(vec![
                Span::raw(fit(&p.name, 40)),
                Span::styled(
                    if p.active {
                        format!(" [{}]", t("shaders.tag.active"))
                    } else {
                        String::new()
                    },
                    app.theme.ok(),
                ),
                Span::styled(
                    if p.has_settings {
                        format!(" [{}]", t("shaders.tag.custom_settings"))
                    } else {
                        String::new()
                    },
                    app.theme.dim(),
                ),
                Span::styled(
                    if p.managed.is_some() {
                        String::new()
                    } else {
                        format!(" [{}]", t("content.tag.unmanaged"))
                    },
                    app.theme.dim(),
                ),
            ]);
            Item::new(
                main,
                Line::from(
                    p.managed
                        .as_ref()
                        .map_or(t("shaders.local_file").to_owned(), |m| {
                            tf("shaders.managed", &[("source", m)])
                        }),
                ),
            )
        })
        .collect();
    let focused = app.focus == Focus::Main;
    list(
        f,
        app,
        main,
        &tf("shaders.list_title", &[("instance", &view.3)]),
        focused,
        items,
        Nav::Packs,
        t("shaders.empty"),
    );
    if let Some(d) = detail {
        let mut lines = vec![
            kv(
                app,
                t("shaders.loader"),
                view.1
                    .shader_loader
                    .map_or(t("shaders.none").into(), |l| format!("{l:?}")),
            ),
            kv(
                app,
                t("shaders.active_pack"),
                view.2
                    .shader_pack
                    .clone()
                    .unwrap_or_else(|| t("shaders.none").into()),
            ),
            kv(
                app,
                t("nav.shaders"),
                if view.2.enabled {
                    t("common.on")
                } else {
                    t("common.off")
                },
            ),
        ];
        for m in &view.1.mods {
            lines.push(kv(
                app,
                t("shaders.detected"),
                format!("{} {}", m.id, m.filename),
            ));
        }
        for i in &view.1.issues {
            lines.push(Line::styled(format!("[!] {i}"), app.theme.warn()));
        }
        lines.push(Line::styled(t("shaders.no_visual_proof"), app.theme.dim()));
        para(app, f, d, t("shaders.infrastructure"), lines, false);
    }
}

pub(super) fn draw_editor(f: &mut Frame, app: &mut App, area: Rect) {
    let (main, detail) = split_detail(area);
    let Some(e) = app.editor.as_ref() else { return };
    let rows = e.rows();
    let mut items = Vec::new();
    for r in &rows {
        items.push(match r {
            Row::Screen { label, .. } => Line::styled(format!("[+] {label}"), app.theme.accent()),
            Row::Group { class, count } => Line::styled(
                format!("[+] {} ({count})", class_label(*class)),
                app.theme.dim(),
            ),
            Row::Profile => Line::styled(
                tf(
                    "shaders.profile_row",
                    &[(
                        "profile",
                        &e.staged_profile()
                            .unwrap_or_else(|| t("shaders.profile_custom").into()),
                    )],
                ),
                app.theme.accent(),
            ),
            Row::Empty => Line::raw(""),
            Row::Missing { name } => Line::styled(
                format!("({})", tf("shaders.not_discovered", &[("name", name)])),
                app.theme.dim(),
            ),
            Row::Setting { id } => match e.get(id) {
                Some(s) => {
                    let v = e.value(s);
                    let label = s
                        .value_labels
                        .get(v)
                        .cloned()
                        .unwrap_or_else(|| v.to_owned());
                    let shown = match s.kind {
                        SettingType::Boolean => {
                            if v == "true" {
                                format!("[x] {}", t("common.on"))
                            } else {
                                format!("[ ] {}", t("common.off"))
                            }
                        }
                        _ => format!(
                            "{}{label}{}",
                            s.prefix.clone().unwrap_or_default(),
                            s.suffix.clone().unwrap_or_default()
                        ),
                    };
                    let mut spans = vec![
                        Span::styled(
                            fit(&s.display_name, 32),
                            if s.editable {
                                app.theme.text()
                            } else {
                                app.theme.dim()
                            },
                        ),
                        Span::raw(format!(" {shown}")),
                    ];
                    if e.is_staged(id) {
                        spans.push(Span::styled(
                            format!(" * {}", t("shaders.staged")),
                            app.theme.warn(),
                        ));
                    } else if s.modified {
                        spans.push(Span::styled(
                            format!(" * {}", t("content.state.modified")),
                            app.theme.accent(),
                        ));
                    }
                    if !s.editable {
                        spans.push(Span::styled(
                            format!(" ({})", t("shaders.read_only")),
                            app.theme.dim(),
                        ));
                    }
                    Line::from(spans)
                }
                None => Line::raw(id.clone()),
            },
        });
    }
    let title = match &e.search {
        Some(s) => tf(
            "shaders.search_title",
            &[("query", &s.text()), ("n", &rows.len())],
        ),
        None => format!(
            "{} ({}) · {}{}",
            e.pack,
            e.instance,
            e.breadcrumb(),
            if e.dirty() {
                format!(" · {}", tf("shaders.unsaved", &[("n", &e.staged_count())]))
            } else {
                String::new()
            }
        ),
    };
    let focused = app.focus == Focus::Main;
    list(
        f,
        app,
        main,
        &title,
        focused,
        items,
        Nav::Editor,
        t("shaders.screen_empty"),
    );
    let Some(d) = detail else { return };
    let Some(e) = app.editor.as_ref() else { return };
    let mut lines = Vec::new();
    match rows.get(e.nav.selected) {
        Some(Row::Setting { id }) => {
            if let Some(s) = e.get(id) {
                let v = e.value(s);
                lines.push(Line::styled(s.display_name.clone(), app.theme.title()));
                lines.push(kv(app, t("overview.id"), s.id.clone()));
                lines.push(kv(
                    app,
                    t("shaders.kind"),
                    format!(
                        "{:?}{}",
                        s.kind,
                        if s.slider {
                            format!(", {}", t("shaders.slider"))
                        } else {
                            String::new()
                        }
                    ),
                ));
                lines.push(kv(app, t("shaders.class"), class_label(s.class)));
                lines.push(kv(
                    app,
                    t("shaders.current"),
                    format!(
                        "{}{}",
                        s.current,
                        if e.is_staged(id) {
                            format!(" → {v} ({})", t("shaders.staged"))
                        } else {
                            String::new()
                        }
                    ),
                ));
                lines.push(kv(app, t("shaders.default"), s.default.clone()));
                if s.kind != SettingType::Boolean {
                    let i = s.values.iter().position(|x| x == v).unwrap_or(0);
                    let n = s.values.len();
                    lines.push(kv(
                        app,
                        t("shaders.allowed"),
                        if n > 10 {
                            format!(
                                "{} … {} ({})",
                                s.values[0],
                                s.values[n - 1],
                                tf("shaders.allowed_range", &[("n", &n), ("pos", &(i + 1))])
                            )
                        } else {
                            s.values
                                .iter()
                                .map(|x| {
                                    s.value_labels
                                        .get(x)
                                        .map_or(x.clone(), |l| format!("{x} ({l})"))
                                })
                                .collect::<Vec<_>>()
                                .join(", ")
                        },
                    ));
                    if s.slider || s.kind == SettingType::Number {
                        let width = usize::from(d.width.saturating_sub(4)).clamp(5, 40);
                        let pos = if n > 1 { i * (width - 1) / (n - 1) } else { 0 };
                        let bar: String = (0..width)
                            .map(|k| if k == pos { '#' } else { '-' })
                            .collect();
                        lines.push(Line::styled(format!("[{bar}]"), app.theme.accent()));
                    }
                }
                if let Some(desc) = &s.description {
                    lines.push(Line::raw(""));
                    lines.push(Line::raw(desc.clone()));
                }
                if let Some(issue) = &s.override_issue {
                    lines.push(Line::styled(format!("[!] {issue}"), app.theme.warn()));
                }
                if !s.profiles.is_empty() {
                    lines.push(kv(
                        app,
                        t("shaders.profiles"),
                        s.profiles
                            .iter()
                            .map(|p| format!("{}={}", p.profile, p.value))
                            .collect::<Vec<_>>()
                            .join(" "),
                    ));
                }
                if let Some(l) = s.locations.first() {
                    lines.push(Line::styled(
                        format!(
                            "{}{}",
                            tf(
                                "shaders.defined_in",
                                &[("location", &format!("{}:{}", l.file, l.line))]
                            ),
                            if s.locations.len() > 1 {
                                format!(
                                    " ({})",
                                    tf("shaders.more", &[("n", &(s.locations.len() - 1))])
                                )
                            } else {
                                String::new()
                            }
                        ),
                        app.theme.dim(),
                    ));
                }
                if s.class == SettingClass::Internal {
                    lines.push(Line::styled(t("shaders.internal_note"), app.theme.dim()));
                }
            }
        }
        Some(Row::Screen { id, label }) => {
            lines.push(Line::styled(label.clone(), app.theme.title()));
            if let Some(s) = e.settings.screens.iter().find(|s| &s.id == id) {
                if let Some(c) = &s.description {
                    lines.push(Line::raw(c.clone()));
                }
                lines.push(kv(app, t("shaders.entries"), s.elements.len().to_string()));
            }
        }
        Some(Row::Profile) => {
            lines.push(Line::styled(
                t("shaders.profiles_choose"),
                app.theme.title(),
            ));
            for p in &e.settings.profiles {
                lines.push(Line::raw(format!(
                    "{} — {}",
                    p.label,
                    tn("shaders.values", p.values.len() as u64, &[])
                )));
            }
        }
        _ => {}
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        tf(
            "shaders.summary",
            &[
                ("settings", &e.settings.settings.len()),
                ("screens", &e.settings.screens.len()),
                ("files", &e.settings.files_scanned),
                ("diagnostics", &e.settings.diagnostics.len()),
            ],
        ),
        app.theme.dim(),
    ));
    lines.push(Line::styled(t("shaders.apply_note"), app.theme.dim()));
    para(
        app,
        f,
        d,
        t("shaders.setting"),
        lines,
        app.focus == Focus::Detail,
    );
}
