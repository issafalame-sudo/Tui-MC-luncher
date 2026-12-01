//! Rendering only: reads [`App`] state, never performs I/O. Layout adapts to
//! the terminal size (sidebar and detail panel collapse on narrow screens).
//! Status is always spelled out in text, not conveyed by color alone.
use super::{
    App, BROWSE_KINDS, Dialog, Focus, Level, Tab, TaskState,
    i18n::t,
    nav::Route,
    shader_editor::{Row, class_label},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Gauge, Paragraph, Wrap},
};
use tui_mc_core::{
    content::AuditState,
    shader_settings::{SettingClass, SettingType},
};

mod content;
mod overlays;
mod panels;
mod shaders;
mod tasks;
mod worlds;
use self::{content::*, overlays::*, shaders::*, tasks::*, worlds::*};
pub(crate) use panels::draw_import;

#[derive(Debug, Default, Clone)]
pub struct HitMap {
    /// Workspace sidebar entries (index into `nav::ENTRIES`).
    pub(super) entries: Vec<(Rect, usize)>,
    /// Home rows (position in the Home list; the last is Create).
    pub(super) home: Vec<(Rect, usize)>,
    pub(super) list: Option<Rect>,
    /// Terminal rows per item in the last rendered list (density).
    pub(super) row_height: u16,
    /// Visible entries of the batch review: (screen area, shown index).
    pub(super) review: Vec<(Rect, usize)>,
}
impl HitMap {
    /// Visible item index under (x, y), accounting for multi-row items.
    pub fn row_at(&self, x: u16, y: u16) -> Option<usize> {
        let r = self.list?;
        contains(r, x, y).then(|| usize::from((y - r.y) / self.row_height.max(1)))
    }
}
/// One word for a task's state (Overview's recent tasks).
pub(crate) fn task_state(t: &super::Task) -> &'static str {
    match &t.state {
        TaskState::Running => task_phase(t),
        TaskState::Pausing => super::i18n::t("state.pausing"),
        TaskState::Paused => super::i18n::t("state.paused"),
        TaskState::Succeeded(_) => super::i18n::t("state.done"),
        TaskState::Failed(_) => super::i18n::t("state.failed"),
        TaskState::Cancelled => super::i18n::t("state.cancelled"),
    }
}
/// Phase of a running task, from its progress snapshot.
fn task_phase(t: &super::Task) -> &'static str {
    use super::i18n::t as tr;
    let Some(p) = &t.progress else {
        return tr("state.running");
    };
    let snap = p.borrow();
    let op = snap.operation.to_ascii_lowercase();
    if snap.downloaded_bytes == 0 && snap.verified_bytes == 0 && t.resumed {
        tr("state.resuming")
    } else if op.contains("verif") || snap.phase_complete {
        tr("state.verifying")
    } else if op.contains("download") || op.contains("fetch") || snap.downloaded_bytes > 0 {
        tr("state.downloading")
    } else if op.is_empty() {
        tr("state.queued")
    } else {
        tr("state.running")
    }
}
pub(crate) fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

pub(crate) fn block<'a>(app: &App, title: &'a str, focused: bool) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_set(app.theme.border_set())
        .border_style(app.theme.border(focused))
        .title(Span::styled(
            format!(" {title} "),
            if focused {
                app.theme.title()
            } else {
                app.theme.text()
            },
        ))
}
/// Truncate (with an ellipsis) and pad to exactly `width` display cells,
/// counting wide (e.g. CJK) characters as two cells.
pub fn fit(text: &str, width: usize) -> String {
    let total = Span::raw(text).width();
    if total <= width {
        let mut out = String::with_capacity(text.len() + width - total);
        out.push_str(text);
        out.extend(std::iter::repeat_n(' ', width - total));
        return out;
    }
    // One pass: keep characters while they and the ellipsis fit.
    let mut out = String::with_capacity(width + 4);
    let mut used = 0;
    for c in text.chars() {
        let mut buf = [0u8; 4];
        let cw = Span::raw(&*c.encode_utf8(&mut buf)).width();
        if used + cw + 1 > width {
            break;
        }
        used += cw;
        out.push(c);
    }
    if width > 0 {
        out.push('…');
        used += 1;
    }
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
    out
}
fn bytes(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}
/// One list entry: a primary line and an optional secondary (detail) line
/// shown in the Comfortable and Spacious densities.
pub struct Item {
    pub main: Line<'static>,
    pub sub: Option<Line<'static>>,
}
impl From<Line<'static>> for Item {
    fn from(main: Line<'static>) -> Self {
        Self { main, sub: None }
    }
}
impl Item {
    pub fn new(main: Line<'static>, sub: Line<'static>) -> Self {
        Self {
            main,
            sub: Some(sub),
        }
    }
}
thread_local! {
    /// Items visible per page for the last rendered list (PageUp/PageDown).
    /// Per thread: the UI thread draws and handles keys; tests running in
    /// parallel threads never see each other's lists.
    pub static PAGE_ITEMS: std::cell::Cell<usize> = const { std::cell::Cell::new(10) };
}

/// Effective rows per item: the density, stepped down one row at a time
/// (spacious → comfortable → compact) only while fewer than three items
/// (or all of a shorter list) would fit. The saved density never changes.
pub fn row_height(app: &App, inner_height: u16, items: usize) -> u16 {
    let want = u16::try_from(items.clamp(1, 3)).unwrap_or(3);
    let mut h = app.theme.density.rows();
    while h > 1 && inner_height < h * want {
        h -= 1;
    }
    h
}

/// Render a list with a selection marker inside `area`; records the list
/// geometry (rows per item) for mouse hits and paging; scrolls `nav`.
#[allow(clippy::too_many_arguments)]
fn list<I: Into<Item>>(
    f: &mut Frame,
    app: &mut App,
    area: Rect,
    title: &str,
    focused: bool,
    items: Vec<I>,
    nav: Nav,
    empty: &str,
) {
    let b = block(app, title, focused);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let rh = row_height(app, inner.height, items.len());
    let per_page = usize::from(inner.height / rh).max(1);
    let len = items.len();
    let n = nav_mut(app, nav);
    let (selected, offset) = match n {
        Some(n) => {
            n.clamp(len);
            let o = n.scroll(per_page);
            (n.selected, o)
        }
        None => (usize::MAX, 0),
    };
    app.hit.list = Some(inner);
    app.hit.row_height = rh;
    PAGE_ITEMS.set(per_page);
    if items.is_empty() {
        f.render_widget(
            Paragraph::new(empty.to_owned())
                .style(app.theme.dim())
                .wrap(Wrap { trim: true }),
            inner,
        );
        return;
    }
    let marker = app.theme.marker();
    let mut lines: Vec<Line> = Vec::with_capacity(per_page * usize::from(rh));
    for (i, item) in items.into_iter().enumerate().skip(offset).take(per_page) {
        let item: Item = item.into();
        let on = i == selected;
        let style = if !on {
            Style::default()
        } else if focused {
            app.theme.selected()
        } else {
            app.theme.selected_unfocused()
        };
        let mut spans = vec![Span::raw(if on {
            format!("{marker} ")
        } else {
            "  ".to_owned()
        })];
        spans.extend(item.main.spans);
        lines.push(Line::from(spans).style(style));
        if rh >= 2 {
            let mut sub = vec![Span::raw("    ")];
            if let Some(s) = item.sub {
                sub.extend(s.spans.into_iter().map(|sp| {
                    if on {
                        sp
                    } else {
                        sp.patch_style(app.theme.dim())
                    }
                }));
            }
            lines.push(Line::from(sub).style(style));
        }
        if rh >= 3 {
            lines.push(Line::raw(""));
        }
    }
    // Scroll indicator: position within the list when it overflows.
    if len > per_page && inner.width > 12 {
        let label = format!(" {}–{} of {len} ", offset + 1, (offset + per_page).min(len));
        let w = label.chars().count() as u16;
        let r = Rect {
            x: area.x + area.width.saturating_sub(w + 2),
            y: area.y + area.height.saturating_sub(1),
            width: w.min(area.width),
            height: 1,
        };
        f.render_widget(Paragraph::new(label).style(app.theme.dim()), r);
    }
    f.render_widget(Paragraph::new(lines), inner);
}
#[derive(Clone, Copy)]
enum Nav {
    Content,
    Browse,
    Versions,
    Packs,
    Editor,
    Tasks,
    Import,
    Queue,
    Worlds,
    Servers,
    PackActive,
    PackInactive,
    History,
}
fn nav_mut(app: &mut App, nav: Nav) -> Option<&mut super::ListNav> {
    Some(match nav {
        Nav::Content => &mut app.content_nav,
        Nav::Browse => &mut app.browse.nav,
        Nav::Versions => &mut app.browse.version_nav,
        Nav::Packs => &mut app.shader_nav,
        Nav::Editor => &mut app.editor.as_mut()?.nav,
        Nav::Tasks => &mut app.task_nav,
        Nav::Import => &mut app.import_nav,
        Nav::Queue => &mut app.queue_nav,
        Nav::Worlds => &mut app.worlds_nav,
        Nav::Servers => &mut app.servers_nav,
        Nav::PackActive => &mut app.pack_order.as_mut()?.active_nav,
        Nav::PackInactive => &mut app.pack_order.as_mut()?.inactive_nav,
        Nav::History => &mut app.hist_nav,
    })
}
pub(crate) fn para_pub(
    app: &App,
    f: &mut Frame,
    area: Rect,
    title: &str,
    lines: Vec<Line<'static>>,
    focused: bool,
) {
    para(app, f, area, title, lines, focused)
}
fn para(
    app: &App,
    f: &mut Frame,
    area: Rect,
    title: &str,
    lines: Vec<Line<'static>>,
    focused: bool,
) {
    f.render_widget(
        Paragraph::new(lines)
            .block(block(app, title, focused))
            .wrap(Wrap { trim: false }),
        area,
    );
}
pub(crate) fn kv(app: &App, k: &str, v: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{k:<14}"), app.theme.dim()),
        Span::styled(v.into(), app.theme.text()),
    ])
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    app.hit = HitMap::default();
    if area.width < 40 || area.height < 10 {
        f.render_widget(
            Paragraph::new(crate::tui::i18n::tf(
                "ui.too_small",
                &[("w", &area.width), ("h", &area.height)],
            ))
            .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    match app.route {
        Route::Home => super::home::draw(f, app, area),
        Route::Create => super::create::draw(f, app, area),
        Route::Settings => super::settings_ui::draw(f, app, area),
        Route::About => super::about::draw(f, app, area),
        Route::Tasks => {
            let [header, body, status] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(3),
                Constraint::Length(2),
            ])
            .areas(area);
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(format!(" {} ", t("tasks.all_title")), app.theme.title()),
                    Span::styled(t("tasks.all_subtitle"), app.theme.dim()),
                ])),
                header,
            );
            draw_tasks(f, app, body);
            draw_status(f, app, status);
        }
        Route::Workspace => draw_workspace(f, app, area),
    }
    if let Some(Dialog::Review(r)) = &app.dialog {
        let hits = super::review::draw(f, &app.theme, r, area);
        app.hit.review = hits;
    } else if app.dialog.is_some() {
        app.hit.review.clear();
        draw_dialog(f, app, area);
    }
    if app.help {
        draw_help(f, app, area);
    }
}

fn draw_workspace(f: &mut Frame, app: &mut App, area: Rect) {
    let [header, body, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(2),
    ])
    .areas(area);
    super::workspace::draw_header(f, app, header);
    let wide = area.width >= 80;
    let body = if wide {
        let [side, main] =
            Layout::horizontal([Constraint::Length(22), Constraint::Min(20)]).areas(body);
        super::workspace::draw_sidebar(f, app, side);
        main
    } else {
        body
    };
    match app.tab {
        Tab::Overview => super::workspace::draw_overview(f, app, body),
        Tab::Content => draw_content(f, app, body),
        Tab::Browse => draw_browse(f, app, body),
        Tab::Queue => draw_queue(f, app, body),
        Tab::Worlds => draw_worlds(f, app, body),
        Tab::Shaders => draw_shaders(f, app, body),
        Tab::Tasks => draw_tasks(f, app, body),
        Tab::Instance => super::workspace::draw_instance_settings(f, app, body),
        Tab::Console => para(
            app,
            f,
            body,
            t("nav.console"),
            vec![Line::styled(t("console.none"), app.theme.dim())],
            true,
        ),
    }
    draw_status(f, app, status);
    if let Some((title, lines, off)) = &app.text_view {
        let r = centered(area, 90, 85);
        f.render_widget(Clear, r);
        let shown: Vec<Line> = lines
            .iter()
            .skip(*off)
            .map(|l| Line::raw(l.clone()))
            .collect();
        f.render_widget(
            Paragraph::new(shown)
                .block(block(app, title, true))
                .wrap(Wrap { trim: false }),
            r,
        );
    }
    if app.console.is_some() {
        draw_console(f, app, body);
    }
    if app.pack_order.is_some() {
        draw_pack_order(f, app, body);
    }
    if app.datapacks.is_some() {
        super::datapacks_ui::draw(f, app, body);
    }
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let note = app.notes.back().map(|n| {
        let (tag, style) = match n.level {
            Level::Info => ("info", app.theme.text()),
            Level::Ok => ("ok", app.theme.ok()),
            Level::Warn => ("warning", app.theme.warn()),
            Level::Error => ("error", app.theme.error()),
        };
        Line::from(vec![
            Span::styled(format!("[{tag}] "), style.add_modifier(Modifier::BOLD)),
            Span::styled(n.text.clone(), style),
        ])
    });
    let hints = if app.route == Route::Tasks {
        if app.hist_view {
            t("hint.history")
        } else {
            t("hint.tasks_global")
        }
    } else {
        match app.tab {
            Tab::Overview => t("hint.overview"),
            Tab::Content => t("hint.content"),
            Tab::Browse if app.browse.typing => t("hint.browse_typing"),
            Tab::Browse => t("hint.browse"),
            Tab::Worlds if app.servers_mode => t("hint.servers"),
            Tab::Worlds => t("hint.worlds"),
            Tab::Queue => t("hint.queue"),
            Tab::Shaders if app.editor.is_some() => t("hint.editor"),
            Tab::Shaders => t("hint.shaders"),
            Tab::Tasks if app.hist_view => t("hint.history"),
            Tab::Tasks => t("hint.tasks"),
            Tab::Instance => t("hint.instance"),
            Tab::Console => t("hint.console"),
        }
    };
    let lines = vec![
        note.unwrap_or_else(|| Line::raw("")),
        Line::from(vec![
            Span::styled(hints, app.theme.dim()),
            Span::styled(
                format!(
                    "  · {}",
                    if app.route == Route::Tasks {
                        t("hint.global_tasks")
                    } else {
                        t("hint.global")
                    }
                ),
                app.theme.dim(),
            ),
        ]),
    ];
    f.render_widget(Paragraph::new(lines), area);
}
fn split_detail(area: Rect) -> (Rect, Option<Rect>) {
    if area.width >= 100 {
        let [a, b] = Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
            .areas(area);
        (a, Some(b))
    } else if area.height >= 24 {
        let [a, b] = Layout::vertical([Constraint::Min(6), Constraint::Length(10)]).areas(area);
        (a, Some(b))
    } else {
        (area, None)
    }
}

fn centered(area: Rect, pw: u16, ph: u16) -> Rect {
    let w = (area.width * pw / 100).max(30).min(area.width);
    let h = (area.height * ph / 100).max(7).min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}
