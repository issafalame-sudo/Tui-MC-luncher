//! TUI: shaders ui (split from mod.rs; behaviour unchanged).
#![allow(clippy::wildcard_imports)]
use super::i18n::{t, tf, tn};
use super::*;

impl App {
    pub(super) fn shaders_key(&mut self, k: KeyEvent) {
        let len = self.shaders.as_ref().map_or(0, |s| s.packs.len());
        if Self::nav_key(&mut self.shader_nav, len, &k) {
            return;
        }
        let Some(view) = &self.shaders else { return };
        let id = view.instance.clone();
        let pack = view
            .packs
            .get(self.shader_nav.selected)
            .map(|p| p.name.clone());
        let select = |app: &mut App, name: Option<String>, on: bool| {
            let i = id.clone();
            app.spawn(
                tf("task.shader_selection", &[("id", &id)]),
                Some(id.clone()),
                false,
                false,
                move |paths, _, _| async move {
                    let store = work::store(&paths)?;
                    let s = tui_mc_core::shaders::select(&store, &i, name.as_deref(), on)?;
                    Ok(Output::Done(super::i18n::tf(
                        "shaders.done.active",
                        &[
                            (
                                "pack",
                                &s.shader_pack
                                    .unwrap_or_else(|| super::i18n::t("shaders.done.none").into()),
                            ),
                            (
                                "state",
                                &if s.enabled {
                                    super::i18n::t("common.on")
                                } else {
                                    super::i18n::t("common.off")
                                },
                            ),
                        ],
                    )))
                },
            );
            // dev.12 review F6: the shader list is invalidated like content.
            app.touches(super::touch::SHADERS);
        };
        match k.code {
            KeyCode::Enter => {
                if let Some(p) = pack {
                    let i = id.clone();
                    self.spawn(
                        tf("task.analyze_shader", &[("p", &p)]),
                        Some(id),
                        false,
                        false,
                        move |paths, _, c| async move {
                            work::open_editor(&paths, &i, &p, &c)
                                .map(|e| Output::Editor(Box::new(e)))
                        },
                    );
                }
            }
            KeyCode::Char('a') => {
                if let Some(p) = pack {
                    select(self, Some(p), true);
                }
            }
            KeyCode::Char('e') => select(self, None, true),
            KeyCode::Char('d') => select(self, None, false),
            _ => {}
        }
    }
    pub(super) fn editor_rows(&self) -> Vec<Row> {
        self.editor
            .as_ref()
            .map(ShaderEditor::rows)
            .unwrap_or_default()
    }
    pub(super) fn editor_key(&mut self, k: KeyEvent) {
        let rows = self.editor_rows();
        let Some(e) = self.editor.as_mut() else {
            return;
        };
        if Self::nav_key(&mut e.nav, rows.len(), &k) {
            return;
        }
        let row = rows.get(e.nav.selected).cloned();
        let setting = match &row {
            Some(Row::Setting { id }) => Some(id.clone()),
            _ => None,
        };
        let mut problem = None;
        match k.code {
            KeyCode::Esc | KeyCode::Backspace => {
                if !e.back() {
                    if e.dirty() {
                        return self.confirm_leave_editor();
                    }
                    self.editor = None;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => match &row {
                Some(Row::Setting { id }) => {
                    let boolean = e.get(id).is_some_and(|s| {
                        s.kind == tui_mc_core::shader_settings::SettingType::Boolean
                    });
                    if boolean {
                        problem = e.step(id, true).err();
                    }
                }
                Some(Row::Profile) => return self.open_profiles(),
                Some(r) => e.enter(r),
                None => {}
            },
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') => {
                if let Some(id) = &setting {
                    problem = e.step(id, true).err();
                }
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') => {
                if let Some(id) = &setting {
                    problem = e.step(id, false).err();
                }
            }
            KeyCode::Char('r') => {
                if let Some(id) = &setting {
                    problem = e.reset(id).err();
                }
            }
            KeyCode::Char('R') => {
                self.dialog = Some(Dialog::Confirm {
                    title: t("shaders.reset_all_title").into(),
                    body: vec![t("shaders.reset_all_body").into()],
                    pending: Pending::ResetAllShader,
                    danger: false,
                });
                return;
            }
            KeyCode::Char('p') => return self.open_profiles(),
            KeyCode::Char('/') => {
                e.search = Some(TextInput::default());
                e.nav = ListNav::default();
            }
            KeyCode::Char('a') => return self.preview_shader(),
            KeyCode::Char('d') if e.dirty() => {
                self.dialog = Some(Dialog::Confirm {
                    title: t("shaders.discard_title").into(),
                    body: vec![tn("shaders.discard_body", e.staged_count() as u64, &[])],
                    pending: Pending::DiscardShader,
                    danger: true,
                });
                return;
            }
            KeyCode::Char('E') => {
                return self.input(
                    t("shaders.export_title"),
                    t("shaders.export_prompt"),
                    "",
                    InputFor::ShaderExport,
                );
            }
            KeyCode::Char('I') => {
                return self.input(
                    t("shaders.import_title"),
                    t("shaders.import_prompt"),
                    "",
                    InputFor::ShaderImport,
                );
            }
            _ => {}
        }
        if let Some(p) = problem {
            self.note(Level::Warn, p);
        }
    }
    pub(super) fn editor_search_key(&mut self, k: KeyEvent) {
        let Some(e) = self.editor.as_mut() else {
            return;
        };
        let len = e.rows().len();
        let Some(s) = e.search.as_mut() else { return };
        match k.code {
            KeyCode::Esc => {
                e.search = None;
                e.nav = ListNav::default();
            }
            KeyCode::Enter => {
                // Keep the filtered list; leave typing by jumping to results.
                let id = e.rows().get(e.nav.selected).cloned();
                e.search = None;
                if let Some(Row::Setting { id }) = id {
                    let path = e.get(&id).and_then(|s| s.menu_path.clone());
                    if let Some(p) = path {
                        e.path = std::iter::once(String::new()).chain(p).collect();
                        let rows = e.rows();
                        e.nav = ListNav::default();
                        e.nav.selected = rows
                            .iter()
                            .position(|r| *r == Row::Setting { id: id.clone() })
                            .unwrap_or(0);
                    } else {
                        self.note(Level::Info, tf("shaders.not_on_screen", &[("id", &id)]));
                    }
                }
            }
            KeyCode::Up => e.nav.up(len),
            KeyCode::Down => e.nav.down(len),
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                s.insert(c);
                e.nav = ListNav::default();
            }
            KeyCode::Backspace => s.backspace(),
            KeyCode::Left => s.left(),
            KeyCode::Right => s.right(),
            _ => {}
        }
    }
    pub(super) fn open_profiles(&mut self) {
        let Some(e) = &self.editor else { return };
        if e.settings.profiles.is_empty() {
            return self.note(Level::Info, t("shaders.no_profiles"));
        }
        let names = e
            .settings
            .profiles
            .iter()
            .map(|p| (p.id.clone(), p.label.clone()))
            .collect();
        self.dialog = Some(Dialog::Profiles {
            names,
            nav: ListNav::default(),
        });
    }
    pub(super) fn preview_shader(&mut self) {
        let Some(e) = &self.editor else { return };
        match e.changes() {
            Ok(c) if c.is_empty() => self.note(Level::Info, t("shaders.no_staged")),
            Ok(c) => {
                let mut body = vec![tn(
                    "shaders.apply_body",
                    c.len() as u64,
                    &[("path", &e.overrides.display())],
                )];
                body.extend(c.iter().map(|x| format!("{}: {} → {}", x.id, x.from, x.to)));
                if e.externally_modified() {
                    body.push(t("shaders.apply_external").into());
                }
                body.push(t("shaders.apply_preserved").into());
                self.dialog = Some(Dialog::Confirm {
                    title: t("shaders.apply_title").into(),
                    body,
                    pending: Pending::ApplyShader,
                    danger: false,
                });
            }
            Err(err) => self.note(Level::Error, err.to_string()),
        }
    }
}
