//! TUI: the interactive batch review — the one installation preview of a
//! selection, with its blocking problems, pre-release exceptions and the
//! actions that resolve them. Nothing is downloaded until `y` (or `A`).
//!
//! Keys: ↑↓/PgUp/PgDn/Home/End move · `/` filters rows · Space approves the
//! highlighted pre-release · `A` approves every shown pre-release and
//! installs (one explicit action) · `y`/Enter installs a valid plan · `e`
//! allows a restricted project once · `p` changes the policy for this
//! batch · `x` removes the highlighted project from the selection · `v`
//! chooses its exact version · `n`/Esc cancels.
#![allow(clippy::wildcard_imports)]
use super::*;
use ratatui::{Frame, layout::Rect};
use std::collections::BTreeSet;
use tui_mc_core::content::{Allowance, Approval, ConflictKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Dim,
    Warn,
    Error,
    Ok,
    Header,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    None,
    Item { plan: usize, item: usize },
    Conflict { report: usize, diag: usize },
}
#[derive(Debug, Clone)]
pub struct Row {
    pub text: String,
    pub sub: Option<String>,
    pub tone: Tone,
    pub target: Target,
}

pub struct Review {
    pub out: work::BatchOutcome,
    pub rows: Vec<Row>,
    /// Indexes into `rows` matching the filter.
    pub shown: Vec<usize>,
    pub nav: ListNav,
    pub filter: TextInput,
    pub filtering: bool,
    /// Approved pre-release version ids (pending exceptions only).
    pub approved: BTreeSet<String>,
}

impl Review {
    pub fn new(out: work::BatchOutcome) -> Self {
        let mut r = Self {
            out,
            rows: Vec::new(),
            shown: Vec::new(),
            nav: ListNav::default(),
            filter: TextInput::default(),
            filtering: false,
            approved: BTreeSet::new(),
        };
        r.rebuild();
        r
    }
    pub fn pending(&self) -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        for (p, plan) in self.out.plans.iter().enumerate() {
            for (i, item) in plan.items.iter().enumerate() {
                if item.approval == Approval::Required {
                    v.push((p, i));
                }
            }
        }
        v
    }
    pub fn unapproved(&self) -> usize {
        self.pending()
            .iter()
            .filter(|(p, i)| {
                !self
                    .approved
                    .contains(&self.out.plans[*p].items[*i].version_id)
            })
            .count()
    }
    pub fn blocking(&self) -> usize {
        self.out.conflicts.iter().map(|c| c.diagnostics.len()).sum()
    }
    pub fn files(&self) -> (usize, u64) {
        (
            self.out.plans.iter().map(|p| p.download_files).sum(),
            self.out.plans.iter().map(|p| p.download_bytes).sum(),
        )
    }
    /// The row model: summary, blocking problems, then each kind's plan.
    pub fn rebuild(&mut self) {
        let mut rows = Vec::new();
        let (files, bytes) = self.files();
        let push = |rows: &mut Vec<Row>, text: String, sub: Option<String>, tone, target| {
            rows.push(Row {
                text,
                sub,
                tone,
                target,
            })
        };
        let blocking = self.blocking();
        let unapproved = self.unapproved();
        push(
            &mut rows,
            i18n::tf(
                "review.summary",
                &[
                    ("n", &self.out.ids.len()),
                    ("id", &self.out.instance),
                    ("policy", &self.out.policy.label()),
                    ("files", &files),
                    ("size", &mib(bytes)),
                ],
            ),
            Some(if blocking > 0 {
                i18n::tf("review.blocking", &[("n", &blocking)])
            } else if unapproved > 0 {
                i18n::tf("review.unapproved", &[("n", &unapproved)])
            } else {
                i18n::t("review.ready").into()
            }),
            if blocking > 0 {
                Tone::Error
            } else if unapproved > 0 {
                Tone::Warn
            } else {
                Tone::Ok
            },
            Target::None,
        );
        for (ri, report) in self.out.conflicts.iter().enumerate() {
            push(
                &mut rows,
                i18n::tf(
                    "review.blocking_header",
                    &[
                        ("kind", &report.kind.label()),
                        ("n", &report.diagnostics.len()),
                        (
                            "more",
                            &if report.complete {
                                ""
                            } else {
                                i18n::t("review.stopped_early")
                            },
                        ),
                    ],
                ),
                None,
                Tone::Header,
                Target::None,
            );
            for (di, d) in report.diagnostics.iter().enumerate() {
                let mut sub = d.detail.clone();
                if !d.related.is_empty() {
                    sub.push_str(&i18n::tf("review.also", &[("list", &d.related.join(", "))]));
                }
                if let Some(a) = d.actions.first() {
                    sub.push_str(&i18n::tf("review.fix", &[("action", a)]));
                }
                if d.kind == ConflictKind::ChannelRestricted {
                    sub.push_str(i18n::t("review.allow_once_hint"));
                }
                push(
                    &mut rows,
                    format!("✗ {}: {}", d.kind.label(), d.project),
                    Some(sub),
                    Tone::Error,
                    Target::Conflict {
                        report: ri,
                        diag: di,
                    },
                );
            }
        }
        for (pi, plan) in self.out.plans.iter().enumerate() {
            push(
                &mut rows,
                i18n::tf(
                    "review.plan_header",
                    &[
                        ("kind", &plan.kind.label()),
                        ("files", &plan.download_files),
                        ("size", &mib(plan.download_bytes)),
                    ],
                ),
                None,
                Tone::Header,
                Target::None,
            );
            for (ii, i) in plan.items.iter().enumerate() {
                let (mark, tone) = match i.approval {
                    Approval::Required if self.approved.contains(&i.version_id) => {
                        (i18n::t("review.approved"), Tone::Ok)
                    }
                    Approval::Required => (i18n::t("review.needs_approval"), Tone::Warn),
                    Approval::Allowance => (i18n::t("review.one_time_exception"), Tone::Normal),
                    Approval::Rule => (i18n::t("review.allowed_by_rule"), Tone::Normal),
                    Approval::UserChosen if i.channel_exception => {
                        (i18n::t("review.exact_choice"), Tone::Normal)
                    }
                    _ => ("", Tone::Normal),
                };
                let title = if i.title.is_empty() {
                    &i.slug
                } else {
                    &i.title
                };
                let mut sub = i.reason.clone();
                if !i.required_by.is_empty() && !i.reason.contains(&i.required_by[0]) {
                    sub.push_str(&i18n::tf(
                        "review.required_by",
                        &[("list", &i.required_by.join(", "))],
                    ));
                }
                sub.push_str(&format!(" · {}", mib(i.file.size)));
                push(
                    &mut rows,
                    format!(
                        "{:?} {title} {} [{}]{}{}{}",
                        i.action,
                        i.version_number,
                        i.version_type,
                        i.previous
                            .as_ref()
                            .map(|p| i18n::tf(
                                "review.replacing",
                                &[("version", &p.version_number)]
                            ))
                            .unwrap_or_default(),
                        if i.dependency {
                            i18n::t("review.dependency")
                        } else {
                            ""
                        },
                        if mark.is_empty() {
                            String::new()
                        } else {
                            format!(" · {mark}")
                        }
                    ),
                    Some(sub),
                    tone,
                    Target::Item { plan: pi, item: ii },
                );
            }
            for a in &plan.already_installed {
                push(
                    &mut rows,
                    i18n::tf("review.already_installed", &[("name", a)]),
                    None,
                    Tone::Dim,
                    Target::None,
                );
            }
            for u in &plan.up_to_date {
                push(
                    &mut rows,
                    i18n::tf("review.kept", &[("name", u)]),
                    None,
                    Tone::Dim,
                    Target::None,
                );
            }
            for o in &plan.optional {
                push(
                    &mut rows,
                    i18n::tf(
                        if o.installed {
                            "review.optional_installed"
                        } else {
                            "review.optional_not_installed"
                        },
                        &[("name", &o.title), ("by", &o.wanted_by)],
                    ),
                    None,
                    Tone::Dim,
                    Target::None,
                );
            }
            for n in &plan.notes {
                push(
                    &mut rows,
                    i18n::tf("review.note", &[("text", n)]),
                    None,
                    Tone::Dim,
                    Target::None,
                );
            }
        }
        self.rows = rows;
        self.refilter();
    }
    pub fn refilter(&mut self) {
        let q = self.filter.text().to_lowercase();
        self.shown = self
            .rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                *i == 0
                    || q.is_empty()
                    || r.text.to_lowercase().contains(&q)
                    || r.sub
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        self.nav.clamp(self.shown.len());
    }
    pub fn target(&self) -> Target {
        self.shown
            .get(self.nav.selected)
            .map_or(Target::None, |i| self.rows[*i].target)
    }
    /// The selected project id behind the highlighted row, if it is one the
    /// user selected (not a dependency).
    fn selected_project(&self) -> Option<String> {
        let id = match self.target() {
            Target::Item { plan, item } => self.out.plans[plan].items[item].project_id.clone(),
            Target::Conflict { report, diag } => self.out.conflicts[report].diagnostics[diag]
                .project_id
                .clone()?,
            Target::None => return None,
        };
        self.out.ids.contains(&id).then_some(id)
    }
}

impl App {
    /// Open the review of a planned selection (plans and conflicts together).
    pub(super) fn open_review(&mut self, out: work::BatchOutcome) {
        let all_installed = out.conflicts.is_empty()
            && !out.plans.is_empty()
            && out.plans.iter().all(|p| p.items.is_empty());
        if all_installed {
            self.batch_busy = None;
            let mut body = vec![i18n::t("review.nothing_to_install").to_owned()];
            for p in &out.plans {
                body.extend(plan_lines(p).into_iter().skip(1));
            }
            self.selection.finish(&out.instance, &out.ids);
            self.show(Dialog::Message {
                title: i18n::t("nav.selection").into(),
                body,
            });
            return;
        }
        self.show(Dialog::Review(Box::new(Review::new(out))));
    }

    pub(super) fn review_key(&mut self, mut r: Box<Review>, k: KeyEvent) {
        if r.filtering {
            match k.code {
                KeyCode::Esc | KeyCode::Enter => r.filtering = false,
                KeyCode::Backspace => r.filter.backspace(),
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                    r.filter.insert(c)
                }
                _ => {}
            }
            r.refilter();
            self.dialog = Some(Dialog::Review(r));
            return;
        }
        let len = r.shown.len();
        let page = usize::from(REVIEW_PAGE.get()).max(1);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => r.nav.up(len),
            KeyCode::Down | KeyCode::Char('j') => r.nav.down(len),
            KeyCode::PageUp => r.nav.page_up(len, page),
            KeyCode::PageDown => r.nav.page_down(len, page),
            KeyCode::Home | KeyCode::Char('g') => r.nav.home(),
            KeyCode::End | KeyCode::Char('G') => r.nav.end(len),
            KeyCode::Char('/') => r.filtering = true,
            KeyCode::Char(' ') => {
                if let Target::Item { plan, item } = r.target() {
                    let i = &r.out.plans[plan].items[item];
                    if i.approval == Approval::Required {
                        let v = i.version_id.clone();
                        if !r.approved.remove(&v) {
                            r.approved.insert(v);
                        }
                        r.rebuild();
                    } else {
                        self.note(Level::Info, i18n::t("review.only_prereleases"));
                    }
                }
            }
            KeyCode::Char('A') => {
                if r.blocking() > 0 {
                    self.note(Level::Warn, i18n::t("review.resolve_first"));
                } else {
                    let all: Vec<String> = r
                        .pending()
                        .iter()
                        .map(|(p, i)| r.out.plans[*p].items[*i].version_id.clone())
                        .collect();
                    r.approved.extend(all);
                    return self.install_reviewed(r);
                }
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                if r.blocking() > 0 {
                    self.note(
                        Level::Warn,
                        i18n::tf("review.blocking_remain", &[("n", &r.blocking())]),
                    );
                } else if r.unapproved() > 0 {
                    self.note(
                        Level::Warn,
                        i18n::tf("review.not_approved", &[("n", &r.unapproved())]),
                    );
                } else {
                    return self.install_reviewed(r);
                }
            }
            KeyCode::Char('e') => {
                if let Target::Conflict { report, diag } = r.target() {
                    let d = &r.out.conflicts[report].diagnostics[diag];
                    if d.kind == ConflictKind::ChannelRestricted
                        && let Some(id) = d.project_id.clone()
                    {
                        let channel = if d.available_channels.iter().any(|c| c == "beta") {
                            ChannelPolicy::Beta
                        } else {
                            ChannelPolicy::Alpha
                        };
                        let name = d.project.clone();
                        let inst = r.out.instance.clone();
                        self.batch_how
                            .entry(inst)
                            .or_default()
                            .allow
                            .push(Allowance {
                                project: id,
                                version: None,
                                channel,
                            });
                        self.note(
                            Level::Info,
                            i18n::tf(
                                "review.exception_added",
                                &[("name", &name), ("channel", &channel.label())],
                            ),
                        );
                        return self.replan(&r);
                    }
                }
                self.note(Level::Info, i18n::t("review.e_applies"));
            }
            KeyCode::Char('p') => {
                let inst = r.out.instance.clone();
                let next = next_policy(r.out.policy);
                self.batch_how.entry(inst).or_default().policy = Some(next);
                self.note(
                    Level::Info,
                    i18n::tf("review.policy_changed", &[("policy", &next.label())]),
                );
                return self.replan(&r);
            }
            KeyCode::Char('x') | KeyCode::Delete => match r.selected_project() {
                Some(id) => {
                    let inst = r.out.instance.clone();
                    self.selection.remove(&inst, &id);
                    self.note(Level::Info, i18n::t("review.removed"));
                    if self.selection.count(&inst) == 0 {
                        self.batch_busy = None;
                        self.batch_how.remove(&inst);
                        return;
                    }
                    return self.replan(&r);
                }
                None => self.note(Level::Info, i18n::t("review.x_removes")),
            },
            KeyCode::Char('v') => match r.selected_project() {
                Some(id) => {
                    self.batch_busy = None;
                    self.tab = Tab::Queue;
                    self.focus = Focus::Main;
                    let inst = r.out.instance.clone();
                    if let Some(pos) = self
                        .selection
                        .items(&inst)
                        .iter()
                        .position(|i| i.project_id == id)
                    {
                        self.queue_nav.selected = pos;
                    }
                    self.note(Level::Info, i18n::t("review.version_hint"));
                    return self.queue_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                }
                None => self.note(Level::Info, i18n::t("review.v_chooses")),
            },
            KeyCode::Char('n') | KeyCode::Esc => {
                self.batch_busy = None;
                // One-time exceptions and the policy override belong to this
                // review only; nothing outlives it.
                self.batch_how.remove(&r.out.instance);
                self.note(
                    Level::Info,
                    i18n::tf("review.not_installed", &[("id", &r.out.instance)]),
                );
                return;
            }
            _ => {}
        }
        self.dialog = Some(Dialog::Review(r));
    }

    /// Plan again for the review's own instance, even when another
    /// workspace is open now (dev.12 review F3: planning only the open one
    /// closed the review silently and kept its one-time exceptions).
    fn replan(&mut self, r: &Review) {
        self.batch_busy = None;
        self.start_batch_for(r.out.instance.clone());
    }

    /// Approve the chosen exceptions on each plan (bound to its exact
    /// fingerprint) and run the batch.
    fn install_reviewed(&mut self, r: Box<Review>) {
        let Review { out, approved, .. } = *r;
        let mut plans = out.plans;
        for plan in &mut plans {
            let mine: Vec<String> = plan
                .pending_exceptions()
                .iter()
                .map(|i| i.version_id.clone())
                .filter(|v| approved.contains(v))
                .collect();
            if !mine.is_empty() {
                plan.approve(mine);
            }
        }
        if let Some(missing) = plans.iter().find_map(|p| p.check_approved().err()) {
            self.batch_busy = None;
            return self.note(Level::Error, missing.to_string());
        }
        self.start_resumable(
            Resume::Batch {
                instance: out.instance,
                plans,
                ids: out.ids,
            },
            false,
        );
    }
}

thread_local! {
    /// Rows per page of the last drawn review (PageUp/PageDown), per thread.
    pub static REVIEW_PAGE: std::cell::Cell<u16> = const { std::cell::Cell::new(10) };
}

/// Draw the review; returns the screen row of each visible list entry
/// (y, first row, rows, shown index) for mouse hits.
pub fn draw(f: &mut Frame, theme: &theme::Theme, r: &Review, area: Rect) -> Vec<(Rect, usize)> {
    use ratatui::{
        style::Modifier,
        text::{Line, Span},
        widgets::{Block, Borders, Clear, Paragraph},
    };
    let w = (area.width * 9 / 10).max(40).min(area.width);
    let h = (area.height * 9 / 10).max(10).min(area.height);
    let rect = Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    };
    f.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(theme.border_set())
        .border_style(theme.border(true))
        .title(Span::styled(
            i18n::tf(
                "review.title",
                &[("id", &r.out.instance), ("policy", &r.out.policy.label())],
            ),
            theme.title(),
        ));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    if inner.height < 3 {
        return Vec::new();
    }
    let footer_h = 2u16;
    let list = Rect {
        height: inner.height - footer_h,
        ..inner
    };
    // Two rows per entry (primary + details) unless the user chose compact
    // or the dialog is short; never blank filler rows.
    let two = theme.density != theme::Density::Compact && list.height >= 8;
    let row_h = |row: &Row| if two && row.sub.is_some() { 2 } else { 1 };
    // Scroll so the selected entry is visible, with as many entries above
    // it as fit (variable-height rows).
    let heights: Vec<u16> = r.shown.iter().map(|i| row_h(&r.rows[*i])).collect();
    let sel = r.nav.selected.min(heights.len().saturating_sub(1));
    let mut start = sel;
    let mut used = heights.get(sel).copied().unwrap_or(1);
    while start > 0 && used + heights[start - 1] <= list.height {
        start -= 1;
        used += heights[start];
    }
    let mut hits = Vec::new();
    let mut y = list.y;
    let mut visible = 0u16;
    let width = usize::from(list.width.saturating_sub(2));
    for (pos, &ri) in r.shown.iter().enumerate().skip(start) {
        let row = &r.rows[ri];
        let hgt = row_h(row);
        if y + hgt > list.y + list.height {
            break;
        }
        let selected = pos == r.nav.selected;
        let style = match row.tone {
            Tone::Normal => theme.text(),
            Tone::Dim => theme.dim(),
            Tone::Warn => theme.warn(),
            Tone::Error => theme.error(),
            Tone::Ok => theme.ok(),
            Tone::Header => theme.accent().add_modifier(Modifier::BOLD),
        };
        let marker = if selected { theme.marker() } else { " " };
        let line = Line::from(vec![
            Span::raw(format!("{marker} ")),
            Span::styled(
                draw::fit(&row.text, width),
                if selected { theme.selected() } else { style },
            ),
        ]);
        let area1 = Rect {
            y,
            height: 1,
            ..list
        };
        f.render_widget(Paragraph::new(line), area1);
        if hgt == 2
            && let Some(sub) = &row.sub
        {
            f.render_widget(
                Paragraph::new(Line::styled(
                    format!("    {}", draw::fit(sub, width.saturating_sub(2))),
                    theme.dim(),
                )),
                Rect {
                    y: y + 1,
                    height: 1,
                    ..list
                },
            );
        }
        hits.push((
            Rect {
                y,
                height: hgt,
                ..list
            },
            pos,
        ));
        y += hgt;
        visible += 1;
    }
    REVIEW_PAGE.set(visible.max(1));
    // Details of the highlighted entry that did not fit, then the keys.
    let detail = r
        .shown
        .get(r.nav.selected)
        .and_then(|i| r.rows[*i].sub.clone())
        .filter(|_| !two)
        .unwrap_or_default();
    let keys = if r.filtering {
        i18n::tf("review.filter", &[("text", &r.filter.text())])
    } else {
        i18n::tf(
            "review.keys",
            &[
                ("from", &if r.shown.is_empty() { 0 } else { start + 1 }),
                ("to", &(start + usize::from(visible))),
                ("total", &r.shown.len()),
            ],
        )
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::styled(draw::fit(&detail, usize::from(inner.width)), theme.dim()),
            Line::styled(draw::fit(&keys, usize::from(inner.width)), theme.dim()),
        ]),
        Rect {
            y: inner.y + inner.height - footer_h,
            height: footer_h,
            ..inner
        },
    );
    hits
}
