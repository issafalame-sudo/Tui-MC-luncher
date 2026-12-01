//! Instance creation: a full-screen workflow with creation methods on the
//! left (custom, Modrinth modpack, local .mrpack, Prism Launcher import,
//! CurseForge shown as unavailable) and the chosen method's form on the
//! right. Version and loader lists come from the official metadata,
//! loaded in the background; nothing is created until the user confirms,
//! and the form keeps its values after a failure.
use super::{
    App, Dialog, InputFor, LOADERS, Level, ListNav, Output, Pending, TextInput,
    draw::{self, block, fit},
    i18n::{t, tf},
    nav::Route,
    work,
};
use crate::milestone4::VersionRow;
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};
use tui_mc_core::{
    loaders::LoaderKind,
    modrinth::{Project, ProjectSummary, SearchQuery, Version},
};

pub const METHODS: [&str; 5] = [
    "create.method.custom",
    "create.method.modrinth",
    "create.method.local",
    "create.method.prism",
    "create.method.curseforge",
];
/// Official manifest version types, in the order offered.
pub const CATEGORIES: [(&str, &str); 4] = [
    ("release", "create.category.release"),
    ("snapshot", "create.category.snapshot"),
    ("old_beta", "create.category.old_beta"),
    ("old_alpha", "create.category.old_alpha"),
];
/// Custom form fields, in Tab order.
const FIELDS: usize = 8;
const F_NAME: usize = 0;
const F_ID: usize = 1;
const F_CATEGORY: usize = 2;
const F_VERSION: usize = 3;
const F_LOADER: usize = 4;
const F_LOADER_VERSION: usize = 5;
const F_PREPARE: usize = 6;
const F_CREATE: usize = 7;

pub enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}
impl<T> Load<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }
}

/// A Minecraft version from the official manifest: (id, type).
pub type VersionEntry = (String, String);

pub struct CreateScreen {
    pub method: usize,
    pub in_methods: bool,
    pub field: usize,
    pub name: TextInput,
    pub id: TextInput,
    /// The identifier was edited by hand (no longer follows the name).
    pub id_touched: bool,
    pub versions: Load<Vec<VersionEntry>>,
    pub category: usize,
    pub vquery: TextInput,
    pub vnav: ListNav,
    pub loader: usize,
    /// Loader versions of (loader index, Minecraft version).
    pub lversions: Load<Vec<VersionRow>>,
    pub lkey: Option<(usize, String)>,
    /// 0 = latest compatible stable (chosen by the installer), else row-1.
    pub lnav: ListNav,
    pub prepare: bool,
    pub seq: u64,
    pub error: Option<String>,
    // Modrinth modpacks.
    pub mquery: TextInput,
    pub mtyping: bool,
    pub mhits: Load<Vec<ProjectSummary>>,
    pub mnav: ListNav,
    pub moffset: u32,
    pub mdetail: Option<Box<(Project, Vec<Version>)>>,
    pub mvnav: ListNav,
    // Local .mrpack.
    pub path: TextInput,
    pub preview: Load<Vec<String>>,
    /// The identifier this screen last started creating: its completion
    /// resets the form and opens the instance; others leave it alone.
    pub submitted: Option<String>,
}
impl Default for CreateScreen {
    fn default() -> Self {
        Self {
            method: 0,
            in_methods: false,
            field: F_NAME,
            name: TextInput::default(),
            id: TextInput::default(),
            id_touched: false,
            versions: Load::Idle,
            category: 0,
            vquery: TextInput::default(),
            vnav: ListNav::default(),
            loader: 0,
            lversions: Load::Idle,
            lkey: None,
            lnav: ListNav::default(),
            prepare: !tui_mc_core::game_files::RESTRICTED,
            seq: 0,
            error: None,
            mquery: TextInput::default(),
            mtyping: true,
            mhits: Load::Idle,
            mnav: ListNav::default(),
            moffset: 0,
            mdetail: None,
            mvnav: ListNav::default(),
            path: TextInput::default(),
            preview: Load::Idle,
            submitted: None,
        }
    }
}
impl CreateScreen {
    /// Versions of the chosen category matching the search, newest first.
    pub fn shown_versions(&self) -> Vec<&VersionEntry> {
        let q = self.vquery.text().trim().to_lowercase();
        let cat = CATEGORIES[self.category].0;
        self.versions.ready().map_or(Vec::new(), |v| {
            v.iter()
                .filter(|(id, kind)| {
                    kind == cat && (q.is_empty() || id.to_lowercase().contains(&q))
                })
                .collect()
        })
    }
    pub fn version(&self) -> Option<String> {
        self.shown_versions()
            .get(self.vnav.selected)
            .map(|(id, _)| id.clone())
    }
    pub fn loader_kind(&self) -> Option<LoaderKind> {
        LOADERS[self.loader]
    }
    /// The exact loader version chosen (`None`: latest compatible stable).
    pub fn loader_version(&self) -> Option<String> {
        let i = self.lnav.selected.checked_sub(1)?;
        self.lversions.ready()?.get(i).map(|r| r.version.clone())
    }
}

/// Identifier suggested from a display name ("My Pack 2" → "my-pack-2").
pub fn suggest_id(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// What the confirmation creates.
pub struct CreateRequest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub loader: Option<LoaderKind>,
    pub loader_version: Option<String>,
    pub prepare: bool,
}

impl App {
    pub fn open_create_screen(&mut self) {
        self.route = Route::Create;
        self.dirty = true;
        self.create_sync();
    }
    /// Start whatever background loading the form needs now (the version
    /// manifest once; loader versions for the chosen pair). Results carry a
    /// sequence number, so a slower stale answer is dropped.
    pub(super) fn create_sync(&mut self) {
        if self.create.method == 0 && matches!(self.create.versions, Load::Idle) {
            self.create.versions = Load::Loading;
            self.spawn(
                t("task.read_versions"),
                None,
                false,
                true,
                |_, d, c| async move {
                    let r = tui_mc_core::minecraft::VersionService::new(d)
                        .index(false, &c)
                        .await
                        .map(|i| {
                            i.versions
                                .into_iter()
                                .map(|v| (v.id, v.kind))
                                .collect::<Vec<_>>()
                        })
                        .map_err(|e| e.to_string());
                    Ok(Output::CreateVersions(r))
                },
            );
        }
        if self.create.method == 3 && self.imports.is_empty() {
            self.spawn(
                t("task.find_prism"),
                None,
                false,
                true,
                |_, _, _| async move { work::prism_instances().map(Output::Imports) },
            );
        }
        let want = match (self.create.loader_kind(), self.create.version()) {
            (Some(_), Some(v)) => Some((self.create.loader, v)),
            _ => None,
        };
        if want != self.create.lkey {
            self.create.lkey = want.clone();
            self.create.lnav = ListNav::default();
            self.create.seq += 1;
            let seq = self.create.seq;
            match want {
                None => self.create.lversions = Load::Idle,
                Some((li, mc)) => {
                    self.create.lversions = Load::Loading;
                    let Some(kind) = LOADERS[li] else { return };
                    self.spawn(
                        tf("task.list_loader_versions", &[("kind", &kind), ("mc", &mc)]),
                        None,
                        false,
                        true,
                        move |_, d, c| async move {
                            let r = crate::milestone4::loader_versions(d, kind, &mc, false, &c)
                                .await
                                .map_err(|e| e.to_string());
                            Ok(Output::CreateLoaders(seq, r))
                        },
                    );
                }
            }
        }
    }

    pub(super) fn create_key(&mut self, k: KeyEvent) {
        let c = &mut self.create;
        // The method list.
        if c.in_methods {
            match k.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    c.method = (c.method + METHODS.len() - 1) % METHODS.len()
                }
                KeyCode::Down | KeyCode::Char('j') => c.method = (c.method + 1) % METHODS.len(),
                KeyCode::Enter | KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                    c.in_methods = false
                }
                KeyCode::Esc | KeyCode::Char('q') => return self.leave_create(),
                KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
                _ => {}
            }
            return self.create_sync();
        }
        if matches!(k.code, KeyCode::BackTab)
            || (k.code == KeyCode::Left && self.create_left_goes_to_methods())
        {
            self.create.in_methods = true;
            return;
        }
        match self.create.method {
            0 => self.custom_key(k),
            1 => self.modrinth_key(k),
            2 => self.local_key(k),
            3 => {
                if k.code == KeyCode::Esc {
                    return self.leave_create();
                }
                self.import_key(k)
            }
            _ => {
                if matches!(k.code, KeyCode::Esc | KeyCode::Char('q')) {
                    self.leave_create();
                }
            }
        }
        self.create_sync();
    }
    fn create_left_goes_to_methods(&self) -> bool {
        match self.create.method {
            0 => !matches!(
                self.create.field,
                F_NAME | F_ID | F_VERSION | F_CATEGORY | F_LOADER | F_PREPARE
            ),
            1 => !self.create.mtyping,
            2 => false,
            _ => true,
        }
    }
    /// Create → Home; the form keeps its values for the next visit.
    fn leave_create(&mut self) {
        self.route = Route::Home;
        self.dirty = true;
    }

    fn custom_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let c = &mut self.create;
        c.error = None;
        match k.code {
            KeyCode::Esc => return self.leave_create(),
            KeyCode::Tab => {
                c.field = (c.field + 1) % FIELDS;
                return;
            }
            KeyCode::Enter if ctrl => return self.submit_custom(),
            KeyCode::Enter if c.field == F_CREATE => return self.submit_custom(),
            KeyCode::Enter => {
                c.field = (c.field + 1) % FIELDS;
                return;
            }
            _ => {}
        }
        let list_len = |c: &CreateScreen, f: usize| match f {
            F_VERSION => c.shown_versions().len(),
            F_LOADER_VERSION => c.lversions.ready().map_or(0, |v| v.len() + 1),
            _ => 0,
        };
        match c.field {
            F_NAME | F_ID => {
                let input = if c.field == F_NAME {
                    &mut c.name
                } else {
                    &mut c.id
                };
                match k.code {
                    KeyCode::Up => c.field = (c.field + FIELDS - 1) % FIELDS,
                    KeyCode::Down => c.field += 1,
                    KeyCode::Char(ch) if !ctrl => input.insert(ch),
                    KeyCode::Backspace => input.backspace(),
                    KeyCode::Delete => input.delete(),
                    KeyCode::Left => input.left(),
                    KeyCode::Right => input.right(),
                    KeyCode::Home => input.home(),
                    KeyCode::End => input.end(),
                    _ => {}
                }
                if c.field == F_ID
                    && matches!(
                        k.code,
                        KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Delete
                    )
                {
                    c.id_touched = true;
                }
                if !c.id_touched {
                    c.id = TextInput::with(&suggest_id(c.name.text()));
                }
            }
            F_CATEGORY => match k.code {
                KeyCode::Left | KeyCode::Char('h') => {
                    c.category = (c.category + CATEGORIES.len() - 1) % CATEGORIES.len();
                    c.vnav = ListNav::default();
                }
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                    c.category = (c.category + 1) % CATEGORIES.len();
                    c.vnav = ListNav::default();
                }
                KeyCode::Up => c.field -= 1,
                KeyCode::Down => c.field += 1,
                _ => {}
            },
            F_VERSION => {
                let len = list_len(c, F_VERSION);
                match k.code {
                    KeyCode::Up if c.vnav.selected == 0 => c.field -= 1,
                    KeyCode::Up => c.vnav.up(len),
                    KeyCode::Down if len == 0 => c.field += 1,
                    KeyCode::Down => c.vnav.down(len),
                    KeyCode::PageUp => c.vnav.page_up(len, 8),
                    KeyCode::PageDown => c.vnav.page_down(len, 8),
                    KeyCode::Char('r') if ctrl => {
                        c.versions = Load::Idle; // retry the manifest
                    }
                    KeyCode::Char(ch) if !ctrl => {
                        c.vquery.insert(ch);
                        c.vnav = ListNav::default();
                    }
                    KeyCode::Backspace => {
                        c.vquery.backspace();
                        c.vnav = ListNav::default();
                    }
                    _ => {}
                }
            }
            F_LOADER => match k.code {
                KeyCode::Left | KeyCode::Char('h') => {
                    c.loader = (c.loader + LOADERS.len() - 1) % LOADERS.len()
                }
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                    c.loader = (c.loader + 1) % LOADERS.len()
                }
                KeyCode::Up => c.field -= 1,
                KeyCode::Down => c.field += 1,
                _ => {}
            },
            F_LOADER_VERSION => {
                let len = list_len(c, F_LOADER_VERSION);
                match k.code {
                    KeyCode::Up if c.lnav.selected == 0 => c.field -= 1,
                    KeyCode::Up => c.lnav.up(len),
                    KeyCode::Down if len == 0 || c.lnav.selected + 1 >= len => c.field += 1,
                    KeyCode::Down => c.lnav.down(len),
                    KeyCode::PageUp => c.lnav.page_up(len, 8),
                    KeyCode::PageDown => c.lnav.page_down(len, 8),
                    KeyCode::Char('r') if ctrl => c.lkey = None, // retry
                    _ => {}
                }
            }
            F_PREPARE => match k.code {
                KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right => c.prepare = !c.prepare,
                KeyCode::Up => c.field -= 1,
                KeyCode::Down => c.field += 1,
                _ => {}
            },
            _ => match k.code {
                KeyCode::Up => c.field -= 1,
                KeyCode::Down => c.field = F_NAME,
                _ => {}
            },
        }
    }

    /// Validate the custom form, then ask for confirmation. Nothing is
    /// created by changing a field.
    fn submit_custom(&mut self) {
        match self.validate_custom() {
            Err(e) => {
                self.create.error = Some(e.clone());
                self.note(Level::Error, e);
            }
            Ok(req) => {
                let mut body = vec![
                    tf(
                        "create.confirm.what",
                        &[("name", &req.name), ("id", &req.id)],
                    ),
                    tf(
                        "create.confirm.version",
                        &[
                            ("version", &req.version),
                            (
                                "loader",
                                &req.loader.map_or(t("loader.vanilla").to_owned(), |k| {
                                    format!(
                                        "{k} {}",
                                        req.loader_version
                                            .clone()
                                            .unwrap_or_else(|| t("create.loader_latest").into())
                                    )
                                }),
                            ),
                        ],
                    ),
                ];
                body.push(
                    if req.prepare || req.loader.is_some() {
                        t("create.confirm.prepare")
                    } else {
                        t("create.confirm.no_prepare")
                    }
                    .into(),
                );
                body.push(t("create.confirm.java").into());
                if let Some(free) = self.instances_free_bytes() {
                    body.push(tf("create.confirm.disk", &[("free", &super::mib(free))]));
                    if free < 1024 * 1024 * 1024 {
                        body.push(t("create.confirm.low_disk").into());
                    }
                }
                self.dialog = Some(Dialog::Confirm {
                    title: t("create.confirm.title").into(),
                    body,
                    pending: Pending::CreateInstance(Box::new(req)),
                    danger: false,
                });
            }
        }
    }
    fn instances_free_bytes(&self) -> Option<u64> {
        let root = work::store(&self.paths).ok()?.root().to_path_buf();
        tui_mc_core::system::free_space(&root)
    }
    pub(super) fn validate_custom(&self) -> std::result::Result<CreateRequest, String> {
        let c = &self.create;
        let name = c.name.text().trim().to_owned();
        if name.is_empty() {
            return Err(t("create.error.name").into());
        }
        if name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err(t("create.error.name_invalid").into());
        }
        let id = c.id.text().trim().to_owned();
        tui_mc_core::instances::validate_id(&id)
            .map_err(|e| format!("{}: {e}", t("create.error.id")))?;
        if self.instances.iter().any(|i| i.id == id) {
            return Err(tf("create.error.duplicate", &[("id", &id)]));
        }
        let version = match &c.versions {
            Load::Ready(_) => c
                .version()
                .ok_or_else(|| t("create.error.version").to_owned())?,
            Load::Failed(e) => return Err(tf("create.error.manifest", &[("error", e)])),
            _ => return Err(t("create.error.manifest_loading").into()),
        };
        let loader = c.loader_kind();
        if let Some(kind) = loader {
            match &c.lversions {
                Load::Ready(v) if v.is_empty() => {
                    return Err(tf(
                        "create.error.no_loader",
                        &[("loader", &kind), ("version", &version)],
                    ));
                }
                Load::Ready(_) => {}
                Load::Failed(e) => return Err(tf("create.error.loader_list", &[("error", e)])),
                _ => return Err(t("create.error.loader_loading").into()),
            }
        }
        // Game-file restriction: no instance is created when it would need the game files.
        if (c.prepare || loader.is_some()) && tui_mc_core::game_files::restricted() {
            return Err(t("restricted.create").into());
        }
        Ok(CreateRequest {
            id,
            name,
            version,
            loader,
            loader_version: c.loader_version(),
            prepare: c.prepare || loader.is_some(),
        })
    }
    pub(super) fn run_create(&mut self, req: CreateRequest) {
        let tx = self.tx.clone();
        let id = req.id.clone();
        self.create.submitted = Some(id.clone());
        self.spawn(
            tf("task.create", &[("id", &id)]),
            Some(id),
            true,
            false,
            move |paths, d, c| async move {
                let warn = move |w: String| {
                    let _ = tx.try_send(super::Msg::Note(Level::Warn, w));
                };
                let msg = work::create_instance(
                    &paths,
                    d,
                    &req.id,
                    &req.name,
                    &req.version,
                    req.loader,
                    req.loader_version.as_deref(),
                    req.prepare,
                    &warn,
                    &c,
                )
                .await?;
                Ok(Output::Created(req.id, msg))
            },
        );
    }

    fn modrinth_key(&mut self, k: KeyEvent) {
        let c = &mut self.create;
        if c.mtyping {
            match k.code {
                KeyCode::Esc => {
                    if c.mquery.text().is_empty() {
                        return self.leave_create();
                    }
                    c.mtyping = false;
                }
                KeyCode::Enter => {
                    c.mtyping = false;
                    c.moffset = 0;
                    return self.modpack_search();
                }
                KeyCode::Down | KeyCode::Tab => c.mtyping = false,
                KeyCode::Char(ch) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                    c.mquery.insert(ch)
                }
                KeyCode::Backspace => c.mquery.backspace(),
                KeyCode::Left => c.mquery.left(),
                KeyCode::Right => c.mquery.right(),
                _ => {}
            }
            return;
        }
        if let Some(d) = &c.mdetail {
            let len = d.1.len() + 1; // + "newest release"
            match k.code {
                KeyCode::Esc | KeyCode::Backspace => c.mdetail = None,
                KeyCode::Up | KeyCode::Char('k') => c.mvnav.up(len),
                KeyCode::Down | KeyCode::Char('j') => c.mvnav.down(len),
                KeyCode::Enter => {
                    let version = c
                        .mvnav
                        .selected
                        .checked_sub(1)
                        .and_then(|i| d.1.get(i))
                        .map(|v| v.id.clone());
                    let project = d.0.id.clone();
                    let id = suggest_id(&d.0.slug);
                    self.dialog = Some(Dialog::Input {
                        title: t("create.modpack.id_title").into(),
                        prompt: t("create.modpack.id_prompt").into(),
                        input: TextInput::with(&id),
                        purpose: InputFor::ModpackId(project, version),
                    });
                }
                _ => {}
            }
            return;
        }
        let len = c.mhits.ready().map_or(0, Vec::len);
        match k.code {
            KeyCode::Esc => self.leave_create(),
            KeyCode::Char('/') => c.mtyping = true,
            KeyCode::Up | KeyCode::Char('k') if c.mnav.selected == 0 => c.mtyping = true,
            KeyCode::Up | KeyCode::Char('k') => c.mnav.up(len),
            KeyCode::Down | KeyCode::Char('j') => c.mnav.down(len),
            KeyCode::Char('n') if len > 0 => {
                c.moffset += 20;
                self.modpack_search();
            }
            KeyCode::Char('p') if c.moffset > 0 => {
                c.moffset = c.moffset.saturating_sub(20);
                self.modpack_search();
            }
            KeyCode::Enter => {
                let hit = c
                    .mhits
                    .ready()
                    .and_then(|h| h.get(c.mnav.selected))
                    .map(|h| (h.project_id.clone(), h.title.clone()));
                if let Some((id, title)) = hit {
                    self.detail_want = Some(id.clone());
                    self.spawn(
                        tf("task.read_modpack", &[("title", &title)]),
                        None,
                        false,
                        true,
                        move |_, d, c| async move {
                            work::project(d, &id, None, &c)
                                .await
                                .map(|p| Output::CreateModpack(Box::new(p)))
                        },
                    );
                }
            }
            _ => {}
        }
    }
    fn modpack_search(&mut self) {
        self.create.seq += 1;
        let seq = self.create.seq;
        self.create.mhits = Load::Loading;
        self.create.mnav = ListNav::default();
        let query = SearchQuery {
            text: self.create.mquery.text().trim().to_owned(),
            project_type: Some("modpack".into()),
            minecraft: None,
            loader: None,
            category: None,
            sort: work::sort_for(if self.create.mquery.text().trim().is_empty() {
                1
            } else {
                0
            }),
            limit: 20,
            offset: self.create.moffset,
        };
        self.spawn(
            t("task.search_modpacks"),
            None,
            false,
            true,
            move |_, d, c| async move {
                let r = work::search(d, query, &c).await.map_err(|e| e.to_string());
                Ok(Output::CreateSearch(seq, r))
            },
        );
    }

    fn local_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let c = &mut self.create;
        match k.code {
            KeyCode::Esc => return self.leave_create(),
            KeyCode::Enter if matches!(c.preview, Load::Ready(_)) && !ctrl => {
                let path = c.path.text().trim().to_owned();
                let stem = std::path::Path::new(&path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(suggest_id)
                    .unwrap_or_default();
                self.dialog = Some(Dialog::Input {
                    title: t("create.local.id_title").into(),
                    prompt: t("create.modpack.id_prompt").into(),
                    input: TextInput::with(&stem),
                    purpose: InputFor::ModpackId(path, None),
                });
                return;
            }
            KeyCode::Enter => {
                let typed = c.path.text().trim().to_owned();
                let path = std::path::PathBuf::from(&typed);
                if path.extension().is_none_or(|e| e != "mrpack") {
                    c.preview = Load::Failed(t("create.local.only_mrpack").into());
                    return;
                }
                c.preview = Load::Loading;
                self.spawn(
                    t("task.read_modpack_file"),
                    None,
                    false,
                    true,
                    move |_, _, c| async move {
                        let r = tui_mc_core::mrpack::plan(&path, &[], &c)
                            .map(|p| pack_preview(&p))
                            .map_err(|e| e.to_string());
                        Ok(Output::CreatePreview(typed, r))
                    },
                );
                return;
            }
            KeyCode::Char(ch) if !ctrl => c.path.insert(ch),
            KeyCode::Backspace => c.path.backspace(),
            KeyCode::Delete => c.path.delete(),
            KeyCode::Left => c.path.left(),
            KeyCode::Right => c.path.right(),
            KeyCode::Home => c.path.home(),
            KeyCode::End => c.path.end(),
            _ => return,
        }
        c.preview = Load::Idle; // the path changed: preview again
    }
}

/// Preview lines of a local pack (read and validated; nothing written).
fn pack_preview(p: &tui_mc_core::mrpack::PackPlan) -> Vec<String> {
    let mut out = vec![
        format!("{} {}", p.name, p.version_id),
        format!(
            "Minecraft {}{}",
            p.minecraft,
            p.loader
                .as_ref()
                .map(|(k, v)| format!(" · {k} {v}"))
                .unwrap_or_default()
        ),
        tf(
            "create.local.preview_files",
            &[
                ("files", &p.files.iter().filter(|f| f.selected).count()),
                ("overrides", &p.overrides.len()),
            ],
        ),
    ];
    let optional = p.files.iter().filter(|f| !f.selected).count();
    if optional > 0 {
        out.push(tf("create.local.preview_optional", &[("n", &optional)]));
    }
    out
}

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let [header, body, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(2),
    ])
    .areas(area);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {} ", t("create.title")), app.theme.title()),
            Span::styled(t("create.subtitle"), app.theme.dim()),
        ])),
        header,
    );
    let side_w = if body.width >= 80 { 30 } else { 0 };
    let [side, main] =
        Layout::horizontal([Constraint::Length(side_w), Constraint::Min(20)]).areas(body);
    if side_w > 0 {
        let lines: Vec<Line> = METHODS
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let on = i == app.create.method;
                let style = if on && app.create.in_methods {
                    app.theme.selected()
                } else if on {
                    app.theme.accent().add_modifier(Modifier::BOLD)
                } else if i == 4 {
                    app.theme.dim()
                } else {
                    app.theme.text()
                };
                Line::styled(
                    fit(
                        &format!(" {} {}", if on { app.theme.marker() } else { " " }, t(m)),
                        usize::from(side_w.saturating_sub(2)),
                    ),
                    style,
                )
            })
            .collect();
        f.render_widget(
            Paragraph::new(lines).block(block(app, t("create.methods"), app.create.in_methods)),
            side,
        );
    }
    match app.create.method {
        0 => draw_custom(f, app, main),
        1 => draw_modrinth(f, app, main),
        2 => draw_local(f, app, main),
        3 => draw::draw_import(f, app, main),
        _ => draw::para_pub(
            app,
            f,
            main,
            t("create.method.curseforge"),
            vec![
                Line::styled(t("create.curseforge.unavailable"), app.theme.warn()),
                Line::raw(""),
                Line::raw(t("create.curseforge.why")),
            ],
            false,
        ),
    }
    let hint = match app.create.method {
        _ if app.create.in_methods => t("create.hint.methods"),
        0 => t("create.hint.custom"),
        1 if app.create.mtyping => t("create.hint.modrinth_typing"),
        1 if app.create.mdetail.is_some() => t("create.hint.modrinth_detail"),
        1 => t("create.hint.modrinth"),
        2 => t("create.hint.local"),
        3 => t("create.hint.prism"),
        _ => t("create.hint.back"),
    };
    let note = app.notes.back().map_or(Line::raw(""), |n| {
        let style = match n.level {
            Level::Error => app.theme.error(),
            Level::Warn => app.theme.warn(),
            Level::Ok => app.theme.ok(),
            Level::Info => app.theme.text(),
        };
        Line::styled(n.text.clone(), style)
    });
    f.render_widget(
        Paragraph::new(vec![note, Line::styled(hint, app.theme.dim())]),
        status,
    );
}

fn field_label(app: &App, n: usize, key: &'static str) -> Span<'static> {
    let on = app.create.field == n && !app.create.in_methods;
    Span::styled(
        format!("{}{:<16}", if on { "▸ " } else { "  " }, t(key)),
        if on {
            app.theme.accent().add_modifier(Modifier::BOLD)
        } else {
            app.theme.dim()
        },
    )
}

fn draw_custom(f: &mut Frame, app: &mut App, area: Rect) {
    let b = block(app, t("create.method.custom"), !app.create.in_methods);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let c = &app.create;
    let w = usize::from(inner.width.saturating_sub(20)).max(8);
    let input_line = |n: usize, key: &'static str, input: &TextInput| {
        let (text, _) = input.view(w);
        Line::from(vec![
            field_label(app, n, key),
            Span::styled(text, app.theme.text()),
            Span::styled(
                if app.create.field == n && !app.create.in_methods {
                    "▏"
                } else {
                    ""
                },
                app.theme.accent(),
            ),
        ])
    };
    let mut lines = vec![
        input_line(F_NAME, "create.field.name", &c.name),
        input_line(F_ID, "create.field.id", &c.id),
        Line::from(vec![
            field_label(app, F_CATEGORY, "create.field.category"),
            Span::styled(
                CATEGORIES
                    .iter()
                    .enumerate()
                    .map(|(i, (_, k))| {
                        if i == c.category {
                            format!("[{}]", t(k))
                        } else {
                            format!(" {} ", t(k))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
                app.theme.text(),
            ),
        ]),
        Line::from(vec![
            field_label(app, F_VERSION, "create.field.version"),
            Span::styled(
                c.version().unwrap_or_else(|| "—".into()),
                app.theme.text().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if c.vquery.text().is_empty() {
                    format!("   {}", t("create.version_type_to_search"))
                } else {
                    format!("   {} {}", t("create.search"), c.vquery.text())
                },
                app.theme.dim(),
            ),
        ]),
    ];
    // The version list (a few rows) under the version field.
    let rows = 6usize.min(usize::from(inner.height.saturating_sub(14)).max(3));
    match &c.versions {
        Load::Ready(_) => {
            let shown = c.shown_versions();
            let mut nav = c.vnav;
            nav.clamp(shown.len());
            let off = nav.scroll(rows);
            if shown.is_empty() {
                lines.push(Line::styled(
                    format!("{:18}{}", "", t("create.no_versions")),
                    app.theme.dim(),
                ));
            }
            for (i, (id, _)) in shown.iter().enumerate().skip(off).take(rows) {
                let on = i == nav.selected;
                lines.push(Line::styled(
                    format!(
                        "{:18}{} {}",
                        "",
                        if on { app.theme.marker() } else { " " },
                        id
                    ),
                    if on && c.field == F_VERSION {
                        app.theme.selected()
                    } else if on {
                        app.theme.accent()
                    } else {
                        app.theme.text()
                    },
                ));
            }
            lines.push(Line::styled(
                format!(
                    "{:18}{}",
                    "",
                    tf("create.versions_count", &[("n", &shown.len())])
                ),
                app.theme.dim(),
            ));
        }
        Load::Loading | Load::Idle => lines.push(Line::styled(
            format!("{:18}{}", "", t("create.loading_versions")),
            app.theme.dim(),
        )),
        Load::Failed(e) => lines.push(Line::styled(
            format!(
                "{:18}{} ({})",
                "",
                tf("create.error.manifest", &[("error", e)]),
                t("create.retry")
            ),
            app.theme.error(),
        )),
    }
    lines.push(Line::from(vec![
        field_label(app, F_LOADER, "create.field.loader"),
        Span::styled(
            LOADERS
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let n = l.map_or(t("loader.vanilla").to_owned(), |k| k.to_string());
                    if i == c.loader {
                        format!("[{n}]")
                    } else {
                        format!(" {n} ")
                    }
                })
                .collect::<Vec<_>>()
                .join(""),
            app.theme.text(),
        ),
    ]));
    // Loader versions.
    let mut lv = vec![field_label(
        app,
        F_LOADER_VERSION,
        "create.field.loader_version",
    )];
    match (&c.lversions, c.loader_kind()) {
        (_, None) => lv.push(Span::styled(t("create.loader_none"), app.theme.dim())),
        (Load::Ready(v), Some(_)) => {
            let choice = match c.lnav.selected.checked_sub(1).and_then(|i| v.get(i)) {
                None => t("create.loader_latest").to_owned(),
                Some(r) => format!(
                    "{} ({}{})",
                    r.version,
                    r.channel,
                    if r.recommended {
                        format!(", {}", t("create.recommended"))
                    } else {
                        String::new()
                    }
                ),
            };
            lv.push(Span::styled(
                choice,
                app.theme.text().add_modifier(Modifier::BOLD),
            ));
            lv.push(Span::styled(
                format!("   {}", tf("create.loader_count", &[("n", &v.len())])),
                app.theme.dim(),
            ));
        }
        (Load::Failed(e), Some(_)) => lv.push(Span::styled(
            fit(&format!("{e} ({})", t("create.retry")), w),
            app.theme.error(),
        )),
        (_, Some(_)) if c.version().is_none() => lv.push(Span::styled(
            t("create.choose_version_first"),
            app.theme.dim(),
        )),
        _ => lv.push(Span::styled(t("create.loading_loader"), app.theme.dim())),
    }
    lines.push(Line::from(lv));
    if c.field == F_LOADER_VERSION
        && let Load::Ready(v) = &c.lversions
    {
        let mut nav = c.lnav;
        nav.clamp(v.len() + 1);
        let off = nav.scroll(rows);
        for i in (0..=v.len()).skip(off).take(rows) {
            let on = i == nav.selected;
            let label = match i.checked_sub(1).and_then(|j| v.get(j)) {
                None => t("create.loader_latest").to_owned(),
                Some(r) => format!(
                    "{} · {}{}",
                    r.version,
                    r.channel,
                    if r.recommended {
                        format!(" · {}", t("create.recommended"))
                    } else {
                        String::new()
                    }
                ),
            };
            lines.push(Line::styled(
                format!(
                    "{:18}{} {label}",
                    "",
                    if on { app.theme.marker() } else { " " }
                ),
                if on {
                    app.theme.selected()
                } else {
                    app.theme.text()
                },
            ));
        }
    }
    let forced = c.loader_kind().is_some();
    lines.push(Line::from(vec![
        field_label(app, F_PREPARE, "create.field.prepare"),
        Span::styled(
            format!(
                "{} {}",
                app.theme.check(c.prepare || forced),
                if forced {
                    t("create.prepare_forced")
                } else {
                    t("create.prepare_help")
                }
            ),
            app.theme.text(),
        ),
    ]));
    lines.push(Line::raw(""));
    let on = c.field == F_CREATE && !c.in_methods;
    lines.push(Line::styled(
        format!("  [ {} ]", t("create.button")),
        if on {
            app.theme.selected()
        } else {
            app.theme.accent().add_modifier(Modifier::BOLD)
        },
    ));
    if let Some(e) = &c.error {
        lines.push(Line::styled(format!("  {e}"), app.theme.error()));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        format!("  {}", t("create.validation_note")),
        app.theme.dim(),
    ));
    if tui_mc_core::game_files::RESTRICTED {
        lines.push(Line::styled(
            format!("  {}", t("restricted.banner")),
            app.theme.warn(),
        ));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_modrinth(f: &mut Frame, app: &mut App, area: Rect) {
    let b = block(app, t("create.method.modrinth"), !app.create.in_methods);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let c = &app.create;
    let (q, _) = c.mquery.view(usize::from(inner.width.saturating_sub(14)));
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{} ", t("create.search")), app.theme.dim()),
        Span::styled(q, app.theme.text()),
        Span::styled(if c.mtyping { "▏" } else { "" }, app.theme.accent()),
    ])];
    lines.push(Line::raw(""));
    if let Some(d) = &c.mdetail {
        lines.push(Line::styled(d.0.title.clone(), app.theme.title()));
        lines.push(Line::styled(
            fit(&d.0.description, usize::from(inner.width)),
            app.theme.dim(),
        ));
        lines.push(Line::raw(""));
        let rows = usize::from(inner.height.saturating_sub(7)).max(3);
        let mut nav = c.mvnav;
        nav.clamp(d.1.len() + 1);
        let off = nav.scroll(rows);
        for i in (0..=d.1.len()).skip(off).take(rows) {
            let on = i == nav.selected;
            let label = match i.checked_sub(1).and_then(|j| d.1.get(j)) {
                None => t("create.modpack.newest").to_owned(),
                Some(v) => format!(
                    "{} · {} · MC {} · {}",
                    v.version_number,
                    v.version_type,
                    v.game_versions.join(", "),
                    v.loaders.join(", ")
                ),
            };
            lines.push(Line::styled(
                fit(
                    &format!("{} {label}", if on { app.theme.marker() } else { " " }),
                    usize::from(inner.width),
                ),
                if on {
                    app.theme.selected()
                } else {
                    app.theme.text()
                },
            ));
        }
    } else {
        match &c.mhits {
            Load::Idle => lines.push(Line::styled(t("create.modpack.start"), app.theme.dim())),
            Load::Loading => lines.push(Line::styled(t("create.searching"), app.theme.dim())),
            Load::Failed(e) => lines.push(Line::styled(e.clone(), app.theme.error())),
            Load::Ready(h) if h.is_empty() => {
                lines.push(Line::styled(t("create.modpack.none"), app.theme.dim()))
            }
            Load::Ready(h) => {
                let rows = usize::from(inner.height.saturating_sub(3)).max(1);
                let mut nav = c.mnav;
                nav.clamp(h.len());
                let off = nav.scroll(rows);
                for (i, hit) in h.iter().enumerate().skip(off).take(rows) {
                    let on = i == nav.selected && !c.mtyping;
                    lines.push(Line::styled(
                        fit(
                            &format!(
                                "{} {} · {} · {}",
                                if on { app.theme.marker() } else { " " },
                                hit.title,
                                hit.author,
                                tf("create.modpack.downloads", &[("n", &hit.downloads)])
                            ),
                            usize::from(inner.width),
                        ),
                        if on {
                            app.theme.selected()
                        } else {
                            app.theme.text()
                        },
                    ));
                }
            }
        }
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_local(f: &mut Frame, app: &mut App, area: Rect) {
    let b = block(app, t("create.method.local"), !app.create.in_methods);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let c = &app.create;
    let (p, _) = c.path.view(usize::from(inner.width.saturating_sub(10)));
    let mut lines = vec![
        Line::styled(t("create.local.help"), app.theme.dim()),
        Line::raw(""),
        Line::from(vec![
            Span::styled(format!("{} ", t("create.local.path")), app.theme.dim()),
            Span::styled(p, app.theme.text()),
            Span::styled("▏", app.theme.accent()),
        ]),
        Line::raw(""),
    ];
    match &c.preview {
        Load::Idle => lines.push(Line::styled(
            t("create.local.enter_preview"),
            app.theme.dim(),
        )),
        Load::Loading => lines.push(Line::styled(t("create.local.reading"), app.theme.dim())),
        Load::Failed(e) => lines.push(Line::styled(e.clone(), app.theme.error())),
        Load::Ready(p) => {
            lines.extend(p.iter().map(|l| Line::raw(l.clone())));
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                t("create.local.enter_install"),
                app.theme.accent(),
            ));
        }
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(t("create.local.formats"), app.theme.dim()));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifiers_are_suggested_from_names() {
        assert_eq!(suggest_id("My Pack 2"), "my-pack-2");
        assert_eq!(suggest_id("  Été  Survie!! "), "t-survie");
        assert_eq!(suggest_id("SMP_world"), "smp_world");
        assert!(tui_mc_core::instances::validate_id(&suggest_id("Fabulously Optimized")).is_ok());
    }
}
