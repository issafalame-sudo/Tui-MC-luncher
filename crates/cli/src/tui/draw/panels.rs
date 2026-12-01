//! TUI rendering: the Prism Launcher import list (creation screen).
#![allow(clippy::wildcard_imports)]
use super::*;
use crate::tui::i18n::tf;

pub(crate) fn draw_import(f: &mut Frame, app: &mut App, area: Rect) {
    let (main, detail) = split_detail(area);
    let items: Vec<Line> = app
        .imports
        .iter()
        .map(|i| {
            Line::from(vec![
                Span::raw(fit(&i.name, 24)),
                Span::styled(
                    format!(
                        " {} {}",
                        i.minecraft.clone().unwrap_or_else(|| "?".into()),
                        i.loader
                            .as_ref()
                            .map_or(t("loader.vanilla").into(), |(k, v)| format!("{k} {v}"))
                    ),
                    app.theme.dim(),
                ),
            ])
        })
        .collect();
    let focused = app.focus == Focus::Main;
    list(
        f,
        app,
        main,
        t("panels.import.title"),
        focused,
        items,
        Nav::Import,
        t("panels.import.empty"),
    );
    let Some(d) = detail else { return };
    let mut lines = Vec::new();
    if let Some(i) = app.imports.get(app.import_nav.selected) {
        lines.push(kv(
            app,
            t("panels.import.source"),
            i.path.display().to_string(),
        ));
        for c in &i.unsupported_components {
            lines.push(Line::styled(
                tf("panels.import.unsupported", &[("component", c)]),
                app.theme.warn(),
            ));
        }
        for n in &i.notes {
            lines.push(Line::styled(
                tf("content.note", &[("note", n)]),
                app.theme.dim(),
            ));
        }
        if let Some(p) = app.import_preview.as_ref().filter(|p| p.0.path == i.path) {
            lines.push(kv(
                app,
                t("panels.import.files"),
                format!("{} ({})", p.1.files, bytes(p.1.bytes)),
            ));
            lines.push(kv(
                app,
                t("nav.mods"),
                tf(
                    "panels.import.mods_value",
                    &[("n", &p.1.mods), ("managed", &p.1.managed_mods)],
                ),
            ));
            lines.push(kv(app, t("nav.worlds"), p.1.saves.to_string()));
            lines.push(kv(
                app,
                t("panels.import.excluded"),
                p.1.excluded.join(", "),
            ));
            if !p.1.skipped_links.is_empty() {
                lines.push(Line::styled(
                    tf(
                        "panels.import.skipped_links",
                        &[("n", &p.1.skipped_links.len())],
                    ),
                    app.theme.warn(),
                ));
            }
        } else {
            lines.push(Line::styled(
                t("panels.import.enter_preview"),
                app.theme.dim(),
            ));
        }
        lines.push(Line::styled(
            t("panels.import.original_kept"),
            app.theme.dim(),
        ));
    }
    para(app, f, d, t("panels.import.preview_title"), lines, false);
}
