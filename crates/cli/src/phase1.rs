use super::{Cli, async_operation, output};
use clap::{Args, Subcommand};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
};
use tui_mc_core::{
    Error, Result,
    auth::{MicrosoftProvider, VerifiedSession},
    config::Config,
    console::{self, Level},
    downloads::{Cancellation, DownloadManager},
    instances::InstanceStore,
    java, launch,
    minecraft::{VersionMetadata, VersionService},
    paths::AppPaths,
    process::{self, RunOptions},
    runtimes::RuntimeStore,
    storage,
    vanilla::VanillaInstaller,
};

#[derive(Debug, Subcommand)]
pub(super) enum Commands {
    /// Launch an owned Vanilla instance (authentication configuration required).
    Launch(LaunchArgs),
    /// Read persisted redacted console logs, optionally following a live launch.
    Logs {
        id: String,
        #[arg(long)]
        follow: bool,
        #[arg(long)]
        history: bool,
        #[arg(long,value_parser=["debug","info","warn","error"],default_value="info")]
        level: String,
    },
    /// Inspect or stop a supervised instance, without unsafe PID-only signalling.
    Process {
        #[command(subcommand)]
        command: ProcessCommand,
    },
    /// Authentication setup/status; no unverified login or guest fallback.
    Account {
        #[command(subcommand)]
        command: AccountCommand,
    },
}
#[derive(Debug, Subcommand)]
pub(super) enum AccountCommand {
    Login,
    List,
    Setup,
    Switch {
        id: String,
    },
    Remove {
        id: String,
        #[arg(long)]
        yes: bool,
    },
}
#[derive(Debug, Subcommand)]
pub(super) enum ProcessCommand {
    Info {
        id: String,
    },
    Stop {
        id: String,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        yes: bool,
    },
    Crashes {
        id: String,
    },
}
#[derive(Debug, Args, Default)]
pub(super) struct LaunchArgs {
    id: String,
    #[arg(long)]
    offline: bool,
    #[arg(long)]
    java: Option<PathBuf>,
    #[arg(long)]
    settings: Option<PathBuf>,
    #[arg(long)]
    min_ram: Option<u32>,
    #[arg(long)]
    max_ram: Option<u32>,
    #[arg(long)]
    width: Option<u16>,
    #[arg(long)]
    height: Option<u16>,
    #[arg(long)]
    fullscreen: bool,
    #[arg(long, allow_hyphen_values = true)]
    jvm_arg: Vec<String>,
    #[arg(long, allow_hyphen_values = true)]
    game_arg: Vec<String>,
    /// Run a background supervisor. Authentication is checked again in that process.
    #[arg(long)]
    detach: bool,
    /// Explicit permission to force-stop the owned child if cancellation grace expires.
    #[arg(long)]
    yes: bool,
    #[arg(long, hide = true)]
    supervised: bool,
    /// Open this world directly: its folder name under saves/ (Quick Play,
    /// Minecraft 1.20 / 23w14a and later, detected from the version metadata).
    #[arg(long, value_name = "FOLDER", conflicts_with = "server")]
    world: Option<String>,
    /// Join this server directly (host, host:port or [IPv6]:port): Quick Play
    /// where the version declares it, else the client's --server/--port.
    #[arg(long, value_name = "ADDRESS")]
    server: Option<String>,
    /// Validate the launch (and the join target) and print the plan; nothing
    /// is started and no authentication is attempted.
    #[arg(long)]
    dry_run: bool,
}
impl LaunchArgs {
    /// A direct-join launch for `tui-mc world join` / `tui-mc server join`.
    pub(super) fn join(
        id: &str,
        world: Option<String>,
        server: Option<String>,
        dry_run: bool,
        detach: bool,
    ) -> Self {
        Self {
            id: id.to_owned(),
            world,
            server,
            dry_run,
            detach,
            ..Self::default()
        }
    }
}

/// Local, unauthenticated validation of a direct join, before any network
/// or authentication: the instance is prepared and idle, the world exists
/// and is not open in Minecraft, and the version supports the join.
async fn plan_join(
    store: &InstanceStore,
    args: &LaunchArgs,
    prepared: Option<&tui_mc_core::vanilla::Prepared>,
    cancel: &Cancellation,
) -> Result<Option<tui_mc_core::quickplay::Join>> {
    use tui_mc_core::quickplay::{self, Target};
    let target = match (&args.world, &args.server) {
        (Some(w), _) => Target::World { folder: w.clone() },
        (None, Some(s)) => Target::Server { address: s.clone() },
        (None, None) => return Ok(None),
    };
    quickplay::preflight(store, &args.id, target, prepared, !args.supervised, cancel)
        .await
        .map(Some)
}
fn manager(paths: &AppPaths) -> Result<DownloadManager> {
    DownloadManager::new(paths.cache_dir.clone(), 4)
}
fn store(paths: &AppPaths) -> Result<InstanceStore> {
    Ok(InstanceStore::new(
        Config::load(&paths.config_file())?.instances_path(paths),
    ))
}
fn runtime_store(paths: &AppPaths) -> Result<RuntimeStore> {
    Ok(RuntimeStore::new(
        paths.data_dir.join("runtimes"),
        manager(paths)?,
    ))
}

pub(super) fn install_java(cli: &Cli, paths: &AppPaths, id: &str, offline: bool) -> Result<()> {
    let runtime =
        super::milestone4::progress_operation(cli, paths, |downloads, cancel| async move {
            let metadata = VersionService::new(downloads.clone())
                .resolve(id, offline, &cancel)
                .await?;
            RuntimeStore::new(paths.data_dir.join("runtimes"), downloads)
                .install(
                    metadata.java_version.as_ref().ok_or(Error::Unsupported(
                        "metadata does not declare a Java requirement; select a manual Java",
                    ))?,
                    offline,
                    &cancel,
                )
                .await
        })?;
    output(cli, &runtime, || {
        format!(
            "Installed/verified Java {}: {}",
            runtime.version,
            runtime.executable.display()
        )
    })
}
pub(super) fn managed(
    cli: &Cli,
    paths: &AppPaths,
    id: Option<&str>,
    remove: bool,
    yes: bool,
) -> Result<()> {
    let store = runtime_store(paths)?;
    if let Some(id) = id {
        if remove {
            store.remove(id, yes)?;
            output(cli, &serde_json::json!({"removed":id}), || {
                format!("Removed managed runtime {id}")
            })
        } else {
            let info = store.info(id)?;
            output(cli, &info, || {
                format!(
                    "{}: Java {}, {}",
                    info.id, info.requirement.major_version, info.executable_relative
                )
            })
        }
    } else {
        let list = store.list()?;
        output(cli, &list, || {
            list.iter()
                .map(|r| {
                    format!(
                        "{}\tJava {}\t{}",
                        r.id, r.requirement.major_version, r.requirement.component
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    }
}
pub(super) fn prepare(
    cli: &Cli,
    paths: &AppPaths,
    id: &str,
    offline: bool,
    install_java: bool,
) -> Result<()> {
    // Game-file restriction: refused before the progress display starts (the core refuses too).
    tui_mc_core::game_files::check("preparing the game (client, libraries, assets)")?;
    let prepared =
        super::milestone4::progress_operation(cli, paths, |downloads, cancel| async move {
            let installer = VanillaInstaller {
                downloads,
                shared: paths.data_dir.join("minecraft"),
            };
            let prepared = installer
                .prepare(&store(paths)?, id, offline, &cancel)
                .await?;
            if install_java {
                let settings = effective_settings(paths, &store(paths)?, id, None)?;
                select_java(
                    paths,
                    &prepared.metadata,
                    settings.java_executable.as_deref(),
                    true,
                    offline,
                    &cancel,
                )
                .await?;
            }
            Ok(prepared)
        })?;
    output(
        cli,
        &serde_json::json!({"instance":id,"minecraft_version":prepared.metadata.id,"verified_files":prepared.counts().total_files,"counts":prepared.counts(),"classpath_entries":prepared.classpath.len(),"natives_directory":prepared.natives_directory,"prepared":true,"launched":false}),
        || {
            format!(
                "Prepared and verified {} files for {}. No game launched.",
                prepared.counts().total_files,
                prepared.metadata.id
            )
        },
    )
}

pub(super) async fn select_java(
    paths: &AppPaths,
    metadata: &VersionMetadata,
    manual: Option<&Path>,
    install: bool,
    offline: bool,
    cancel: &Cancellation,
) -> Result<java::JavaRuntime> {
    let requirement = metadata.java_version.as_ref().ok_or(Error::Unsupported(
        "Java requirement absent; legacy automatic selection is not guessed",
    ))?;
    if let Some(path) = manual {
        let runtime = java::probe(path, cancel).await?;
        if runtime.major_version != requirement.major_version
            || runtime.architecture != std::env::consts::ARCH
        {
            return Err(Error::Invalid(
                "manual Java does not match required major/architecture".into(),
            ));
        }
        return Ok(runtime);
    }
    let inventory = java::discover(&paths.data_dir.join("runtimes"), cancel).await?;
    if let Ok(runtime) = java::resolve(&inventory, requirement.major_version) {
        return Ok(runtime);
    }
    if install {
        return runtime_store(paths)?
            .install(requirement, offline, cancel)
            .await;
    }
    Err(Error::Invalid("compatible Java not installed".into()))
}

pub(super) fn run(cli: &Cli, paths: &AppPaths, command: &Commands) -> Result<ExitCode> {
    match command {
        Commands::Account { command } => match command {
            AccountCommand::Setup => output(
                cli,
                &serde_json::json!({"configured":false,"instructions":"docs/AUTH_SETUP.md","ownership_bypass":false}),
                || {
                    "See docs/AUTH_SETUP.md: register your own authorized public client and confirm Minecraft service access. Never provide passwords or private client secrets.".into()
                },
            )?,
            AccountCommand::Login => {
                async_operation(|cancel| async move {
                    VerifiedSession::acquire(&MicrosoftProvider, &cancel).await
                })?;
            }
            AccountCommand::List => {
                let registry = account_store(paths).list()?;
                output(cli, &registry, || {
                    if registry.accounts.is_empty() {
                        "No registered accounts. Real login remains disabled pending Minecraft authorization.".into()
                    } else {
                        registry
                            .accounts
                            .iter()
                            .map(|a| {
                                format!(
                                    "{}\t{}{}",
                                    a.profile.uuid,
                                    a.profile.name,
                                    if registry.selected.as_deref() == Some(&a.profile.uuid) {
                                        " (selected)"
                                    } else {
                                        ""
                                    }
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                })?;
            }
            AccountCommand::Switch { id } => {
                account_store(paths).select(id)?;
                output(cli, &serde_json::json!({"selected":id}), || {
                    "Account selected; this does not establish entitlement.".into()
                })?;
            }
            AccountCommand::Remove { id, yes } => {
                let store = account_store(paths);
                let backend = tui_mc_core::accounts::SystemCredentials::new(store.namespace())?;
                async_operation(|cancel| async move {
                    store.remove(id, *yes, &backend, &cancel).await
                })?;
                output(cli, &serde_json::json!({"removed":id}), || {
                    "Account and secure credentials removed.".into()
                })?;
            }
        },
        Commands::Launch(args) => return launch_command(cli, paths, args),
        Commands::Logs {
            id,
            follow,
            history,
            level,
        } => {
            let store = store(paths)?;
            store.get(id)?;
            let root = store.root().join(id);
            if *history {
                let records = process::history(&root)?;
                output(cli, &records, || {
                    records
                        .iter()
                        .map(|r| format!("{}\t{}\t{} ms", r.launch_id, r.state, r.playtime_ms))
                        .collect::<Vec<_>>()
                        .join("\n")
                })?;
            } else {
                let record = process::state(&root)?;
                let minimum = match level.as_str() {
                    "debug" => Level::Debug,
                    "warn" => Level::Warn,
                    "error" => Level::Error,
                    _ => Level::Info,
                };
                async_operation(|cancel| async move {
                    console::follow(&record.log_path, minimum, *follow, &cancel, |event| {
                        output(cli, &event, || {
                            format!("[{} {:?}] {}", event.stream, event.level, event.text)
                        })
                    })
                    .await
                })?;
            }
        }
        Commands::Process { command } => {
            let id = match command {
                ProcessCommand::Info { id }
                | ProcessCommand::Stop { id, .. }
                | ProcessCommand::Crashes { id } => id,
            };
            let store = store(paths)?;
            store.get(id)?;
            let root = store.root().join(id);
            match command {
                ProcessCommand::Info { .. } => {
                    let state = process::state(&root)?;
                    output(cli, &state, || {
                        format!("{}: {}", state.launch_id, state.state)
                    })?;
                }
                ProcessCommand::Stop { force, yes, .. } => {
                    async_operation(|_| async move { process::stop(&root, *force, *yes).await })?;
                    output(
                        cli,
                        &serde_json::json!({"stop_requested":true,"force":force}),
                        || {
                            "Stop request sent to live supervisor; inspect process info for completion.".into()
                        },
                    )?;
                }
                ProcessCommand::Crashes { .. } => {
                    let reports = console::crash_reports(&root.join("minecraft"))?;
                    output(cli, &reports, || {
                        reports
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })?;
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn account_store(paths: &AppPaths) -> tui_mc_core::accounts::AccountStore {
    tui_mc_core::accounts::AccountStore {
        path: paths.data_dir.join("accounts/metadata.json"),
    }
}
pub(super) fn effective_settings(
    paths: &AppPaths,
    store: &InstanceStore,
    id: &str,
    explicit: Option<&Path>,
) -> Result<tui_mc_core::launch::LaunchSettings> {
    store.get(id)?;
    let path = explicit
        .map(Path::to_owned)
        .unwrap_or_else(|| store.root().join(id).join("launch.toml"));
    let global = Config::load(&paths.config_file())?.launch;
    let settings = match storage::read_document(&path)? {
        Some(text) => global.overlay(&text)?,
        None => global,
    };
    settings.validate()?;
    Ok(settings)
}

async fn detach(
    cli: &Cli,
    paths: &AppPaths,
    args: &LaunchArgs,
    cancel: &Cancellation,
) -> Result<process::LaunchRecord> {
    let mut command = std::process::Command::new(
        std::env::current_exe()
            .map_err(|e| Error::io("locate supervisor executable", "tui-mc", e))?,
    );
    command
        .args(supervisor_arguments(cli, args))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let started = console::now_ms()?;
    let mut child = command
        .spawn()
        .map_err(|e| Error::io("start detached supervisor", "tui-mc", e))?;
    let root = store(paths)?.root().join(&args.id);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        if let Ok(record) = process::state(&root)
            && record.started_at_unix_ms >= started
            && record.supervisor_pid == child.id()
        {
            return Ok(record);
        }
        if child
            .try_wait()
            .map_err(|e| Error::io("inspect detached supervisor", "tui-mc", e))?
            .is_some()
        {
            return Err(Error::Invalid(
                "detached supervisor failed before launch; no success reported".into(),
            ));
        }
        if cancel.check().is_err() || std::time::Instant::now() >= deadline {
            process::signal_supervisor(&mut child)?;
            return if cancel.check().is_err() {
                Err(Error::Cancelled)
            } else {
                Err(Error::Invalid("detached startup timed out; graceful supervisor cancellation requested, inspect process state; no forced orphaning".into()))
            };
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

fn supervisor_arguments(cli: &Cli, args: &LaunchArgs) -> Vec<std::ffi::OsString> {
    let mut result = Vec::new();
    if let Some(root) = &cli.root {
        result.push("--root".into());
        result.push(root.as_os_str().into());
    }
    result.extend([
        "--quiet".into(),
        "launch".into(),
        args.id.clone().into(),
        "--supervised".into(),
    ]);
    for (flag, enabled) in [
        ("--offline", args.offline),
        ("--fullscreen", args.fullscreen),
        ("--yes", args.yes),
    ] {
        if enabled {
            result.push(flag.into());
        }
    }
    for (flag, path) in [("--java", &args.java), ("--settings", &args.settings)] {
        if let Some(path) = path {
            result.push(flag.into());
            result.push(path.as_os_str().into());
        }
    }
    for (flag, value) in [
        ("--min-ram", args.min_ram),
        ("--max-ram", args.max_ram),
        ("--width", args.width.map(u32::from)),
        ("--height", args.height.map(u32::from)),
    ] {
        if let Some(value) = value {
            result.push(format!("{flag}={value}").into());
        }
    }
    // Join targets as separate arguments (never re-parsed by a shell).
    for (flag, value) in [("--world", &args.world), ("--server", &args.server)] {
        if let Some(v) = value {
            result.push(flag.into());
            result.push(v.into());
        }
    }
    result.extend(args.jvm_arg.iter().map(|s| format!("--jvm-arg={s}").into()));
    result.extend(
        args.game_arg
            .iter()
            .map(|s| format!("--game-arg={s}").into()),
    );
    result
}

pub(super) fn launch_command(cli: &Cli, paths: &AppPaths, args: &LaunchArgs) -> Result<ExitCode> {
    if args.dry_run {
        let store = store(paths)?;
        store.get(&args.id)?;
        let join =
            async_operation(|cancel| async move { plan_join(&store, args, None, &cancel).await })?;
        output(
            cli,
            &serde_json::json!({"dry_run": true, "instance": args.id, "join": join}),
            || {
                let mut out = vec![match &join {
                    Some(j) => format!(
                        "{}: would launch with {:?} ({})",
                        args.id,
                        j.method,
                        match &j.target {
                            tui_mc_core::quickplay::Target::World { folder } =>
                                format!("world folder {folder:?}"),
                            tui_mc_core::quickplay::Target::Server { address } =>
                                format!("server {address}"),
                        }
                    ),
                    None => format!("{}: would launch normally", args.id),
                }];
                if let Some(j) = &join {
                    out.extend(j.notes.iter().map(|n| format!("note: {n}")));
                    if !j.extra_args.is_empty() {
                        out.push(format!("extra arguments: {}", j.extra_args.join(" ")));
                    }
                }
                out.push("Nothing was started. A real launch needs Microsoft/Minecraft authentication (pending approval; see docs/AUTH_SETUP.md).".into());
                out.join("\n")
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    {
        let record = async_operation(|cancel| async move {
            let store = store(paths)?;
            store.get(&args.id)?;
            // Join targets are validated locally before authentication.
            plan_join(&store, args, None, &cancel).await?;
            // Fail before downloads/spawn when there is no authorized provider.
            let session = VerifiedSession::acquire(&MicrosoftProvider, &cancel).await?;
            if args.detach && !args.supervised {
                return detach(cli, paths, args, &cancel).await;
            }
            let installer = VanillaInstaller {
                downloads: manager(paths)?,
                shared: paths.data_dir.join("minecraft"),
            };
            let prepared = installer
                .prepare(&store, &args.id, args.offline, &cancel)
                .await?;
            let settings_path = args
                .settings
                .clone()
                .unwrap_or_else(|| store.root().join(&args.id).join("launch.toml"));
            let global = Config::load(&paths.config_file())?.launch;
            let mut settings = match storage::read_document(&settings_path)? {
                Some(text) => global.overlay(&text)?,
                None => global,
            };
            if let Some(ram) = args.min_ram {
                settings.min_ram_mib = ram;
            }
            if let Some(ram) = args.max_ram {
                settings.max_ram_mib = ram;
            }
            if let Some(width) = args.width {
                settings.width = width;
            }
            if let Some(height) = args.height {
                settings.height = height;
            }
            settings.fullscreen |= args.fullscreen;
            settings.jvm_args.extend(args.jvm_arg.clone());
            settings.game_args.extend(args.game_arg.clone());
            settings.validate()?;
            let java = select_java(
                paths,
                &prepared.metadata,
                args.java.as_deref().or(settings.java_executable.as_deref()),
                true,
                args.offline,
                &cancel,
            )
            .await?;
            // Re-validated against the freshly prepared (possibly repaired) files.
            let join = plan_join(&store, args, Some(&prepared), &cancel).await?;
            let launch = launch::build_joining(
                &prepared,
                java.executable,
                &settings,
                &session,
                join.as_ref(),
            )?;
            // Automatic world backups (opt-in policy), never of a world
            // open in Minecraft; failures are reported, not fatal.
            // An invalid policy file or a failed backup is reported and
            // the launch continues (dev.9 review): backups are a safety net,
            // not a launch requirement.
            let policy = match tui_mc_core::worlds::policy::load(&store, &args.id) {
                Ok(p) => p,
                Err(e) => {
                    report_backup_problem(
                        cli,
                        &format!("backup policy not read ({e}); no automatic backups this time"),
                    );
                    tui_mc_core::worlds::policy::Policy {
                        before_launch: false,
                        after_session: false,
                        ..Default::default()
                    }
                }
            };
            if policy.before_launch {
                match tui_mc_core::worlds::policy::run(&store, &args.id, None, &cancel) {
                    Ok(results) => {
                        for r in results {
                            if let Some(why) = r.skipped {
                                report_backup_problem(
                                    cli,
                                    &format!(
                                        "automatic backup of {} before launch skipped: {why}",
                                        r.world
                                    ),
                                );
                            }
                        }
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e) => report_backup_problem(
                        cli,
                        &format!("automatic backups before launch failed ({e}); launching anyway"),
                    ),
                }
            }
            let record = process::run(
                launch,
                &store.root().join(&args.id),
                &paths.data_dir.join("runtimes"),
                RunOptions {
                    prepared: Some(prepared),
                    force_after_grace: args.yes,
                    minimum: Level::Info,
                    ..RunOptions::default()
                },
                &cancel,
                |event| {
                    if !cli.quiet {
                        let mut stderr = std::io::stderr().lock();
                        writeln!(
                            stderr,
                            "[{} {:?}] {}",
                            event.stream, event.level, event.text
                        )
                        .map_err(|e| Error::io("write console", "stderr", e))?;
                    }
                    Ok(())
                },
            )
            .await?;
            if policy.after_session {
                // The game has exited and released its locks.
                // The session already ran: a backup failure must not hide
                // its result.
                match tui_mc_core::worlds::policy::run(
                    &store,
                    &args.id,
                    None,
                    &Cancellation::default(),
                ) {
                    Ok(results) => {
                        for r in results {
                            if let Some(why) = r.skipped {
                                report_backup_problem(
                                    cli,
                                    &format!(
                                        "automatic backup of {} after the session skipped: {why}",
                                        r.world
                                    ),
                                );
                            }
                        }
                    }
                    Err(e) => report_backup_problem(
                        cli,
                        &format!("automatic backups after the session failed: {e}"),
                    ),
                }
            }
            Ok(record)
        })?;
        let failed = record.exit_code.is_some_and(|code| code != 0) || record.signal.is_some();
        output(cli, &record, || {
            format!(
                "Launch {}: {} (exit {:?}, {} ms)",
                record.launch_id, record.state, record.exit_code, record.playtime_ms
            )
        })?;
        if failed {
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Automatic-backup problems go to stderr (and the log), never failing the
/// launch or hiding a finished session's result.
fn report_backup_problem(cli: &super::Cli, text: &str) {
    tracing::warn!("{text}");
    if !cli.quiet {
        let _ = writeln!(std::io::stderr().lock(), "warning: {text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    #[test]
    fn typed_detached_arguments_preserve_values_named_detach() -> Result<()> {
        let cli = Cli::try_parse_from([
            "tui-mc",
            "--root",
            "space 世界",
            "launch",
            "test",
            "--detach",
            "--game-arg=--detach",
        ])
        .map_err(|_| Error::Unsupported("test parse"))?;
        let Some(super::super::Command::Phase1(Commands::Launch(args))) = &cli.command else {
            return Err(Error::Unsupported("test command"));
        };
        let mut argv = vec![std::ffi::OsString::from("tui-mc")];
        argv.extend(supervisor_arguments(&cli, args));
        let child =
            Cli::try_parse_from(argv).map_err(|_| Error::Unsupported("supervisor parse"))?;
        let Some(super::super::Command::Phase1(Commands::Launch(child))) = child.command else {
            return Err(Error::Unsupported("child command"));
        };
        assert_eq!(child.game_arg, ["--detach"]);
        assert!(!child.detach);
        assert!(child.supervised);
        Ok(())
    }
}
