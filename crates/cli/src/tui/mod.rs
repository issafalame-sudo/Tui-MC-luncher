//! Interactive terminal UI (`tui-mc tui`, Cargo feature `tui`).
//!
//! Architecture: one render thread owns [`App`] and blocks on a bounded
//! channel (no polling); an input thread forwards Crossterm events; a small
//! Tokio runtime runs background work that calls core services directly and
//! posts typed results. Progress is read from the core `Progress` snapshots,
//! forwarded at most every 100 ms while a task runs. The screen is redrawn
//! only after an event changed something. The terminal is restored on normal
//! exit, error, panic, Ctrl-C and SIGTERM/SIGHUP.
mod about;
mod batch;
mod bugreport;
pub mod console;
mod console_ui;
mod create;
mod datapacks_ui;
mod dialogs;
mod draw;
mod history;
mod home;
pub mod i18n;
pub mod keys;
mod launch_ui;
mod modpack_ui;
mod nav;
mod organize;
pub mod packs;
mod persist;
mod review;
pub mod selection;
mod settings_ui;
pub mod shader_editor;
mod shaders_ui;
mod theme;
mod widgets;
mod work;
mod workspace;
mod worlds_ui;

use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use shader_editor::{Row, ShaderEditor};
use std::{
    collections::VecDeque,
    io::IsTerminal,
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    time::{Duration, Instant},
};
use theme::Theme;
use tui_mc_core::{
    Error, Result,
    content::{ChannelPolicy, ContentKind, Plan},
    downloads::{Cancellation, DownloadManager},
    loaders::LoaderKind,
    modrinth::{Project, ProjectSummary, SearchQuery, Version},
    paths::AppPaths,
    prism_import::{Preview, PrismInstance},
    progress::{Progress, Snapshot},
};
use widgets::{ListNav, TextInput};
pub use work::{InstanceRow, ModsView, ShaderView};

const QUEUE: usize = 256;
const MAX_TASKS: usize = 40;
const MAX_NOTES: usize = 6;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(350);

/// Screens of the instance workspace (see `nav::ENTRIES` for the sidebar:
/// Mods and Resource packs share `Content`, Worlds and Servers `Worlds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Content,
    Browse,
    Shaders,
    Worlds,
    Console,
    Tasks,
    Queue,
    /// Instance settings.
    Instance,
}
impl Tab {
    #[cfg(test)]
    pub const ALL: [Tab; 9] = [
        Tab::Overview,
        Tab::Content,
        Tab::Browse,
        Tab::Shaders,
        Tab::Worlds,
        Tab::Console,
        Tab::Tasks,
        Tab::Queue,
        Tab::Instance,
    ];
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Main,
    Detail,
}

pub enum Output {
    /// Readable instances, and unreadable instance directories (id, reason).
    Instances(Vec<InstanceRow>, Vec<(String, String)>),
    Mods(u64, Box<ModsView>),
    Updates(String, Plan),
    Plan(Plan),
    Done(String),
    Search(u64, Vec<ProjectSummary>),
    Project(Box<(Project, Vec<Version>)>),
    /// Installed project ids of (instance, kind), for marking browse rows.
    Installed(u64, String, ContentKind, std::collections::BTreeSet<String>),
    /// One unified batch preview: the plans and blocking problems of every
    /// content kind of a selection.
    Batch(Box<work::BatchOutcome>),
    /// A batch finished: (instance, message, queued project ids done).
    BatchDone(String, String, Vec<String>),
    Worlds(Box<WorldsView>),
    PackOrder(String, Box<tui_mc_core::resourcepacks::Listing>),
    TransferPreview(Box<tui_mc_core::worlds::transfer::Preview>),
    Status(
        String,
        std::result::Result<tui_mc_core::servers::Status, String>,
    ),
    /// An instance was deleted (its selection goes too: a recreated
    /// instance with the same id must not inherit it).
    Deleted(String),
    /// A world's datapack listing (opens or refreshes the datapack screen).
    Datapacks(Box<datapacks_ui::Listing>),
    /// A datapack change finished: (message, refreshed listing).
    DatapacksDone(String, Box<datapacks_ui::Listing>),
    /// (world, query, hits): stale answers are dropped.
    DatapackSearch(String, String, Vec<ProjectSummary>),
    /// Restored selection entries needing attention: (instance, project, why).
    SelectionCheck(Vec<(String, String, String)>),
    /// Versions of a queued project (instance, project id, versions).
    Versions(String, String, Vec<Version>),
    Shaders(u64, Box<ShaderView>),
    Editor(Box<ShaderEditor>),
    ShaderApplied(usize),
    Imports(Vec<PrismInstance>),
    ImportPreview(Box<(PrismInstance, Preview)>),
    Accounts(Vec<(String, String, bool)>),
    System(
        Box<(
            tui_mc_core::system::SystemInfo,
            Option<tui_mc_core::java::JavaInventory>,
        )>,
    ),
    Text(String, Vec<String>),
    ShaderImport(Vec<(String, String)>, Vec<String>),
    /// A new instance exists: (id, message). Opens its workspace when the
    /// user is still on the creation screen or Home.
    Created(String, String),
    /// The official version manifest: (id, type) newest first.
    CreateVersions(std::result::Result<Vec<create::VersionEntry>, String>),
    CreateLoaders(
        u64,
        std::result::Result<Vec<crate::milestone4::VersionRow>, String>,
    ),
    CreateSearch(u64, std::result::Result<Vec<ProjectSummary>, String>),
    CreateModpack(Box<(Project, Vec<Version>)>),
    /// (previewed path, result).
    CreatePreview(String, std::result::Result<Vec<String>, String>),
    Overview(Box<workspace::Overview>),
    /// Launch-settings editor read (global defaults or an instance).
    LaunchEditor(Box<launch_ui::LaunchEditor>),
    /// A setting saved, with the editor re-read.
    LaunchEditorSaved(String, Box<launch_ui::LaunchEditor>),
    /// (instance, modpack project, version id and label), newest first.
    PackVersions(String, String, Vec<(String, String)>),
    /// A modpack update or rollback planned, ready for confirmation.
    PackPreview(Box<modpack_ui::PackPreview>),
    /// A diagnostic report built for "Report a bug".
    BugReport(Box<bugreport::Preview>),
    /// Storage measured and a cleanup previewed.
    StorageReport(Box<tui_mc_core::cache_clean::Report>),
    /// A cleanup ended (outcome, the storage measured again).
    Cleaned(
        Box<tui_mc_core::cache_clean::Outcome>,
        Box<tui_mc_core::cache_clean::Report>,
    ),
}
// Messages are moved through a bounded queue of 256 entries; boxing the
// result variant would only add allocations.
#[allow(clippy::large_enum_variant)]
pub enum Msg {
    Input(Event),
    Note(Level, String),
    Done(u64, Result<Output>),
    Progress,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskState {
    Running,
    /// Pause requested: stopping at the next safe point.
    Pausing,
    /// Stopped with its partial downloads kept; `r` resumes.
    Paused,
    Succeeded(String),
    Failed(String),
    Cancelled,
}
/// What a pausable task does, so it can be started again after a pause.
/// Each runs through the same verified, transactional code as the first
/// time; downloads continue from their verified partial files (HTTP Range
/// with If-Range), and a pause never leaves a half-applied change behind
/// (interrupted transactions roll back).
#[derive(Clone)]
pub enum Resume {
    Prepare(String),
    Plan(Box<Plan>),
    Batch {
        instance: String,
        plans: Vec<Plan>,
        ids: Vec<String>,
    },
}
pub struct Task {
    pub id: u64,
    pub title: String,
    pub instance: Option<String>,
    pub state: TaskState,
    pub started: Instant,
    pub ended: Option<Instant>,
    pub progress: Option<tokio::sync::watch::Receiver<Snapshot>>,
    pub cancel: Cancellation,
    /// Silent tasks (list refreshes) are not shown in notifications.
    pub silent: bool,
    /// Present for tasks that can be paused and resumed.
    pub resume: Option<Resume>,
    /// For a failed task: the explanation and context shown by Enter on the
    /// Tasks screen (the error itself is in `state`).
    pub details: Vec<String>,
    /// Wall-clock start (Unix ms), for the persistent history.
    pub started_ms: u64,
    /// Content kinds a paused batch had already committed.
    pub applied: Vec<String>,
    /// What the task is, for decisions (its title is display text only and
    /// may be translated).
    pub kind: TaskKind,
    /// Restarted from a pause (shown as "resuming" until data arrives).
    pub resumed: bool,
    /// What this task changes in its instance (`touch` bits): when it ends
    /// (done, failed, cancelled or paused) exactly those views are
    /// invalidated (`content_changed`).
    pub changes: u8,
}

/// The kind of a task: code decides on this, never on the (translatable)
/// title. `op` is the stable operation name stored in the task history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaskKind {
    #[default]
    Other,
    Search,
    PlanBatch,
    InstallBatch,
    Plan,
    Apply,
    Join,
}
impl TaskKind {
    pub fn op(self) -> Option<&'static str> {
        match self {
            Self::Other => None,
            Self::Search => Some("Search"),
            Self::PlanBatch => Some("Plan batch"),
            Self::InstallBatch => Some("Install batch"),
            Self::Plan => Some("Plan"),
            Self::Apply => Some("Apply"),
            Self::Join => Some("Join"),
        }
    }
}

/// Content a task changes in its instance (bits of `Task::changes`).
pub(crate) mod touch {
    use tui_mc_core::content::ContentKind;
    pub const MODS: u8 = 1;
    pub const SHADERS: u8 = 2;
    pub const PACKS: u8 = 4;
    pub fn of(kind: ContentKind) -> u8 {
        match kind {
            ContentKind::Mod => MODS,
            ContentKind::Shader => SHADERS,
            ContentKind::ResourcePack => PACKS,
        }
    }
}
/// Refreshes requested while handling one event, merged so a completion
/// that asks for the same view twice starts one read (`flush_refreshes`).
mod refresh {
    pub const CONTENT: u8 = 1;
    pub const SHADERS: u8 = 2;
    pub const INSTALLED: u8 = 4;
    pub const OVERVIEW: u8 = 8;
    pub const WORLDS: u8 = 16;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
}
pub struct Note {
    pub level: Level,
    pub text: String,
}

/// Actions waiting for confirmation or input.
pub enum Pending {
    Delete(String),
    Stop(String),
    ApplyPlan(Box<Plan>),
    ClearQueue(String),
    ClearAllQueues,
    ClearHistory,
    RemoveDatapack(String, String, String),
    /// (instance, world, project id, title)
    InstallDatapack(String, String, String, String),
    TransferWorld {
        source: String,
        world: String,
        destination: String,
        folder: String,
        mode: tui_mc_core::worlds::transfer::Mode,
    },
    ApplyPackOrder {
        instance: String,
        active: Vec<String>,
        expected: Vec<String>,
        force: bool,
    },
    RemoveContent {
        instance: String,
        kind: ContentKind,
        key: String,
        prune: bool,
    },
    Identify,
    ApplyShader,
    DiscardShader,
    LeaveEditor,
    ResetAllShader,
    Quit,
    InstallModpack {
        project: String,
        version: Option<String>,
        id: String,
    },
    CreateInstance(Box<create::CreateRequest>),
    /// Open a (sanitized) URL in the desktop browser.
    OpenUrl(String),
    /// Continue to Home / Settings / a sidebar entry after the staged
    /// changes question.
    LeaveToHome,
    LeaveToSettings(usize),
    /// Close Settings (after the staged global launch edits are settled).
    CloseSettings,
    /// Rebuild the bug report with instance names (after the confirmation).
    BugReportNames,
    /// Apply a previewed modpack update or rollback.
    ApplyPack(Box<modpack_ui::PackPreview>),
    /// Clean these cache categories (previewed in Settings › Storage).
    CleanCache(Vec<tui_mc_core::cache_clean::CleanKind>),
    LeaveToEntry(usize),
    RestoreDefaults(String),
    DiscardPackOrder,
}
pub enum InputFor {
    DatapackImport(String, String),
    WorldDuplicate(String, String),
    WorldRename(String, String),
    WorldRestore(String, std::path::PathBuf),
    WorldExport(String, String),
    WorldImport(String),
    WorldDelete(String, String),
    /// (source instance, world folder): text is "destination [as name]".
    WorldTransfer(String, String),
    ServerAdd(String),
    Rename(String),
    Duplicate(String),
    ImportFile,
    ShaderExport,
    ShaderImport,
    PrismImport(Box<PrismInstance>, bool),
    ModpackId(String, Option<String>),
    DeleteConfirm(String),
    ExportInstance(String),
    LaunchField(tui_mc_core::launch_edit::LaunchField),
    /// File to export the shown bug report to.
    BugReportExport,
    /// Home: move an instance to a group (empty: no group).
    Group(String),
    /// Minecraft version whose official Java runtime to install or repair.
    InstallRuntime,
    BackupValue(String, launch_ui::Extra),
}
pub enum Dialog {
    Confirm {
        title: String,
        body: Vec<String>,
        pending: Pending,
        danger: bool,
    },
    Input {
        title: String,
        prompt: String,
        input: TextInput,
        purpose: InputFor,
    },
    Profiles {
        names: Vec<(String, String)>,
        nav: ListNav,
    },
    /// Choose the exact version of a queued project ("" = newest in channel).
    Versions {
        instance: String,
        project: String,
        names: Vec<(String, String)>,
        nav: ListNav,
    },
    /// Versions of an instance's modpack (Enter previews the change).
    PackVersions {
        instance: String,
        project: String,
        names: Vec<(String, String)>,
        nav: ListNav,
    },
    Message {
        title: String,
        body: Vec<String>,
    },
    /// The diagnostic report preview (Report a bug).
    BugReport {
        body: Vec<String>,
    },
    /// The interactive installation preview of a selection.
    Review(Box<review::Review>),
    /// Unsaved staged changes: a apply, d discard, Esc cancel.
    Leave {
        body: Vec<String>,
        then: Box<Pending>,
    },
}
/// An error for the interface, in its language: the game-files
/// restriction is explained by the catalog; other errors are the core's text.
pub(crate) fn error_text(e: &Error) -> String {
    match e {
        Error::Restricted { .. } => i18n::t("restricted.message").to_owned(),
        other => other.to_string(),
    }
}

pub const LOADERS: [Option<LoaderKind>; 5] = [
    None,
    Some(LoaderKind::Fabric),
    Some(LoaderKind::Quilt),
    Some(LoaderKind::Forge),
    Some(LoaderKind::NeoForge),
];

/// A server-list edit run on the worker pool.
type ServerEdit = Box<dyn FnOnce(&tui_mc_core::instances::InstanceStore) -> Result<()> + Send>;
pub struct WorldsView {
    pub instance: String,
    pub worlds: Vec<tui_mc_core::worlds::WorldInfo>,
    pub servers: Vec<tui_mc_core::servers::Server>,
    pub backups: usize,
}
pub struct Browse {
    pub kind: usize,
    pub query: TextInput,
    pub typing: bool,
    pub due: Option<Instant>,
    pub seq: u64,
    pub inflight: Option<Cancellation>,
    pub hits: Vec<ProjectSummary>,
    pub nav: ListNav,
    pub offset: u32,
    pub sort: usize,
    pub use_instance: bool,
    pub channel: ChannelPolicy,
    pub loading: bool,
    pub error: Option<String>,
    pub detail: Option<Box<(Project, Vec<Version>)>>,
    pub version_nav: ListNav,
}
pub const BROWSE_KINDS: [(&str, &str); 4] = [
    ("mod", "Mods"),
    ("modpack", "Modpacks"),
    ("shader", "Shaders"),
    ("resourcepack", "Resource packs"),
];

pub struct App {
    pub paths: AppPaths,
    /// The theme drawn: `prefs` plus the session's environment `overrides`.
    pub theme: Theme,
    /// Saved preferences (`tui.toml`); only these are ever written.
    pub prefs: theme::Prefs,
    /// Session-only environment overrides (`NO_COLOR`, ASCII terminals).
    pub overrides: theme::Overrides,
    /// Which screen is shown (Home first).
    pub route: nav::Route,
    /// The instance whose workspace is open (or was last open).
    pub current: Option<String>,
    pub tab: Tab,
    pub focus: Focus,
    pub instances: Vec<InstanceRow>,
    /// Home: highlighted entry (instances, then "+ Create instance").
    pub home_nav: ListNav,
    pub home_query: TextInput,
    pub home_typing: bool,
    pub create: create::CreateScreen,
    pub settings: settings_ui::SettingsState,
    pub about_back: nav::Route,
    pub about_scroll: u16,
    pub about_licenses: bool,
    /// Tasks screen: every instance's tasks (else only the current one's).
    pub tasks_all: bool,
    pub overview: Option<workspace::Overview>,
    /// The launch-settings editor shown (Settings › Minecraft defaults, or
    /// the current instance's Instance settings).
    pub launch_editor: Option<launch_ui::LaunchEditor>,
    /// Selection revision whose save failed (retried after a change).
    pub selection_failed: Option<u64>,
    /// Home organization (sort, order, groups, favorites, icons) and its
    /// file (None: in memory only, e.g. a newer-schema file).
    pub org: organize::Organization,
    pub org_path: Option<std::path::PathBuf>,
    /// Unreadable instance directories last reported.
    pub instance_problems: String,
    /// Settings › Storage: the last measurement and cleanup preview.
    pub storage_report: Option<tui_mc_core::cache_clean::Report>,
    /// The diagnostic report shown by "Report a bug".
    pub bug_report: Option<bugreport::Preview>,
    /// Cleanup categories chosen (partial and unreferenced by default).
    pub clean_kinds: std::collections::BTreeSet<tui_mc_core::cache_clean::CleanKind>,
    /// The session's download manager (built on first use), with the
    /// connection setting it was built for.
    downloads: Option<(u8, DownloadManager)>,
    /// Modrinth metadata shared by searches and plans of this session.
    pub metadata: std::sync::Arc<tui_mc_core::modrinth::cache::MetadataCache>,
    pub content: Option<ModsView>,
    pub content_kind: ContentKind,
    pub content_nav: ListNav,
    pub browse: Browse,
    pub shaders: Option<ShaderView>,
    pub shader_nav: ListNav,
    pub editor: Option<ShaderEditor>,
    pub tasks: VecDeque<Task>,
    pub task_nav: ListNav,
    pub imports: Vec<PrismInstance>,
    pub import_nav: ListNav,
    pub import_preview: Option<Box<(PrismInstance, Preview)>>,
    pub accounts: Option<Vec<(String, String, bool)>>,
    pub system: Option<
        Box<(
            tui_mc_core::system::SystemInfo,
            Option<tui_mc_core::java::JavaInventory>,
        )>,
    >,
    pub text_view: Option<(String, Vec<String>, usize)>,
    pub dialog: Option<Dialog>,
    pub help: bool,
    pub notes: VecDeque<Note>,
    pub quit: bool,
    pub dirty: bool,
    next_task: u64,
    tx: SyncSender<Msg>,
    /// Background runtime (taken at shutdown to bound its wait).
    rt: Option<tokio::runtime::Runtime>,
    /// Rows of the last rendered main list (for mouse mapping).
    pub hit: draw::HitMap,
    /// Persistent batch selection, per target instance.
    pub selection: selection::Selection,
    /// Where selections are saved (`None`: persistence off for this session).
    pub selection_path: Option<std::path::PathBuf>,
    /// Restored selections were checked against the instances once.
    pub selection_checked: bool,
    /// Persistent task history (disabled when retention is 0).
    pub history: history::History,
    /// Tasks screen shows the persistent history instead of this session.
    pub hist_view: bool,
    pub hist_nav: ListNav,
    /// Index into `history::Status::FILTERS`.
    pub hist_filter: usize,
    /// Only the selected instance's records.
    pub hist_instance: bool,
    pub hist_query: TextInput,
    pub hist_typing: bool,
    pub queue_nav: ListNav,
    /// Installed project ids for the browse target (instance, kind).
    pub installed: Option<(String, ContentKind, std::collections::BTreeSet<String>)>,
    /// Sequence numbers of the latest content, installed-id and shader
    /// reads: an older read finishing later is dropped, never shown.
    pub content_seq: u64,
    pub installed_seq: u64,
    pub shaders_seq: u64,
    /// The shown instance's Mods/Resource packs list or shader list changed
    /// while hidden: reloaded when its screen opens.
    pub content_stale: bool,
    pub shaders_stale: bool,
    /// `refresh` bits requested during the current event.
    pending_refresh: u8,
    /// A batch for this instance is planning or installing.
    pub batch_busy: Option<String>,
    pub bindings: keys::Bindings,
    /// Results that arrived while another dialog was open (shown after it).
    pub deferred: VecDeque<Dialog>,
    /// The project whose details were requested last (stale results dropped).
    pub detail_want: Option<String>,
    /// Scroll offset of the open message/confirmation dialog.
    pub dialog_scroll: u16,
    /// Searchable help: query, typing state, scroll.
    pub help_query: TextInput,
    pub help_typing: bool,
    pub help_scroll: u16,
    /// Full-screen console of one launch log (live or historical).
    pub console: Option<console::ConsoleView>,
    pub worlds: Option<WorldsView>,
    pub worlds_nav: ListNav,
    pub servers_nav: ListNav,
    /// Worlds (false) or servers (true) list has focus.
    pub servers_mode: bool,
    pub statuses: std::collections::BTreeMap<
        String,
        std::result::Result<tui_mc_core::servers::Status, String>,
    >,
    /// `--root` the TUI was started with (forwarded to launches).
    pub portable_root: Option<std::path::PathBuf>,
    /// Id of the task the last `spawn` started (None if it failed to start).
    pub last_spawned: Option<u64>,
    /// The task planning or installing the current batch.
    pub batch_task: Option<u64>,
    /// Session-only batch policy overrides and one-time exceptions, per
    /// instance (cleared after a successful batch; never saved).
    pub batch_how: std::collections::BTreeMap<String, work::BatchPolicy>,
    /// Resource-pack order editor (staged).
    pub pack_order: Option<packs::PackOrder>,
    /// The datapack screen of one world.
    pub datapacks: Option<datapacks_ui::DatapackScreen>,
    /// Last scheduled automatic backup per instance (this session).
    pub last_auto_backup: std::collections::BTreeMap<String, Instant>,
}

impl App {
    pub fn new(paths: AppPaths, theme: Theme, tx: SyncSender<Msg>) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("prism-tui-worker")
            .enable_all()
            .build()
            .map_err(|e| Error::io("start TUI runtime", "runtime", e))?;
        let prefs = theme::Prefs {
            theme: theme.name,
            borders: if theme.ascii {
                theme::Borders::Ascii
            } else {
                theme::Borders::Unicode
            },
            density: theme.density,
            ..theme::Prefs::default()
        };
        let mut app = Self {
            paths,
            theme,
            prefs,
            overrides: theme::Overrides::default(),
            route: nav::Route::Home,
            current: None,
            tab: Tab::Overview,
            focus: Focus::Main,
            instances: Vec::new(),
            home_nav: ListNav::default(),
            home_query: TextInput::default(),
            home_typing: false,
            create: create::CreateScreen::default(),
            settings: settings_ui::SettingsState::default(),
            about_back: nav::Route::Home,
            about_scroll: 0,
            about_licenses: false,
            tasks_all: false,
            overview: None,
            launch_editor: None,
            selection_failed: None,
            storage_report: None,
            bug_report: None,
            org: organize::Organization::default(),
            org_path: None,
            instance_problems: String::new(),
            clean_kinds: [
                tui_mc_core::cache_clean::CleanKind::Partial,
                tui_mc_core::cache_clean::CleanKind::Unreferenced,
            ]
            .into(),
            downloads: None,
            metadata: std::sync::Arc::new(tui_mc_core::modrinth::cache::MetadataCache::default()),
            content: None,
            content_kind: ContentKind::Mod,
            content_nav: ListNav::default(),
            browse: Browse {
                kind: 0,
                query: TextInput::default(),
                typing: false,
                due: None,
                seq: 0,
                inflight: None,
                hits: Vec::new(),
                nav: ListNav::default(),
                offset: 0,
                sort: 1,
                use_instance: true,
                channel: ChannelPolicy::Release,
                loading: false,
                error: None,
                detail: None,
                version_nav: ListNav::default(),
            },
            shaders: None,
            shader_nav: ListNav::default(),
            editor: None,
            tasks: VecDeque::new(),
            task_nav: ListNav::default(),
            imports: Vec::new(),
            import_nav: ListNav::default(),
            import_preview: None,
            accounts: None,
            system: None,
            text_view: None,
            dialog: None,
            help: false,
            notes: VecDeque::new(),
            quit: false,
            dirty: true,
            next_task: 1,
            tx,
            rt: Some(rt),
            hit: draw::HitMap::default(),
            selection: selection::Selection::default(),
            selection_path: None,
            selection_checked: false,
            history: history::History::disabled(),
            hist_view: false,
            hist_nav: ListNav::default(),
            hist_filter: 0,
            hist_instance: false,
            hist_query: TextInput::default(),
            hist_typing: false,
            queue_nav: ListNav::default(),
            installed: None,
            content_seq: 0,
            installed_seq: 0,
            shaders_seq: 0,
            content_stale: false,
            shaders_stale: false,
            pending_refresh: 0,
            batch_busy: None,
            bindings: keys::Bindings::defaults(),
            deferred: VecDeque::new(),
            detail_want: None,
            dialog_scroll: 0,
            help_query: TextInput::default(),
            help_typing: false,
            help_scroll: 0,
            console: None,
            worlds: None,
            worlds_nav: ListNav::default(),
            servers_nav: ListNav::default(),
            servers_mode: false,
            statuses: std::collections::BTreeMap::new(),
            portable_root: None,
            last_spawned: None,
            batch_task: None,
            batch_how: std::collections::BTreeMap::new(),
            pack_order: None,
            datapacks: None,
            last_auto_backup: std::collections::BTreeMap::new(),
        };
        app.bindings = keys::Bindings::load(&app.paths.config_dir);
        for w in app.bindings.warnings.clone() {
            app.note(
                Level::Warn,
                i18n::tf("app.keybindings_warning", &[("warning", &w)]),
            );
        }
        app.refresh_instances();
        Ok(app)
    }

    pub fn note(&mut self, level: Level, text: impl Into<String>) {
        let text: String = text.into().chars().filter(|c| !c.is_control()).collect();
        self.notes.push_back(Note { level, text });
        while self.notes.len() > MAX_NOTES {
            self.notes.pop_front();
        }
        self.dirty = true;
    }
    /// The workspace instance (the one last entered from Home).
    pub fn selected_instance(&self) -> Option<&InstanceRow> {
        let id = self.current.as_deref()?;
        self.instances.iter().find(|i| i.id == id)
    }
    /// Indexes of the tasks the Tasks screen lists, newest first: this
    /// instance's in a workspace, every task when asked (or from Home).
    pub fn visible_tasks(&self) -> Vec<usize> {
        let all = self.tasks_all || self.route != nav::Route::Workspace;
        (0..self.tasks.len())
            .rev()
            .filter(|&i| {
                all || self.tasks[i].instance.is_none() || self.tasks[i].instance == self.current
            })
            .collect()
    }
    /// Tasks whose work is still executing (a pausing task still is).
    pub fn running_tasks(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| matches!(t.state, TaskState::Running | TaskState::Pausing))
            .count()
    }

    /// Spawn background work. `progress` gives the work a reporting
    /// download manager whose snapshots the Tasks screen renders.
    fn spawn<F, Fut>(
        &mut self,
        title: impl Into<String>,
        instance: Option<String>,
        progress: bool,
        silent: bool,
        work: F,
    ) where
        F: FnOnce(AppPaths, DownloadManager, Cancellation) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<Output>> + Send + 'static,
    {
        let id = self.next_task;
        self.next_task += 1;
        self.last_spawned = None;
        let cancel = Cancellation::default();
        let (reporter, receiver) = if progress {
            let (r, rx) = Progress::channel();
            (Some(r), Some(rx))
        } else {
            (None, None)
        };
        // One download manager per session (one HTTPS client and connection
        // pool, one connection limit shared by every task): building a TLS
        // client per task cost milliseconds on every screen switch.
        let conns = self.prefs.connections;
        let base = match &self.downloads {
            Some((n, d)) if *n == conns => d.clone(),
            _ => match DownloadManager::new(self.paths.cache_dir.clone(), usize::from(conns)) {
                Ok(d) => {
                    let d = d.with_metadata_cache(self.metadata.clone());
                    self.downloads = Some((conns, d.clone()));
                    d
                }
                Err(e) => {
                    self.note(Level::Error, e.to_string());
                    return;
                }
            },
        };
        let downloads = match &reporter {
            Some(r) => base.reporting(r.clone()),
            None => base,
        };
        let tx = self.tx.clone();
        let paths = self.paths.clone();
        let c = cancel.clone();
        let Some(rt) = self.rt.as_ref() else {
            return self.note(Level::Error, i18n::t("app.runtime_stopped"));
        };
        if let Some(mut rx) = receiver.clone() {
            let tx = tx.clone();
            let done = cancel.clone();
            rt.spawn(async move {
                // Throttled wakeups: at most 10 redraws per second per task.
                loop {
                    tokio::select! {
                        changed = rx.changed() => if changed.is_err() { break; },
                        () = done.cancelled() => break,
                    }
                    let _ = tx.try_send(Msg::Progress);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            });
        }
        // Each task runs on the runtime's blocking pool and drives its own
        // future there: synchronous file work (copies, hashing, parsing)
        // never starves the async workers that run signal handling,
        // progress forwarding and downloads. A panicking task is reported
        // as a failure instead of staying "running" forever.
        let handle = rt.handle().clone();
        // Messages a task composes use the interface language (the active
        // language is per thread; worker threads start in English).
        let lang = i18n::active();
        rt.spawn_blocking(move || {
            i18n::set(lang);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handle.block_on(work(paths, downloads, c))
            }))
            .unwrap_or_else(|_| Err(Error::Invalid(i18n::t("app.task_panicked").into())));
            if let Some(r) = &reporter {
                r.complete(result.is_ok());
            }
            let _ = tx.send(Msg::Done(id, result));
        });
        self.tasks.push_back(Task {
            id,
            title: title.into(),
            instance,
            state: TaskState::Running,
            started: Instant::now(),
            ended: None,
            progress: receiver,
            cancel,
            silent,
            resume: None,
            details: Vec::new(),
            started_ms: history::now_ms(),
            changes: 0,
            applied: Vec::new(),
            kind: TaskKind::Other,
            resumed: false,
        });
        if !silent {
            self.record_task(id);
        }
        while self.tasks.len() > MAX_TASKS {
            // Never evict running, pausing or paused tasks (a paused one
            // holds its resume description).
            match self.tasks.iter().position(|t| {
                !matches!(
                    t.state,
                    TaskState::Running | TaskState::Pausing | TaskState::Paused
                )
            }) {
                Some(i) => {
                    self.tasks.remove(i);
                }
                None => break,
            }
        }
        self.last_spawned = Some(id);
        self.dirty = true;
    }

    pub fn refresh_instances(&mut self) {
        self.spawn(
            i18n::t("task.load_instances"),
            None,
            false,
            true,
            |paths, _, _| async move {
                work::instances(&paths).map(|(rows, problems)| Output::Instances(rows, problems))
            },
        );
    }
    pub(crate) fn refresh_content(&mut self) {
        if let Some(i) = self.selected_instance().map(|i| i.id.clone()) {
            let kind = self.content_kind;
            self.content_seq += 1;
            self.content_stale = false;
            let seq = self.content_seq;
            self.spawn(
                i18n::tf("task.scan", &[("dir", &kind.dir()), ("i", &i)]),
                Some(i.clone()),
                false,
                true,
                move |paths, d, c| async move {
                    work::mods(&paths, d, &i, kind, &c).map(|v| Output::Mods(seq, Box::new(v)))
                },
            );
        }
    }
    /// Start (or restart after a pause) a pausable task.
    fn start_resumable(&mut self, r: Resume, resumed: bool) {
        let suffix = if resumed {
            format!(" ({})", i18n::t("state.resumed_suffix"))
        } else {
            String::new()
        };
        match r.clone() {
            Resume::Prepare(id) => {
                let i = id.clone();
                self.spawn(
                    i18n::tf("task.prepare", &[("id", &id)]) + &suffix,
                    Some(id),
                    true,
                    false,
                    move |paths, d, c| async move {
                        work::prepare(&paths, d, &i, false, &c)
                            .await
                            .map(Output::Done)
                    },
                );
            }
            Resume::Plan(plan) => {
                let inst = plan.instance.clone();
                let kind = plan.kind;
                self.spawn(
                    i18n::tf(
                        "task.apply_plan",
                        &[("kind", &plan.kind.label()), ("inst", &inst)],
                    ) + &suffix,
                    Some(inst),
                    true,
                    false,
                    move |paths, d, c| async move {
                        work::apply(&paths, d, &plan, &c).await.map(Output::Done)
                    },
                );
                self.touches(touch::of(kind));
            }
            Resume::Batch {
                instance,
                plans,
                ids,
            } => {
                let n = ids.len();
                let kinds = plans.iter().fold(0, |b, p| b | touch::of(p.kind));
                self.batch_busy = Some(instance.clone());
                self.spawn(
                    i18n::tf("task.install_batch", &[("n", &n), ("instance", &instance)]) + &suffix,
                    Some(instance.clone()),
                    true,
                    false,
                    move |paths, d, c| async move {
                        let msg = work::apply_batch(&paths, d, &plans, &c).await?;
                        Ok(Output::BatchDone(instance, msg, ids))
                    },
                );
                self.touches(kinds);
                self.batch_task = self.last_spawned;
                if self.batch_task.is_none() {
                    self.batch_busy = None;
                }
            }
        }
        if let Some(id) = self.last_spawned
            && let Some(t) = self.tasks.iter_mut().find(|t| t.id == id)
        {
            t.kind = match &r {
                Resume::Plan(_) => TaskKind::Apply,
                Resume::Batch { .. } => TaskKind::InstallBatch,
                Resume::Prepare(_) => TaskKind::Other,
            };
            t.resumed = resumed;
            t.resume = Some(r);
        }
    }
    fn refresh_shaders(&mut self) {
        if let Some(i) = self.selected_instance().map(|i| i.id.clone()) {
            self.shaders_seq += 1;
            self.shaders_stale = false;
            let seq = self.shaders_seq;
            self.spawn(
                i18n::tf("task.scan_shaders", &[("i", &i)]),
                Some(i.clone()),
                false,
                true,
                move |paths, _, _| async move {
                    work::shader_view(&paths, &i).map(|v| Output::Shaders(seq, Box::new(v)))
                },
            );
        }
    }
    fn enter_tab(&mut self, tab: Tab) {
        if self.tab_has_unsaved(tab) {
            self.confirm_leave_editor();
            return;
        }
        self.tab = tab;
        self.focus = Focus::Main;
        self.dirty = true;
        if tab == Tab::Browse {
            self.refresh_installed();
        }
        if tab == Tab::Worlds {
            self.refresh_worlds();
        }
        if tab == Tab::Queue {
            let n = self
                .selected_instance()
                .map_or(0, |i| self.selection.count(&i.id));
            self.queue_nav.clamp(n);
        }
        if tab == Tab::Tasks {
            self.task_nav.clamp(self.visible_tasks().len());
        }
        match tab {
            Tab::Overview => self.refresh_overview(),
            Tab::Instance => {
                self.refresh_overview();
                if let Some(id) = self.current.clone() {
                    self.open_launch_editor(launch_ui::Scope::Instance(id));
                }
            }
            Tab::Console => {
                if let Some(id) = self.current.clone() {
                    self.open_console(&id);
                }
            }
            Tab::Content
                if self.content_stale
                    || self.content.as_ref().map(|c| Some(c.instance.as_str()))
                        != Some(self.selected_instance().map(|i| i.id.as_str()))
                    || self
                        .content
                        .as_ref()
                        .is_some_and(|c| c.kind != self.content_kind) =>
            {
                self.refresh_content()
            }
            Tab::Shaders
                if self.shaders.as_ref().map(|s| s.instance.as_str())
                    != self.selected_instance().map(|i| i.id.as_str()) =>
            {
                self.editor = None;
                self.refresh_shaders();
            }
            // Same instance, packs changed meanwhile: re-read the list
            // (an open editor and its staged values are kept).
            Tab::Shaders if self.shaders_stale => self.refresh_shaders(),
            _ => {}
        }
    }
    /// Unsaved shader settings when leaving the editor: apply, discard or
    /// stay (the staged changes are kept).
    fn confirm_leave_editor(&mut self) {
        self.confirm_leave(Pending::LeaveEditor);
    }

    pub fn handle(&mut self, msg: Msg) {
        // Ignored events (mouse motion, key releases) must not cancel a
        // redraw another message in the same drain asked for.
        let was_dirty = self.dirty;
        self.dirty = true;
        match msg {
            Msg::Quit => self.quit = true,
            Msg::Progress => {}
            Msg::Note(level, text) => self.note(level, text),
            Msg::Done(id, result) => self.finish(id, result),
            Msg::Input(Event::Key(k)) if k.kind != KeyEventKind::Release => self.key(k),
            Msg::Input(Event::Mouse(m)) => {
                let relevant = matches!(
                    m.kind,
                    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp | MouseEventKind::Down(_)
                );
                if relevant {
                    self.mouse(m);
                } else {
                    self.dirty = was_dirty;
                }
            }
            Msg::Input(Event::Paste(p)) => self.paste(&p),
            Msg::Input(Event::Resize(..)) => {}
            Msg::Input(_) => self.dirty = was_dirty,
        }
        if self.dialog.is_none()
            && let Some(d) = self.deferred.pop_front()
        {
            self.dialog = Some(d);
            self.dirty = true;
        }
        self.save_selection();
    }
    /// Write a task's current state to the persistent history (start and end
    /// only, never per progress update). Failures are reported.
    pub(crate) fn record_task(&mut self, id: u64) {
        if self.history.retention == 0 {
            return;
        }
        let Some(t) = self.tasks.iter().find(|t| t.id == id) else {
            return;
        };
        let (status, message) = match &t.state {
            TaskState::Running | TaskState::Pausing => (history::Status::Running, String::new()),
            TaskState::Paused => (history::Status::Paused, "paused".to_owned()),
            TaskState::Succeeded(m) => (history::Status::Succeeded, m.clone()),
            TaskState::Failed(m) => (history::Status::Failed, m.clone()),
            TaskState::Cancelled => (history::Status::Cancelled, "cancelled".to_owned()),
        };
        let progress = t.progress.as_ref().map(|rx| {
            let s = rx.borrow();
            (s.completed_files, s.total_files, s.downloaded_bytes)
        });
        let r = history::record(
            &self.history,
            t.id,
            t.kind.op(),
            &t.title,
            t.instance.as_deref(),
            t.started_ms,
            status,
            &message,
            &t.details,
            progress,
        );
        if let Err(e) = self.history.upsert(r) {
            self.note(
                Level::Error,
                i18n::tf("app.history_not_saved", &[("error", &e)]),
            );
        }
    }
    pub(crate) fn trim_history(&mut self) {
        self.history.retention = self.prefs.history;
        if self.prefs.history > 0 && self.history.path.is_none() {
            let (h, w) = history::History::load(
                &persist::state_path(&self.paths.data_dir, history::FILE),
                self.prefs.history,
            );
            self.history = h;
            if let Some(w) = w {
                self.note(Level::Warn, w);
            }
        }
        if let Err(e) = self.history.trim() {
            self.note(
                Level::Error,
                i18n::tf("app.history_not_trimmed", &[("error", &e)]),
            );
        }
    }
    /// Save changed selection queues (persistent selections on). A failure
    /// is reported once per change, never silent.
    pub(crate) fn save_selection(&mut self) {
        if !self.selection.dirty() {
            return;
        }
        let Some(path) = self.selection_path.clone() else {
            return;
        };
        // dev.12 review F5: after a failure, wait for the next change
        // (never retry on every key or progress tick).
        let rev = self.selection.revision();
        if self.selection_failed == Some(rev) {
            return;
        }
        if let Err(e) = self.selection.save(&path) {
            self.selection_failed = Some(rev);
            self.note(
                Level::Error,
                i18n::tf("app.selection_not_saved", &[("error", &e)]),
            );
        }
    }
    /// Restored selections, once the instance list is known: drop queues of
    /// deleted instances and check the rest in the background (projects
    /// still published, chosen versions still compatible, content installed
    /// meanwhile). Nothing is installed or downloaded.
    fn check_restored_selection(&mut self) {
        if self.selection_checked {
            return;
        }
        self.selection_checked = true;
        let existing: std::collections::BTreeSet<String> =
            self.instances.iter().map(|i| i.id.clone()).collect();
        let gone = self.selection.drop_missing(&existing);
        if !gone.is_empty() {
            self.note(
                Level::Warn,
                i18n::tf("app.selection_dropped", &[("ids", &gone.join(", "))]),
            );
        }
        let queues: Vec<(String, Vec<selection::QueueItem>)> = self
            .selection
            .instances()
            .into_iter()
            .map(|i| {
                let q = self.selection.items(&i).to_vec();
                (i, q)
            })
            .collect();
        if queues.is_empty() {
            return;
        }
        let n: usize = queues.iter().map(|(_, q)| q.len()).sum();
        self.note(
            Level::Info,
            i18n::tf("app.selection_restored", &[("n", &n)]),
        );
        self.spawn(
            i18n::t("task.check_selections"),
            None,
            false,
            true,
            move |paths, d, c| async move {
                let stale = work::check_selection(&paths, d, &queues, &c).await?;
                Ok(Output::SelectionCheck(stale))
            },
        );
    }
    /// Show a dialog produced by background work. Never replaces one the
    /// user is in (typing, confirming): it waits until that one closes, so
    /// a stray `y`/Enter can never confirm an unseen plan.
    pub(crate) fn show(&mut self, d: Dialog) {
        if self.dialog.is_some() {
            if self.deferred.len() >= 8
                && let Some(old) = self.deferred.pop_front()
            {
                if let Dialog::Review(r) = &old {
                    // Its one-time exceptions end with it (dev.12 review F3).
                    self.batch_how.remove(&r.out.instance);
                    self.batch_busy = None;
                }
                self.note(Level::Warn, i18n::t("app.results_overflow"));
            }
            self.deferred.push_back(d);
            self.note(Level::Info, i18n::t("app.result_ready"));
        } else {
            self.dialog = Some(d);
        }
    }

    fn finish(&mut self, id: u64, result: Result<Output>) {
        let task = self.tasks.iter().find(|t| t.id == id);
        let silent = task.map(|t| t.silent);
        let changed = task.and_then(|t| Some((t.instance.clone()?, t.changes)));
        self.finish_task(id, result);
        // The final state (done, failed, cancelled, paused) goes to history.
        if silent == Some(false) {
            self.record_task(id);
        }
        // Whatever the outcome (a failure or cancellation may follow a
        // committed part), the views of what it changed are re-read from
        // the instance's records: only committed files are ever listed.
        if let Some((instance, bits)) = changed
            && bits != 0
        {
            self.content_changed(&instance, bits);
        }
        self.flush_refreshes();
    }
    /// Projects of the committed kinds of a batch leave the selection.
    fn finish_applied_kinds(&mut self, instance: &str, ids: &[String], applied: &[String]) {
        let done: Vec<String> = self
            .selection
            .items(instance)
            .iter()
            .filter(|i| ids.contains(&i.project_id) && applied.iter().any(|a| a == i.kind.label()))
            .map(|i| i.project_id.clone())
            .collect();
        self.selection.finish(instance, &done);
        self.queue_nav.clamp(self.selection.count(instance));
    }
    /// Set the kind of the task just spawned.
    pub(crate) fn task_kind(&mut self, kind: TaskKind) {
        if let Some(id) = self.last_spawned
            && let Some(t) = self.tasks.iter_mut().find(|t| t.id == id)
        {
            t.kind = kind;
        }
    }
    /// Mark the task just spawned as changing `bits` of its instance.
    pub(crate) fn touches(&mut self, bits: u8) {
        if let Some(id) = self.last_spawned
            && let Some(t) = self.tasks.iter_mut().find(|t| t.id == id)
        {
            t.changes |= bits;
        }
    }
    /// `bits` of `instance` changed on disk. Views of another workspace
    /// are rebuilt when it opens (`enter_workspace`), so only the shown
    /// instance's views are touched: a visible one is re-read now, a
    /// hidden one is marked stale and re-read when its screen opens.
    pub(crate) fn content_changed(&mut self, instance: &str, bits: u8) {
        if self.current.as_deref() != Some(instance) {
            return;
        }
        let shown = |app: &App, tab: Tab| app.route == nav::Route::Workspace && app.tab == tab;
        if bits & touch::of(self.content_kind) != 0 {
            if shown(self, Tab::Content) {
                self.pending_refresh |= refresh::CONTENT;
            } else {
                self.content_stale = true;
            }
        }
        if bits & touch::SHADERS != 0 {
            if shown(self, Tab::Shaders) {
                self.pending_refresh |= refresh::SHADERS;
            } else {
                self.shaders_stale = true;
            }
        }
        if let Some(k) = self.browse_content_kind()
            && bits & touch::of(k) != 0
        {
            if shown(self, Tab::Browse) {
                self.pending_refresh |= refresh::INSTALLED;
            } else {
                // Re-read when Browse opens; never shown stale meanwhile.
                self.installed = None;
            }
        }
        if shown(self, Tab::Overview) || shown(self, Tab::Instance) {
            self.pending_refresh |= refresh::OVERVIEW;
        }
    }
    /// Start each refresh requested during this event once.
    pub(crate) fn flush_refreshes(&mut self) {
        let p = std::mem::take(&mut self.pending_refresh);
        if p & refresh::CONTENT != 0 {
            self.refresh_content();
        }
        if p & refresh::SHADERS != 0 {
            self.refresh_shaders();
        }
        if p & refresh::INSTALLED != 0 {
            self.refresh_installed();
        }
        if p & refresh::OVERVIEW != 0 {
            self.refresh_overview();
        }
        if p & refresh::WORLDS != 0 {
            self.refresh_worlds();
        }
    }
    fn finish_task(&mut self, id: u64, result: Result<Output>) {
        let Some(pos) = self.tasks.iter().position(|t| t.id == id) else {
            return;
        };
        let silent = self.tasks[pos].silent;
        let title = self.tasks[pos].title.clone();
        let kind = self.tasks[pos].kind;
        // A pause only counts when the task can be resumed: `c` during
        // "Pausing" drops the resume, and the task then ends as cancelled.
        let pausing =
            self.tasks[pos].state == TaskState::Pausing && self.tasks[pos].resume.is_some();
        let stopped = match &result {
            Err(Error::Cancelled) => Some(Vec::new()),
            Err(Error::Partial { applied, failed }) if matches!(**failed, Error::Cancelled) => {
                Some(applied.clone())
            }
            _ => None,
        };
        if pausing && let Some(applied) = stopped {
            // Kinds already applied are done: resuming re-runs only the rest,
            // and their projects leave the selection now (dev.12 review F2).
            if let Some(Resume::Batch {
                plans,
                instance,
                ids,
            }) = self.tasks[pos].resume.as_mut()
            {
                plans.retain(|p| !applied.iter().any(|a| a == p.kind.label()));
                let (instance, ids) = (instance.clone(), ids.clone());
                if !applied.is_empty() {
                    self.finish_applied_kinds(&instance, &ids, &applied);
                    self.tasks[pos].applied = applied.clone();
                }
            }
            self.tasks[pos].state = TaskState::Paused;
            self.tasks[pos].ended = Some(Instant::now());
            self.note(
                Level::Info,
                i18n::tf(
                    "app.task_paused",
                    &[
                        ("title", &title),
                        (
                            "applied",
                            &if applied.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    " ({})",
                                    i18n::tf(
                                        "app.already_applied",
                                        &[("kinds", &applied.join(", "))]
                                    )
                                )
                            },
                        ),
                    ],
                ),
            );
            return;
        }
        let result = match result {
            // Planned, but with blocking problems: a failed planning task in
            // the history; the review shows the problems and their actions.
            Ok(Output::Batch(out)) if !out.conflicts.is_empty() => {
                let n: usize = out.conflicts.iter().map(|c| c.diagnostics.len()).sum();
                self.tasks[pos].details = out
                    .conflicts
                    .iter()
                    .flat_map(|c| c.diagnostics.iter())
                    .map(|d| format!("{}: {} — {}", d.kind.label(), d.project, d.detail))
                    .collect();
                self.tasks[pos].state =
                    TaskState::Failed(i18n::tf("app.blocking_problems", &[("n", &n)]));
                self.tasks[pos].ended = Some(Instant::now());
                if self.batch_task == Some(id) {
                    self.batch_task = None;
                }
                self.apply_output(Output::Batch(out), silent, &title);
                return;
            }
            other => other,
        };
        let state = match &result {
            Ok(Output::Done(m)) => TaskState::Succeeded(m.clone()),
            Ok(_) => TaskState::Succeeded("done".into()),
            Err(Error::Cancelled) => TaskState::Cancelled,
            Err(Error::Partial { applied, failed }) if matches!(**failed, Error::Cancelled) => {
                TaskState::Failed(i18n::tf(
                    "app.cancelled_after",
                    &[("kinds", &applied.join(", "))],
                ))
            }
            Err(e) => TaskState::Failed(error_text(e)),
        };
        self.tasks[pos].state = state;
        self.tasks[pos].ended = Some(Instant::now());
        match result {
            Err(Error::Cancelled) => {
                if self.batch_task == Some(id) {
                    if let Some(i) = self.batch_busy.take() {
                        self.batch_how.remove(&i);
                    }
                    self.batch_task = None;
                }
                self.note(
                    Level::Warn,
                    i18n::tf("app.task_cancelled", &[("title", &title)]),
                );
            }
            Err(e) => {
                if !silent || !matches!(e, Error::Cancelled) {
                    self.note(Level::Error, format!("{title}: {}", error_text(&e)));
                }
                if kind == TaskKind::Search {
                    self.browse.loading = false;
                    self.browse.error = Some(e.to_string());
                }
                if self.batch_task == Some(id) {
                    let instance = self.batch_busy.take().unwrap_or_default();
                    self.batch_how.remove(&instance);
                    self.batch_task = None;
                    // Partial success: the kinds committed before the failure
                    // are installed; their projects leave the selection
                    // (the rest stays queued).
                    if let Error::Partial { applied, .. } = &e
                        && let Some(Resume::Batch { ids, .. }) = self.tasks[pos].resume.clone()
                    {
                        self.finish_applied_kinds(&instance, &ids, applied);
                    }
                    // The real cause, explained, in a dialog: never only a
                    // generic notice (the error note above stays too).
                    let planning = kind == TaskKind::PlanBatch;
                    let body = self.batch_failure(&instance, &e, planning);
                    self.tasks[pos].details = body.clone();
                    self.show(Dialog::Message {
                        title: if planning {
                            i18n::t("app.batch_not_planned").into()
                        } else {
                            i18n::t("app.batch_not_installed").into()
                        },
                        body,
                    });
                } else if matches!(kind, TaskKind::Apply | TaskKind::Plan) {
                    let ex = tui_mc_core::content::explain(&e);
                    let mut d = vec![i18n::tf("app.problem", &[("summary", &ex.summary)])];
                    d.extend(ex.advice.iter().map(|a| format!("  - {a}")));
                    self.tasks[pos].details = d;
                }
            }
            Ok(out) => self.apply_output(out, silent, &title),
        }
    }
    fn apply_output(&mut self, out: Output, silent: bool, title: &str) {
        match out {
            Output::Instances(rows, problems) => {
                // Reported once per distinct problem set, never hiding the
                // readable instances.
                let text = problems
                    .iter()
                    .map(|(id, why)| format!("{id}: {why}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                if !problems.is_empty() && self.instance_problems != text {
                    self.note(
                        Level::Warn,
                        i18n::tf(
                            "home.unreadable",
                            &[("n", &problems.len()), ("list", &text)],
                        ),
                    );
                }
                self.instance_problems = text;
                // Home keeps the highlighted instance (by id, not position).
                let rows_before = self.home_rows();
                let keep = rows_before
                    .get(self.home_nav.selected)
                    .map(|&i| self.instances[i].id.clone());
                let on_create =
                    self.home_nav.selected >= rows_before.len() && !rows_before.is_empty();
                self.instances = rows;
                let rows = self.home_rows();
                if let Some(k) = keep
                    && let Some(p) = rows.iter().position(|&i| self.instances[i].id == k)
                {
                    self.home_nav.selected = p;
                } else if on_create {
                    self.home_nav.selected = rows.len();
                }
                self.home_nav.clamp(rows.len() + 1);
                self.check_restored_selection();
            }
            Output::Deleted(id) => {
                self.selection.clear(&id);
                self.batch_how.remove(&id);
                self.note(Level::Ok, i18n::tf("app.deleted", &[("id", &id)]));
                if self.current.as_deref() == Some(id.as_str()) {
                    // Its workspace is gone: back to Home, nothing stale left.
                    self.leave_workspace_views();
                    self.current = None;
                    self.overview = None;
                    self.content = None;
                    self.shaders = None;
                    self.worlds = None;
                    if self.route == nav::Route::Workspace {
                        self.route = nav::Route::Home;
                    }
                }
                self.refresh_instances();
            }
            Output::Created(id, msg) => {
                self.note(Level::Ok, msg);
                self.refresh_instances();
                // dev.12 review F8: only the creation this form started
                // resets it and opens its workspace; another one finishing
                // never wipes a form being typed or moves you away.
                if self.create.submitted.as_deref() == Some(id.as_str()) {
                    let on_create = self.route == nav::Route::Create;
                    self.create = create::CreateScreen::default();
                    if (on_create || self.route == nav::Route::Home) && self.dialog.is_none() {
                        self.enter_workspace(&id);
                    }
                }
            }
            Output::CreateVersions(r) => {
                self.create.versions = match r {
                    Ok(v) => create::Load::Ready(v),
                    Err(e) => create::Load::Failed(e),
                };
                self.create_sync();
            }
            Output::CreateLoaders(seq, r) if seq == self.create.seq => {
                self.create.lversions = match r {
                    Ok(v) => create::Load::Ready(v),
                    Err(e) => create::Load::Failed(e),
                };
            }
            Output::CreateLoaders(..) => {} // stale: another loader/version since
            Output::CreateSearch(seq, r) if seq == self.create.seq => {
                self.create.mhits = match r {
                    Ok(v) => create::Load::Ready(v),
                    Err(e) => create::Load::Failed(e),
                };
            }
            Output::CreateSearch(..) => {}
            Output::CreateModpack(p) if self.detail_want.as_deref() == Some(p.0.id.as_str()) => {
                self.create.mdetail = Some(p);
                self.create.mvnav = ListNav::default();
            }
            Output::CreateModpack(_) => {}
            // dev.12 review F4: a preview of a path the form no longer
            // holds is dropped (Enter would confirm another file).
            Output::CreatePreview(path, _)
                if self.create.path.text().trim() != path
                    || !matches!(self.create.preview, create::Load::Loading) => {}
            Output::CreatePreview(_, r) => {
                self.create.preview = match r {
                    Ok(v) => create::Load::Ready(v),
                    Err(e) => create::Load::Failed(e),
                };
            }
            Output::Overview(o) if self.current.as_deref() == Some(o.instance.as_str()) => {
                self.overview = Some(*o);
            }
            Output::Overview(_) => {}
            Output::LaunchEditor(e) => self.accept_launch_editor(*e),
            Output::StorageReport(r) => self.storage_report = Some(*r),
            Output::PackVersions(_, _, names) if names.is_empty() => {
                self.note(Level::Info, i18n::t("pack.no_versions"));
            }
            Output::PackVersions(instance, project, names) => {
                let nav = ListNav::default();
                self.show(Dialog::PackVersions {
                    instance,
                    project,
                    names,
                    nav,
                });
            }
            Output::PackPreview(p) => self.show_pack_preview(*p),
            Output::BugReport(p) => self.show_bug_report(*p),
            Output::Cleaned(out, after) => {
                let level = if out.errors.is_empty() {
                    Level::Ok
                } else {
                    Level::Warn
                };
                self.note(
                    level,
                    i18n::tf(
                        "settings.storage.cleaned",
                        &[
                            ("files", &out.removed),
                            ("size", &mib(out.bytes)),
                            ("skipped", &out.skipped),
                            ("errors", &out.errors.len()),
                        ],
                    ),
                );
                self.storage_report = Some(*after);
            }
            Output::LaunchEditorSaved(msg, e) => {
                self.note(Level::Ok, msg);
                self.accept_launch_editor(*e);
            }
            Output::Datapacks(l) => self.show_datapacks(*l),
            Output::DatapacksDone(msg, l) => {
                self.note(Level::Ok, msg);
                if self.datapacks.is_some() {
                    self.show_datapacks(*l);
                }
            }
            Output::DatapackSearch(world, query, hits) => {
                if let Some(s) = self
                    .datapacks
                    .as_mut()
                    .filter(|s| s.world == world && s.query.text() == query)
                {
                    s.loading = false;
                    s.hits = hits;
                    s.hit_nav = ListNav::default();
                }
            }
            Output::SelectionCheck(stale) => {
                let n = stale.len();
                for (inst, project, why) in stale {
                    self.selection.mark_stale(&inst, &project, Some(why));
                }
                if n > 0 {
                    self.note(Level::Warn, i18n::tf("app.selection_stale", &[("n", &n)]));
                }
            }
            Output::Mods(seq, v)
                if seq != self.content_seq
                    || self.selected_instance().is_none_or(|i| i.id != v.instance)
                    || v.kind != self.content_kind =>
            {
                // An older scan, or one of another instance or kind: dropped.
            }
            Output::Mods(_, v) => {
                let same = self
                    .content
                    .as_ref()
                    .filter(|c| c.instance == v.instance && c.kind == v.kind);
                // dev.12 review F11: updates already applied (the project is
                // now at the planned version) are no longer announced.
                let updates = same.and_then(|c| c.updates.clone()).and_then(|mut u| {
                    u.items.retain(|i| {
                        !v.rows.iter().any(|r| {
                            (r.key == i.slug || r.key == i.project_id)
                                && r.version == i.version_number
                        })
                    });
                    (!u.items.is_empty()).then_some(u)
                });
                // The highlighted entry stays highlighted (by key) when the
                // list is re-read; the scroll position is kept.
                let keep = same
                    .and_then(|c| c.rows.get(self.content_nav.selected))
                    .map(|r| r.key.clone());
                self.content = Some(ModsView { updates, ..*v });
                if let Some(c) = &self.content {
                    if let Some(p) = keep.and_then(|k| c.rows.iter().position(|r| r.key == k)) {
                        self.content_nav.selected = p;
                    }
                    self.content_nav.clamp(c.rows.len());
                }
            }
            Output::Updates(instance, plan) => {
                if let Some(c) = self.content.as_mut().filter(|c| c.instance == instance) {
                    let n = plan.items.len();
                    c.updates = Some(plan);
                    self.note(Level::Info, i18n::tf("app.updates_available", &[("n", &n)]));
                }
            }
            Output::Plan(plan) => self.confirm_plan(plan),
            Output::Installed(seq, i, k, ids)
                if seq == self.installed_seq && self.current.as_deref() == Some(i.as_str()) =>
            {
                self.installed = Some((i, k, ids));
            }
            Output::Installed(..) => {} // older read or another instance
            // dev.12 review F7: only over the workspace it was read for.
            Output::PackOrder(instance, l)
                if self.route == nav::Route::Workspace
                    && self.current.as_deref() == Some(instance.as_str()) =>
            {
                self.pack_order = Some(packs::PackOrder::from_listing(&instance, *l))
            }
            Output::PackOrder(..) => {}
            Output::TransferPreview(p) => {
                let args: [(&str, &dyn std::fmt::Display); 5] = [
                    ("world", &format!("{:?}", p.world)),
                    ("from", &p.source_instance),
                    ("to", &p.destination_instance),
                    ("folder", &format!("{:?}", p.destination_folder)),
                    ("size", &mib(p.size_bytes)),
                ];
                let mut body = vec![if p.mode == tui_mc_core::worlds::transfer::Mode::Move {
                    i18n::tf("app.transfer_move", &args)
                } else {
                    i18n::tf("app.transfer_copy", &args)
                }];
                if p.name_conflict {
                    body.push(i18n::t("app.transfer_conflict").into());
                    self.show(Dialog::Message {
                        title: i18n::t("app.transfer_title").into(),
                        body,
                    });
                } else {
                    body.extend(
                        p.warnings
                            .iter()
                            .map(|w| i18n::tf("app.warning_line", &[("warning", w)])),
                    );
                    body.push(i18n::t("app.transfer_no_guarantee").into());
                    let danger = p.mode == tui_mc_core::worlds::transfer::Mode::Move;
                    let pending = Pending::TransferWorld {
                        source: p.source_instance.clone(),
                        world: p.world.clone(),
                        destination: p.destination_instance.clone(),
                        folder: p.destination_folder.clone(),
                        mode: p.mode,
                    };
                    self.show(Dialog::Confirm {
                        title: i18n::t("app.transfer_confirm").into(),
                        body,
                        pending,
                        danger,
                    });
                }
            }
            Output::Worlds(v) if self.selected_instance().is_none_or(|i| i.id != v.instance) => {}
            Output::Worlds(v) => {
                self.worlds_nav.clamp(v.worlds.len());
                self.servers_nav.clamp(v.servers.len());
                self.worlds = Some(*v);
            }
            Output::Status(addr, r) => {
                if self.statuses.len() > 256 {
                    self.statuses.clear();
                }
                self.statuses.insert(addr, r);
            }
            Output::Versions(instance, project, versions) => {
                let mut names = vec![(String::new(), i18n::t("app.newest_in_channel").to_owned())];
                names.extend(versions.iter().map(|v| {
                    (
                        v.id.clone(),
                        format!(
                            "{} ({}, {})",
                            v.version_number,
                            v.version_type,
                            v.date_published.get(..10).unwrap_or("")
                        ),
                    )
                }));
                self.show(Dialog::Versions {
                    instance,
                    project,
                    names,
                    nav: ListNav::default(),
                });
            }
            Output::Batch(out) => self.open_review(*out),
            Output::BatchDone(instance, msg, ids) => {
                self.batch_busy = None;
                self.batch_task = None;
                // One-time exceptions are used up; never kept.
                self.batch_how.remove(&instance);
                self.selection.finish(&instance, &ids);
                self.queue_nav.clamp(self.selection.count(&instance));
                self.note(Level::Ok, msg);
                // The changed views are re-read by `content_changed` (the
                // task's `changes`); Home's rows here.
                self.refresh_instances();
            }
            Output::Done(m) => {
                if !silent {
                    self.note(Level::Ok, m);
                }
                self.refresh_instances();
                if self.route == nav::Route::Workspace {
                    self.pending_refresh |= match self.tab {
                        Tab::Content => refresh::CONTENT,
                        Tab::Shaders => refresh::SHADERS,
                        Tab::Worlds => refresh::WORLDS,
                        Tab::Overview | Tab::Instance => refresh::OVERVIEW,
                        _ => 0,
                    };
                }
            }
            Output::Search(seq, hits) => {
                if seq == self.browse.seq {
                    self.browse.hits = hits;
                    self.browse.loading = false;
                    self.browse.error = None;
                    self.browse.nav = ListNav::default();
                }
            }
            Output::Project(p) if self.detail_want.as_deref() != Some(p.0.id.as_str()) => {}
            Output::Project(p) => {
                self.browse.detail = Some(p);
                self.browse.version_nav = ListNav::default();
            }
            Output::Shaders(seq, v)
                if seq != self.shaders_seq
                    || self.selected_instance().is_none_or(|i| i.id != v.instance) => {}
            Output::Shaders(_, v) => {
                self.shader_nav.clamp(v.packs.len());
                self.shaders = Some(*v);
            }
            // dev.12 review F1: an editor analysed for another instance (or
            // after leaving Shaders) is dropped: applying it would write to
            // that other instance while this one is shown.
            Output::Editor(e)
                if self.route != nav::Route::Workspace
                    || self.tab != Tab::Shaders
                    || self.current.as_deref() != Some(e.instance.as_str()) => {}
            Output::Editor(e) => {
                // Never replace an editor holding unapplied staged changes.
                match &self.editor {
                    Some(cur) if cur.dirty() => self.note(
                        Level::Warn,
                        i18n::tf("app.editor_reread", &[("pack", &cur.pack)]),
                    ),
                    _ => self.editor = Some(*e),
                }
            }
            Output::ShaderApplied(n) => {
                self.note(Level::Ok, i18n::tf("app.shader_written", &[("n", &n)]));
                // Written values are no longer pending; the reload shows them.
                if let Some(e) = self.editor.as_mut() {
                    e.discard();
                }
                self.reload_editor();
            }
            Output::Imports(v) => {
                if v.is_empty() {
                    self.note(Level::Info, i18n::t("app.no_prism_instances"));
                }
                self.imports = v;
                self.import_nav.clamp(self.imports.len());
            }
            Output::ImportPreview(p) => self.import_preview = Some(p),
            Output::Accounts(a) => self.accounts = Some(a),
            Output::System(s) => self.system = Some(s),
            Output::Text(title, lines) => self.text_view = Some((title, lines, 0)),
            Output::ShaderImport(set, unknown) => {
                if let Some(e) = self.editor.as_mut() {
                    e.reset_all();
                    let mut bad = Vec::new();
                    for (k, v) in &set {
                        if let Err(err) = e.set(k, v) {
                            bad.push(err);
                        }
                    }
                    let n = e.staged_count();
                    self.note(
                        Level::Info,
                        i18n::tf(
                            "app.shader_import_staged",
                            &[
                                ("n", &n),
                                ("unknown", &unknown.len()),
                                ("invalid", &bad.len()),
                            ],
                        ),
                    );
                }
            }
        }
        let _ = title;
    }
    fn reload_editor(&mut self) {
        if let Some(e) = &self.editor {
            let (i, p) = (e.instance.clone(), e.pack.clone());
            self.spawn(
                i18n::tf("task.analyze_shader", &[("p", &p)]),
                Some(i.clone()),
                false,
                true,
                move |paths, _, c| async move {
                    work::open_editor(&paths, &i, &p, &c).map(|e| Output::Editor(Box::new(e)))
                },
            );
        }
    }
    fn paste(&mut self, text: &str) {
        match &mut self.dialog {
            Some(Dialog::Input { input, .. }) => input.paste(text),
            Some(_) => {}
            None if self.route == nav::Route::Home && self.home_typing => {
                self.home_query.paste(text)
            }
            None if self.route == nav::Route::Create => {
                let c = &mut self.create;
                match c.method {
                    0 if c.field == 0 => c.name.paste(text),
                    0 if c.field == 1 => {
                        c.id.paste(text);
                        c.id_touched = true;
                    }
                    0 if c.field == 3 => c.vquery.paste(text),
                    1 if c.mtyping => c.mquery.paste(text),
                    2 => {
                        c.path.paste(text);
                        c.preview = create::Load::Idle;
                    }
                    _ => {}
                }
            }
            None if self.route == nav::Route::Settings && self.settings.typing => {
                self.settings.query.paste(text)
            }
            _ if self.browse.typing && self.tab == Tab::Browse => {
                self.browse.query.paste(text);
                self.browse.due = Some(Instant::now() + SEARCH_DEBOUNCE);
            }
            _ => {
                if let Some(s) = self.editor.as_mut().and_then(|e| e.search.as_mut()) {
                    s.paste(text);
                }
            }
        }
    }

    fn key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.request_quit();
            return;
        }
        // 1. Modal dialogs and help come first (Escape closes them).
        if self.dialog.is_some() {
            self.dialog_key(k);
            return;
        }
        if self.help {
            self.help_key(k);
            return;
        }
        match self.route {
            nav::Route::Home => return self.home_key(k),
            nav::Route::Create => {
                // F1 only: `?` may be text in the form.
                if k.code == KeyCode::F(1) {
                    self.help = true;
                    return;
                }
                return self.create_key(k);
            }
            nav::Route::Settings => {
                let free = self.settings.capture.is_none() && !self.settings.typing;
                if free && matches!(k.code, KeyCode::Char('?') | KeyCode::F(1)) {
                    self.help = true;
                    return;
                }
                if free && k.code == KeyCode::Char('q') {
                    return self.request_quit();
                }
                return self.global_settings_key(k);
            }
            nav::Route::About => return self.about_key(k),
            nav::Route::Tasks => return self.global_tasks_key(k),
            nav::Route::Workspace => {}
        }
        // 2. Full-screen overlays of the workspace handle their own keys
        // (Escape returns to the screen below).
        if self.pack_order.is_some() {
            self.pack_order_key(k);
            return;
        }
        if self.datapacks.is_some() {
            self.datapacks_key(k);
            return;
        }
        if self.console.is_some() {
            self.console_key(k);
            if self.console.is_none() && self.tab == Tab::Console {
                self.enter_tab(Tab::Overview);
            }
            return;
        }
        if self.text_view.is_some() {
            if let Some((_, lines, off)) = self.text_view.as_mut() {
                match k.code {
                    KeyCode::Esc | KeyCode::Char('q') => self.text_view = None,
                    KeyCode::Down | KeyCode::Char('j') => {
                        *off = (*off + 1).min(lines.len().saturating_sub(1))
                    }
                    KeyCode::Up | KeyCode::Char('k') => *off = off.saturating_sub(1),
                    KeyCode::PageDown => *off = (*off + 20).min(lines.len().saturating_sub(1)),
                    KeyCode::PageUp => *off = off.saturating_sub(20),
                    _ => {}
                }
            }
            return;
        }
        // 3. Text fields capture every printable key (no global shortcuts).
        if self.tab == Tab::Browse && self.browse.typing {
            self.browse_typing(k);
            return;
        }
        if self.tab == Tab::Shaders
            && self.editor.as_ref().is_some_and(|e| e.search.is_some())
            && self.focus != Focus::Sidebar
        {
            self.editor_search_key(k);
            return;
        }
        if self.tab == Tab::Tasks && self.hist_view && self.hist_typing {
            return self.history_key(k);
        }
        // 4. Nested views return to their parent; then the workspace
        // returns to Home.
        if k.code == KeyCode::Esc && self.workspace_escape() {
            return;
        }
        // Configurable bindings: user keys become the action's default key;
        // a rebound default is dropped. Esc, Ctrl-C, ? and F1 always pass.
        let Some(k) = self.bindings.translate(self.key_context(), k) else {
            return;
        };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('q') => return self.request_quit(),
            KeyCode::Char('?') | KeyCode::F(1) => return self.help = true,
            KeyCode::Tab => {
                return self.focus = match self.focus {
                    Focus::Sidebar => Focus::Main,
                    Focus::Main => Focus::Detail,
                    Focus::Detail => Focus::Sidebar,
                };
            }
            KeyCode::BackTab => {
                return self.focus = match self.focus {
                    Focus::Sidebar => Focus::Detail,
                    Focus::Main => Focus::Sidebar,
                    Focus::Detail => Focus::Main,
                };
            }
            KeyCode::Char(c @ '0'..='9')
                if !(self.tab == Tab::Shaders && self.editor.is_some()) =>
            {
                let i = if c == '0' {
                    9
                } else {
                    (c as usize) - ('1' as usize)
                };
                return self.enter_entry(i);
            }
            KeyCode::Char(',') => return self.enter_entry(nav::ENTRIES.len() - 1),
            KeyCode::F(5) => return self.refresh_current(),
            KeyCode::F(2) => return self.open_settings(settings_ui::CAT_ACCOUNTS),
            KeyCode::F(3) => return self.open_settings(0),
            KeyCode::F(4) => return self.open_settings(settings_ui::CAT_ADVANCED),
            KeyCode::Char('r') if ctrl => return self.refresh_current(),
            _ => {}
        }
        if self.focus == Focus::Sidebar {
            let n = nav::ENTRIES.len();
            let i = self.entry();
            match k.code {
                KeyCode::Up | KeyCode::Char('k') => self.enter_entry((i + n - 1) % n),
                KeyCode::Down | KeyCode::Char('j') => self.enter_entry((i + 1) % n),
                _ => {}
            }
            self.focus = if matches!(k.code, KeyCode::Enter | KeyCode::Right | KeyCode::Char('l')) {
                Focus::Main
            } else {
                Focus::Sidebar
            };
            return;
        }
        match self.tab {
            Tab::Overview => self.instances_key(k),
            Tab::Content => self.content_key(k),
            Tab::Browse => self.browse_key(k),
            Tab::Queue => self.queue_key(k),
            Tab::Worlds => self.worlds_key(k),
            Tab::Shaders => {
                if self.editor.is_some() {
                    self.editor_key(k)
                } else {
                    self.shaders_key(k)
                }
            }
            Tab::Tasks => self.tasks_key(k),
            Tab::Instance => self.instance_settings_key(k),
            Tab::Console => {
                if matches!(k.code, KeyCode::Enter | KeyCode::Char('l'))
                    && let Some(id) = self.current.clone()
                {
                    self.open_console(&id);
                }
            }
        }
    }
    /// Home → T: every instance's tasks; Escape returns Home.
    fn global_tasks_key(&mut self, k: KeyEvent) {
        if self.hist_view {
            if k.code == KeyCode::Esc && !self.hist_typing {
                self.hist_view = false;
                return;
            }
            return self.history_key(k);
        }
        match k.code {
            KeyCode::Esc => {
                self.route = nav::Route::Home;
                self.dirty = true;
            }
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
            _ => {
                if let Some(k) = self.bindings.translate("tasks", k) {
                    self.tasks_key(k)
                }
            }
        }
    }
    /// Help overlay: `/` searches actions, keys and contexts; arrows scroll;
    /// any other key closes it.
    fn help_key(&mut self, k: KeyEvent) {
        if self.help_typing {
            match k.code {
                KeyCode::Esc | KeyCode::Enter => self.help_typing = false,
                KeyCode::Backspace => self.help_query.backspace(),
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.help_query.insert(c);
                    self.help_scroll = 0;
                }
                _ => {}
            }
            return;
        }
        match k.code {
            KeyCode::Char('/') => self.help_typing = true,
            KeyCode::Down | KeyCode::Char('j') => {
                self.help_scroll = self.help_scroll.saturating_add(1)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.help_scroll = self.help_scroll.saturating_sub(1)
            }
            KeyCode::PageDown => self.help_scroll = self.help_scroll.saturating_add(10),
            KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(10),
            _ => {
                self.help = false;
                self.help_scroll = 0;
            }
        }
    }
    pub fn key_context(&self) -> &'static str {
        match self.route {
            nav::Route::Home => return "home",
            nav::Route::Create => return "create",
            nav::Route::Settings => return "settings",
            nav::Route::About => return "about",
            nav::Route::Tasks => return "tasks",
            nav::Route::Workspace => {}
        }
        if self.focus == Focus::Sidebar {
            return "global";
        }
        match self.tab {
            // The Overview keeps the "instances" action ids, so existing
            // keybinding files continue to work.
            Tab::Overview => "instances",
            Tab::Content => "content",
            Tab::Browse => "browse",
            Tab::Queue => "queue",
            Tab::Worlds if self.servers_mode => "servers",
            Tab::Worlds => "worlds",
            Tab::Shaders if self.editor.is_some() => "editor",
            Tab::Shaders => "shaders",
            Tab::Tasks => "tasks",
            Tab::Instance => "instance",
            Tab::Console => "console",
        }
    }
    fn refresh_current(&mut self) {
        match self.tab {
            Tab::Overview | Tab::Instance => {
                self.refresh_instances();
                self.refresh_overview();
            }
            Tab::Content => self.refresh_content(),
            Tab::Worlds => self.refresh_worlds(),
            Tab::Shaders if self.editor.is_some() => {
                if self.editor.as_ref().is_some_and(ShaderEditor::dirty) {
                    self.note(Level::Warn, i18n::t("app.apply_before_reload"));
                } else {
                    self.reload_editor();
                }
            }
            Tab::Shaders => self.refresh_shaders(),
            _ => self.enter_tab(self.tab),
        }
    }
    fn request_quit(&mut self) {
        let running = self.running_tasks();
        let unsaved = self.editor.as_ref().is_some_and(ShaderEditor::dirty);
        if running == 0 && !unsaved {
            self.quit = true;
            return;
        }
        let mut body = Vec::new();
        if running > 0 {
            body.push(i18n::tf("app.quit_running", &[("n", &running)]));
        }
        if unsaved {
            body.push(i18n::t("app.quit_staged").into());
        }
        body.push(i18n::t("app.quit_question").into());
        self.dialog = Some(Dialog::Confirm {
            title: i18n::t("home.key_quit").into(),
            body,
            pending: Pending::Quit,
            danger: true,
        });
    }
    fn nav_key(nav: &mut ListNav, len: usize, k: &KeyEvent) -> bool {
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => nav.up(len),
            KeyCode::Down | KeyCode::Char('j') => nav.down(len),
            KeyCode::PageUp => nav.page_up(len, draw::PAGE_ITEMS.get()),
            KeyCode::PageDown => nav.page_down(len, draw::PAGE_ITEMS.get()),
            KeyCode::Home | KeyCode::Char('g') => nav.home(),
            KeyCode::End | KeyCode::Char('G') => nav.end(len),
            _ => return false,
        }
        true
    }

    /// Overview of the workspace instance (action ids `instances.*`).
    fn instances_key(&mut self, k: KeyEvent) {
        let Some(inst) = self.selected_instance().cloned() else {
            if k.code == KeyCode::Char('n') {
                self.open_create_screen();
            }
            return;
        };
        let id = inst.id.clone();
        match k.code {
            KeyCode::Char('n') => self.open_create_screen(),
            KeyCode::Char('E') => {
                let home = std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_default();
                let dest = home.join(format!("{id}-prism-export.zip"));
                self.input(
                    i18n::t("overview.export_title"),
                    i18n::t("overview.export_prompt"),
                    &dest.display().to_string(),
                    InputFor::ExportInstance(id),
                );
            }
            KeyCode::Char('p') | KeyCode::Char('r') => {
                self.start_resumable(Resume::Prepare(id), false);
            }
            KeyCode::Char('v') => {
                let i = id.clone();
                self.spawn(
                    i18n::tf("task.verify", &[("id", &id)]),
                    Some(id),
                    true,
                    false,
                    move |paths, d, c| async move {
                        work::verify(&paths, &d, &i, &c).await.map(Output::Done)
                    },
                );
            }
            KeyCode::Char('R') => self.input(
                i18n::t("app.rename_title"),
                i18n::t("app.rename_prompt"),
                &inst.name,
                InputFor::Rename(id),
            ),
            KeyCode::Char('D') => self.input(
                i18n::t("app.duplicate_title"),
                i18n::t("app.duplicate_prompt"),
                &format!("{id}-copy"),
                InputFor::Duplicate(id),
            ),
            KeyCode::Delete | KeyCode::Char('x') => self.input(
                i18n::t("app.delete_title"),
                &i18n::tf("app.delete_prompt", &[("id", &id)]),
                "",
                InputFor::DeleteConfirm(id),
            ),
            KeyCode::Char('o') => self.open_instance_folder(&id),
            KeyCode::Char('l') => self.open_console(&id),
            KeyCode::Char('w') => self.enter_entry(5),
            KeyCode::Char('u') => self.pack_versions(),
            KeyCode::Char('b') => self.pack_rollback(),
            KeyCode::Enter => {
                let i = id.clone();
                self.spawn(
                    i18n::tf("task.read_history", &[("id", &id)]),
                    Some(id),
                    false,
                    true,
                    move |paths, _, _| async move {
                        let store = work::store(&paths)?;
                        let root = store.root().join(&i);
                        let mut lines = Vec::new();
                        for h in tui_mc_core::process::history(&root)? {
                            lines.push(i18n::tf(
                                "app.launch_line",
                                &[
                                    ("launch", &h.launch_id),
                                    ("state", &h.state),
                                    ("exit", &format!("{:?}", h.exit_code)),
                                    ("seconds", &(h.playtime_ms / 1000)),
                                    ("log", &h.log_path.display()),
                                ],
                            ));
                        }
                        if let Ok(r) = tui_mc_core::process::state(&root) {
                            let log = std::fs::read(&r.log_path).unwrap_or_default();
                            let tail =
                                String::from_utf8_lossy(&log[log.len().saturating_sub(16384)..])
                                    .into_owned();
                            lines.push(String::new());
                            lines
                                .push(i18n::tf("app.last_log", &[("path", &r.log_path.display())]));
                            lines.extend(tail.lines().map(tui_mc_core::shader_settings::sanitize));
                        }
                        if lines.is_empty() {
                            lines.push(i18n::t("app.no_launches_pending").into());
                        }
                        Ok(Output::Text(
                            i18n::tf("app.history_and_logs", &[("id", &i)]),
                            lines,
                        ))
                    },
                );
            }
            KeyCode::Char('L') => {
                self.dialog = Some(Dialog::Message {
                    title: i18n::t("app.launch_unavailable").into(),
                    body: vec![
                        i18n::t("app.launch_unavailable_1").into(),
                        i18n::t("app.launch_unavailable_2").into(),
                        i18n::t("app.launch_unavailable_3").into(),
                    ],
                })
            }
            KeyCode::Char('s') if inst.running => {
                self.dialog = Some(Dialog::Confirm {
                    title: i18n::t("app.stop_title").into(),
                    body: vec![i18n::tf("app.stop_body", &[("id", &id)])],
                    pending: Pending::Stop(id),
                    danger: true,
                })
            }
            KeyCode::Char('m') => self.enter_entry(1),
            _ => {}
        }
    }
    fn input(&mut self, title: &str, prompt: &str, initial: &str, purpose: InputFor) {
        self.dialog = Some(Dialog::Input {
            title: title.into(),
            prompt: prompt.into(),
            input: TextInput::with(initial),
            purpose,
        });
    }

    fn content_key(&mut self, k: KeyEvent) {
        let len = self.content.as_ref().map_or(0, |c| c.rows.len());
        if Self::nav_key(&mut self.content_nav, len, &k) {
            return;
        }
        let Some(view) = self.content.as_ref() else {
            return;
        };
        let (id, kind) = (view.instance.clone(), view.kind);
        let row = view.rows.get(self.content_nav.selected).cloned();
        let act = |app: &mut App, title: String, action: work::ModAction, key: String| {
            let i = id.clone();
            app.spawn(
                title,
                Some(id.clone()),
                false,
                false,
                move |paths, d, c| async move {
                    work::mod_action(&paths, d, &i, kind, &key, action, &c)
                        .await
                        .map(Output::Done)
                },
            );
            app.touches(touch::of(kind));
        };
        if k.code == KeyCode::Char('o') && kind == ContentKind::ResourcePack {
            return self.open_pack_order(id);
        }
        match k.code {
            KeyCode::Char('t') => {
                self.content_kind = match self.content_kind {
                    ContentKind::Mod => ContentKind::Shader,
                    ContentKind::Shader => ContentKind::ResourcePack,
                    ContentKind::ResourcePack => ContentKind::Mod,
                };
                self.content = None;
                self.refresh_content();
            }
            KeyCode::Char('U') => {
                let i = id.clone();
                self.spawn(
                    i18n::tf("task.plan_updates", &[("id", &id)]),
                    Some(id.clone()),
                    false,
                    false,
                    move |paths, d, c| async move {
                        work::plan_updates(&paths, d, &i, kind, Vec::new(), &c)
                            .await
                            .map(Output::Plan)
                    },
                );
                self.task_kind(TaskKind::Plan);
            }
            KeyCode::Char('c') => {
                let next = next_policy(view.channel);
                act(
                    self,
                    i18n::tf("task.set_channel", &[("id", &id)]),
                    work::ModAction::Channel(next),
                    String::new(),
                );
            }
            KeyCode::Char('i') => self.input(
                i18n::t("app.import_file_title"),
                &i18n::tf("app.import_file_prompt", &[("ext", &kind.extension())]),
                "",
                InputFor::ImportFile,
            ),
            KeyCode::Char('I') => {
                self.dialog = Some(Dialog::Confirm {
                    title: i18n::t("app.identify_title").into(),
                    body: vec![
                        i18n::t("app.identify_body_1").into(),
                        i18n::t("app.identify_body_2").into(),
                    ],
                    pending: Pending::Identify,
                    danger: false,
                })
            }
            KeyCode::Char('u') => {
                if let Some(r) = row.filter(|r| r.managed) {
                    let i = id.clone();
                    self.spawn(
                        i18n::tf("task.plan_update", &[("title", &r.title)]),
                        Some(id.clone()),
                        false,
                        false,
                        move |paths, d, c| async move {
                            work::plan_updates(&paths, d, &i, kind, vec![r.key], &c)
                                .await
                                .map(Output::Plan)
                        },
                    );
                    self.task_kind(TaskKind::Plan);
                }
            }
            KeyCode::Char('C') => {
                let i = id.clone();
                self.spawn(
                    i18n::tf("task.check_updates", &[("id", &id)]),
                    Some(id.clone()),
                    false,
                    false,
                    move |paths, d, c| async move {
                        work::plan_updates(&paths, d, &i, kind, Vec::new(), &c)
                            .await
                            .map(|p| Output::Updates(i, p))
                    },
                );
            }
            _ => {
                let Some(r) = row else { return };
                if !r.managed && k.code != KeyCode::Enter {
                    self.note(
                        Level::Warn,
                        i18n::tf("app.unmanaged", &[("file", &r.filename)]),
                    );
                    return;
                }
                match k.code {
                    KeyCode::Char('e') | KeyCode::Char(' ') if kind == ContentKind::Mod => act(
                        self,
                        i18n::tf("task.toggle", &[("title", &r.title)]),
                        work::ModAction::Enable(!r.enabled),
                        r.key,
                    ),
                    KeyCode::Char('P') => act(
                        self,
                        i18n::tf("task.pin", &[("title", &r.title)]),
                        work::ModAction::Pin(!r.pinned),
                        r.key,
                    ),
                    KeyCode::Char('b') => match work::rollback_plan(
                        &self.paths,
                        match DownloadManager::new(self.paths.cache_dir.clone(), 1) {
                            Ok(d) => d,
                            Err(e) => return self.note(Level::Error, e.to_string()),
                        },
                        &id,
                        kind,
                        &r.key,
                    ) {
                        Ok(plan) => self.confirm_plan(plan),
                        Err(e) => self.note(Level::Error, e.to_string()),
                    },
                    KeyCode::Char('x') | KeyCode::Char('X') => {
                        let prune = k.code == KeyCode::Char('X');
                        let mut body = vec![i18n::tf(
                            "app.remove_question",
                            &[("title", &r.title), ("file", &r.filename)],
                        )];
                        if !r.required_by.is_empty() {
                            body.push(i18n::tf(
                                "app.remove_required",
                                &[("names", &r.required_by.join(", "))],
                            ));
                        }
                        if prune {
                            body.push(i18n::t("app.remove_prune").into());
                        }
                        self.dialog = Some(Dialog::Confirm {
                            title: i18n::t("app.remove_title").into(),
                            body,
                            pending: Pending::RemoveContent {
                                instance: self
                                    .content
                                    .as_ref()
                                    .map(|c| c.instance.clone())
                                    .unwrap_or_default(),
                                kind: self.content.as_ref().map_or(self.content_kind, |c| c.kind),
                                key: r.key,
                                prune,
                            },
                            danger: true,
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    fn browse_typing(&mut self, k: KeyEvent) {
        let q = &mut self.browse.query;
        match k.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Down | KeyCode::Tab => {
                self.browse.typing = false;
                if k.code == KeyCode::Enter {
                    self.browse.due = Some(Instant::now());
                }
                return;
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => q.insert(c),
            KeyCode::Backspace => q.backspace(),
            KeyCode::Delete => q.delete(),
            KeyCode::Left => q.left(),
            KeyCode::Right => q.right(),
            KeyCode::Home => q.home(),
            KeyCode::End => q.end(),
            _ => return,
        }
        self.browse.offset = 0;
        self.browse.due = Some(Instant::now() + SEARCH_DEBOUNCE);
    }
    /// Start the debounced search if due; returns the next deadline.
    pub fn tick(&mut self) -> Option<Instant> {
        // Console following: bounded 4 Hz polling, only while following.
        let console_due = match self.console.as_mut() {
            Some(c) if c.follow => {
                if c.poll() > 0 {
                    self.dirty = true;
                }
                c.polls = c.polls.wrapping_add(1);
                if c.polls % 8 == 0 {
                    let root = work::store(&self.paths).map(|s| s.root().join(&c.instance));
                    let live = root
                        .ok()
                        .and_then(|r| tui_mc_core::process::state(&r).ok())
                        .is_some_and(|r| r.state == "running" && r.log_path == c.path);
                    if live != c.live {
                        c.live = live;
                        self.dirty = true;
                    }
                }
                Some(Instant::now() + Duration::from_millis(250))
            }
            _ => None,
        };
        // Scheduled automatic world backups (only while the TUI runs).
        let mut backup_due: Option<Instant> = None;
        let scheduled: Vec<(String, u32)> = self
            .instances
            .iter()
            .filter(|i| i.backup_interval_minutes > 0 && !i.running)
            .map(|i| (i.id.clone(), i.backup_interval_minutes))
            .collect();
        for (id, minutes) in scheduled {
            let every = Duration::from_secs(u64::from(minutes) * 60);
            let last = *self
                .last_auto_backup
                .entry(id.clone())
                .or_insert_with(Instant::now);
            if last.elapsed() >= every {
                self.last_auto_backup.insert(id.clone(), Instant::now());
                let i = id.clone();
                self.spawn(
                    i18n::tf("task.scheduled_backup", &[("id", &id)]),
                    Some(id),
                    false,
                    true,
                    move |paths, _, c| async move {
                        let r =
                            tui_mc_core::worlds::policy::run(&work::store(&paths)?, &i, None, &c)?;
                        let made = r.iter().filter(|x| x.backup.is_some()).count();
                        let skipped = r.iter().filter(|x| x.skipped.is_some()).count();
                        Ok(Output::Done(i18n::tf(
                            "app.scheduled_backup_done",
                            &[("id", &i), ("made", &made), ("skipped", &skipped)],
                        )))
                    },
                );
            } else {
                let next = last + every;
                backup_due = Some(backup_due.map_or(next, |d| d.min(next)));
            }
        }
        let console_due = match (console_due, backup_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let Some(due) = self.browse.due else {
            return console_due;
        };
        if Instant::now() < due {
            return Some(console_due.map_or(due, |c| c.min(due)));
        }
        self.browse.due = None;
        self.search_now();
        console_due
    }
    fn search_now(&mut self) {
        if let Some(c) = self.browse.inflight.take() {
            c.cancel(); // obsolete search
        }
        self.browse.seq += 1;
        let seq = self.browse.seq;
        let (pt, _) = BROWSE_KINDS[self.browse.kind];
        let target = self.browse_target();
        let query = SearchQuery {
            text: self.browse.query.text().to_owned(),
            project_type: Some(pt.into()),
            minecraft: target.as_ref().map(|t| t.0.clone()),
            loader: target
                .as_ref()
                .and_then(|t| t.1.first().cloned())
                .filter(|_| pt != "resourcepack"),
            category: None,
            sort: work::sort_for(self.browse.sort),
            limit: 25,
            offset: self.browse.offset,
        };
        self.browse.loading = true;
        self.browse.detail = None;
        self.spawn(
            i18n::tf(
                "task.search",
                &[("kind", &BROWSE_KINDS[self.browse.kind].1)],
            ),
            None,
            false,
            true,
            move |_, d, c| async move {
                work::search(d, query, &c)
                    .await
                    .map(|h| Output::Search(seq, h))
            },
        );
        self.task_kind(TaskKind::Search);
        self.browse.inflight = self.tasks.back().map(|t| t.cancel.clone());
    }
    /// Compatibility target of the selected instance for a content kind
    /// (always applied to queued projects: they belong to that instance).
    fn browse_target_for(&self, kind: ContentKind) -> Option<(String, Vec<String>)> {
        let inst = self.selected_instance()?;
        let store = work::store(&self.paths).ok()?;
        tui_mc_core::content::target(&store, &inst.id, kind)
            .ok()
            .map(|t| (t.minecraft, t.loaders))
    }
    fn browse_target(&self) -> Option<(String, Vec<String>)> {
        if !self.browse.use_instance || BROWSE_KINDS[self.browse.kind].0 == "modpack" {
            return None;
        }
        let inst = self.selected_instance()?;
        let store = work::store(&self.paths).ok()?;
        let kind = match BROWSE_KINDS[self.browse.kind].0 {
            "mod" => ContentKind::Mod,
            "shader" => ContentKind::Shader,
            _ => ContentKind::ResourcePack,
        };
        tui_mc_core::content::target(&store, &inst.id, kind)
            .ok()
            .map(|t| (t.minecraft, t.loaders))
    }
    fn browse_key(&mut self, k: KeyEvent) {
        if self.focus == Focus::Detail {
            let len = self.browse.detail.as_ref().map_or(0, |d| d.1.len());
            if Self::nav_key(&mut self.browse.version_nav, len, &k) {
                return;
            }
        } else if Self::nav_key(&mut self.browse.nav, self.browse.hits.len(), &k) {
            return;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Enter if ctrl => return self.start_batch(),
            KeyCode::Char(' ') => return self.browse_toggle(),
            KeyCode::Char('a') => return self.browse_select_all(),
            KeyCode::Char('S') => return self.enter_tab(Tab::Queue),
            KeyCode::Char('i')
                if self.browse_content_kind().is_some()
                    && self
                        .selected_instance()
                        .is_some_and(|i| self.selection.count(&i.id) > 0) =>
            {
                return self.start_batch();
            }
            _ => {}
        }
        match k.code {
            KeyCode::Char('/') => self.browse.typing = true,
            KeyCode::Char('t') => {
                self.browse.kind = (self.browse.kind + 1) % BROWSE_KINDS.len();
                self.browse.offset = 0;
                // Results of the previous kind must never be selected as the new one.
                self.browse.hits.clear();
                self.browse.nav = ListNav::default();
                self.browse.detail = None;
                self.refresh_installed();
                self.search_now();
            }
            KeyCode::Char('f') => {
                self.browse.use_instance = !self.browse.use_instance;
                self.search_now();
            }
            KeyCode::Char('s') => {
                self.browse.sort = (self.browse.sort + 1) % 5;
                self.search_now();
            }
            KeyCode::Char('c') => {
                // A display filter only: never the installation policy.
                self.browse.channel = match self.browse.channel {
                    ChannelPolicy::Beta => ChannelPolicy::Alpha,
                    ChannelPolicy::Alpha => ChannelPolicy::Release,
                    _ => ChannelPolicy::Beta,
                };
            }
            KeyCode::Char('n') | KeyCode::Right => {
                self.browse.offset += 25;
                self.search_now();
            }
            KeyCode::Char('p') | KeyCode::Left if self.browse.offset > 0 => {
                self.browse.offset = self.browse.offset.saturating_sub(25);
                self.search_now();
            }
            KeyCode::Enter => {
                if let Some(h) = self.browse.hits.get(self.browse.nav.selected) {
                    let id = h.project_id.clone();
                    self.detail_want = Some(id.clone());
                    let target = self.browse_target();
                    self.spawn(
                        i18n::tf("task.load_hit", &[("title", &h.title)]),
                        None,
                        false,
                        true,
                        move |_, d, c| async move {
                            work::project(d, &id, target, &c)
                                .await
                                .map(|p| Output::Project(Box::new(p)))
                        },
                    );
                }
            }
            KeyCode::Char('i') => self.browse_install(),
            _ => {}
        }
    }
    fn browse_install(&mut self) {
        let Some(hit) = self.browse.hits.get(self.browse.nav.selected).cloned() else {
            return;
        };
        let version = self
            .browse
            .detail
            .as_ref()
            .filter(|d| d.0.id == hit.project_id && self.focus == Focus::Detail)
            .and_then(|d| d.1.get(self.browse.version_nav.selected))
            .map(|v| v.id.clone());
        let pt = BROWSE_KINDS[self.browse.kind].0;
        if pt == "modpack" {
            self.input(
                i18n::t("app.install_modpack"),
                i18n::t("app.new_instance_id"),
                &hit.slug.replace('_', "-"),
                InputFor::ModpackId(hit.project_id, version),
            );
            return;
        }
        let Some(inst) = self.selected_instance().map(|i| i.id.clone()) else {
            return self.note(Level::Warn, i18n::t("app.open_instance_first"));
        };
        let kind = match pt {
            "mod" => ContentKind::Mod,
            "shader" => ContentKind::Shader,
            _ => ContentKind::ResourcePack,
        };
        // A single install never inherits a batch review's one-time
        // exceptions or policy override.
        let how = work::BatchPolicy::default();
        let project = hit.project_id.clone();
        self.spawn(
            i18n::tf("task.plan_install", &[("title", &hit.title)]),
            Some(inst.clone()),
            false,
            false,
            move |paths, d, c| async move {
                work::plan_install(
                    &paths,
                    d,
                    &inst,
                    kind,
                    &project,
                    version.as_deref(),
                    how,
                    &c,
                )
                .await
                .map(Output::Plan)
            },
        );
        self.task_kind(TaskKind::Plan);
    }

    /// History records shown: newest first, filtered by status, instance
    /// and the search text.
    pub(crate) fn history_rows(&self) -> Vec<&history::Record> {
        let status = history::Status::FILTERS[self.hist_filter % history::Status::FILTERS.len()];
        let inst = self.selected_instance().map(|i| i.id.as_str());
        let q = self.hist_query.text().to_lowercase();
        self.history
            .records
            .iter()
            .rev()
            .filter(|r| status.is_none_or(|s| r.status == s))
            .filter(|r| !self.hist_instance || r.instance.as_deref() == inst)
            .filter(|r| {
                q.is_empty()
                    || r.title.to_lowercase().contains(&q)
                    || r.message.to_lowercase().contains(&q)
                    || r.details.iter().any(|d| d.to_lowercase().contains(&q))
            })
            .collect()
    }
    fn history_key(&mut self, k: KeyEvent) {
        if self.hist_typing {
            match k.code {
                KeyCode::Esc | KeyCode::Enter => self.hist_typing = false,
                KeyCode::Backspace => self.hist_query.backspace(),
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.hist_query.insert(c)
                }
                _ => {}
            }
            self.hist_nav = ListNav::default();
            return;
        }
        let len = self.history_rows().len();
        if Self::nav_key(&mut self.hist_nav, len, &k) {
            return;
        }
        match k.code {
            KeyCode::Char('H') | KeyCode::Esc => self.hist_view = false,
            KeyCode::Char('/') => self.hist_typing = true,
            KeyCode::Char('f') => {
                self.hist_filter = (self.hist_filter + 1) % history::Status::FILTERS.len();
                self.hist_nav = ListNav::default();
            }
            KeyCode::Char('i') => {
                self.hist_instance = !self.hist_instance;
                self.hist_nav = ListNav::default();
            }
            KeyCode::Enter => {
                if let Some(r) = self.history_rows().get(self.hist_nav.selected).copied() {
                    let mut body = vec![
                        format!("{} · {}", r.status.label(), r.title),
                        i18n::tf(
                            "app.history_instance_line",
                            &[
                                (
                                    "instance",
                                    &r.instance.as_deref().unwrap_or(i18n::t("app.none")),
                                ),
                                (
                                    "duration",
                                    &r.duration_s()
                                        .map_or(i18n::t("app.unknown").to_owned(), |d| {
                                            format!("{d:.1} s")
                                        }),
                                ),
                            ],
                        ),
                    ];
                    if let Some((d, t)) = r.files {
                        body.push(i18n::tf(
                            "app.history_files",
                            &[
                                ("done", &d),
                                ("total", &t),
                                (
                                    "downloaded",
                                    &r.bytes
                                        .map(|b| {
                                            format!(
                                                " · {}",
                                                i18n::tf(
                                                    "app.history_downloaded",
                                                    &[("size", &mib(b))]
                                                )
                                            )
                                        })
                                        .unwrap_or_default(),
                                ),
                            ],
                        ));
                    }
                    if !r.message.is_empty() {
                        body.push(String::new());
                        body.push(r.message.clone());
                    }
                    if !r.details.is_empty() {
                        body.push(String::new());
                        body.extend(
                            r.details
                                .iter()
                                .filter(|l| !l.starts_with("Error: "))
                                .cloned(),
                        );
                    }
                    self.show(Dialog::Message {
                        title: i18n::t("settings.history").into(),
                        body,
                    });
                }
            }
            KeyCode::Char('E') => {
                let rows = self.history_rows();
                if rows.is_empty() {
                    return self.note(Level::Info, i18n::t("app.history_nothing_export"));
                }
                let text = history::History::report(&rows);
                let n = rows.len();
                let path = persist::state_path(
                    &self.paths.data_dir,
                    &format!("history-report-{}.txt", now_secs()),
                );
                match persist::write(&path, text.as_bytes()) {
                    Ok(()) => self.note(
                        Level::Ok,
                        i18n::tf(
                            "app.history_exported",
                            &[("n", &n), ("path", &path.display())],
                        ),
                    ),
                    Err(e) => self.note(
                        Level::Error,
                        i18n::tf("app.history_not_exported", &[("error", &e)]),
                    ),
                }
            }
            KeyCode::Char('X') if !self.history.records.is_empty() => {
                self.dialog = Some(Dialog::Confirm {
                    title: i18n::t("app.history_clear_title").into(),
                    body: vec![i18n::tf(
                        "app.history_clear_body",
                        &[("n", &self.history.records.len())],
                    )],
                    pending: Pending::ClearHistory,
                    danger: true,
                });
            }
            _ => {}
        }
    }
    fn tasks_key(&mut self, k: KeyEvent) {
        if self.hist_view {
            return self.history_key(k);
        }
        if k.code == KeyCode::Char('H') {
            self.hist_view = true;
            self.hist_nav = ListNav::default();
            if self.history.retention == 0 {
                self.note(Level::Info, i18n::t("app.history_off"));
            }
            return;
        }
        let visible = self.visible_tasks();
        if Self::nav_key(&mut self.task_nav, visible.len(), &k) {
            return;
        }
        let idx = visible.get(self.task_nav.selected).copied();
        match k.code {
            KeyCode::Char('a') if self.route == nav::Route::Workspace => {
                self.tasks_all = !self.tasks_all;
                self.task_nav = ListNav::default();
            }
            KeyCode::Char('c') | KeyCode::Delete => {
                if let Some(t) = idx.and_then(|i| self.tasks.get_mut(i)) {
                    match t.state {
                        TaskState::Running | TaskState::Pausing => {
                            t.cancel.cancel();
                            t.resume = None;
                            let title = t.title.clone();
                            self.note(
                                Level::Info,
                                i18n::tf("app.cancelling", &[("title", &title)]),
                            );
                        }
                        TaskState::Paused => {
                            t.state = TaskState::Cancelled;
                            t.ended = Some(Instant::now());
                            let batch = match t.resume.take() {
                                Some(Resume::Batch { instance, .. }) => Some(instance),
                                _ => None,
                            };
                            let (title, tid) = (t.title.clone(), t.id);
                            let applied = t.applied.clone();
                            // The history must not keep it as "paused" (it
                            // would later read as interrupted).
                            self.record_task(tid);
                            if let Some(instance) = batch {
                                self.batch_busy = None;
                                self.batch_task = None;
                                // One-time exceptions end with their batch
                                // (dev.12 review F2).
                                self.batch_how.remove(&instance);
                            }
                            self.note(
                                Level::Info,
                                if applied.is_empty() {
                                    i18n::tf("app.cancelled_paused", &[("title", &title)])
                                } else {
                                    i18n::tf(
                                        "app.cancelled_paused_applied",
                                        &[("title", &title), ("kinds", &applied.join(", "))],
                                    )
                                },
                            );
                        }
                        _ => {}
                    }
                }
            }
            KeyCode::Char('p') => {
                if let Some(t) = idx.and_then(|i| self.tasks.get_mut(i))
                    && t.state == TaskState::Running
                {
                    if t.resume.is_some() {
                        t.state = TaskState::Pausing;
                        t.cancel.cancel();
                        let title = t.title.clone();
                        self.note(Level::Info, i18n::tf("app.pausing", &[("title", &title)]));
                    } else {
                        let title = t.title.clone();
                        self.note(
                            Level::Warn,
                            i18n::tf("app.not_pausable", &[("title", &title)]),
                        );
                    }
                }
            }
            KeyCode::Char('r') => {
                if let Some(i) = idx
                    && self
                        .tasks
                        .get(i)
                        .is_some_and(|t| t.state == TaskState::Paused)
                    && let Some(mut t) = self.tasks.remove(i)
                    && let Some(r) = t.resume.take()
                {
                    // The paused record ends here; the resumed run is a new
                    // task with its own record.
                    if self.history.retention > 0 {
                        let rec = history::record(
                            &self.history,
                            t.id,
                            t.kind.op(),
                            &t.title,
                            t.instance.as_deref(),
                            t.started_ms,
                            history::Status::Cancelled,
                            i18n::t("app.paused_resumed"),
                            &t.details,
                            None,
                        );
                        if let Err(e) = self.history.upsert(rec) {
                            self.note(
                                Level::Error,
                                i18n::tf("app.history_not_saved", &[("error", &e)]),
                            );
                        }
                    }
                    self.task_nav = ListNav::default();
                    self.start_resumable(r, true);
                }
            }
            KeyCode::Enter => {
                if let Some(t) = idx.and_then(|i| self.tasks.get(i)) {
                    let mut body = vec![format!(
                        "{}{}",
                        t.title,
                        t.instance
                            .as_ref()
                            .map(|i| format!(" · {}", i18n::tf("app.task_instance", &[("id", i)])))
                            .unwrap_or_default()
                    )];
                    body.push(match &t.state {
                        TaskState::Failed(m) => i18n::tf("app.task_failed", &[("message", m)]),
                        TaskState::Succeeded(m) => i18n::tf("app.task_done", &[("message", m)]),
                        TaskState::Cancelled => i18n::t("app.task_cancelled_detail").into(),
                        TaskState::Running => i18n::t("app.task_running").into(),
                        TaskState::Pausing => i18n::t("app.task_pausing").into(),
                        TaskState::Paused => i18n::t("app.task_paused_detail").into(),
                    });
                    if !t.details.is_empty() {
                        body.push(String::new());
                        // The error is already on the line above.
                        body.extend(
                            t.details
                                .iter()
                                .filter(|l| !l.starts_with("Error: "))
                                .cloned(),
                        );
                    }
                    self.show(Dialog::Message {
                        title: i18n::t("app.task_details").into(),
                        body,
                    });
                }
            }
            KeyCode::Char('C') => {
                self.tasks.retain(|t| {
                    matches!(
                        t.state,
                        TaskState::Running | TaskState::Pausing | TaskState::Paused
                    )
                });
                let n = self.visible_tasks().len();
                self.task_nav.clamp(n);
            }
            _ => {}
        }
    }
    fn import_key(&mut self, k: KeyEvent) {
        if Self::nav_key(&mut self.import_nav, self.imports.len(), &k) {
            return;
        }
        let Some(src) = self.imports.get(self.import_nav.selected).cloned() else {
            return;
        };
        match k.code {
            KeyCode::Enter => self.spawn(
                i18n::tf("task.preview_prism", &[("name", &src.name)]),
                None,
                false,
                true,
                move |_, _, c| async move {
                    let p = tui_mc_core::prism_import::preview(&src, false, &c)?;
                    Ok(Output::ImportPreview(Box::new((src, p))))
                },
            ),
            KeyCode::Char('i') | KeyCode::Char('S') => {
                let exclude = k.code == KeyCode::Char('S');
                let id: String = src
                    .folder
                    .to_lowercase()
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect();
                self.input(
                    if exclude {
                        i18n::t("app.import_without_saves")
                    } else {
                        i18n::t("app.import_with_saves")
                    },
                    i18n::t("app.new_instance_id"),
                    &id,
                    InputFor::PrismImport(Box::new(src), exclude),
                );
            }
            _ => {}
        }
    }
    /// Apply changed preferences now and save all of them together, so
    /// changing one never resets another. A failed save is reported and the
    /// change stays applied for this session only.
    pub(super) fn set_prefs(&mut self, p: theme::Prefs, what: String) {
        let before = self.prefs;
        self.apply_prefs(p);
        let forced = match (self.overrides.mono, self.overrides.ascii) {
            (true, true) => format!(" ({})", i18n::t("app.forced_mono_ascii")),
            (true, false) => format!(" ({})", i18n::t("app.forced_mono")),
            (false, true) => format!(" ({})", i18n::t("app.forced_ascii")),
            (false, false) => String::new(),
        };
        // Only what changed here is written; another launcher process's
        // saved changes to other preferences are kept and adopted.
        match theme::save_changes(&self.paths.config_dir, p, Some(before)) {
            Ok(merged) => {
                if merged != p {
                    self.apply_prefs(merged);
                }
                self.note(
                    Level::Ok,
                    i18n::tf("app.prefs_saved", &[("what", &what), ("forced", &forced)]),
                )
            }
            Err(e) => self.note(
                Level::Error,
                i18n::tf("app.prefs_not_saved", &[("what", &what), ("error", &e)]),
            ),
        }
    }
    /// Use preferences now (theme, language) without saving them.
    pub(super) fn apply_prefs(&mut self, p: theme::Prefs) {
        self.prefs = p;
        self.theme = theme::effective(p, self.overrides);
        i18n::set(p.language.and_then(i18n::find).unwrap_or_else(i18n::system));
        self.history.retention = p.history;
    }
    fn settings_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Char('t') => {
                let names = theme::ThemeName::ALL;
                let i = names
                    .iter()
                    .position(|n| *n == self.prefs.theme)
                    .unwrap_or(0);
                let mut p = self.prefs;
                p.theme = names[(i + 1) % names.len()];
                self.set_prefs(p, i18n::tf("app.pref_theme", &[("value", &p.theme.id())]));
            }
            KeyCode::Char('a') => {
                let mut p = self.prefs;
                p.borders = match p.borders {
                    theme::Borders::Unicode => theme::Borders::Ascii,
                    theme::Borders::Ascii => theme::Borders::Unicode,
                };
                self.set_prefs(
                    p,
                    i18n::tf("app.pref_borders", &[("value", &p.borders.id())]),
                );
            }
            KeyCode::Char('d') => {
                // Applied immediately; selections are item indexes, so they
                // survive the change of row height.
                let mut p = self.prefs;
                p.density = p.density.next();
                self.set_prefs(
                    p,
                    i18n::tf("app.pref_density", &[("value", &p.density.id())]),
                );
            }
            KeyCode::Char('i') => {
                // The launcher-wide default policy (content-policy.toml);
                // instances with their own policy are unaffected.
                let dir = self.paths.config_dir.clone();
                let current = tui_mc_core::content::policy::load_default(&dir);
                match current {
                    Err(e) => self.note(
                        Level::Error,
                        i18n::tf("app.policy_not_changed", &[("error", &e)]),
                    ),
                    Ok(c) => {
                        let next = next_policy(ChannelPolicy::effective(None, None, c));
                        match tui_mc_core::content::policy::save_default(&dir, Some(next)) {
                            Ok(()) => self.note(
                                Level::Ok,
                                i18n::tf("app.policy_saved", &[("policy", &next.label())]),
                            ),
                            Err(e) => self.note(
                                Level::Error,
                                i18n::tf("app.policy_not_saved", &[("error", &e)]),
                            ),
                        }
                    }
                }
            }
            KeyCode::Char('s') => {
                let mut p = self.prefs;
                p.selections = !p.selections;
                if p.selections {
                    self.selection_path =
                        Some(persist::state_path(&self.paths.data_dir, selection::FILE));
                    // Save what is selected now (merging other processes').
                    self.selection.mark_all_changed();
                } else {
                    self.selection_path = None;
                }
                self.set_prefs(
                    p,
                    if p.selections {
                        i18n::t("app.pref_selections_on").to_owned()
                    } else {
                        i18n::t("app.pref_selections_off").to_owned()
                    },
                );
            }
            KeyCode::Char('h') => {
                let mut p = self.prefs;
                let all = theme::HISTORY_CHOICES;
                let i = all.iter().position(|n| *n == p.history).unwrap_or(0);
                p.history = all[(i + 1) % all.len()];
                self.set_prefs(
                    p,
                    if p.history == 0 {
                        i18n::t("app.pref_history_off").to_owned()
                    } else {
                        i18n::tf("app.pref_history_keep", &[("n", &p.history)])
                    },
                );
                self.trim_history();
            }
            KeyCode::Char('X') => {
                let n: usize = self
                    .selection
                    .instances()
                    .iter()
                    .map(|i| self.selection.count(i))
                    .sum();
                if n == 0 {
                    self.note(Level::Info, i18n::t("app.no_selections"));
                } else {
                    self.dialog = Some(Dialog::Confirm {
                        title: i18n::t("app.clear_selections_title").into(),
                        body: vec![i18n::tf("app.clear_selections_body", &[("n", &n)])],
                        pending: Pending::ClearAllQueues,
                        danger: true,
                    });
                }
            }
            KeyCode::Char('K') => {
                // Reset: move a custom file aside (never deleted), defaults on.
                let path = self.paths.config_dir.join("tui-keys.toml");
                let backup = self.paths.config_dir.join("tui-keys.toml.reset-backup");
                let result = if path.exists() {
                    std::fs::rename(&path, &backup)
                        .map(|()| i18n::tf("app.keys_reset", &[("path", &backup.display())]))
                } else {
                    Ok(i18n::t("app.keys_already_default").into())
                };
                match result {
                    Ok(m) => {
                        self.bindings = keys::Bindings::defaults();
                        self.note(Level::Ok, m);
                    }
                    Err(e) => self.note(
                        Level::Error,
                        i18n::tf("app.keys_reset_failed", &[("error", &e)]),
                    ),
                }
            }
            KeyCode::Char('w') => {
                let path = self.paths.config_dir.join("tui-keys.toml");
                let r = tui_mc_core::storage::ensure_directory(&self.paths.config_dir)
                    .and_then(|()| tui_mc_core::storage::create_document(&path, &keys::template()));
                match r {
                    Ok(()) => self.note(
                        Level::Ok,
                        i18n::tf("app.keys_template_written", &[("path", &path.display())]),
                    ),
                    Err(e) => self.note(
                        Level::Warn,
                        i18n::tf("app.keys_template_failed", &[("error", &e)]),
                    ),
                }
            }
            _ => {}
        }
    }

    fn mouse(&mut self, m: MouseEvent) {
        let scroll = matches!(
            m.kind,
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
        );
        if scroll {
            let down = m.kind == MouseEventKind::ScrollDown;
            let k = KeyEvent::new(
                if down { KeyCode::Down } else { KeyCode::Up },
                KeyModifiers::NONE,
            );
            if matches!(self.dialog, Some(Dialog::Review(_))) {
                self.key(k);
            } else if self.dialog.is_none() && !self.help {
                match self.route {
                    nav::Route::Home if self.home_typing => {}
                    nav::Route::Workspace if self.focus == Focus::Sidebar => {
                        self.focus = Focus::Main;
                        self.key(k);
                    }
                    nav::Route::Create => {} // lists there scroll by keys
                    _ => self.key(k),
                }
            }
            return;
        }
        if m.kind != MouseEventKind::Down(MouseButton::Left) {
            return; // motion etc.: no visible change requested here
        }
        // A click on a review entry highlights it.
        if let Some(Dialog::Review(r)) = self.dialog.as_mut() {
            if let Some((_, pos)) = self
                .hit
                .review
                .iter()
                .find(|(rect, _)| draw::contains(*rect, m.column, m.row))
            {
                r.nav.selected = *pos;
            }
            return;
        }
        if self.dialog.is_some() || self.help {
            return;
        }
        match self.route {
            nav::Route::Home => return self.home_click(m.column, m.row),
            nav::Route::Workspace => {}
            _ => return,
        }
        if let Some((_, i)) = self
            .hit
            .entries
            .iter()
            .find(|(r, _)| draw::contains(*r, m.column, m.row))
            .copied()
        {
            self.enter_entry(i);
            return;
        }
        if let Some(row) = self.hit.row_at(m.column, m.row)
            && let Some(p) = self.pack_order.as_mut()
        {
            let (nav, len) = if p.on_active {
                (&mut p.active_nav, p.active.len())
            } else {
                (&mut p.inactive_nav, p.inactive.len())
            };
            nav.click(row, len);
            return;
        }
        if let Some(row) = self.hit.row_at(m.column, m.row) {
            self.focus = Focus::Main;
            let tasks = self.visible_tasks().len();
            let nav = match self.tab {
                Tab::Content => Some((
                    &mut self.content_nav,
                    self.content.as_ref().map_or(0, |c| c.rows.len()),
                )),
                Tab::Browse => Some((&mut self.browse.nav, self.browse.hits.len())),
                Tab::Tasks if self.hist_view => {
                    let n = self.history_rows().len();
                    Some((&mut self.hist_nav, n))
                }
                Tab::Tasks => Some((&mut self.task_nav, tasks)),
                Tab::Shaders => {
                    let len = self.editor.as_ref().map_or(0, |e| e.rows().len());
                    match self.editor.as_mut() {
                        Some(e) => Some((&mut e.nav, len)),
                        None => Some((
                            &mut self.shader_nav,
                            self.shaders.as_ref().map_or(0, |s| s.packs.len()),
                        )),
                    }
                }
                _ => None,
            };
            if let Some((nav, len)) = nav {
                nav.click(row, len);
            }
        }
    }
}

/// Dropping the app (any exit path, including a panic unwinding through a
/// test) cancels whatever still runs, so the runtime's shutdown never waits
/// on work nobody will cancel.
impl Drop for App {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.cancel.cancel();
        }
        if let Some(rt) = self.rt.take() {
            rt.shutdown_timeout(Duration::from_secs(5));
        }
    }
}

/// Restores the terminal on drop (normal exit, error, unwind).
struct TerminalGuard;
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}
static KEYBOARD_ENHANCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether to request the keyboard disambiguation protocol (needed to tell
/// Ctrl-Enter from Enter). No terminal query is made (it would delay
/// startup and fight the input thread): known supporting terminals are
/// detected from the environment; `TUI_MC_KEYBOARD=enhanced|legacy` (formerly `PRISM_TUI_KEYBOARD`, still read)
/// overrides. Elsewhere `i` is the fallback for "install selected".
fn want_keyboard_enhancement() -> bool {
    match std::env::var("TUI_MC_KEYBOARD")
        .or_else(|_| std::env::var("PRISM_TUI_KEYBOARD"))
        .as_deref()
    {
        Ok("enhanced") => return true,
        Ok("legacy") => return false,
        _ => {}
    }
    let term = std::env::var("TERM").unwrap_or_default();
    let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
    std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("WEZTERM_EXECUTABLE").is_some()
        || matches!(
            term.as_str(),
            "xterm-kitty" | "xterm-ghostty" | "foot" | "foot-extra"
        )
        || matches!(program.as_str(), "WezTerm" | "ghostty" | "kitty")
}
fn restore_terminal() {
    use ratatui::crossterm::{execute, terminal};
    if KEYBOARD_ENHANCED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let _ = execute!(
            std::io::stdout(),
            ratatui::crossterm::event::PopKeyboardEnhancementFlags
        );
    }
    let _ = terminal::disable_raw_mode();
    let _ = execute!(
        std::io::stdout(),
        ratatui::crossterm::event::DisableMouseCapture,
        ratatui::crossterm::event::DisableBracketedPaste,
        terminal::LeaveAlternateScreen,
        ratatui::crossterm::cursor::Show
    );
}

/// Preview lines of one plan: header, items with their reasons, optional
/// dependencies, notes. Shared by single and batch previews.
fn plan_lines(plan: &Plan) -> Vec<String> {
    let mut body = vec![i18n::tf(
        "app.plan_header",
        &[
            ("kind", &plan.kind.label()),
            ("instance", &plan.instance),
            ("channel", &format!("{:?}", plan.channel)),
            ("files", &plan.download_files),
            ("size", &mib(plan.download_bytes)),
        ],
    )];
    for i in &plan.items {
        body.push(format!(
            "  {:?} {} {} ({}){}{}{}",
            i.action,
            if i.title.is_empty() {
                &i.slug
            } else {
                &i.title
            },
            i.version_number,
            i.version_type,
            i.previous
                .as_ref()
                .map(|p| format!(
                    " {}",
                    i18n::tf("app.plan_replacing", &[("version", &p.version_number)])
                ))
                .unwrap_or_default(),
            if i.dependency {
                format!(
                    " · {}",
                    i18n::tf(
                        "app.plan_required_by",
                        &[("names", &i.required_by.join(", "))]
                    )
                )
            } else {
                String::new()
            },
            if i.channel_exception {
                format!(" [{}]", i18n::t("app.plan_exact_pin"))
            } else {
                String::new()
            }
        ));
        body.push(format!("      {} · {}", i.reason, mib(i.file.size)));
    }
    body.extend(
        plan.already_installed
            .iter()
            .map(|a| format!("  {}", i18n::tf("app.plan_already", &[("name", a)]))),
    );
    body.extend(plan.optional.iter().map(|o| {
        format!(
            "  {}",
            i18n::tf(
                "app.plan_optional",
                &[
                    ("title", &o.title),
                    ("by", &o.wanted_by),
                    (
                        "state",
                        &if o.installed {
                            i18n::t("app.plan_optional_installed")
                        } else {
                            i18n::t("app.plan_optional_not_auto")
                        },
                    ),
                ],
            )
        )
    }));
    body.extend(
        plan.notes
            .iter()
            .map(|n| format!("  {}", i18n::tf("app.plan_note", &[("note", n)]))),
    );
    body
}
/// The desktop opener for folders and URLs (one argument, no shell).
pub(crate) fn opener() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    }
}
/// Wall-clock Unix seconds (0 if the clock is before 1970).
pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
/// Prefer Release → Strict Release → Beta → Allow All → Prefer Release.
pub(crate) fn next_policy(p: ChannelPolicy) -> ChannelPolicy {
    let all = ChannelPolicy::ALL;
    let i = all.iter().position(|x| *x == p).unwrap_or(0);
    all[(i + 1) % all.len()]
}
pub(crate) fn mib(bytes: u64) -> String {
    if bytes < 1_048_576 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    }
}

/// Build the app as `tui-mc tui` starts it: saved preferences from
/// `tui.toml` plus the session's environment overrides. Restart tests use
/// this same path.
pub(crate) fn start(
    paths: &AppPaths,
    overrides: theme::Overrides,
    tx: SyncSender<Msg>,
) -> Result<App> {
    let (prefs, warning) = theme::load_prefs(&paths.config_dir);
    // The language is set before anything is drawn (explicit choice, else
    // the system language, else English).
    i18n::set(
        prefs
            .language
            .and_then(i18n::find)
            .unwrap_or_else(i18n::system),
    );
    let mut app = App::new(paths.clone(), theme::effective(prefs, overrides), tx)?;
    app.prefs = prefs;
    app.overrides = overrides;
    if prefs.history > 0 {
        let (h, warning) = history::History::load(
            &persist::state_path(&paths.data_dir, history::FILE),
            prefs.history,
        );
        app.history = h;
        if let Some(w) = warning {
            app.note(Level::Warn, w);
        }
    }
    {
        let (org, path, warning) =
            organize::load(&persist::state_path(&paths.data_dir, organize::FILE));
        app.org = org;
        app.org_path = path;
        if let Some(w) = warning {
            app.note(Level::Warn, w);
        }
    }
    if prefs.selections {
        let path = persist::state_path(&paths.data_dir, selection::FILE);
        let (sel, warning) = selection::Selection::load(&path);
        app.selection = sel;
        app.selection_path = Some(path);
        if let Some(w) = warning {
            app.note(Level::Warn, w);
        }
    }
    if let Some(w) = warning {
        app.note(Level::Warn, w);
    }
    Ok(app)
}

/// Whether the TUI can start here: stdin and stdout are terminals and the
/// terminal is not `TERM=dumb`. Bare `tui-mc` opens the TUI only then.
pub fn interactive() -> bool {
    std::io::stdout().is_terminal()
        && std::io::stdin().is_terminal()
        && !std::env::var("TERM").is_ok_and(|t| t == "dumb")
}

/// `tui-mc tui`: refuses non-interactive environments.
pub fn run(paths: &AppPaths, root: Option<&std::path::Path>) -> Result<std::process::ExitCode> {
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        return Err(Error::Invalid("tui-mc tui needs an interactive terminal (stdin and stdout); use the CLI commands for scripts".into()));
    }
    if std::env::var("TERM").is_ok_and(|t| t == "dumb") {
        return Err(Error::Invalid(
            "TERM=dumb cannot display the TUI; use the CLI commands".into(),
        ));
    }
    let (tx, rx) = sync_channel::<Msg>(QUEUE);
    let mut app = start(paths, theme::Overrides::from_env(), tx.clone())?;
    app.portable_root = root.map(std::path::Path::to_path_buf);
    // Restore before the default panic message is printed.
    let previous = std::panic::take_hook();
    // Only a panic on the UI thread ends the TUI; a worker panic is caught
    // and reported, so the terminal must stay in raw/alternate mode.
    let ui_thread = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == ui_thread {
            restore_terminal();
            previous(info);
        } else {
            tracing::error!("background task panicked: {info}");
        }
    }));
    {
        use ratatui::crossterm::{execute, terminal};
        terminal::enable_raw_mode().map_err(|e| Error::io("enable raw mode", "terminal", e))?;
        let _guard = TerminalGuard;
        execute!(
            std::io::stdout(),
            terminal::EnterAlternateScreen,
            ratatui::crossterm::event::EnableMouseCapture,
            ratatui::crossterm::event::EnableBracketedPaste
        )
        .map_err(|e| Error::io("enter alternate screen", "terminal", e))?;
        if want_keyboard_enhancement()
            && execute!(
                std::io::stdout(),
                ratatui::crossterm::event::PushKeyboardEnhancementFlags(
                    ratatui::crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                )
            )
            .is_ok()
        {
            KEYBOARD_ENHANCED.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let backend = ratatui::backend::CrosstermBackend::new(std::io::stdout());
        let mut terminal = ratatui::Terminal::new(backend)
            .map_err(|e| Error::io("create terminal", "terminal", e))?;
        // Input thread: blocking reads, bounded queue (back-pressure).
        let input = tx.clone();
        std::thread::Builder::new()
            .name("prism-tui-input".into())
            .spawn(move || {
                while let Ok(ev) = event::read() {
                    if input.send(Msg::Input(ev)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| Error::io("start input thread", "terminal", e))?;
        // SIGTERM/SIGHUP quit cleanly (Ctrl-C arrives as a key in raw mode).
        #[cfg(unix)]
        {
            let sig = tx.clone();
            if let Some(rt) = app.rt.as_ref() {
                rt.spawn(async move {
                    use tokio::signal::unix::{SignalKind, signal};
                    if let (Ok(mut t), Ok(mut h)) = (
                        signal(SignalKind::terminate()),
                        signal(SignalKind::hangup()),
                    ) {
                        tokio::select! { _ = t.recv() => {}, _ = h.recv() => {} }
                        let _ = sig.send(Msg::Quit);
                    }
                });
            }
        }
        // Cancel running work on every exit path, including a drawing
        // error, before the runtime shuts down.
        let result = event_loop(&mut app, &mut terminal, &rx);
        for t in app
            .tasks
            .iter()
            .filter(|t| matches!(t.state, TaskState::Running | TaskState::Pausing))
        {
            t.cancel.cancel();
        }
        if let Err(e) = result {
            if let Some(rt) = app.rt.take() {
                rt.shutdown_timeout(Duration::from_secs(5));
            }
            return Err(e);
        }
    }
    // Give cancelled tasks a moment to unwind their transactions.
    if let Some(rt) = app.rt.take() {
        rt.shutdown_timeout(Duration::from_secs(5));
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn event_loop<B: ratatui::backend::Backend>(
    app: &mut App,
    terminal: &mut ratatui::Terminal<B>,
    rx: &Receiver<Msg>,
) -> Result<()> {
    let mut first = true;
    loop {
        if app.dirty {
            terminal
                .draw(|f| draw::draw(f, app))
                .map_err(|_| Error::Unsupported("terminal drawing failed"))?;
            app.dirty = false;
            if first {
                first = false;
                // Test hook for the PTY harness: proves the panic hook
                // restores the terminal. Inert unless explicitly set.
                if std::env::var_os("PRISM_TUI_TEST_PANIC").is_some() {
                    panic!("PRISM_TUI_TEST_PANIC requested");
                }
            }
        }
        if app.quit {
            return Ok(());
        }
        let msg = match app.tick() {
            Some(deadline) => {
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(m) => m,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => return Ok(()),
                }
            }
            None if app.browse.due.is_none() => match rx.recv() {
                Ok(m) => m,
                Err(_) => return Ok(()),
            },
            None => continue,
        };
        app.handle(msg);
        // Drain whatever else is queued before redrawing (coalescing).
        while let Ok(m) = rx.try_recv() {
            app.handle(m);
        }
    }
}

#[cfg(test)]
mod tests;
