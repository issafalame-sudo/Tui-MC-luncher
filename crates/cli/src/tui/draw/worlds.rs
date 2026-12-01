//! TUI rendering: Worlds (6) and Servers (7), one list each.
#![allow(clippy::wildcard_imports)]
use super::*;
use crate::tui::i18n::{t, tf, tn};

pub(super) fn draw_worlds(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(v) = &app.worlds else {
        f.render_widget(
            Paragraph::new(t("worlds.reading")).style(app.theme.dim()),
            area,
        );
        return;
    };
    // Worlds and Servers are separate sidebar entries over this screen: the
    // shown one gets the whole area (and the mouse hit map).
    let servers_shown = app.servers_mode;
    let worlds: Vec<Item> = v
        .worlds
        .iter()
        .map(|w| {
            let main = Line::from(vec![
                Span::styled(
                    fit(w.name.as_deref().unwrap_or(&w.folder), 26),
                    app.theme.text(),
                ),
                Span::styled(
                    format!(" {:<10}", w.game_mode.as_deref().unwrap_or("?")),
                    app.theme.dim(),
                ),
                Span::raw(format!(" {:<9}", w.version.as_deref().unwrap_or("?"))),
                Span::styled(
                    format!(
                        " {}",
                        w.last_played_unix_ms
                            .map_or(t("time.never").into(), tui_mc_core::console::format_utc)
                    ),
                    app.theme.dim(),
                ),
                Span::raw(format!(" {:>9}", crate::tui::mib(w.size_bytes))),
                Span::styled(
                    if w.metadata_error.is_some() {
                        t("worlds.metadata_unavailable")
                    } else {
                        ""
                    },
                    app.theme.warn(),
                ),
            ]);
            Item::new(
                main,
                Line::from(tf(
                    "worlds.folder_line",
                    &[
                        ("folder", &w.folder),
                        (
                            "hardcore",
                            &w.hardcore
                                .filter(|h| *h)
                                .map_or("", |_| t("worlds.hardcore")),
                        ),
                    ],
                )),
            )
        })
        .collect();
    let title = tn(
        "worlds.title",
        v.backups as u64,
        &[("instance", &v.instance)],
    );
    let wfocus = app.focus == Focus::Main;
    if !servers_shown {
        return list(
            f,
            app,
            area,
            &title,
            wfocus,
            worlds,
            Nav::Worlds,
            t("worlds.empty"),
        );
    }
    let Some(v) = &app.worlds else { return };
    let servers: Vec<Item> = v
        .servers
        .iter()
        .map(|s| {
            let status = match app.statuses.get(&s.address) {
                Some(Ok(st)) => format!(
                    " · {} · {}/{} · {}",
                    st.version.as_deref().unwrap_or("?"),
                    st.players_online.map_or("?".into(), |n| n.to_string()),
                    st.players_max.map_or("?".into(), |n| n.to_string()),
                    st.latency_ms.map_or("? ms".into(), |l| format!("{l} ms"))
                ),
                Some(Err(e)) => tf("worlds.unreachable", &[("error", &fit(e, 40))]),
                None => String::new(),
            };
            let main = Line::from(vec![
                Span::styled(fit(&s.name, 24), app.theme.text()),
                Span::styled(format!(" {}", fit(&s.address, 30)), app.theme.dim()),
                Span::raw(status),
            ]);
            Item::new(
                main,
                Line::from(match app.statuses.get(&s.address) {
                    Some(Ok(st)) => format!(
                        "{}{}",
                        st.motd.as_deref().map_or(String::new(), |m| fit(m, 60)),
                        if st.endpoint.via_srv {
                            tf(
                                "worlds.via_srv",
                                &[
                                    ("host", &st.endpoint.connect_host),
                                    ("port", &st.endpoint.connect_port),
                                ],
                            )
                        } else {
                            String::new()
                        }
                    ),
                    _ => t("worlds.server_hint").into(),
                }),
            )
        })
        .collect();
    let sfocus = app.focus == Focus::Main;
    list(
        f,
        app,
        area,
        t("worlds.servers_title"),
        sfocus,
        servers,
        Nav::Servers,
        t("worlds.servers_empty"),
    );
}
