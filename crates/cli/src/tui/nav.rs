//! Navigation model: an explicit route (Home, an instance workspace, the
//! creation screen, global settings, About, global tasks) instead of
//! independent flags. The workspace operates on one instance, fixed when it
//! is entered (`App::current`); background results keep their own instance
//! ids, so switching instances never redirects running work.
//!
//! Escape, in order: an open dialog or help closes; a text field stops
//! capturing; a nested view (shader editor menu, project details, history,
//! overlays) returns to its parent; unsaved staged changes ask Apply /
//! Discard / Cancel; otherwise the workspace returns to Home.
use super::{App, Dialog, Focus, Level, Pending, Tab, i18n::t};
use tui_mc_core::content::ContentKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Home,
    Workspace,
    Create,
    Settings,
    About,
    /// Every instance's tasks, opened from Home.
    Tasks,
}

/// One entry of the workspace sidebar: a screen, plus the content kind or
/// worlds/servers half it shows (Mods and Resource packs share the content
/// screen; Worlds and Servers share the worlds screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub tab: Tab,
    pub kind: Option<ContentKind>,
    pub servers: bool,
    pub label: &'static str,
}
const fn e(tab: Tab, kind: Option<ContentKind>, servers: bool, label: &'static str) -> Entry {
    Entry {
        tab,
        kind,
        servers,
        label,
    }
}
/// Keys 1–9 and 0 select the first ten; `,` opens instance settings.
pub const ENTRIES: [Entry; 11] = [
    e(Tab::Overview, None, false, "nav.overview"),
    e(Tab::Content, Some(ContentKind::Mod), false, "nav.mods"),
    e(Tab::Browse, None, false, "nav.browse"),
    e(Tab::Shaders, None, false, "nav.shaders"),
    e(
        Tab::Content,
        Some(ContentKind::ResourcePack),
        false,
        "nav.resource_packs",
    ),
    e(Tab::Worlds, None, false, "nav.worlds"),
    e(Tab::Worlds, None, true, "nav.servers"),
    e(Tab::Console, None, false, "nav.console"),
    e(Tab::Tasks, None, false, "nav.tasks"),
    e(Tab::Queue, None, false, "nav.selection"),
    e(Tab::Instance, None, false, "nav.instance_settings"),
];

impl App {
    /// The sidebar entry matching the current screen.
    pub fn entry(&self) -> usize {
        ENTRIES
            .iter()
            .position(|e| {
                e.tab == self.tab
                    && match self.tab {
                        Tab::Content => {
                            e.kind
                                == Some(if self.content_kind == ContentKind::ResourcePack {
                                    ContentKind::ResourcePack
                                } else {
                                    ContentKind::Mod
                                })
                        }
                        Tab::Worlds => e.servers == self.servers_mode,
                        _ => true,
                    }
            })
            .unwrap_or(0)
    }
    pub fn enter_entry(&mut self, i: usize) {
        let Some(e) = ENTRIES.get(i).copied() else {
            return;
        };
        if self.tab_has_unsaved(e.tab) {
            return self.confirm_leave(Pending::LeaveToEntry(i));
        }
        if let Some(k) = e.kind {
            self.content_kind = k;
        }
        if e.tab == Tab::Worlds {
            self.servers_mode = e.servers;
        }
        self.enter_tab(e.tab);
    }

    /// Open the workspace of `id`. Views of another instance are dropped
    /// (they are reloaded for this one); tasks, selections and their
    /// instance ids are untouched.
    pub fn enter_workspace(&mut self, id: &str) {
        if self.current.as_deref() != Some(id) {
            self.content = None;
            self.content_nav = Default::default();
            self.shaders = None;
            self.shader_nav = Default::default();
            self.editor = None;
            self.worlds = None;
            self.worlds_nav = Default::default();
            self.servers_nav = Default::default();
            self.pack_order = None;
            self.datapacks = None;
            self.console = None;
            self.installed = None;
            self.browse.detail = None;
            self.detail_want = None;
            self.queue_nav = Default::default();
            self.overview = None;
            self.current = Some(id.to_owned());
        }
        self.route = Route::Workspace;
        self.focus = Focus::Main;
        self.tasks_all = false;
        self.tab = Tab::Overview;
        self.enter_tab(Tab::Overview);
        self.dirty = true;
    }

    /// Workspace → Home (asks first about staged changes that would be
    /// lost). Running tasks continue.
    pub fn go_home(&mut self) {
        if self.unsaved_edits() > 0 {
            return self.confirm_leave(Pending::LeaveToHome);
        }
        self.leave_workspace_views();
        self.route = Route::Home;
        self.home_select_current();
        self.dirty = true;
    }
    /// Close per-instance overlays when leaving the workspace (their state
    /// is re-read on return).
    pub(super) fn leave_workspace_views(&mut self) {
        self.console = None;
        self.datapacks = None;
        self.text_view = None;
        self.editor = None;
        if self
            .launch_editor
            .as_ref()
            .is_some_and(|e| e.scope != super::launch_ui::Scope::Global)
        {
            self.launch_editor = None;
        }
        self.help = false;
        self.focus = Focus::Main;
        if self.pack_order.as_ref().is_some_and(|p| !p.changed()) {
            self.pack_order = None;
        }
    }
    /// Highlight the instance last opened on Home.
    pub fn home_select_current(&mut self) {
        if let Some(cur) = self.current.clone() {
            let rows = self.home_rows();
            if let Some(p) = rows.iter().position(|&i| self.instances[i].id == cur) {
                self.home_nav.selected = p;
            }
        }
    }

    /// Unsaved shader settings: Apply, Discard or Cancel (stay).
    /// Staged edits that leaving would lose: shader settings and launch
    /// settings (global or instance).
    pub(super) fn unsaved_edits(&self) -> usize {
        self.editor.as_ref().map_or(0, |e| e.staged_count())
            + self.launch_editor.as_ref().map_or(0, |e| e.staged.len())
    }
    /// Leaving the current workspace tab for `to` would lose staged edits.
    pub(super) fn tab_has_unsaved(&self, to: Tab) -> bool {
        (self.tab == Tab::Shaders
            && to != Tab::Shaders
            && self.editor.as_ref().is_some_and(|x| x.dirty()))
            || (self.tab == Tab::Instance
                && to != Tab::Instance
                && self.launch_editor.as_ref().is_some_and(|x| x.dirty()))
    }
    pub(super) fn confirm_leave(&mut self, then: Pending) {
        let n = self.unsaved_edits();
        self.dialog = Some(Dialog::Leave {
            body: vec![
                super::i18n::tn("leave.staged", n as u64, &[]),
                t("leave.question").to_owned(),
            ],
            then: Box::new(then),
        });
    }

    /// Escape on an ordinary workspace screen (no dialog, overlay or text
    /// field active): nested views return to their parent first.
    /// Returns true when handled here.
    pub(super) fn workspace_escape(&mut self) -> bool {
        match self.tab {
            Tab::Shaders if self.editor.is_some() => return false, // editor_key: menu back / leave
            Tab::Tasks if self.hist_view => return false,          // history_key: back to tasks
            Tab::Browse if self.focus == Focus::Detail => {
                self.focus = Focus::Main;
                return true;
            }
            _ => {}
        }
        if self.focus == Focus::Detail {
            self.focus = Focus::Main;
            return true;
        }
        self.go_home();
        true
    }

    /// Global screens reachable from anywhere outside text fields.
    pub fn open_settings(&mut self, category: usize) {
        if self.route == Route::Workspace && self.unsaved_edits() > 0 {
            return self.confirm_leave(Pending::LeaveToSettings(category));
        }
        if self.route == Route::Workspace {
            self.leave_workspace_views();
        }
        self.settings.back = if self.route == Route::Settings {
            self.settings.back
        } else {
            self.route
        };
        self.settings.category = category;
        self.settings.rows_focus = false;
        self.route = Route::Settings;
        self.settings_entered();
        self.dirty = true;
    }
    pub fn open_about(&mut self) {
        if self.route != Route::About {
            self.about_back = self.route;
        }
        self.about_scroll = 0;
        self.route = Route::About;
        self.dirty = true;
    }
    /// About → the screen it was opened from.
    pub fn close_about(&mut self) {
        self.route = match self.about_back {
            Route::About => Route::Home,
            r => r,
        };
        self.dirty = true;
    }
    pub fn open_global_tasks(&mut self) {
        self.route = Route::Tasks;
        self.tasks_all = true;
        self.hist_view = false;
        self.task_nav = Default::default();
        self.dirty = true;
    }
    /// After a leave confirmation: what was asked before the question.
    pub(super) fn continue_leave(&mut self, then: Pending, apply: bool) {
        // Launch settings first: a refused save keeps everything staged.
        if apply && !self.apply_launch_edits() {
            return;
        }
        self.discard_launch_edits();
        if apply && let Some(e) = &self.editor {
            match super::work::apply_shader(&self.paths, e) {
                Ok(n) => self.note(Level::Ok, super::i18n::tn("leave.applied", n as u64, &[])),
                Err(err) => {
                    // Not applied: stay, keep the staged changes.
                    self.note(Level::Error, format!("{}: {err}", t("leave.not_applied")));
                    return;
                }
            }
        }
        if let Some(e) = self.editor.as_mut() {
            e.discard();
        }
        self.editor = None;
        match then {
            Pending::LeaveToHome => self.go_home(),
            Pending::LeaveToSettings(c) => self.open_settings(c),
            Pending::LeaveEditor => {}
            Pending::LeaveToEntry(i) => self.enter_entry(i),
            Pending::CloseSettings => self.close_settings(),
            other => self.run_pending(other),
        }
    }
}
