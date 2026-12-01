//! TUI: console ui (split from mod.rs; behaviour unchanged).
#![allow(clippy::wildcard_imports)]
use super::i18n::{t, tf, tn};
use super::*;

impl App {
    /// Open the console of the instance's latest launch (live when the
    /// launcher's record says so), else its latest.log (historical).
    pub fn open_console(&mut self, id: &str) {
        let root = match work::store(&self.paths) {
            Ok(s) => s.root().join(id),
            Err(e) => return self.note(Level::Error, e.to_string()),
        };
        let (path, title, live) = match tui_mc_core::process::state(&root) {
            Ok(r) if r.log_path.is_file() => {
                let live = r.state == "running";
                let title = if live {
                    tf(
                        "console.title_live",
                        &[("id", &id), ("launch", &r.launch_id), ("pid", &r.child_pid)],
                    )
                } else {
                    tf(
                        "console.title_history",
                        &[("id", &id), ("launch", &r.launch_id), ("state", &r.state)],
                    )
                };
                (r.log_path, title, live)
            }
            _ if root.join("minecraft/logs/latest.log").is_file() => (
                root.join("minecraft/logs/latest.log"),
                tf("console.title_latest", &[("id", &id)]),
                false,
            ),
            _ => {
                return self.note(Level::Info, tf("console.no_log", &[("id", &id)]));
            }
        };
        self.console = Some(console::ConsoleView::open(id, path, title, live));
        self.dirty = true;
    }
    pub(super) fn console_key(&mut self, k: KeyEvent) {
        let Some(c) = self.console.as_mut() else {
            return;
        };
        if c.typing {
            let q = c.search.get_or_insert_with(String::new);
            match k.code {
                KeyCode::Esc | KeyCode::Enter => c.typing = false,
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(ch)
                    if !k.modifiers.contains(KeyModifiers::CONTROL) && q.chars().count() < 200 =>
                {
                    q.push(ch)
                }
                _ => {}
            }
            return;
        }
        let Some(k) = self.bindings.translate("console", k) else {
            return;
        };
        let Some(c) = self.console.as_mut() else {
            return;
        };
        let n = c.visible().len();
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => self.console = None,
            KeyCode::Char('f') => {
                c.follow = !c.follow;
                c.scroll = 0;
            }
            KeyCode::Char('/') => c.typing = true,
            KeyCode::Char('l') => c.cycle_level(),
            KeyCode::Up | KeyCode::Char('k') => {
                c.follow = false;
                c.scroll = (c.scroll + 1).min(n.saturating_sub(1));
            }
            KeyCode::Down | KeyCode::Char('j') => c.scroll = c.scroll.saturating_sub(1),
            KeyCode::PageUp => {
                c.follow = false;
                c.scroll = (c.scroll + 20).min(n.saturating_sub(1));
            }
            KeyCode::PageDown => c.scroll = c.scroll.saturating_sub(20),
            KeyCode::End => {
                c.scroll = 0;
                c.follow = true;
            }
            KeyCode::Home => {
                c.follow = false;
                c.scroll = n.saturating_sub(1);
            }
            KeyCode::Char('e') => {
                let text: String = c
                    .visible()
                    .iter()
                    .map(|e| format!("[{} {:?}] {}\n", e.stream, e.level, e.text))
                    .collect();
                let dir = match work::store(&self.paths) {
                    Ok(s) => s.root().join(&c.instance).join("log-exports"),
                    Err(e) => return self.note(Level::Error, e.to_string()),
                };
                let r = tui_mc_core::storage::create_unique(&dir, "console", ".txt").and_then(
                    |(p, mut f)| {
                        use std::io::Write;
                        f.write_all(text.as_bytes())
                            .map_err(|e| Error::io("write export", &p, e))?;
                        Ok(p)
                    },
                );
                match r {
                    Ok(p) => self.note(
                        Level::Ok,
                        tn("console.exported", n as u64, &[("path", &p.display())]),
                    ),
                    Err(e) => self.note(Level::Error, e.to_string()),
                }
            }
            KeyCode::Char('o') => {
                let p = c.path.clone();
                match std::process::Command::new("xdg-open")
                    .arg(&p)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                {
                    Ok(_) => {
                        self.note(Level::Info, tf("console.opened", &[("path", &p.display())]))
                    }
                    Err(e) => self.note(
                        Level::Error,
                        tf(
                            "console.cannot_open",
                            &[("path", &p.display()), ("error", &e)],
                        ),
                    ),
                }
            }
            KeyCode::Char('a') => {
                let (id, path) = (c.instance.clone(), c.path.clone());
                self.spawn(
                    tf("task.analyze_crash", &[("id", &id)]),
                    Some(id.clone()),
                    false,
                    false,
                    move |paths, _, _| async move {
                        let store = work::store(&paths)?;
                        let mut files = tui_mc_core::console::crash_reports(
                            &store.root().join(&id).join("minecraft"),
                        )?;
                        files.sort();
                        let mut files: Vec<_> = files.pop().into_iter().collect();
                        files.push(path);
                        let mut lines = Vec::new();
                        for f in files {
                            let a = tui_mc_core::crash::analyze_file(&f)?;
                            lines.extend(crate::manage::crash_text(&a).lines().map(str::to_owned));
                            lines.push(String::new());
                        }
                        Ok(Output::Text(
                            tf("console.crash_title", &[("id", &id)]),
                            lines,
                        ))
                    },
                );
            }
            KeyCode::Char('s') if c.live => {
                let id = c.instance.clone();
                self.dialog = Some(Dialog::Confirm {
                    title: t("console.stop_title").into(),
                    body: vec![tf("console.stop_body", &[("id", &id)])],
                    pending: Pending::Stop(id),
                    danger: true,
                });
            }
            _ => {}
        }
    }
}
