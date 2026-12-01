use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::{CommandFactory, Parser, Subcommand};
use serde::Serialize;
use tui_mc_core::{
    Error, Result,
    config::Config,
    diagnostics,
    downloads::{Cancellation, DownloadManager},
    instances::InstanceStore,
    java,
    minecraft::{VersionService, library_artifacts},
    paths::AppPaths,
    system::SystemInfo,
};
mod content;
mod manage;
mod milestone4;
mod phase1;
mod progress_ui;
#[cfg(feature = "tui")]
mod tui;

#[derive(Debug, Parser)]
#[command(
    name = "tui-mc",
    version,
    about = "TUI MC Launcher: a terminal Minecraft: Java Edition launcher (experimental technical pre-alpha; not affiliated with Mojang, Microsoft or Prism Launcher)",
    after_help = "Examples:\n  tui-mc                      (in a terminal: opens the interactive interface)\n  tui-mc instance create survival --version 1.21.1\n  tui-mc version info latest-release\n  tui-mc java install --minecraft latest-release\n  tui-mc resourcepack install <project> --instance survival --dry-run\n  tui-mc doctor report --output report.txt\n\nTemporary restrictions of this technical pre-alpha: Minecraft's game files (client, libraries, assets) are not downloaded, so preparing or repairing instances, installing mod loaders and `version fetch` are refused until Microsoft sign-in and ownership verification exist. Launching also needs authorized Microsoft/Minecraft authentication; see docs/AUTH_SETUP.md. There is no guest or token bypass."
)]
struct Cli {
    /// Isolate all launcher directories beneath this path (portable/testing mode).
    #[arg(long, global = true, value_name = "DIRECTORY")]
    root: Option<PathBuf>,
    /// Emit structured results on stdout; runtime errors are JSON on stderr.
    #[arg(long, global = true)]
    json: bool,
    /// Suppress successful human-readable output and diagnostic logging (not errors or JSON).
    #[arg(long, short = 'q', global = true, conflicts_with_all = ["verbose", "debug"])]
    quiet: bool,
    /// Enable operational logging on stderr; repeat for debug logging.
    #[arg(long, short = 'v', action = clap::ArgAction::Count, global = true)]
    verbose: u8,
    /// Enable debug logging on stderr. Configuration contents are never logged.
    #[arg(long, global = true)]
    debug: bool,
    /// Show throttled progress on stderr even when it is not a terminal; disabled by --json/--quiet.
    #[arg(long, global = true)]
    progress: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(flatten)]
    Milestone4(milestone4::Commands),
    #[command(flatten)]
    Content(content::Commands),
    #[command(flatten)]
    Phase1(phase1::Commands),
    #[command(flatten)]
    Manage(manage::Commands),
    /// Inspect or initialize a readable, versioned TOML configuration.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Manage local instance metadata (does not install Minecraft).
    Instance {
        #[command(subcommand)]
        command: InstanceCommand,
    },
    /// Check local configuration and instance metadata, without changing files.
    Doctor {
        #[command(subcommand)]
        command: Option<DoctorCommand>,
    },
    /// Report directly detected platform information.
    System {
        #[command(subcommand)]
        command: SystemCommand,
    },
    /// Resolve official Minecraft manifests and show version information (prefetching game files is temporarily disabled in this pre-alpha (needs Minecraft's game files)).
    Version {
        #[command(subcommand)]
        command: VersionCommand,
    },
    /// Detect and test installed or manually provisioned managed Java runtimes.
    Java {
        #[command(subcommand)]
        command: JavaCommand,
    },
    /// Open the interactive terminal UI (requires an interactive terminal).
    #[cfg(feature = "tui")]
    Tui,
    /// Import instances from other launchers (read-only on the source).
    Import {
        #[command(subcommand)]
        command: ImportCommand,
    },
    /// Download-cache storage and safe cleanup (instances, worlds, backups,
    /// shared game files and Java runtimes are never removed).
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
    /// Print a shell completion script (bash, zsh, fish) to stdout; nothing is installed.
    Completions {
        #[arg(value_enum)]
        shell: ShellArg,
    },
}

#[derive(Debug, Subcommand)]
enum VersionCommand {
    /// List the current official index, or an explicitly requested offline snapshot.
    List {
        #[arg(long, value_parser = ["release", "snapshot", "old_alpha", "old_beta"])]
        kind: Option<String>,
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=10000))]
        limit: u16,
        #[arg(long)]
        offline: bool,
    },
    /// Resolve metadata by explicit id, latest-release or latest-snapshot; verify its SHA-1.
    Info {
        id: String,
        #[arg(long)]
        offline: bool,
    },
    /// Prefetch the client, assets and libraries into the shared cache: temporarily disabled in this pre-alpha (needs Minecraft's game files).
    Fetch {
        id: String,
        #[arg(long)]
        assets: bool,
        #[arg(long)]
        libraries: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DoctorCommand {
    /// Build a privacy-sanitized diagnostic report for a bug report. It is
    /// shown (or written to a new file) and never sent anywhere; review it
    /// before sharing.
    Report {
        /// Write to this new file (an existing file is never replaced).
        #[arg(long)]
        output: Option<PathBuf>,
        /// Also probe Java runtimes (runs each Java once with a time limit).
        #[arg(long)]
        java: bool,
        /// Include instance names and ids (off by default: they can be personal).
        #[arg(long)]
        instance_names: bool,
    },
}

#[derive(Debug, Subcommand)]
enum CacheCommand {
    /// Measure storage and preview what a cleanup would remove (nothing is removed).
    Status,
    /// Remove cache files of the chosen categories after re-checking each one.
    Clean {
        /// Categories: partial, unreferenced, installed-copies, metadata
        /// (default: partial and unreferenced).
        #[arg(long, value_enum, value_delimiter = ',')]
        include: Vec<CleanArg>,
        /// Show what would be removed; remove nothing.
        #[arg(long)]
        dry_run: bool,
        /// Required to remove files.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum CleanArg {
    Partial,
    Unreferenced,
    InstalledCopies,
    Metadata,
}
impl CleanArg {
    fn kind(self) -> tui_mc_core::cache_clean::CleanKind {
        use tui_mc_core::cache_clean::CleanKind as K;
        match self {
            Self::Partial => K::Partial,
            Self::Unreferenced => K::Unreferenced,
            Self::InstalledCopies => K::InstalledCopies,
            Self::Metadata => K::Metadata,
        }
    }
}

#[derive(Debug, Subcommand)]
enum JavaCommand {
    /// Install and validate the official isolated runtime declared by Minecraft metadata.
    Install {
        #[arg(long)]
        minecraft: String,
        #[arg(long)]
        offline: bool,
    },
    /// Inspect one launcher-managed runtime by its rt-<manifest-hash> identifier.
    Info { id: String },
    /// List launcher-managed runtimes without probing executables.
    Managed,
    /// Remove one managed runtime; fail if in use. Requires --yes.
    Remove {
        id: String,
        #[arg(long)]
        yes: bool,
    },
    /// Probe JAVA_HOME, absolute PATH entries and launcher data/runtimes (no installation).
    List,
    /// Execute one Java properties/version probe with bounded output and a timeout.
    Test { executable: PathBuf },
    /// Select a host-architecture runtime matching an explicit major or official Minecraft metadata.
    Resolve {
        #[arg(long, required_unless_present = "minecraft", conflicts_with = "minecraft", value_parser = clap::value_parser!(u16).range(1..=100))]
        major: Option<u16>,
        #[arg(long, required_unless_present = "major")]
        minecraft: Option<String>,
        #[arg(long, requires = "minecraft")]
        offline: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    /// Show platform-aware directories without creating or loading configuration.
    Paths,
    /// Show effective configuration. A missing file uses defaults without writes.
    Show,
    /// Create a default configuration; refuse to overwrite any existing file.
    Init {
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
enum InstanceCommand {
    /// Validate effective launch configuration without authenticating or launching.
    Validate { id: String },
    /// Read-only offline verification of every prepared content/native file.
    Verify { id: String },
    /// Verify/repair client, libraries, natives and assets: temporarily disabled in this pre-alpha (needs Minecraft's game files). Use `instance verify` for local checks.
    Prepare {
        id: String,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        install_java: bool,
    },
    /// Reserve an instance directory and write its metadata (no game files). `--loader` is temporarily disabled in this pre-alpha (needs Minecraft's game files).
    Create {
        /// Portable identifier: a-z, 0-9, - and _; not a filesystem path.
        id: String,
        /// Minecraft version identifier (no latest-version alias or implicit download).
        #[arg(long)]
        version: String,
        /// Display name; Unicode and spaces are supported.
        #[arg(long)]
        name: Option<String>,
        /// Validate and show the operation without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Loader to install right after creation: temporarily disabled in this pre-alpha (needs Minecraft's game files).
        #[arg(long,value_parser=["vanilla","fabric","quilt","forge","neoforge"],default_value="vanilla")]
        loader: String,
        #[arg(long)]
        loader_version: Option<String>,
    },
    /// List metadata records alphabetically by display name, then identifier.
    List,
    /// Inspect one metadata record.
    Info { id: String },
    /// Clean recognized uncommitted creation scratch files; preserve unexpected content.
    Recover,
    /// Change an instance's display name (the identifier stays).
    Rename { id: String, name: String },
    /// Copy an instance (game directory and settings, not launcher state) to a new identifier.
    Duplicate {
        id: String,
        new_id: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Permanently delete an instance, including its worlds. Requires --yes.
    Delete {
        id: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SystemCommand {
    /// Report OS, kernel, CPU, memory, GPU/driver, disks and sandbox support (no subprocesses by default).
    Info {
        /// Run a real bubblewrap confinement probe (starts a process).
        #[arg(long)]
        probe: bool,
        /// Probe Java runtimes (starts processes).
        #[arg(long)]
        java: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ImportCommand {
    /// Prism Launcher: list instances, preview one, or copy it into a new isolated instance. Instances that use a mod loader are temporarily refused in this pre-alpha (needs Minecraft's game files).
    Prism {
        /// Prism instance folder name (omit with --list).
        name: Option<String>,
        /// New TUI MC Launcher instance identifier.
        #[arg(long, required_unless_present = "list")]
        id: Option<String>,
        /// Prism `instances` directory (default: native and Flatpak locations).
        #[arg(long)]
        source: Option<PathBuf>,
        #[arg(long)]
        list: bool,
        /// Do not copy `saves/`.
        #[arg(long)]
        exclude_saves: bool,
        /// Show what would be copied without writing anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ShellArg {
    Bash,
    Zsh,
    Fish,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let level = if cli.quiet {
        tracing::level_filters::LevelFilter::OFF
    } else if cli.debug || cli.verbose > 1 {
        tracing::level_filters::LevelFilter::DEBUG
    } else if cli.verbose > 0 {
        tracing::level_filters::LevelFilter::INFO
    } else {
        tracing::level_filters::LevelFilter::WARN
    };
    if let Err(error) = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(false)
        .without_time()
        .with_writer(io::stderr)
        .try_init()
    {
        return report_error(
            cli.json,
            "logging_error",
            &format!("cannot initialize logging: {error}"),
        );
    }
    match run(&cli) {
        Ok(code) => code,
        Err(Error::Io { source, path, .. })
            if path == std::path::Path::new("stdout")
                && source.kind() == io::ErrorKind::BrokenPipe =>
        {
            ExitCode::SUCCESS
        }
        Err(error @ Error::Cancelled) => {
            report_error_with_exit(cli.json, error.code(), &error.to_string(), 130)
        }
        Err(Error::Conflicts(report)) => report_conflicts(cli.json, &report),
        Err(error) => report_error(cli.json, error.code(), &error.to_string()),
    }
}

/// Every blocking problem of a content plan, with its corrective actions;
/// with --json, the typed report itself.
fn report_conflicts(json: bool, report: &tui_mc_core::content::ConflictReport) -> ExitCode {
    let result = if json {
        writeln!(
            io::stderr().lock(),
            "{}",
            serde_json::json!({ "error": { "code": "plan_conflicts", "message": report.to_string(), "conflicts": report } })
        )
    } else {
        let mut text = format!("error: {report}");
        text.push_str("\nWhat you can do:");
        for d in &report.diagnostics {
            text.push_str(&format!("\n  {}:", d.project));
            for a in &d.actions {
                text.push_str(&format!("\n    - {a}"));
            }
        }
        writeln!(io::stderr().lock(), "{}", terminal_safe(&text))
    };
    if result.is_ok() {
        ExitCode::from(1)
    } else {
        ExitCode::from(74)
    }
}

/// Text from providers, mod files, packs or logs can contain terminal
/// escape sequences: human output keeps newlines and tabs and drops every
/// other control character (dev.13 review F7). JSON output is escaped by
/// the serializer.
pub(crate) fn terminal_safe(text: &str) -> std::borrow::Cow<'_, str> {
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        text.chars()
            .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
            .collect::<String>()
            .into()
    } else {
        text.into()
    }
}

fn report_error(json: bool, code: &str, message: &str) -> ExitCode {
    report_error_with_exit(json, code, message, 1)
}

fn report_error_with_exit(json: bool, code: &str, message: &str, exit: u8) -> ExitCode {
    let result = if json {
        writeln!(
            io::stderr().lock(),
            "{}",
            serde_json::json!({ "error": { "code": code, "message": message } })
        )
    } else {
        writeln!(io::stderr().lock(), "error: {}", terminal_safe(message))
    };
    // Reporting errors can fail too (closed stderr, full device). Do not panic.
    if result.is_ok() {
        ExitCode::from(exit)
    } else {
        ExitCode::from(74)
    }
}

fn output(cli: &Cli, value: &impl Serialize, human: impl FnOnce() -> String) -> Result<()> {
    let mut out = io::stdout().lock();
    render_output(&mut out, cli.json, cli.quiet, value, human)
        .map_err(|e| Error::io("write to", "stdout", e))
}

fn render_output(
    out: &mut impl Write,
    json: bool,
    quiet: bool,
    value: &impl Serialize,
    human: impl FnOnce() -> String,
) -> io::Result<()> {
    if json {
        serde_json::to_writer_pretty(&mut *out, value).map_err(|error| {
            io::Error::new(error.io_error_kind().unwrap_or(io::ErrorKind::Other), error)
        })?;
        writeln!(out)?;
    } else if !quiet {
        writeln!(out, "{}", terminal_safe(&human()))?;
    }
    out.flush()
}

fn run(cli: &Cli) -> Result<ExitCode> {
    let Some(command) = &cli.command else {
        // Bare `tui-mc` opens the TUI in an interactive terminal (as
        // `tui-mc tui` does); scripts, pipes, `TERM=dumb`, `--json` and
        // `--quiet` get the help instead, and so does the CLI-only build.
        #[cfg(feature = "tui")]
        if !cli.json && !cli.quiet && tui::interactive() {
            let paths = AppPaths::discover(cli.root.as_deref())?;
            return tui::run(&paths, cli.root.as_deref());
        }
        Cli::command()
            .print_help()
            .map_err(|e| Error::io("write help to", "stdout", e))?;
        return Ok(ExitCode::SUCCESS);
    };
    // Platform reporting and --help do not depend on writable home directories.
    if let Command::Completions { shell } = command {
        let mut buffer = Vec::new();
        let mut cmd = Cli::command();
        let shell = match shell {
            ShellArg::Bash => clap_complete::Shell::Bash,
            ShellArg::Zsh => clap_complete::Shell::Zsh,
            ShellArg::Fish => clap_complete::Shell::Fish,
        };
        // Printed only; shell configuration files are never modified.
        // Generated into memory: clap_complete panics on write errors (e.g.
        // a closed pipe), which must surface as a normal error instead.
        clap_complete::generate(shell, &mut cmd, "tui-mc", &mut buffer);
        return match io::stdout().lock().write_all(&buffer) {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(ExitCode::SUCCESS),
            Err(e) => Err(Error::io("write completions to", "stdout", e)),
        };
    }
    if let Command::System {
        command: SystemCommand::Info { probe, java },
    } = command
    {
        let paths = AppPaths::discover(cli.root.as_deref()).ok();
        let dirs: Vec<&std::path::Path> = paths
            .as_ref()
            .map(|p| vec![p.data_dir.as_path(), p.cache_dir.as_path()])
            .unwrap_or_default();
        let mut info = SystemInfo::detect_with(&dirs);
        if *probe {
            info.sandbox.probe = Some(
                async_operation(|cancel| async move {
                    tui_mc_core::sandbox::Sandbox::detect()?
                        .probe(&cancel)
                        .await
                })
                .map_err(|e| e.to_string()),
            );
        }
        let runtimes = match (java, &paths) {
            (true, Some(p)) => Some(async_operation(|cancel| async move {
                java::discover(&p.data_dir.join("runtimes"), &cancel).await
            })?),
            _ => None,
        };
        let value = serde_json::json!({"system": info, "java": runtimes});
        output(cli, &value, || {
            let na = || "unavailable".to_owned();
            let gib = |b: Option<u64>| {
                b.map_or_else(na, |b| format!("{:.1} GiB", b as f64 / 1_073_741_824.0))
            };
            let mut s = vec![
                format!(
                    "OS: {} ({})",
                    info.distribution.clone().unwrap_or_else(na),
                    info.os
                ),
                format!("Kernel: {}", info.kernel.clone().unwrap_or_else(na)),
                format!("Architecture: {}", info.architecture),
                format!("CPU: {}", info.cpu_model.clone().unwrap_or_else(na)),
                format!(
                    "CPUs: {} logical, {} physical cores",
                    info.logical_cpus.map_or_else(na, |n| n.to_string()),
                    info.physical_cores.map_or_else(na, |n| n.to_string())
                ),
                format!(
                    "Available parallelism: {}",
                    info.available_parallelism
                        .map_or_else(na, |n| n.to_string())
                ),
                format!(
                    "Memory: {} total, {} available",
                    gib(info.memory_total_bytes),
                    gib(info.memory_available_bytes)
                ),
                format!(
                    "Session: {}; desktop: {}",
                    info.session_type.clone().unwrap_or_else(na),
                    info.desktop.clone().unwrap_or_else(na)
                ),
            ];
            if info.gpus.is_empty() {
                s.push("GPU: unavailable".into());
            }
            for g in &info.gpus {
                s.push(format!(
                    "GPU {}: {} {} driver {} {}",
                    g.card,
                    g.vendor_name
                        .clone()
                        .or(g.vendor.map(String::from))
                        .unwrap_or_else(|| "unknown vendor".into()),
                    g.device_name
                        .clone()
                        .or(g.device_id.clone())
                        .unwrap_or_default(),
                    g.driver.clone().unwrap_or_else(na),
                    g.driver_version.clone().unwrap_or_default()
                ));
            }
            for d in &info.disks {
                s.push(format!(
                    "Disk {}: {} free of {}",
                    d.path,
                    gib(d.available_bytes),
                    gib(d.total_bytes)
                ));
            }
            s.push(format!(
                "Sandbox: bwrap {}, prlimit {}, user namespaces {}{}",
                if info.sandbox.bwrap { "yes" } else { "no" },
                if info.sandbox.prlimit { "yes" } else { "no" },
                info.sandbox.user_namespaces.map_or_else(na, |b| if b {
                    "yes".into()
                } else {
                    "no".into()
                }),
                match &info.sandbox.probe {
                    Some(Ok(())) => ", probe passed".into(),
                    Some(Err(e)) => format!(", probe failed: {e}"),
                    None => String::new(),
                }
            ));
            if let Some(z) = &info.zlib_ng {
                s.push(format!(
                    "System zlib: zlib-ng ({z}); see KNOWN_ISSUES for Forge processors"
                ));
            }
            if let Some(r) = &runtimes {
                for j in &r.runtimes {
                    s.push(format!(
                        "Java {}: {} {} {}",
                        j.major_version,
                        j.executable.display(),
                        j.vendor,
                        j.architecture
                    ));
                }
            }
            s.join("\n")
        })?;
        return Ok(ExitCode::SUCCESS);
    }
    let paths = AppPaths::discover(cli.root.as_deref())?;
    match command {
        Command::Milestone4(command) => return milestone4::run(cli, &paths, command),
        Command::Content(command) => return content::run(cli, &paths, command),
        Command::Phase1(command) => return phase1::run(cli, &paths, command),
        Command::Manage(command) => return manage::run(cli, &paths, command),
        Command::Version { command } => {
            let (progress_sender, progress) = tokio::sync::watch::channel(None);
            let manager = DownloadManager::new(paths.cache_dir.clone(), 4)?
                .with_progress(progress_sender.clone());
            let service = VersionService::new(manager);
            match command {
                VersionCommand::List {
                    kind,
                    limit,
                    offline,
                } => {
                    let index =
                        async_operation(
                            |cancel| async move { service.index(*offline, &cancel).await },
                        )?;
                    let entries: Vec<_> = index
                        .versions
                        .into_iter()
                        .filter(|entry| kind.as_ref().is_none_or(|kind| *kind == entry.kind))
                        .take(usize::from(*limit))
                        .collect();
                    output(cli, &entries, || {
                        entries
                            .iter()
                            .map(|v| format!("{}\t{}\t{}", v.id, v.kind, v.release_time))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })?;
                }
                VersionCommand::Info { id, offline } => {
                    let metadata = async_operation(|cancel| async move {
                        service.resolve(id, *offline, &cancel).await
                    })?;
                    output(cli, &metadata, || {
                        format!(
                            "Minecraft {} ({})\nMain class: {}\nDeclared Java major: {}\nLibrary records: {}\nMetadata verified; game not installed.",
                            metadata.id,
                            metadata.kind,
                            metadata.main_class.as_deref().unwrap_or("unavailable"),
                            metadata.java_version.as_ref().map_or_else(
                                || "unavailable (no guess)".into(),
                                |j| j.major_version.to_string()
                            ),
                            metadata.libraries.len()
                        )
                    })?;
                }
                VersionCommand::Fetch {
                    id,
                    assets,
                    libraries,
                } => {
                    tui_mc_core::game_files::check("fetching Minecraft game files")?;
                    let (version, files, total) =
                        milestone4::progress_operation(cli, &paths, |dm, cancel| async move {
                            let service = VersionService::new(dm.with_progress(progress_sender));
                            let metadata = service.resolve(id, false, &cancel).await?;
                            let mut artifacts = vec![
                                metadata
                                    .downloads
                                    .get("client")
                                    .ok_or(Error::Unsupported(
                                        "client download descriptor unavailable",
                                    ))?
                                    .clone(),
                            ];
                            if *libraries {
                                artifacts.extend(library_artifacts(&metadata)?);
                            }
                            if *assets {
                                let reference = metadata
                                    .asset_index
                                    .as_ref()
                                    .ok_or(Error::Unsupported("asset index unavailable"))?;
                                artifacts.extend(
                                    service.asset_index(reference, &cancel).await?.artifacts()?,
                                );
                            }
                            let mut unique = std::collections::BTreeMap::new();
                            for artifact in &artifacts {
                                unique.insert(&artifact.sha1, artifact.size);
                            }
                            let total: u64 = unique.values().sum();
                            let files = service.downloads().fetch_many(artifacts, &cancel).await?;
                            Ok((metadata.id, files, total))
                        })?;
                    output(
                        cli,
                        &serde_json::json!({ "version": version, "cache_objects": files.len(), "declared_bytes": total, "cache_root": paths.cache_dir, "installed": false, "last_transfer": progress.borrow().clone() }),
                        || {
                            format!(
                                "Verified {} cache objects for Minecraft {version} ({total} declared bytes). No game was installed or launched.",
                                files.len()
                            )
                        },
                    )?;
                }
            }
        }
        Command::Java { command } => match command {
            JavaCommand::Install { minecraft, offline } => {
                phase1::install_java(cli, &paths, minecraft, *offline)?
            }
            JavaCommand::Managed => phase1::managed(cli, &paths, None, false, false)?,
            JavaCommand::Info { id } => phase1::managed(cli, &paths, Some(id), false, false)?,
            JavaCommand::Remove { id, yes } => phase1::managed(cli, &paths, Some(id), true, *yes)?,
            JavaCommand::List => {
                let inventory = async_operation(|cancel| async move {
                    java::discover(&paths.data_dir.join("runtimes"), &cancel).await
                })?;
                output(cli, &inventory, || {
                    let mut lines: Vec<_> = inventory
                        .runtimes
                        .iter()
                        .map(|j| {
                            format!(
                                "Java {}\t{}\t{}\t{}",
                                j.version,
                                j.vendor,
                                j.architecture,
                                j.executable.display()
                            )
                        })
                        .collect();
                    for issue in &inventory.issues {
                        lines.push(format!(
                            "Unavailable {}: {}",
                            issue.path.display(),
                            issue.detail
                        ));
                    }
                    if lines.is_empty() {
                        "No Java runtimes detected.".into()
                    } else {
                        lines.join("\n")
                    }
                })?;
            }
            JavaCommand::Test { executable } => {
                let runtime =
                    async_operation(
                        |cancel| async move { java::probe(executable, &cancel).await },
                    )?;
                output(cli, &runtime, || {
                    format!(
                        "Java {} ({}, {})\n{}",
                        runtime.version,
                        runtime.vendor,
                        runtime.architecture,
                        runtime.executable.display()
                    )
                })?;
            }
            JavaCommand::Resolve {
                major,
                minecraft,
                offline,
            } => {
                let runtime = async_operation(|cancel| async move {
                    let major = if let Some(major) = major {
                        *major
                    } else {
                        let id = minecraft.as_deref().ok_or_else(|| {
                            Error::Invalid("provide --major or --minecraft".into())
                        })?;
                        let service =
                            VersionService::new(DownloadManager::new(paths.cache_dir.clone(), 4)?);
                        service.resolve(id, *offline, &cancel).await?.java_version.ok_or(Error::Unsupported("version metadata does not declare a Java requirement; no default guessed"))?.major_version
                    };
                    java::resolve(
                        &java::discover(&paths.data_dir.join("runtimes"), &cancel).await?,
                        major,
                    )
                })?;
                output(cli, &runtime, || {
                    format!(
                        "Selected Java {}: {}",
                        runtime.version,
                        runtime.executable.display()
                    )
                })?;
            }
        },
        Command::Config { command } => match command {
            ConfigCommand::Paths => output(cli, &paths, || {
                format!(
                    "Config: {}\nData: {}\nCache: {}\nState: {}",
                    paths.config_dir.display(),
                    paths.data_dir.display(),
                    paths.cache_dir.display(),
                    paths.state_dir.display()
                )
            })?,
            ConfigCommand::Show => {
                let config = Config::load(&paths.config_file())?;
                output(cli, &config, || {
                    format!(
                        "Schema: {}\nInstances: {}",
                        config.schema_version,
                        config.instances_path(&paths).display()
                    )
                })?;
            }
            ConfigCommand::Init { dry_run } => {
                let path = paths.config_file();
                match std::fs::symlink_metadata(&path) {
                    Ok(_) => {
                        return Err(Error::Invalid(
                            "configuration path already exists; it was not modified".into(),
                        ));
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(Error::io("inspect", &path, e)),
                }
                if !dry_run {
                    Config::initialize(&path)?;
                    tracing::info!("initialized configuration");
                }
                output(
                    cli,
                    &serde_json::json!({ "path": path, "dry_run": dry_run }),
                    || {
                        format!(
                            "{} configuration: {}",
                            if *dry_run {
                                "Would initialize"
                            } else {
                                "Initialized"
                            },
                            path.display()
                        )
                    },
                )?;
            }
        },
        Command::Instance { command } => {
            let config = Config::load(&paths.config_file())?;
            let store = InstanceStore::new(config.instances_path(&paths));
            match command {
                InstanceCommand::Validate { id } => {
                    let s = phase1::effective_settings(&paths, &store, id, None)?;
                    output(
                        cli,
                        &serde_json::json!({"valid":true,"min_ram_mib":s.min_ram_mib,"max_ram_mib":s.max_ram_mib,"environment_keys":s.environment.keys().collect::<Vec<_>>()}),
                        || "Effective launch settings are valid; no game launched.".into(),
                    )?;
                }
                InstanceCommand::Verify { id } => {
                    return milestone4::inspect(cli, &paths, &store, id, true);
                }
                InstanceCommand::Prepare {
                    id,
                    offline,
                    install_java,
                } => phase1::prepare(cli, &paths, id, *offline, *install_java)?,
                InstanceCommand::Create {
                    id,
                    version,
                    name,
                    dry_run,
                    loader,
                    loader_version,
                } => {
                    let instance = store.plan(id, name.as_deref(), version)?;
                    let kind = (loader != "vanilla")
                        .then(|| tui_mc_core::loaders::LoaderKind::parse(loader))
                        .transpose()?;
                    let mut installed = None;
                    if kind.is_some() && !dry_run {
                        // Game-file restriction: refused before the instance is created.
                        tui_mc_core::game_files::check("creating an instance with a mod loader")?;
                    }
                    if !dry_run {
                        store.create(&instance)?;
                        tracing::info!("created local instance metadata");
                        if let Some(kind) = kind {
                            installed = Some(
                                milestone4::install_loader(
                                    cli,
                                    &paths,
                                    id,
                                    kind,
                                    loader_version.as_deref(),
                                    None,
                                    false,
                                )
                                .map_err(|e| {
                                    Error::Invalid(format!(
                                        "instance '{id}' was created but {kind} preparation failed: {e}. Retry with `tui-mc {} install {id}` or delete the instance.",
                                        kind.id()
                                    ))
                                })?,
                            );
                        }
                    }
                    output(
                        cli,
                        &serde_json::json!({ "instance": instance, "dry_run": dry_run, "operation": "create_local_metadata", "loader": installed.as_ref().map(|i| milestone4::installed_json(id, i)) }),
                        || match (&installed, kind) {
                            (Some(i), Some(kind)) => format!(
                                "Created instance '{id}'.\n{}",
                                milestone4::installed_summary(id, kind, i)
                            ),
                            _ => format!(
                                "{} local metadata for {} ({}). Minecraft has not been installed.",
                                if *dry_run { "Would create" } else { "Created" },
                                instance.name,
                                instance.id
                            ),
                        },
                    )?;
                }
                InstanceCommand::List => {
                    let instances = store.list()?;
                    output(cli, &instances, || {
                        if instances.is_empty() {
                            "No local instances.".into()
                        } else {
                            instances
                                .iter()
                                .map(|i| format!("{}\t{}\t{}", i.id, i.name, i.minecraft_version))
                                .collect::<Vec<_>>()
                                .join("\n")
                        }
                    })?;
                }
                InstanceCommand::Info { id } => {
                    return milestone4::inspect(cli, &paths, &store, id, false);
                }
                InstanceCommand::Rename { id, name } => {
                    let i = store.rename(id, name)?;
                    output(cli, &i, || format!("Renamed {} to {}", i.id, i.name))?;
                }
                InstanceCommand::Duplicate { id, new_id, name } => {
                    let i =
                        store.duplicate(id, new_id, name.as_deref(), &Cancellation::default())?;
                    output(cli, &i, || {
                        format!(
                            "Duplicated {id} as {} ({}). Run `tui-mc instance prepare {}` (or install its loader) before use.",
                            i.id, i.name, i.id
                        )
                    })?;
                }
                InstanceCommand::Delete { id, yes } => {
                    store.delete(id, *yes)?;
                    output(cli, &serde_json::json!({"deleted": id}), || {
                        format!("Deleted instance {id} and all its files.")
                    })?;
                }
                InstanceCommand::Recover => {
                    let recovered = store.recover()?;
                    output(cli, &recovered, || {
                        format!(
                            "Recovered {} uncommitted creation transactions.",
                            recovered.len()
                        )
                    })?;
                }
            }
        }
        Command::Doctor {
            command:
                Some(DoctorCommand::Report {
                    output: out,
                    java,
                    instance_names,
                }),
        } => return doctor_report(cli, &paths, out.as_deref(), *java, *instance_names),
        Command::Doctor { command: None } => {
            let checks = diagnostics::doctor(&paths);
            let passed = checks.iter().all(|check| check.passed);
            output(cli, &checks, || {
                checks
                    .iter()
                    .map(|c| {
                        format!(
                            "{} {}: {}",
                            if c.passed { "PASS" } else { "FAIL" },
                            c.name,
                            c.detail
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })?;
            if !passed {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Cache { command } => return cache_command(cli, &paths, command),
        Command::System { .. } | Command::Completions { .. } => {}
        #[cfg(feature = "tui")]
        Command::Tui => return tui::run(&paths, cli.root.as_deref()),
        Command::Import { command } => return import_command(cli, &paths, command),
    }
    Ok(ExitCode::SUCCESS)
}

/// Recent failed or interrupted tasks from the TUI task history (operation
/// and message only; sanitized again by the report).
fn recent_task_errors(paths: &AppPaths) -> Vec<String> {
    let path = paths.data_dir.join("tui").join("history.json");
    let Ok(file) = std::fs::File::open(&path) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if std::io::Read::read_to_end(&mut std::io::Read::take(file, 4 * 1024 * 1024), &mut bytes)
        .is_err()
    {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let mut out: Vec<(u64, String)> = v
        .get("records")
        .and_then(|r| r.as_array())
        .into_iter()
        .flatten()
        .filter(|r| {
            matches!(
                r.get("status").and_then(|s| s.as_str()),
                Some("failed" | "interrupted")
            )
        })
        .map(|r| {
            let s = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
            (
                r.get("started_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                format!("{}: {}", s("operation"), s("message")),
            )
        })
        .collect();
    out.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    out.into_iter()
        .take(tui_mc_core::report::MAX_ITEMS)
        .map(|(_, m)| m)
        .collect()
}

/// `tui-mc doctor report`.
pub(crate) fn report_build(
    paths: &AppPaths,
    java: Option<tui_mc_core::java::JavaInventory>,
    instance_names: bool,
    terminal_size: Option<(u16, u16)>,
) -> Result<tui_mc_core::report::Report> {
    let s = tui_mc_core::report::Sanitizer::for_current_user()?;
    let info = tui_mc_core::system::SystemInfo::detect_with(&[
        paths.data_dir.as_path(),
        paths.cache_dir.as_path(),
    ]);
    let b = tui_mc_core::report::Build {
        version: env!("CARGO_PKG_VERSION"),
        commit: env!("TUI_MC_BUILD_COMMIT"),
        features: if cfg!(feature = "tui") {
            "CLI + TUI"
        } else {
            "CLI only"
        },
        rustc: env!("TUI_MC_RUSTC_VERSION"),
        terminal_size,
    };
    Ok(tui_mc_core::report::build(
        paths,
        &b,
        &info,
        &recent_task_errors(paths),
        &tui_mc_core::report::Options {
            java,
            instance_names,
        },
        &s,
    ))
}

fn doctor_report(
    cli: &Cli,
    paths: &AppPaths,
    out: Option<&std::path::Path>,
    java: bool,
    instance_names: bool,
) -> Result<ExitCode> {
    let inventory = if java {
        Some(async_operation(|cancel| async move {
            tui_mc_core::java::discover(&paths.data_dir.join("runtimes"), &cancel).await
        })?)
    } else {
        None
    };
    let report = report_build(paths, inventory, instance_names, None)?;
    let body = if cli.json {
        serde_json::to_string_pretty(&report)
            .map_err(|_| Error::Unsupported("cannot serialize the report"))?
    } else {
        tui_mc_core::report::text(&report)
    };
    match out {
        Some(path) => {
            tui_mc_core::report::write_new(path, &format!("{body}\n"))?;
            output(
                cli,
                &serde_json::json!({"written": path, "format": tui_mc_core::report::FORMAT}),
                || {
                    format!(
                        "Diagnostic report written to {} (privacy-sanitized; review it before sharing; nothing was sent).",
                        path.display()
                    )
                },
            )?;
        }
        None => println!("{}", terminal_safe(&body)),
    }
    Ok(ExitCode::SUCCESS)
}

fn cache_command(cli: &Cli, paths: &AppPaths, command: &CacheCommand) -> Result<ExitCode> {
    use tui_mc_core::cache_clean::{self, CleanKind};
    let store = InstanceStore::new(Config::load(&paths.config_file())?.instances_path(paths));
    let shared = paths.data_dir.join("minecraft");
    let runtimes = paths.data_dir.join("runtimes");
    let roots = cache_clean::Roots {
        cache: &paths.cache_dir,
        shared: &shared,
        runtimes: &runtimes,
        instances: &store,
    };
    let mib = |b: u64| format!("{:.1} MiB", b as f64 / 1_048_576.0);
    let now = std::time::SystemTime::now();
    let roots = &roots;
    let report = async_operation(|cancel| async move { cache_clean::plan(roots, now, &cancel) })?;
    let describe = |r: &cache_clean::Report| {
        let mut lines: Vec<String> = r
            .areas
            .iter()
            .map(|a| {
                format!(
                    "{:?}\t{}\t{} files\t{}",
                    a.kind,
                    mib(a.bytes),
                    a.files,
                    a.path.display()
                )
            })
            .collect();
        for c in &r.categories {
            lines.push(format!(
                "clean {:?}: {} files, {}{}",
                c.kind,
                c.files.len(),
                mib(c.bytes),
                if c.skipped_recent > 0 {
                    format!(" ({} recent or in use, left alone)", c.skipped_recent)
                } else {
                    String::new()
                }
            ));
        }
        if !r.unreadable.is_empty() {
            lines.push(format!(
                "instances not readable (their files are protected): {}",
                r.unreadable.join(", ")
            ));
        }
        lines.join("\n")
    };
    match command {
        CacheCommand::Status => {
            output(cli, &report, || describe(&report))?;
        }
        CacheCommand::Clean {
            include,
            dry_run,
            yes,
        } => {
            let kinds: Vec<CleanKind> = if include.is_empty() {
                vec![CleanKind::Partial, CleanKind::Unreferenced]
            } else {
                include.iter().map(|c| c.kind()).collect()
            };
            if *dry_run || !*yes {
                output(
                    cli,
                    &serde_json::json!({"dry_run": true, "kinds": kinds, "report": report}),
                    || {
                        format!(
                            "{}\nNothing removed{}.",
                            describe(&report),
                            if *dry_run {
                                ""
                            } else {
                                "; rerun with --yes to clean the listed categories"
                            }
                        )
                    },
                )?;
                return Ok(if *dry_run {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(3)
                });
            }
            let out = async_operation(|cancel| async move {
                cache_clean::apply(
                    roots,
                    &report,
                    &kinds,
                    std::time::SystemTime::now(),
                    &cancel,
                )
            })?;
            output(cli, &out, || {
                let mut s = format!(
                    "Removed {} files ({}); {} skipped (changed, recent, in use or referenced)",
                    out.removed,
                    mib(out.bytes),
                    out.skipped
                );
                for e in &out.errors {
                    s.push_str(&format!("\nnot removed: {e}"));
                }
                s
            })?;
            if !out.errors.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn async_operation<T, F: std::future::Future<Output = Result<T>>>(
    operation: impl FnOnce(Cancellation) -> F,
) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::io("initialize async runtime", "runtime", e))?;
    runtime.block_on(async {
        let cancel = Cancellation::default();
        let future = operation(cancel.clone());
        tokio::pin!(future);
        tokio::select! {
            result = &mut future => result,
            signal = interrupt() => {
                cancel.cancel();
                let result = future.await;
                signal.map_err(|e| Error::io("receive interrupt", "signal", e))?;
                result
            }
        }
    })
}

async fn interrupt() -> io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        let mut hangup = signal(SignalKind::hangup())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            result = terminate.recv() => result.ok_or_else(|| io::Error::other("termination signal stream closed")),
            result = hangup.recv() => result.ok_or_else(|| io::Error::other("hangup signal stream closed")),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

fn import_command(cli: &Cli, paths: &AppPaths, command: &ImportCommand) -> Result<ExitCode> {
    let ImportCommand::Prism {
        name,
        id,
        source,
        list,
        exclude_saves,
        dry_run,
    } = command;
    let roots: Vec<PathBuf> = source.iter().cloned().collect();
    let found = tui_mc_core::prism_import::discover(&roots)?;
    if *list || name.is_none() {
        output(cli, &found, || {
            if found.is_empty() {
                return "No Prism Launcher instances found.".into();
            }
            found
                .iter()
                .map(|i| {
                    format!(
                        "{}\t{}\t{} {}{}",
                        i.folder,
                        i.name,
                        i.minecraft.as_deref().unwrap_or("?"),
                        i.loader
                            .as_ref()
                            .map_or("Vanilla".into(), |(k, v)| format!("{k} {v}")),
                        if i.unsupported_components.is_empty() {
                            String::new()
                        } else {
                            format!("\tunsupported: {}", i.unsupported_components.join(", "))
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        return Ok(ExitCode::SUCCESS);
    }
    let name = name.as_deref().unwrap_or_default();
    let instance = found
        .into_iter()
        .find(|i| i.folder == name || i.name == name)
        .ok_or_else(|| Error::Invalid(format!("no Prism instance named {name:?}")))?;
    let id = id
        .clone()
        .ok_or_else(|| Error::Invalid("--id is required".into()))?;
    let preview =
        tui_mc_core::prism_import::preview(&instance, *exclude_saves, &Cancellation::default())?;
    if *dry_run {
        output(
            cli,
            &serde_json::json!({"instance": instance, "preview": preview}),
            || {
                let mut s = vec![
                    format!(
                        "Would import '{}' ({} {}) as '{id}':",
                        instance.name,
                        instance.minecraft.as_deref().unwrap_or("?"),
                        instance
                            .loader
                            .as_ref()
                            .map_or("Vanilla".into(), |(k, v)| format!("{k} {v}"))
                    ),
                    format!(
                        "  {} files ({} bytes), {} mods ({} Prism-managed), {} worlds",
                        preview.files,
                        preview.bytes,
                        preview.mods,
                        preview.managed_mods,
                        preview.saves
                    ),
                    format!("  excluded: {}", preview.excluded.join(", ")),
                ];
                s.extend(
                    preview
                        .skipped_links
                        .iter()
                        .map(|l| format!("  skipped (link/special): {l}")),
                );
                s.extend(
                    instance
                        .unsupported_components
                        .iter()
                        .map(|c| format!("  unsupported component: {c}")),
                );
                s.extend(instance.notes.iter().map(|n| format!("  note: {n}")));
                s.push("The source instance is never modified.".into());
                s.join("\n")
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let store = InstanceStore::new(Config::load(&paths.config_file())?.instances_path(paths));
    let mc = instance
        .minecraft
        .clone()
        .ok_or_else(|| Error::Invalid("the Prism instance declares no Minecraft version".into()))?;
    if instance.loader.is_some() {
        // Game-file restriction: a loader instance needs the game files; refused before creating.
        tui_mc_core::game_files::check("importing an instance that uses a mod loader")?;
    }
    store.create(&store.plan(&id, Some(&instance.name), &mc)?)?;
    let result: Result<(
        tui_mc_core::prism_import::ImportReport,
        Option<tui_mc_core::installation::Installation>,
    )> = (|| {
        tui_mc_core::mrpack::mark_pending(&store, &id)?;
        let report = tui_mc_core::prism_import::import(
            &store,
            &id,
            &instance,
            *exclude_saves,
            &Cancellation::default(),
        )?;
        let installed = match &instance.loader {
            Some((kind, version)) => Some(milestone4::install_loader(
                cli,
                paths,
                &id,
                *kind,
                Some(version),
                None,
                false,
            )?),
            None => None,
        };
        tui_mc_core::mrpack::clear_pending(&store, &id)?;
        Ok((report, installed))
    })();
    match result {
        Ok((report, installed)) => {
            output(
                cli,
                &serde_json::json!({"report": report, "loader": installed.as_ref().map(|i| milestone4::installed_json(&id, i))}),
                || {
                    let mut s = vec![format!(
                        "Imported '{}' as '{id}': {} files, {} managed mods registered{}.",
                        instance.name,
                        report.preview.files,
                        report.registered_mods,
                        if report.launch_settings {
                            ", memory/JVM settings imported"
                        } else {
                            ""
                        }
                    )];
                    if installed.is_none() {
                        s.push(format!(
                            "Vanilla instance: run `tui-mc instance prepare {id}`."
                        ));
                    }
                    s.extend(report.notes.iter().map(|n| format!("note: {n}")));
                    s.push("The Prism Launcher instance was not modified.".into());
                    s.join("\n")
                },
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            let cleanup = tui_mc_core::mrpack::abandon(&store, &id);
            Err(match cleanup {
                Ok(()) => Error::Invalid(format!(
                    "import failed and the new instance '{id}' was removed: {e}"
                )),
                Err(c) => Error::Cleanup {
                    operation: e.to_string(),
                    cleanup: c.to_string(),
                },
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// dev.13 review F7: provider text cannot reach the terminal with
    /// escape sequences in human output.
    #[test]
    fn human_output_drops_terminal_escapes() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        let mut out = Vec::new();
        render_output(&mut out, false, false, &"x", || {
            "Sodium\u{1b}]52;c;ZXZpbA==\u{7} by \u{1b}[2Jauthor\nnext\tline".into()
        })?;
        let text = String::from_utf8(out)?;
        assert!(
            !text.contains('\u{1b}') && !text.contains('\u{7}'),
            "{text:?}"
        );
        assert!(text.contains("next\tline"));
        assert_eq!(terminal_safe("plain"), "plain");
        // `doctor report` keeps working as `doctor` too.
        assert!(Cli::try_parse_from(["tui-mc", "doctor"]).is_ok());
        assert!(Cli::try_parse_from(["tui-mc", "doctor", "report", "--output", "r.txt"]).is_ok());
        Ok(())
    }

    #[test]
    fn clap_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn quiet_conflicts_with_verbose() {
        assert!(Cli::try_parse_from(["tui-mc", "--quiet", "--verbose", "doctor"]).is_err());
    }

    #[test]
    fn broken_pipe_kind_survives_json_serialization() {
        struct ClosedPipe;
        impl Write for ClosedPipe {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        for json in [false, true] {
            let error = render_output(&mut ClosedPipe, json, false, &"value", || "value".into());
            assert!(matches!(error, Err(error) if error.kind() == io::ErrorKind::BrokenPipe));
        }
    }
}
