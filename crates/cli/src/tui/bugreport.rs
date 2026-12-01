//! "Report a bug" (Home `b`, Settings › Advanced, About `r`): a
//! privacy-sanitized diagnostic report from the core (`tui_mc_core::report`,
//! the same as `tui-mc doctor report`), previewed in full, exported to a new
//! local file on request, and never sent anywhere. Java runtimes and
//! instance names are added only when asked (names after a confirmation).
//! The issue tracker opens only when the build configured the project's
//! repository URL, and only after a confirmation.
use super::{
    App, Dialog, InputFor, Level, Output, Pending,
    i18n::{t, tf},
};

/// What the next report includes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Include {
    pub java: bool,
    pub instance_names: bool,
}

/// A generated report, shown before anything else happens.
pub struct Preview {
    pub include: Include,
    pub text: String,
}

impl App {
    /// Build the report in the background and show it.
    pub(super) fn open_bug_report(&mut self, include: Include) {
        let size = ratatui::crossterm::terminal::size().ok();
        self.spawn(
            t("task.bug_report"),
            None,
            false,
            false,
            move |paths, _, c| async move {
                let java = if include.java {
                    Some(tui_mc_core::java::discover(&paths.data_dir.join("runtimes"), &c).await?)
                } else {
                    None
                };
                let report = crate::report_build(&paths, java, include.instance_names, size)?;
                Ok(Output::BugReport(Box::new(Preview {
                    include,
                    text: tui_mc_core::report::text(&report),
                })))
            },
        );
    }
    pub(super) fn show_bug_report(&mut self, p: Preview) {
        let mut body: Vec<String> = vec![t("bug.intro").into(), String::new()];
        body.extend(p.text.lines().map(str::to_owned));
        body.push(String::new());
        body.push(t("bug.keys").into());
        self.bug_report = Some(p);
        self.show(Dialog::BugReport { body });
    }
    pub(super) fn bug_report_key(&mut self, code: ratatui::crossterm::event::KeyCode) -> bool {
        use ratatui::crossterm::event::KeyCode;
        let Some(include) = self.bug_report.as_ref().map(|p| p.include) else {
            return false;
        };
        match code {
            KeyCode::Char('e') => {
                let home = std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_default();
                let name = format!("tui-mc-report-{}.txt", super::now_secs());
                self.input(
                    t("bug.export_title"),
                    t("bug.export_prompt"),
                    &home.join(name).display().to_string(),
                    InputFor::BugReportExport,
                );
            }
            KeyCode::Char('p') => self.open_bug_report(Include {
                java: !include.java,
                ..include
            }),
            KeyCode::Char('n') if !include.instance_names => {
                self.dialog = Some(Dialog::Confirm {
                    title: t("bug.names_title").into(),
                    body: vec![t("bug.names_body").into()],
                    pending: Pending::BugReportNames,
                    danger: true,
                });
            }
            KeyCode::Char('n') => self.open_bug_report(Include {
                instance_names: false,
                ..include
            }),
            KeyCode::Char('o') => match super::about::repository() {
                Some(repo) => {
                    let url = format!("{}/issues", repo.trim_end_matches('/'));
                    self.dialog = Some(Dialog::Confirm {
                        title: t("bug.open_title").into(),
                        body: vec![url.clone(), t("bug.open_body").into()],
                        pending: Pending::OpenUrl(url),
                        danger: false,
                    });
                }
                None => self.note(Level::Info, t("bug.no_tracker")),
            },
            _ => return false,
        }
        true
    }
    /// Export the shown report to a new file (never replacing one).
    pub(super) fn export_bug_report(&mut self, path: &str) {
        let Some(p) = &self.bug_report else { return };
        let path = std::path::PathBuf::from(path.trim());
        match tui_mc_core::report::write_new(&path, &p.text) {
            Ok(()) => self.note(Level::Ok, tf("bug.exported", &[("path", &path.display())])),
            Err(e) => self.note(Level::Error, e.to_string()),
        }
    }
}
