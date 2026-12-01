//! Staged shader-settings editing on top of `tui_mc_core::shader_settings`.
//! Navigating, previewing and staging never touch files. Applying validates
//! through the core planner and writes through the core writer, after
//! checking that the override file was not modified externally.
use super::{
    i18n::{t, tf},
    widgets::{ListNav, TextInput},
};
use std::{collections::BTreeMap, path::PathBuf};
use tui_mc_core::{
    Result,
    shader_settings::{
        self, Change, Element, Request, Setting, SettingClass, SettingType, ShaderSettings,
    },
};

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Screen {
        id: String,
        label: String,
    },
    Setting {
        id: String,
    },
    Profile,
    Empty,
    Missing {
        name: String,
    },
    /// Virtual groups on the main screen for entries no screen shows.
    Group {
        class: SettingClass,
        count: usize,
    },
}

/// Fingerprint of the override file when the editor loaded it.
pub type Fingerprint = Option<(u64, String)>;

pub fn fingerprint(path: &std::path::Path) -> Fingerprint {
    tui_mc_core::files::fingerprint(path, &tui_mc_core::downloads::Cancellation::default())
        .ok()
        .map(|a| (a.size, a.sha1))
}

pub struct ShaderEditor {
    pub instance: String,
    pub pack: String,
    pub overrides: PathBuf,
    pub settings: ShaderSettings,
    pub loaded: Fingerprint,
    staged: BTreeMap<String, String>,
    /// Screen stack; `""` is the main screen. A group view is `"#class"`.
    pub path: Vec<String>,
    pub nav: ListNav,
    pub search: Option<TextInput>,
}

fn class_key(c: SettingClass) -> &'static str {
    match c {
        SettingClass::Visible => "#visible",
        SettingClass::Hidden => "#hidden",
        SettingClass::Internal => "#internal",
        SettingClass::Informational => "#info",
    }
}
pub fn class_label(c: SettingClass) -> &'static str {
    match c {
        SettingClass::Visible => t("shaders.class.visible"),
        SettingClass::Hidden => t("shaders.class.hidden"),
        SettingClass::Internal => t("shaders.class.internal"),
        SettingClass::Informational => t("shaders.class.info"),
    }
}
/// One-word name of a group (breadcrumb).
fn class_short(c: SettingClass) -> &'static str {
    match c {
        SettingClass::Visible => t("shaders.class_short.visible"),
        SettingClass::Hidden => t("shaders.class_short.hidden"),
        SettingClass::Internal => t("shaders.class_short.internal"),
        SettingClass::Informational => t("shaders.class_short.info"),
    }
}

impl ShaderEditor {
    pub fn new(
        instance: String,
        pack: String,
        overrides: PathBuf,
        settings: ShaderSettings,
    ) -> Self {
        let loaded = fingerprint(&overrides);
        Self {
            instance,
            pack,
            overrides,
            settings,
            loaded,
            staged: BTreeMap::new(),
            path: vec![String::new()],
            nav: ListNav::default(),
            search: None,
        }
    }
    pub fn screen(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }
    pub fn breadcrumb(&self) -> String {
        let labels: Vec<String> = self
            .path
            .iter()
            .map(|p| {
                if p.is_empty() {
                    self.settings
                        .screens
                        .first()
                        .map_or(t("shaders.main").into(), |s| s.label.clone())
                } else if let Some(c) = [
                    SettingClass::Hidden,
                    SettingClass::Internal,
                    SettingClass::Informational,
                ]
                .into_iter()
                .find(|c| class_key(*c) == p)
                {
                    class_short(c).to_owned()
                } else {
                    self.settings
                        .screens
                        .iter()
                        .find(|s| &s.id == p)
                        .map_or(p.clone(), |s| s.label.clone())
                }
            })
            .collect();
        labels.join(" / ")
    }
    pub fn rows(&self) -> Vec<Row> {
        if let Some(q) = &self.search {
            let q = q.text().to_lowercase();
            return self
                .settings
                .settings
                .iter()
                .filter(|s| {
                    q.is_empty()
                        || s.id.to_lowercase().contains(&q)
                        || s.display_name.to_lowercase().contains(&q)
                })
                .map(|s| Row::Setting { id: s.id.clone() })
                .collect();
        }
        let screen = self.screen();
        if let Some(c) = [
            SettingClass::Hidden,
            SettingClass::Internal,
            SettingClass::Informational,
        ]
        .into_iter()
        .find(|c| class_key(*c) == screen)
        {
            return self
                .settings
                .settings
                .iter()
                .filter(|s| s.class == c && s.menu_path.is_none())
                .map(|s| Row::Setting { id: s.id.clone() })
                .collect();
        }
        let Some(s) = self.settings.screens.iter().find(|s| s.id == screen) else {
            return Vec::new();
        };
        let mut rows: Vec<Row> = s
            .elements
            .iter()
            .map(|e| match e {
                Element::Option { id } => Row::Setting { id: id.clone() },
                Element::Screen { id, label } => Row::Screen {
                    id: id.clone(),
                    label: label.clone(),
                },
                Element::Profile => Row::Profile,
                Element::Empty => Row::Empty,
                Element::Missing { name } => Row::Missing { name: name.clone() },
            })
            .collect();
        if screen.is_empty() {
            for c in [
                SettingClass::Hidden,
                SettingClass::Informational,
                SettingClass::Internal,
            ] {
                let count = self
                    .settings
                    .settings
                    .iter()
                    .filter(|s| s.class == c && s.menu_path.is_none())
                    .count();
                if count > 0 {
                    rows.push(Row::Group { class: c, count });
                }
            }
        }
        rows
    }
    pub fn get(&self, id: &str) -> Option<&Setting> {
        self.settings.get(id)
    }
    /// Staged value, else the stored current value.
    pub fn value<'a>(&'a self, s: &'a Setting) -> &'a str {
        self.staged
            .get(&s.id)
            .map_or(s.current.as_str(), String::as_str)
    }
    pub fn is_staged(&self, id: &str) -> bool {
        self.staged.contains_key(id)
    }
    pub fn dirty(&self) -> bool {
        !self.staged.is_empty()
    }
    pub fn staged_count(&self) -> usize {
        self.staged.len()
    }
    fn stage(&mut self, id: &str, value: String) {
        let current = self.get(id).map(|s| s.current.clone());
        if current.as_deref() == Some(value.as_str()) {
            self.staged.remove(id);
        } else {
            self.staged.insert(id.into(), value);
        }
    }
    fn editable(&self, id: &str) -> std::result::Result<&Setting, String> {
        let s = self
            .get(id)
            .ok_or_else(|| tf("shaders.err.not_setting", &[("id", &id)]))?;
        if !s.editable {
            return Err(match s.class {
                SettingClass::Internal => tf("shaders.err.internal", &[("id", &id)]),
                _ => tf("shaders.err.informational", &[("id", &id)]),
            });
        }
        Ok(s)
    }
    /// Toggle a boolean, or step through the declared allowed values (a
    /// discrete slider never leaves the pack's value list).
    pub fn step(&mut self, id: &str, forward: bool) -> std::result::Result<(), String> {
        let s = self.editable(id)?.clone();
        let value = self.value(&s).to_owned();
        let next = match s.kind {
            SettingType::Boolean => if value == "true" { "false" } else { "true" }.to_owned(),
            _ => {
                let i = s.values.iter().position(|v| *v == value).unwrap_or(0);
                let n = s.values.len().max(1);
                s.values[if forward {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                }]
                .clone()
            }
        };
        self.stage(id, next);
        Ok(())
    }
    pub fn set(&mut self, id: &str, value: &str) -> std::result::Result<(), String> {
        let s = self.editable(id)?.clone();
        let ok = match s.kind {
            SettingType::Boolean => value == "true" || value == "false",
            _ => s.values.iter().any(|v| v == value),
        };
        if !ok {
            return Err(tf(
                "shaders.err.not_allowed",
                &[("value", &format!("{value:?}")), ("id", &id)],
            ));
        }
        self.stage(id, value.into());
        Ok(())
    }
    pub fn reset(&mut self, id: &str) -> std::result::Result<(), String> {
        let d = self.editable(id)?.default.clone();
        self.stage(id, d);
        Ok(())
    }
    pub fn reset_all(&mut self) {
        let defaults: Vec<(String, String)> = self
            .settings
            .settings
            .iter()
            .filter(|s| s.editable)
            .map(|s| (s.id.clone(), s.default.clone()))
            .collect();
        for (id, d) in defaults {
            self.stage(&id, d);
        }
    }
    pub fn apply_profile(&mut self, name: &str) -> std::result::Result<usize, String> {
        let p = self
            .settings
            .profiles
            .iter()
            .find(|p| p.id == name)
            .ok_or_else(|| tf("shaders.err.no_profile", &[("name", &name)]))?
            .clone();
        let mut n = 0;
        for (k, v) in &p.values {
            if self.get(k).is_some_and(|s| s.editable) {
                self.stage(k, v.clone());
                n += 1;
            }
        }
        Ok(n)
    }
    /// Profile that would match after the staged edits (Iris's rule).
    pub fn staged_profile(&self) -> Option<String> {
        let mut order: Vec<_> = self.settings.profiles.iter().collect();
        order.sort_by_key(|p| std::cmp::Reverse(p.values.len() + p.unknown_entries.len()));
        order
            .into_iter()
            .find(|p| {
                p.values
                    .iter()
                    .all(|(k, v)| self.get(k).is_some_and(|s| self.value(s) == v))
            })
            .map(|p| p.id.clone())
    }
    pub fn discard(&mut self) {
        self.staged.clear();
    }
    /// Validated change list (core planner) for preview and apply.
    pub fn changes(&self) -> Result<Vec<Change>> {
        shader_settings::plan(
            &self.settings,
            &Request {
                set: self
                    .staged
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                ..Request::default()
            },
        )
    }
    /// True if the override file changed since it was loaded.
    pub fn externally_modified(&self) -> bool {
        fingerprint(&self.overrides) != self.loaded
    }
    pub fn enter(&mut self, row: &Row) {
        match row {
            Row::Screen { id, .. } => {
                self.path.push(id.clone());
                self.nav = ListNav::default();
            }
            Row::Group { class, .. } => {
                self.path.push(class_key(*class).into());
                self.nav = ListNav::default();
            }
            _ => {}
        }
    }
    pub fn back(&mut self) -> bool {
        if self.search.take().is_some() {
            self.nav = ListNav::default();
            return true;
        }
        if self.path.len() > 1 {
            self.path.pop();
            self.nav = ListNav::default();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_mc_core::downloads::Cancellation;

    fn editor() -> std::result::Result<(tempfile::TempDir, ShaderEditor), Box<dyn std::error::Error>>
    {
        let t = tempfile::tempdir()?;
        let sh = t.path().join("Pack/shaders");
        std::fs::create_dir_all(sh.join("lang"))?;
        std::fs::write(
            sh.join("final.fsh"),
            "#define FRAGMENT_SHADER\n#ifdef FRAGMENT_SHADER\n#endif\n#define BLOOM\n#ifdef BLOOM\n#endif\n#define QUALITY 2 // [1 2 3]\n#define info0 0 // [0]\n#define TWEAK // documented\n#ifdef TWEAK\n#endif\n",
        )?;
        std::fs::write(
            sh.join("shaders.properties"),
            "screen=<profile> [SUB] info0\nscreen.SUB=BLOOM QUALITY\nprofile.LOW=!BLOOM QUALITY=1\nprofile.HIGH=BLOOM QUALITY=3\n",
        )?;
        std::fs::write(
            sh.join("lang/en_us.lang"),
            "option.BLOOM=Bloom \u{a7}c!\nscreen.SUB=Lighting\n",
        )?;
        let txt = t.path().join("Pack.txt");
        let s = shader_settings::analyze(
            &t.path().join("Pack"),
            Some(&txt),
            "en_us",
            &Cancellation::default(),
        )?;
        Ok((t, ShaderEditor::new("i".into(), "Pack".into(), txt, s)))
    }

    #[test]
    fn navigation_groups_and_search() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let (_t, mut e) = editor()?;
        let rows = e.rows();
        assert!(matches!(rows[0], Row::Profile));
        assert!(rows.iter().any(|r| matches!(
            r,
            Row::Group {
                class: SettingClass::Internal,
                count: 1
            }
        )));
        assert!(rows.iter().any(|r| matches!(
            r,
            Row::Group {
                class: SettingClass::Hidden,
                count: 1
            }
        )));
        e.enter(&rows[1]);
        assert_eq!(e.breadcrumb(), "Shader options / Lighting");
        assert_eq!(
            e.rows(),
            vec![
                Row::Setting { id: "BLOOM".into() },
                Row::Setting {
                    id: "QUALITY".into()
                }
            ]
        );
        assert!(e.back() && !e.back());
        e.search = Some(TextInput::with("bloom"));
        assert_eq!(e.rows(), vec![Row::Setting { id: "BLOOM".into() }]);
        assert_eq!(
            e.get("BLOOM").map(|s| s.display_name.as_str()),
            Some("Bloom !"),
            "formatting codes stripped"
        );
        Ok(())
    }

    #[test]
    fn staging_profiles_read_only_and_apply_with_conflict_detection()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let (_t, mut e) = editor()?;
        assert!(
            e.step("FRAGMENT_SHADER", true).is_err(),
            "internal macro is read-only"
        );
        assert!(
            e.step("info0", true).is_err(),
            "informational entry is read-only"
        );
        e.step("QUALITY", true)?;
        assert_eq!(e.value(e.get("QUALITY").ok_or("q")?), "3");
        e.step("QUALITY", true)?;
        assert_eq!(
            e.value(e.get("QUALITY").ok_or("q")?),
            "1",
            "wraps within the declared list"
        );
        assert!(e.set("QUALITY", "9").is_err());
        assert!(
            !std::path::Path::new(&e.overrides).exists(),
            "staging never writes"
        );
        assert_eq!(e.apply_profile("HIGH")?, 2);
        assert_eq!(e.staged_profile().as_deref(), Some("HIGH"));
        let changes = e.changes()?;
        assert_eq!(changes.len(), 1, "BLOOM already true; QUALITY 2→3");
        e.reset("QUALITY")?;
        assert!(!e.dirty(), "resetting to the stored value unstages");
        e.step("BLOOM", true)?;
        assert!(e.dirty());
        assert!(!e.externally_modified());
        std::fs::write(&e.overrides, "QUALITY=3\n")?;
        assert!(
            e.externally_modified(),
            "external edits are detected before applying"
        );
        e.discard();
        assert!(!e.dirty());
        e.reset_all();
        assert!(!e.dirty(), "defaults equal stored values");
        Ok(())
    }
}
