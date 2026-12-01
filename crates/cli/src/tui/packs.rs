//! Resource-pack order editor (Mods & content → resource packs → `o`).
//!
//! Staged: nothing is written until the previewed order is applied with
//! one confirmation, through `resourcepacks::set_order` (one atomic
//! `options.txt` edit that keeps every other option, refused if the file
//! changed meanwhile). The active list is shown top-down from the highest
//! priority, like the game's own screen: a pack overrides the packs below
//! it where they provide the same files (Minecraft's documented behaviour;
//! not validated in-game by TUI MC Launcher).
use super::{
    App, Dialog, Level, Output, Pending,
    i18n::{t, tf},
    work,
};
use crate::tui::widgets::ListNav;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tui_mc_core::resourcepacks::{self, Compatibility, Listing};

#[derive(Clone)]
pub struct PackRow {
    pub name: String,
    pub description: String,
    pub compatibility: Compatibility,
    pub problem: Option<String>,
}

pub struct PackOrder {
    pub instance: String,
    /// Highest priority first.
    pub active: Vec<PackRow>,
    pub inactive: Vec<PackRow>,
    /// `resourcePacks` as read (staleness check on apply).
    pub expected: Vec<String>,
    original: Vec<String>,
    pub active_nav: ListNav,
    pub inactive_nav: ListNav,
    pub on_active: bool,
}

impl PackOrder {
    pub fn from_listing(instance: &str, l: Listing) -> Self {
        let row = |p: &resourcepacks::PackInfo| PackRow {
            name: p.name.clone(),
            description: tui_mc_core::shader_settings::sanitize(&p.description),
            compatibility: p.compatibility,
            problem: p.problem.clone(),
        };
        let mut active: Vec<(usize, PackRow)> = l
            .packs
            .iter()
            .filter_map(|p| p.position.map(|i| (i, row(p))))
            .collect();
        active.sort_by_key(|a| std::cmp::Reverse(a.0)); // highest position = highest priority first
        let active: Vec<PackRow> = active.into_iter().map(|(_, r)| r).collect();
        let inactive = l
            .packs
            .iter()
            .filter(|p| p.position.is_none())
            .map(row)
            .collect();
        let original = active.iter().map(|r| r.name.clone()).collect();
        Self {
            instance: instance.to_owned(),
            active,
            inactive,
            expected: l.order,
            original,
            active_nav: ListNav::default(),
            inactive_nav: ListNav::default(),
            on_active: true,
        }
    }
    pub fn names(&self) -> Vec<String> {
        self.active.iter().map(|r| r.name.clone()).collect()
    }
    pub fn changed(&self) -> bool {
        self.names() != self.original
    }
    fn mv(&mut self, to: Option<usize>, delta: isize) {
        let i = self.active_nav.selected;
        if i >= self.active.len() {
            return;
        }
        let target = match to {
            Some(t) => t.min(self.active.len() - 1),
            None => (i as isize + delta).clamp(0, self.active.len() as isize - 1) as usize,
        };
        let r = self.active.remove(i);
        self.active.insert(target, r);
        self.active_nav.selected = target;
    }
    fn toggle(&mut self) {
        if self.on_active {
            if self.active_nav.selected < self.active.len() {
                let r = self.active.remove(self.active_nav.selected);
                self.inactive.push(r);
                self.inactive.sort_by(|a, b| a.name.cmp(&b.name));
                self.active_nav.clamp(self.active.len());
            }
        } else if self.inactive_nav.selected < self.inactive.len() {
            // Enabled packs start at the top (highest priority), as in game.
            let r = self.inactive.remove(self.inactive_nav.selected);
            self.active.insert(0, r);
            self.inactive_nav.clamp(self.inactive.len());
        }
    }
    /// Apply one editing key; returns false when the key is not handled.
    pub fn key(&mut self, k: &KeyEvent) -> bool {
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                self.on_active = !self.on_active
            }
            KeyCode::Up | KeyCode::Char('k') if !shift => {
                if self.on_active {
                    self.active_nav.up(self.active.len())
                } else {
                    self.inactive_nav.up(self.inactive.len())
                }
            }
            KeyCode::Down | KeyCode::Char('j') if !shift => {
                if self.on_active {
                    self.active_nav.down(self.active.len())
                } else {
                    self.inactive_nav.down(self.inactive.len())
                }
            }
            KeyCode::Char('K') if self.on_active => self.mv(None, -1),
            KeyCode::Char('J') if self.on_active => self.mv(None, 1),
            KeyCode::Char('T') if self.on_active => self.mv(Some(0), 0),
            KeyCode::Char('B') if self.on_active => self.mv(Some(usize::MAX), 0),
            KeyCode::Char(' ') | KeyCode::Char('e') => self.toggle(),
            _ => return false,
        }
        true
    }
}

impl App {
    pub(super) fn open_pack_order(&mut self, instance: String) {
        self.spawn(
            tf("task.read_resource_packs", &[("instance", &instance)]),
            Some(instance.clone()),
            false,
            true,
            move |paths, _, c| async move {
                let l = resourcepacks::list(&work::store(&paths)?, &instance, &c)?;
                Ok(Output::PackOrder(instance, Box::new(l)))
            },
        );
    }
    pub(super) fn pack_order_key(&mut self, k: KeyEvent) {
        let Some(k) = self.bindings.translate("packs", k) else {
            return;
        };
        let Some(p) = self.pack_order.as_mut() else {
            return;
        };
        if p.key(&k) {
            return;
        }
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if p.changed() {
                    // Staged changes are never dropped without a question.
                    self.dialog = Some(Dialog::Confirm {
                        title: t("packs.discard_title").into(),
                        body: vec![
                            t("packs.discard_body").into(),
                            t("packs.discard_keys").into(),
                        ],
                        pending: Pending::DiscardPackOrder,
                        danger: true,
                    });
                } else {
                    self.pack_order = None;
                }
            }
            KeyCode::Char('d') => {
                let inst = p.instance.clone();
                self.open_pack_order(inst);
                self.note(Level::Info, t("packs.discarded"));
            }
            KeyCode::Char('a') => {
                let incompatible: Vec<String> = p
                    .active
                    .iter()
                    .filter(|r| {
                        !matches!(
                            r.compatibility,
                            Compatibility::Compatible | Compatibility::Unknown
                        )
                    })
                    .map(|r| format!("{} ({:?})", r.name, r.compatibility))
                    .collect();
                let mut body = vec![tf("packs.apply_order", &[("instance", &p.instance)])];
                body.extend(
                    p.active
                        .iter()
                        .enumerate()
                        .map(|(i, r)| format!("  {}. {}", i + 1, r.name)),
                );
                if p.active.is_empty() {
                    body.push(t("packs.apply_none").into());
                }
                body.push(String::new());
                if !incompatible.is_empty() {
                    body.push(tf(
                        "packs.apply_incompatible",
                        &[("list", &incompatible.join(", "))],
                    ));
                    body.push(t("packs.apply_force").into());
                }
                body.push(t("packs.apply_scope").into());
                let pending = Pending::ApplyPackOrder {
                    instance: p.instance.clone(),
                    active: p.names(),
                    expected: p.expected.clone(),
                    force: !incompatible.is_empty(),
                };
                self.dialog = Some(Dialog::Confirm {
                    title: t("packs.apply_title").into(),
                    body,
                    pending,
                    danger: !incompatible.is_empty(),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn listing() -> Listing {
        let p = |n: &str, pos: Option<usize>| resourcepacks::PackInfo {
            name: n.into(),
            directory: true,
            managed: None,
            position: pos,
            description: n.into(),
            compatibility: Compatibility::Compatible,
            problem: None,
        };
        Listing {
            game_format: None,
            order: vec!["vanilla".into(), "file/A".into(), "file/B".into()],
            packs: vec![p("A", Some(1)), p("B", Some(2)), p("C", None)],
        }
    }
    fn k(c: KeyCode) -> KeyEvent {
        let m = if matches!(c, KeyCode::Char(x) if x.is_ascii_uppercase()) {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        KeyEvent::new(c, m)
    }
    #[test]
    fn staging_moves_and_toggles_without_writing() {
        let mut o = PackOrder::from_listing("i", listing());
        assert_eq!(o.names(), ["B", "A"], "highest priority first");
        assert!(!o.changed());
        o.key(&k(KeyCode::Down));
        o.key(&k(KeyCode::Char('K')));
        assert_eq!(o.names(), ["A", "B"]);
        o.key(&k(KeyCode::Char('B')));
        assert_eq!(o.names(), ["B", "A"]);
        o.key(&k(KeyCode::Right));
        o.key(&k(KeyCode::Char(' ')));
        assert_eq!(o.names(), ["C", "B", "A"], "enabled at the top");
        o.key(&k(KeyCode::Left));
        o.key(&k(KeyCode::Up)); // select C at the top
        o.key(&k(KeyCode::Char('e')));
        assert_eq!(o.names(), ["B", "A"]);
        assert_eq!(o.inactive.len(), 1);
        assert!(!o.changed(), "back to the original");
    }
}
