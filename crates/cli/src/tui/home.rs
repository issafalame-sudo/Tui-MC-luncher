//! Home: the startup screen. A large title, the user's real instances
//! (from cheap local reads only) and a final "+ Create instance" entry,
//! centered with a restrained width. Enter opens an instance's workspace;
//! it never launches the game.
use super::{
    App, Level, ListNav,
    draw::{self, Item},
    i18n::{t, tf, tn},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Alignment, Constraint, Layout, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::Paragraph,
};

/// "TUI LAUNCHER" in an outlined, shadowed block face (6 rows): solid
/// `█` strokes with a box-drawing outline, drawn in two tones. Each glyph's
/// rows have one width; the title is assembled once (`big_title`).
const BIG: [(char, [&str; 6]); 10] = [
    (
        'T',
        [
            "████████╗",
            "╚══██╔══╝",
            "   ██║   ",
            "   ██║   ",
            "   ██║   ",
            "   ╚═╝   ",
        ],
    ),
    (
        'U',
        [
            "██╗   ██╗",
            "██║   ██║",
            "██║   ██║",
            "██║   ██║",
            "╚██████╔╝",
            " ╚═════╝ ",
        ],
    ),
    ('I', ["██╗", "██║", "██║", "██║", "██║", "╚═╝"]),
    (
        'L',
        [
            "██╗     ",
            "██║     ",
            "██║     ",
            "██║     ",
            "███████╗",
            "╚══════╝",
        ],
    ),
    (
        'A',
        [
            " █████╗ ",
            "██╔══██╗",
            "███████║",
            "██╔══██║",
            "██║  ██║",
            "╚═╝  ╚═╝",
        ],
    ),
    (
        'N',
        [
            "███╗   ██╗",
            "████╗  ██║",
            "██╔██╗ ██║",
            "██║╚██╗██║",
            "██║ ╚████║",
            "╚═╝  ╚═══╝",
        ],
    ),
    (
        'C',
        [
            " ██████╗",
            "██╔════╝",
            "██║     ",
            "██║     ",
            "╚██████╗",
            " ╚═════╝",
        ],
    ),
    (
        'H',
        [
            "██╗  ██╗",
            "██║  ██║",
            "███████║",
            "██╔══██║",
            "██║  ██║",
            "╚═╝  ╚═╝",
        ],
    ),
    (
        'E',
        [
            "███████╗",
            "██╔════╝",
            "█████╗  ",
            "██╔══╝  ",
            "███████╗",
            "╚══════╝",
        ],
    ),
    (
        'R',
        [
            "██████╗ ",
            "██╔══██╗",
            "██████╔╝",
            "██╔══██╗",
            "██║  ██║",
            "╚═╝  ╚═╝",
        ],
    ),
];
/// The same title in a plain 5-row block face, for 64–91 columns and for
/// ASCII borders (with `#`). Narrower terminals get a one-line title.
const TITLE: [&str; 5] = [
    "█████ █   █ ███   █     ███  █   █ █   █  ████ █   █ █████ ████ ",
    "  █   █   █  █    █    █   █ █   █ ██  █ █     █   █ █     █   █",
    "  █   █   █  █    █    █████ █   █ █ █ █ █     █████ ████  ████ ",
    "  █   █   █  █    █    █   █ █   █ █  ██ █     █   █ █     █  █ ",
    "  █    ███  ███   █████ █   █  ███  █   █  ████ █   █ █████ █   █",
];
const TITLE_TEXT: &str = "TUI LAUNCHER";
/// The outlined title rows (built once; one line, never wrapped).
fn big_title() -> &'static [String] {
    static ROWS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| {
        let mut rows = vec![String::new(); 6];
        for c in TITLE_TEXT.chars() {
            match BIG.iter().find(|(g, _)| *g == c) {
                Some((_, glyph)) => {
                    for (row, part) in rows.iter_mut().zip(glyph) {
                        row.push_str(part);
                    }
                }
                None => rows.iter_mut().for_each(|r| r.push_str("  ")),
            }
        }
        rows
    })
}
fn char_width(rows: &[impl AsRef<str>]) -> u16 {
    rows.iter()
        .map(|l| l.as_ref().chars().count())
        .max()
        .unwrap_or(0) as u16
}
/// Display width of the largest (outlined) title.
pub fn title_width() -> u16 {
    char_width(big_title())
}
/// Two-tone lines: strokes in the accent (bold), outline and shadow dim.
fn two_tone(app: &App, rows: impl Iterator<Item = String>) -> Vec<Line<'static>> {
    let solid = app.theme.accent().add_modifier(Modifier::BOLD);
    let edge = app.theme.dim();
    rows.map(|row| {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut run = String::new();
        let mut kind = 0u8; // 0 blank, 1 solid, 2 edge
        for c in row.chars() {
            let k = match c {
                ' ' => 0,
                '█' | '#' => 1,
                _ => 2,
            };
            if k != kind && !run.is_empty() {
                let text = std::mem::take(&mut run);
                spans.push(match kind {
                    1 => Span::styled(text, solid),
                    2 => Span::styled(text, edge),
                    _ => Span::raw(text),
                });
            }
            kind = k;
            run.push(c);
        }
        if !run.is_empty() {
            spans.push(match kind {
                1 => Span::styled(run, solid),
                2 => Span::styled(run, edge),
                _ => Span::raw(run),
            });
        }
        Line::from(spans)
    })
    .collect()
}
/// The title lines for `width` columns. Always one horizontal title:
/// - outlined 6-row face (Unicode, ≥ 91 columns, tall terminals);
/// - plain 5-row block face (`#` with ASCII borders);
/// - one spaced line, then the bare words, on narrow or short terminals.
pub fn title_lines(app: &App, width: u16, tall: bool) -> Vec<Line<'static>> {
    let style = app.theme.accent().add_modifier(Modifier::BOLD);
    if tall && !app.theme.ascii && width >= title_width() {
        two_tone(app, big_title().iter().cloned())
    } else if tall && width >= char_width(&TITLE) {
        TITLE
            .iter()
            .map(|l| {
                let text = if app.theme.ascii {
                    l.replace('█', "#")
                } else {
                    (*l).to_owned()
                };
                Line::styled(text, style)
            })
            .collect()
    } else if width >= 23 {
        vec![Line::styled("T U I   L A U N C H E R", style)]
    } else {
        vec![Line::styled(TITLE_TEXT, style)]
    }
}
/// The subtitle, letter-spaced (`A  l i g h t …`) and bold when it fits: a
/// terminal cannot enlarge one line's font, so tracking and weight make it
/// read larger. Plain bold text otherwise.
fn subtitle_line(app: &App, width: u16) -> Line<'static> {
    let text = t("home.subtitle");
    let style = app.theme.text().add_modifier(Modifier::BOLD);
    let spaced = text
        .split_whitespace()
        .map(|w| {
            let mut out = String::with_capacity(w.len() * 2);
            for (i, c) in w.chars().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                out.push(c);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("   ");
    if Span::raw(spaced.as_str()).width() <= usize::from(width) {
        Line::styled(spaced, style)
    } else {
        Line::styled(
            draw::fit(text, usize::from(width)).trim_end().to_owned(),
            style,
        )
    }
}

/// Write the title cells directly: the glyphs are single-cell characters,
/// so the per-frame grapheme segmentation of a Paragraph is unnecessary.
fn paint_title(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    let buf = f.buffer_mut();
    // One left edge for the whole block, so its rows stay aligned.
    let widest = lines
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.chars().count())
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0);
    let left = area.x + area.width.saturating_sub(widest as u16) / 2;
    for (row, line) in lines.iter().enumerate() {
        let y = area.y + row as u16;
        if y >= area.y + area.height {
            break;
        }
        let mut x = left;
        for span in &line.spans {
            let style = line.style.patch(span.style);
            for c in span.content.chars() {
                if x >= area.x + area.width {
                    break;
                }
                if c != ' ' {
                    buf[(x, y)].set_char(c).set_style(style);
                }
                x += 1;
            }
        }
    }
}

impl App {
    /// Indexes into `instances` shown on Home: filtered by the search
    /// (name, id, version, loader or group), favorites first, then groups
    /// (named groups by name, ungrouped last), then the sort mode. Every
    /// instance matching the filter is listed.
    pub fn home_rows(&self) -> Vec<usize> {
        use super::organize::SortMode;
        use std::cmp::Ordering;
        let q = self.home_query.text().trim().to_lowercase();
        let org = &self.org;
        let mut rows: Vec<usize> = self
            .instances
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                q.is_empty() || {
                    let loader = i
                        .loader
                        .as_ref()
                        .map_or("vanilla".to_owned(), |(k, v)| format!("{k} {v}"));
                    let group = org.groups.get(&i.id).cloned().unwrap_or_default();
                    [&i.name, &i.id, &i.minecraft, &loader, &group]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&q))
                }
            })
            .map(|(n, _)| n)
            .collect();
        // Sort keys computed once per row (no allocation per comparison;
        // Home asks for its rows several times per frame).
        struct Key {
            fav: bool,
            group: Option<String>,
            name: String,
            loader: String,
            version: Vec<super::organize::Part>,
            pos: usize,
        }
        let pos: std::collections::HashMap<&str, usize> = org
            .order
            .iter()
            .enumerate()
            .map(|(n, id)| (id.as_str(), n))
            .collect();
        let mut keys: Vec<Option<Key>> = (0..self.instances.len()).map(|_| None).collect();
        for &n in &rows {
            let i = &self.instances[n];
            keys[n] = Some(Key {
                fav: org.favorites.contains(&i.id),
                group: org.groups.get(&i.id).map(|g| g.to_lowercase()),
                name: i.name.to_lowercase(),
                loader: if org.sort == SortMode::Loader {
                    loader_text(i).to_lowercase()
                } else {
                    String::new()
                },
                version: if org.sort == SortMode::Version {
                    super::organize::natural_key(&i.minecraft)
                } else {
                    Vec::new()
                },
                pos: pos.get(i.id.as_str()).copied().unwrap_or(usize::MAX),
            });
        }
        rows.sort_by(|&a, &b| {
            let (x, y) = (&self.instances[a], &self.instances[b]);
            let (Some(kx), Some(ky)) = (&keys[a], &keys[b]) else {
                return Ordering::Equal;
            };
            let fav = ky.fav.cmp(&kx.fav);
            let group = match (&kx.group, &ky.group) {
                (Some(g), Some(h)) => g.cmp(h),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            };
            let mode = match org.sort {
                SortMode::Name => Ordering::Equal,
                SortMode::Manual => kx.pos.cmp(&ky.pos),
                SortMode::Version => ky.version.cmp(&kx.version),
                SortMode::Loader => kx.loader.cmp(&ky.loader),
                SortMode::LastPlayed => y.last_played_ms.cmp(&x.last_played_ms),
                SortMode::Playtime => y.playtime_ms.cmp(&x.playtime_ms),
                SortMode::Created => y.created_unix.cmp(&x.created_unix),
            };
            fav.then(group)
                .then(mode)
                .then_with(|| kx.name.cmp(&ky.name))
                .then_with(|| x.id.cmp(&y.id))
        });
        rows
    }
    /// Apply an organization change: to the file (merged with other
    /// launchers' changes) when it is writable, else for this session.
    pub(super) fn organize(&mut self, change: impl FnOnce(&mut super::organize::Organization)) {
        match self.org_path.clone() {
            Some(path) => match super::organize::update(&path, change) {
                Ok(org) => self.org = org,
                Err(e) => self.note(Level::Error, format!("{}: {e}", t("home.org_not_saved"))),
            },
            None => change(&mut self.org),
        }
    }
    /// The instance highlighted on Home (None on the Create entry).
    fn home_selected_id(&self) -> Option<String> {
        self.home_rows()
            .get(self.home_nav.selected)
            .map(|&i| self.instances[i].id.clone())
    }
    /// Keep the highlight on `id` after the order changed.
    fn home_follow(&mut self, id: &str) {
        if let Some(p) = self
            .home_rows()
            .iter()
            .position(|&i| self.instances[i].id == id)
        {
            self.home_nav.selected = p;
        }
    }
    /// Move the highlighted instance one place (switches to manual order,
    /// starting from the order shown).
    fn home_move(&mut self, down: bool) {
        let Some(id) = self.home_selected_id() else {
            return;
        };
        let shown: Vec<String> = self
            .home_rows()
            .iter()
            .map(|&i| self.instances[i].id.clone())
            .collect();
        self.organize(|o| {
            let mut order = shown.clone();
            // Instances hidden by the filter keep their relative place.
            for x in &o.order {
                if !order.contains(x) {
                    order.push(x.clone());
                }
            }
            if let Some(p) = order.iter().position(|x| *x == id) {
                let q = if down { p + 1 } else { p.wrapping_sub(1) };
                if q < shown.len() {
                    order.swap(p, q);
                }
            }
            o.order = order;
            o.sort = super::organize::SortMode::Manual;
        });
        self.home_follow(&id);
    }
    /// Activate Home entry `pos` (an instance, or the final Create entry).
    pub fn home_activate(&mut self, pos: usize) {
        let rows = self.home_rows();
        match rows.get(pos) {
            Some(&i) => {
                let id = self.instances[i].id.clone();
                self.enter_workspace(&id);
            }
            None => self.open_create_screen(),
        }
    }
    pub(super) fn home_key(&mut self, k: KeyEvent) {
        if self.home_typing {
            let q = &mut self.home_query;
            match k.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Down | KeyCode::Up => {
                    self.home_typing = false;
                }
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => q.insert(c),
                KeyCode::Backspace => q.backspace(),
                KeyCode::Delete => q.delete(),
                KeyCode::Left => q.left(),
                KeyCode::Right => q.right(),
                _ => {}
            }
            self.home_nav = ListNav::default();
            return;
        }
        let Some(k) = self.bindings.translate("home", k) else {
            return;
        };
        let len = self.home_rows().len() + 1;
        if App::nav_key(&mut self.home_nav, len, &k) {
            return;
        }
        match k.code {
            KeyCode::Enter => self.home_activate(self.home_nav.selected),
            KeyCode::Char('o') => {
                let id = self.home_selected_id();
                self.organize(|o| o.sort = o.sort.next());
                if let Some(id) = id {
                    self.home_follow(&id);
                }
                let mode = t(self.org.sort.key());
                self.note(Level::Info, tf("home.sorted_by", &[("mode", &mode)]));
            }
            KeyCode::Char('f') => {
                if let Some(id) = self.home_selected_id() {
                    self.organize(|o| {
                        if !o.favorites.remove(&id) {
                            o.favorites.insert(id.clone());
                        }
                    });
                    self.home_follow(&id);
                }
            }
            KeyCode::Char('i') => {
                if let Some(id) = self.home_selected_id() {
                    self.organize(|o| {
                        let next = o.icons.get(&id).map_or(0, |i| usize::from(*i) + 1);
                        if next >= super::organize::ICONS.len() {
                            o.icons.remove(&id);
                        } else if let Ok(n) = u8::try_from(next) {
                            o.icons.insert(id.clone(), n);
                        }
                    });
                }
            }
            KeyCode::Char('m') => {
                if let Some(id) = self.home_selected_id() {
                    let current = self.org.groups.get(&id).cloned().unwrap_or_default();
                    self.input(
                        t("home.group_title"),
                        t("home.group_prompt"),
                        &current,
                        super::InputFor::Group(id),
                    );
                }
            }
            KeyCode::Char('b') => self.open_bug_report(Default::default()),
            KeyCode::Char('K') => self.home_move(false),
            KeyCode::Char('J') => self.home_move(true),
            KeyCode::Char('n') => self.open_create_screen(),
            KeyCode::Char('s') => self.open_settings(0),
            KeyCode::Char('a') => self.open_about(),
            KeyCode::Char('t') => self.open_global_tasks(),
            KeyCode::Char('/') => self.home_typing = true,
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
            KeyCode::F(5) => self.refresh_instances(),
            KeyCode::Char('r') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.refresh_instances()
            }
            KeyCode::Esc if !self.home_query.text().is_empty() => {
                self.home_query = Default::default();
                self.home_nav = ListNav::default();
            }
            _ => {}
        }
    }
    pub(super) fn home_click(&mut self, x: u16, y: u16) {
        if let Some((_, pos)) = self
            .hit
            .home
            .iter()
            .find(|(r, _)| draw::contains(*r, x, y))
            .copied()
        {
            // A click selects; a click on the selected entry opens it.
            if self.home_nav.selected == pos {
                self.home_activate(pos);
            } else {
                self.home_nav.selected = pos;
            }
        }
    }
}

/// Status of an instance as one word and its style.
pub fn status(app: &App, i: &super::InstanceRow) -> (&'static str, ratatui::style::Style) {
    if i.running {
        (t("status.running"), app.theme.ok())
    } else if !i.prepared {
        (t("status.not_prepared"), app.theme.warn())
    } else if i.damaged.is_some_and(|d| d > 0) {
        (t("status.damaged"), app.theme.error())
    } else {
        (t("status.ready"), app.theme.ok())
    }
}
pub fn loader_text(i: &super::InstanceRow) -> String {
    i.loader
        .as_ref()
        .map_or(t("loader.vanilla").to_owned(), |(k, v)| {
            if v.is_empty() {
                k.to_string()
            } else {
                format!("{k} {v}")
            }
        })
}

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let tall = area.height >= 24;
    let title = title_lines(app, area.width.saturating_sub(2), tall);
    let title_h = title.len() as u16;
    // User-visible work only (silent list refreshes are not "tasks").
    let running = app
        .tasks
        .iter()
        .filter(|t| {
            !t.silent
                && matches!(
                    t.state,
                    super::TaskState::Running | super::TaskState::Pausing
                )
        })
        .count();
    // Vertical composition: [title, gap, subtitle, gap, instance card],
    // centered in the space above the footer (keys, task line, note).
    let (mut gap_title, mut gap_card) = match area.height {
        34.. => (2, 2),
        24.. => (1, 2),
        _ => (1, 1),
    };
    let [stack, footer, tasks, note] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    // Very short terminals: the gaps, then the subtitle, give way so the
    // card keeps at least three entry rows.
    let mut sub_h = 1;
    while stack.height < title_h + gap_title + sub_h + gap_card + 5
        && gap_title + sub_h + gap_card > 0
    {
        if gap_card > 0 {
            gap_card -= 1;
        } else if gap_title > 0 {
            gap_title -= 1;
        } else {
            sub_h = 0;
        }
    }
    let head_h = title_h + gap_title + sub_h + gap_card;
    let card_w = area.width.saturating_sub(2).min(76);
    let card_max = stack.height.saturating_sub(head_h);
    let card = card_height(app, card_max);
    let card_h = card.height;
    let free = stack.height.saturating_sub(head_h + card_h);
    let top = stack.y + free / 2;
    paint_title(
        f,
        Rect {
            y: top,
            height: title_h.min(stack.height),
            ..stack
        },
        title,
    );
    let sub_y = top + title_h + gap_title;
    if sub_h > 0 && sub_y < stack.y + stack.height {
        f.render_widget(
            Paragraph::new(subtitle_line(app, area.width.saturating_sub(2)))
                .alignment(Alignment::Center),
            Rect {
                y: sub_y,
                height: 1,
                ..stack
            },
        );
    }
    let card_y = sub_y + sub_h + gap_card;
    draw_card(
        f,
        app,
        Rect {
            x: area.x + area.width.saturating_sub(card_w) / 2,
            y: card_y.min(stack.y + stack.height),
            width: card_w,
            height: card_h.min((stack.y + stack.height).saturating_sub(card_y)),
        },
        card,
    );
    // Footer: the main global actions (also mouse-free: all are keys).
    let mut keys = vec![
        ("S", t("home.key_settings")),
        ("A", t("home.key_about")),
        ("N", t("home.key_new")),
        ("/", t("home.key_search")),
        ("?", t("home.key_help")),
        ("Q", t("home.key_quit")),
    ];
    // Shown where it fits; always in the help overlay.
    if area.width >= 100 {
        keys.insert(5, ("B", t("home.key_report")));
    }
    let mut spans = Vec::new();
    for (i, (k, label)) in keys.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(format!("[{k}]"), app.theme.accent()));
        spans.push(Span::styled(format!(" {label}"), app.theme.dim()));
    }
    f.render_widget(
        Paragraph::new(vec![Line::raw(""), Line::from(spans)]).alignment(Alignment::Center),
        footer,
    );
    let mut task_line = vec![Span::styled(t("home.login_disabled"), app.theme.dim())];
    if running > 0 {
        task_line.insert(
            0,
            Span::styled(
                format!(
                    "● {}  [T] {}   ",
                    tn("home.tasks_running", running as u64, &[]),
                    t("home.view_tasks")
                ),
                app.theme.warn(),
            ),
        );
    }
    f.render_widget(
        Paragraph::new(Line::from(task_line)).alignment(Alignment::Center),
        tasks,
    );
    if let Some(n) = app.notes.back() {
        let style = match n.level {
            Level::Info => app.theme.dim(),
            Level::Ok => app.theme.ok(),
            Level::Warn => app.theme.warn(),
            Level::Error => app.theme.error(),
        };
        f.render_widget(
            Paragraph::new(Line::styled(
                draw::fit(&n.text, usize::from(area.width)),
                style,
            ))
            .alignment(Alignment::Center),
            note,
        );
    }
}

/// Vertical geometry of the instance card for at most `max` rows.
#[derive(Clone, Copy)]
struct Card {
    height: u16,
    /// Blank rows inside the border, above and below the list.
    pad: u16,
    /// A divider row above "+ Create instance" (when instances are listed).
    divider: bool,
}
/// The card hugs its entries (borders, rows, divider) up to `max` rows.
/// Inner padding is added only when everything still fits without paging;
/// a paged card holds whole entries only.
fn card_height(app: &App, max: u16) -> Card {
    let total = app.home_rows().len() + 1;
    let rows = u16::try_from(total).unwrap_or(u16::MAX);
    let inner_max = max.saturating_sub(2);
    let rh = draw::row_height(app, inner_max.saturating_sub(1), total);
    let want = rows.saturating_mul(rh).saturating_add(u16::from(total > 1));
    // The divider is shown only when every entry fits (no paging).
    let (inner, pad, divider) = if want + 2 <= inner_max {
        (want, 1, total > 1)
    } else if want <= inner_max {
        (want, 0, total > 1)
    } else {
        ((inner_max / rh).max(1) * rh, 0, false)
    };
    Card {
        height: (inner.max(1) + 2 + 2 * pad).min(max),
        pad,
        divider,
    }
}
/// The instance card: a rounded panel (ASCII `+-|` with ASCII borders)
/// titled "Your instances" (or the filter), padded, with the list inside
/// and the page position in its lower border.
fn draw_card(f: &mut Frame, app: &mut App, area: Rect, card: Card) {
    if area.height < 3 || area.width < 8 {
        return;
    }
    let heading = if app.home_typing || !app.home_query.text().is_empty() {
        Line::from(vec![
            Span::styled(format!(" {} ", t("home.filter")), app.theme.dim()),
            Span::styled(app.home_query.text().to_owned(), app.theme.text()),
            Span::styled(if app.home_typing { "▏ " } else { " " }, app.theme.accent()),
        ])
    } else {
        Line::from(vec![
            Span::styled(format!(" {} ", t("home.your_instances")), app.theme.title()),
            Span::styled(format!("· {} ", t(app.org.sort.key())), app.theme.dim()),
        ])
    };
    let pad_h = if area.width >= 50 { 2 } else { 1 };
    let inner = Rect {
        x: area.x + 1 + pad_h,
        y: area.y + 1 + card.pad,
        width: area.width.saturating_sub(2 + 2 * pad_h),
        height: area.height.saturating_sub(2 + 2 * card.pad),
    };
    let page = draw_list(f, app, inner, card.divider);
    let mut block = ratatui::widgets::Block::bordered()
        .border_set(app.theme.border_set())
        .border_style(app.theme.border(true))
        .title(heading);
    if let Some(label) = page {
        block = block.title_bottom(Line::styled(label, app.theme.dim()).right_aligned());
    }
    f.render_widget(block, area);
}

/// Render the visible entries in `area`; returns the page position label
/// when the entries do not all fit.
fn draw_list(f: &mut Frame, app: &mut App, area: Rect, divider: bool) -> Option<String> {
    let rows = app.home_rows();
    let total = rows.len() + 1; // + Create instance
    let compact_cols = area.width < 44;
    // Only the visible window is built (large lists stay cheap per frame).
    let list_h = area.height.saturating_sub(u16::from(divider)).max(1);
    let rh = draw::row_height(app, list_h, total);
    app.hit.row_height = rh;
    let per_page = usize::from(list_h / rh).max(1);
    app.home_nav.clamp(total);
    let offset = app.home_nav.scroll(per_page);
    let mut items: Vec<Item> = rows
        .iter()
        .skip(offset)
        .take(per_page)
        .map(|&n| {
            let i = &app.instances[n];
            let (word, style) = status(app, i);
            let org = &app.org;
            // Icon (built-in glyphs only), favorite mark, group tag.
            let icon = org
                .icons
                .get(&i.id)
                .and_then(|n| super::organize::ICONS.get(usize::from(*n)));
            let icon_style = [
                app.theme.accent(),
                app.theme.ok(),
                app.theme.warn(),
                app.theme.error(),
            ][org.icons.get(&i.id).map_or(0, |n| usize::from(*n) % 4)];
            let fav = org.favorites.contains(&i.id);
            let group = org
                .groups
                .get(&i.id)
                .map(|g| super::organize::safe(g).into_owned());
            let prefix_w = usize::from(icon.is_some()) * 2 + usize::from(fav) * 2;
            let group_w = group
                .as_ref()
                .map_or(0, |g| Span::raw(g.as_str()).width() + 3);
            let name_w = usize::from(area.width)
                .saturating_sub(word.chars().count() + 10 + prefix_w + group_w);
            let mut main = Vec::new();
            if let Some((u, a)) = icon {
                main.push(Span::styled(
                    format!("{} ", if app.theme.ascii { a } else { u }),
                    icon_style,
                ));
            }
            if fav {
                main.push(Span::styled(
                    if app.theme.ascii { "* " } else { "★ " },
                    app.theme.warn(),
                ));
            }
            if let Some(g) = &group {
                main.push(Span::styled(format!("[{g}] "), app.theme.dim()));
            }
            main.push(Span::styled(
                draw::fit(&super::organize::safe(&i.name), name_w),
                app.theme.text().add_modifier(Modifier::BOLD),
            ));
            main.push(Span::styled(format!(" {word}"), style));
            if !i.warnings.is_empty() {
                main.push(Span::styled(" [!]", app.theme.warn()));
            }
            let mut sub = vec![Span::raw(tf(
                "home.version_line",
                &[("version", &i.minecraft), ("loader", &loader_text(i))],
            ))];
            if let Some(w) = i.warnings.first() {
                sub.push(Span::styled(
                    format!(" · {}", draw::fit(w, 28)),
                    app.theme.warn(),
                ));
            } else if let Some(m) = &i.modpack
                && !compact_cols
            {
                sub.push(Span::raw(format!(" · {}", draw::fit(m, 24))));
            }
            // Compact density: one line with the version inline.
            if app.theme.density == super::theme::Density::Compact {
                main.insert(
                    1,
                    Span::styled(
                        format!(" {} · {}", i.minecraft, loader_text(i)),
                        app.theme.dim(),
                    ),
                );
            }
            Item::new(Line::from(main), Line::from(sub))
        })
        .collect();
    if offset + items.len() < total && items.len() < per_page {
        items.push(Item::new(
            Line::styled(format!("+ {}", t("home.create")), app.theme.accent()),
            Line::styled(
                draw::fit(
                    if rows.is_empty() && !app.instances.is_empty() {
                        t("home.no_match")
                    } else if app.instances.is_empty() {
                        t("home.first_instance")
                    } else {
                        t("home.create_hint")
                    },
                    usize::from(area.width.saturating_sub(6)),
                ),
                app.theme.dim(),
            ),
        ));
    }
    let selected = app.home_nav.selected;
    draw::PAGE_ITEMS.set(per_page);
    let marker = app.theme.marker();
    let mut y = area.y;
    for (pos, item) in items
        .into_iter()
        .enumerate()
        .map(|(i, it)| (i + offset, it))
    {
        if y >= area.y + area.height {
            break;
        }
        // "+ Create instance" closes the card below a light divider.
        if divider && pos + 1 == total && pos > offset {
            let rule = if app.theme.ascii { "-" } else { "─" };
            f.render_widget(
                Paragraph::new(rule.repeat(usize::from(area.width))).style(app.theme.dim()),
                Rect {
                    y,
                    height: 1,
                    ..area
                },
            );
            y += 1;
            if y >= area.y + area.height {
                break;
            }
        }
        let on = pos == selected;
        let style = if on {
            app.theme.selected()
        } else {
            ratatui::style::Style::default()
        };
        let row = Rect {
            x: area.x,
            y,
            width: area.width,
            height: rh.min(area.y + area.height - y),
        };
        app.hit.home.push((row, pos));
        let mut lines = Vec::with_capacity(usize::from(rh));
        let mut main = vec![Span::raw(if on {
            format!(" {marker} ")
        } else {
            "   ".into()
        })];
        main.extend(item.main.spans);
        lines.push(Line::from(main).style(style));
        if rh >= 2 {
            let mut sub = vec![Span::raw("     ")];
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
        f.render_widget(Paragraph::new(lines), row);
        y += rh;
        if y >= area.y + area.height {
            break;
        }
    }
    (total > per_page).then(|| {
        format!(
            " {}–{} / {total} ",
            offset + 1,
            (offset + per_page).min(total)
        )
    })
}
