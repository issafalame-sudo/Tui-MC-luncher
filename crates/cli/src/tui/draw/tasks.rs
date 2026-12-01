//! TUI rendering: Tasks and the persistent task history.
#![allow(clippy::wildcard_imports)]
use super::*;
use crate::tui::i18n::tf;

pub(super) fn draw_history(f: &mut Frame, app: &mut App, area: Rect) {
    let rows: Vec<Item> =
        app.history_rows()
            .iter()
            .map(|r| {
                let st = match r.status {
                    crate::tui::history::Status::Succeeded => app.theme.ok(),
                    crate::tui::history::Status::Failed
                    | crate::tui::history::Status::Interrupted => app.theme.error(),
                    crate::tui::history::Status::Running | crate::tui::history::Status::Paused => {
                        app.theme.warn()
                    }
                    crate::tui::history::Status::Cancelled => app.theme.dim(),
                };
                Item::new(
                    Line::from(vec![
                        Span::styled(format!("[{:<11}]", r.status.label()), st),
                        Span::raw(format!(" {}", r.title)),
                    ]),
                    Line::from(format!(
                        "{}{} · {}",
                        r.instance
                            .as_deref()
                            .map_or(String::new(), |i| format!("{i} · ")),
                        crate::tui::i18n::ago(r.started_ms),
                        fit(&r.message, 80)
                    )),
                )
            })
            .collect();
    let title = format!(
        "{}{}",
        tf(
            "tasks.history.title",
            &[
                ("shown", &rows.len()),
                ("total", &app.history.records.len()),
                (
                    "status",
                    &crate::tui::history::Status::FILTERS
                        [app.hist_filter % crate::tui::history::Status::FILTERS.len()]
                    .map_or(t("tasks.history.all_status"), |s| s.label()),
                ),
                (
                    "scope",
                    &if app.hist_instance {
                        t("instance.source_instance")
                    } else {
                        t("tasks.history.all_instances")
                    },
                ),
            ],
        ),
        if app.hist_query.text().is_empty() {
            String::new()
        } else {
            format!(" · \"{}\"", app.hist_query.text())
        }
    );
    let focused = app.focus == Focus::Main;
    list(
        f,
        app,
        area,
        &title,
        focused,
        rows,
        Nav::History,
        t("tasks.history.empty"),
    );
}

pub(super) fn draw_tasks(f: &mut Frame, app: &mut App, area: Rect) {
    if app.hist_view {
        return draw_history(f, app, area);
    }
    let (main, detail) = split_detail(area);
    let items: Vec<Item> = app
        .tasks
        .iter()
        .rev()
        .map(|task| {
            let (s, st) = match &task.state {
                TaskState::Running => (task_phase(task), app.theme.warn()),
                TaskState::Pausing => (t("tasks.state.pausing"), app.theme.warn()),
                TaskState::Paused => (t("tasks.state.paused"), app.theme.accent()),
                TaskState::Succeeded(_) => (t("tasks.state.done"), app.theme.ok()),
                TaskState::Failed(_) => (t("tasks.state.failed"), app.theme.error()),
                TaskState::Cancelled => (t("tasks.state.cancelled"), app.theme.dim()),
            };
            let pct = task
                .progress
                .as_ref()
                .and_then(|p| p.borrow().byte_percent.or(p.borrow().percent))
                .map(|p| format!(" {p:.0}%"))
                .unwrap_or_default();
            let main = Line::from(vec![
                Span::styled(format!("[{s:<9}]"), st),
                Span::raw(format!(" {}", task.title)),
                Span::styled(pct, app.theme.accent()),
            ]);
            Item::new(
                main,
                Line::from(format!(
                    "{}{}",
                    task.instance
                        .as_deref()
                        .map_or(String::new(), |i| format!("{i} · ")),
                    match &task.state {
                        TaskState::Running => format!(
                            "{}{}",
                            tf("tasks.elapsed", &[("n", &task.started.elapsed().as_secs())]),
                            if task.resume.is_some() {
                                format!(" · {}", t("tasks.p_pauses"))
                            } else {
                                String::new()
                            }
                        ),
                        TaskState::Pausing => t("tasks.sub.pausing").into(),
                        TaskState::Paused => t("tasks.sub.paused").into(),
                        TaskState::Succeeded(m) => fit(m, 70),
                        TaskState::Failed(e) => fit(e, 70),
                        TaskState::Cancelled => t("tasks.sub.cancelled").into(),
                    }
                )),
            )
        })
        .collect();
    let focused = app.focus == Focus::Main;
    list(
        f,
        app,
        main,
        t("tasks.list_title"),
        focused,
        items,
        Nav::Tasks,
        t("tasks.empty"),
    );
    let Some(d) = detail else { return };
    let idx = app.tasks.len().checked_sub(1 + app.task_nav.selected);
    let Some(task) = idx.and_then(|i| app.tasks.get(i)) else {
        return;
    };
    let mut lines = vec![
        kv(app, t("tasks.detail.task"), task.title.clone()),
        kv(
            app,
            t("ws.menu"),
            task.instance.clone().unwrap_or_else(|| "-".into()),
        ),
        kv(
            app,
            t("tasks.detail.elapsed"),
            format!(
                "{:.1} s",
                task.ended
                    .unwrap_or_else(std::time::Instant::now)
                    .duration_since(task.started)
                    .as_secs_f64()
            ),
        ),
    ];
    let mut gauge = None;
    if let Some(p) = &task.progress {
        let s = p.borrow().clone();
        lines.push(kv(app, t("tasks.detail.phase"), s.operation.clone()));
        lines.push(kv(
            app,
            t("panels.import.files"),
            format!("{} / {}", s.completed_files, s.total_files),
        ));
        lines.push(kv(
            app,
            t("tasks.detail.verified"),
            format!(
                "{} / {}",
                bytes(s.verified_bytes),
                s.total_bytes.map_or("?".into(), bytes)
            ),
        ));
        lines.push(kv(
            app,
            t("tasks.detail.downloaded"),
            tf(
                "tasks.detail.downloaded_value",
                &[
                    ("size", &bytes(s.downloaded_bytes)),
                    ("speed", &bytes(s.bytes_per_second as u64)),
                ],
            ),
        ));
        lines.push(kv(app, t("tasks.detail.cached"), s.cache_hits.to_string()));
        lines.push(kv(
            app,
            t("tasks.detail.remaining"),
            s.remaining_seconds
                .map_or(t("tasks.detail.unknown").into(), |r| format!("{r:.0} s")),
        ));
        gauge = s.byte_percent.or(s.percent);
    } else {
        lines.push(Line::styled(t("tasks.detail.no_progress"), app.theme.dim()));
    }
    match &task.state {
        TaskState::Succeeded(m) => lines.push(Line::styled(m.clone(), app.theme.ok())),
        TaskState::Failed(m) => lines.push(Line::styled(m.clone(), app.theme.error())),
        TaskState::Cancelled => {
            lines.push(Line::styled(t("tasks.detail.cancelled"), app.theme.dim()))
        }
        TaskState::Running if task.resume.is_some() => lines.push(Line::styled(
            t("tasks.detail.running_pausable"),
            app.theme.dim(),
        )),
        TaskState::Running => lines.push(Line::styled(t("tasks.detail.running"), app.theme.dim())),
        TaskState::Pausing => lines.push(Line::styled(t("tasks.detail.pausing"), app.theme.warn())),
        TaskState::Paused => lines.push(Line::styled(t("tasks.detail.paused"), app.theme.accent())),
    }
    let [g, rest] = Layout::vertical([
        Constraint::Length(if gauge.is_some() { 3 } else { 0 }),
        Constraint::Min(3),
    ])
    .areas(d);
    if let Some(pct) = gauge {
        let ratio = (pct / 100.0).clamp(0.0, 1.0);
        f.render_widget(
            Gauge::default()
                .block(block(app, t("tasks.detail.progress"), false))
                .gauge_style(app.theme.accent())
                .ratio(ratio)
                .label(format!("{pct:.1}%")),
            g,
        );
    }
    para(app, f, rest, t("content.details"), lines, false);
}
