use super::{Cli, async_operation, output};
use clap::Subcommand;
use std::{
    io::IsTerminal,
    path::{Path, PathBuf},
    process::ExitCode,
};
use tui_mc_core::{
    Error, Result,
    config::Config,
    downloads::{Cancellation, DownloadManager},
    installation, installer_plan,
    instances::InstanceStore,
    loaders::{Fabric, LoaderAdapter, LoaderKind, Quilt},
    minecraft::VersionService,
    paths::AppPaths,
    progress::Snapshot,
    vanilla::VanillaInstaller,
};

#[derive(Debug, Subcommand)]
pub(super) enum Commands {
    /// Fabric loader from official meta profiles: list versions; installing it is temporarily disabled in this pre-alpha (needs Minecraft's game files).
    Fabric {
        #[command(subcommand)]
        command: LoaderCommand,
    },
    /// Quilt loader from official meta profiles: list versions; installing it is temporarily disabled in this pre-alpha (needs Minecraft's game files).
    Quilt {
        #[command(subcommand)]
        command: LoaderCommand,
    },
    /// Forge: list versions and inspect the official installer; installing it is temporarily disabled in this pre-alpha (needs Minecraft's game files).
    Forge {
        #[command(subcommand)]
        command: LoaderCommand,
    },
    /// NeoForge: list versions and inspect the official installer; installing it is temporarily disabled in this pre-alpha (needs Minecraft's game files).
    #[command(name = "neoforge")]
    NeoForge {
        #[command(subcommand)]
        command: LoaderCommand,
    },
}
#[derive(Debug, Subcommand)]
pub(super) enum LoaderCommand {
    /// List loader versions compatible with a Minecraft version, newest first, with release channel.
    Versions {
        /// Minecraft version or alias (latest-release, latest-snapshot).
        #[arg(long)]
        minecraft: String,
        #[arg(long)]
        offline: bool,
        #[arg(long,default_value_t=20,value_parser=clap::value_parser!(u16).range(1..=4096))]
        limit: u16,
    },
    /// Forge/NeoForge only: download and verify the official installer and report its contracts; executes nothing.
    Inspect {
        #[arg(long)]
        minecraft: String,
        #[arg(long)]
        loader_version: Option<String>,
        #[arg(long)]
        offline: bool,
    },
    /// Install or upgrade this loader on an instance: temporarily disabled in this pre-alpha (needs Minecraft's game files).
    Install {
        id: String,
        #[arg(long)]
        loader_version: Option<String>,
        #[arg(long)]
        offline: bool,
        /// Java for Forge/NeoForge installer processors: any Java at least as new as Minecraft requires (default: the required runtime, installed if missing).
        #[arg(long, value_name = "PATH")]
        java: Option<PathBuf>,
    },
    /// Return to Vanilla only if the instance uses this loader: temporarily disabled in this pre-alpha (needs Minecraft's game files).
    Remove {
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        offline: bool,
    },
    /// Verify and restore the previous installation pointer (any loader or Vanilla).
    Rollback {
        id: String,
        #[arg(long)]
        yes: bool,
    },
}
pub(super) fn progress_operation<T, F: std::future::Future<Output = Result<T>>>(
    cli: &Cli,
    paths: &AppPaths,
    operation: impl FnOnce(DownloadManager, Cancellation) -> F,
) -> Result<T> {
    let (reporter, receiver) = tui_mc_core::progress::Progress::channel();
    let manager = DownloadManager::new(paths.cache_dir.clone(), 4)?.reporting(reporter.clone());
    observe(cli, reporter, receiver, |cancel| operation(manager, cancel))
}
fn observe<T, F: std::future::Future<Output = Result<T>>>(
    cli: &Cli,
    reporter: tui_mc_core::progress::Progress,
    mut receiver: tokio::sync::watch::Receiver<Snapshot>,
    operation: impl FnOnce(Cancellation) -> F,
) -> Result<T> {
    let display = !cli.quiet && !cli.json && (cli.progress || std::io::stderr().is_terminal());
    let mut renderer = super::progress_ui::Renderer::new(std::io::stderr().is_terminal());
    async_operation(|cancel| async move {
        #[cfg(unix)]
        let mut resize = if display && std::io::stderr().is_terminal() {
            Some(
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::window_change())
                    .map_err(|e| Error::io("watch terminal resize", "stderr", e))?,
            )
        } else {
            None
        };
        let future = operation(cancel);
        tokio::pin!(future);
        loop {
            tokio::select! {
                result=&mut future=>{reporter.complete(result.is_ok());if display{renderer.draw(&receiver.borrow(),true)?;}return result;},
                changed=receiver.changed(),if display=>{if changed.is_ok(){renderer.draw(&receiver.borrow(),false)?;}}
                ()=async{#[cfg(unix)]if let Some(signal)=&mut resize{signal.recv().await;return;}std::future::pending::<()>().await;},if display=>{renderer.draw(&receiver.borrow(),false)?;}
            }
        }
    })
}
fn store(paths: &AppPaths) -> Result<InstanceStore> {
    Ok(InstanceStore::new(
        Config::load(&paths.config_file())?.instances_path(paths),
    ))
}
/// Install a loader and return the committed installation (caller reports it).
pub(super) fn install_loader(
    cli: &Cli,
    paths: &AppPaths,
    id: &str,
    kind: LoaderKind,
    version: Option<&str>,
    java: Option<&Path>,
    offline: bool,
) -> Result<installation::Installation> {
    // Game-file restriction: refused before the progress display starts.
    tui_mc_core::game_files::check("installing or changing a mod loader")?;
    let quiet = cli.quiet || cli.json;
    progress_operation(cli, paths, |downloads, cancel| async move {
        install_loader_task(
            paths,
            downloads,
            id,
            kind,
            version,
            java,
            offline,
            &|w| {
                if !quiet {
                    eprintln!("warning: {}", super::terminal_safe(&w));
                }
            },
            &cancel,
        )
        .await
    })
}

/// Terminal-independent loader installation shared by the CLI and the TUI.
/// `warn` receives advisory messages (e.g. the zlib-ng diagnosis).
#[allow(clippy::too_many_arguments)]
pub(super) async fn install_loader_task(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: LoaderKind,
    version: Option<&str>,
    java: Option<&Path>,
    offline: bool,
    warn: &(dyn Fn(String) + Sync),
    cancel: &Cancellation,
) -> Result<installation::Installation> {
    // Game-file restriction: before resolving installers or installing a processor runtime.
    tui_mc_core::game_files::check("installing or changing a mod loader")?;
    let cancel = cancel.clone();
    {
        let store = store(paths)?;
        // Forge-family processors need the Minecraft version's Java runtime.
        let processor_java = if kind.uses_installer() {
            let base = VersionService::new(downloads.clone())
                .resolve(&store.get(id)?.minecraft_version, offline, &cancel)
                .await?;
            Some(match java {
                // Processors are build tools, not the game: any probed Java at
                // least as new as Minecraft's requirement may run them. This
                // lets users pick a JDK with bundled zlib (see KNOWN_ISSUES).
                Some(path) => {
                    let runtime = tui_mc_core::java::probe(path, &cancel).await?;
                    let required = base.java_version.as_ref().map(|j| j.major_version).ok_or(
                        Error::Unsupported("Minecraft metadata lacks a Java requirement"),
                    )?;
                    if runtime.major_version < required
                        || runtime.architecture != std::env::consts::ARCH
                    {
                        return Err(Error::Invalid(format!(
                            "processor Java must be {} Java {required} or newer; {} is Java {} ({})",
                            std::env::consts::ARCH,
                            path.display(),
                            runtime.major_version,
                            runtime.architecture
                        )));
                    }
                    runtime.executable
                }
                None => {
                    super::phase1::select_java(paths, &base, None, true, offline, &cancel)
                        .await?
                        .executable
                }
            })
        } else {
            None
        };
        // Explain (never bypass) the zlib-ng hash risk up front.
        let advice = match &processor_java {
            Some(java) => {
                let required = VersionService::new(downloads.clone())
                    .resolve(&store.get(id)?.minecraft_version, true, &cancel)
                    .await
                    .ok()
                    .and_then(|m| m.java_version.map(|j| j.major_version))
                    .unwrap_or(8);
                tui_mc_core::zlib::processor_advice(
                    java,
                    required,
                    &paths.data_dir.join("runtimes"),
                    &cancel,
                )
                .await?
            }
            None => None,
        };
        if let Some(a) = &advice {
            warn(a.message());
        }
        let result = installation::change_loader(
            &VanillaInstaller {
                downloads,
                shared: paths.data_dir.join("minecraft"),
            },
            &store,
            id,
            Some(installation::LoaderRequest {
                kind,
                version,
                processor_java: processor_java.as_deref(),
            }),
            offline,
            &cancel,
        )
        .await;
        match (result, advice) {
            (Err(Error::Integrity { path, reason }), Some(a))
                if reason.contains("processor output") =>
            {
                Err(Error::Invalid(format!(
                    "integrity check failed for {}: declared processor output hash mismatch; nothing was published. {}",
                    path.display(),
                    a.message()
                )))
            }
            (result, _) => result,
        }
    }
}

pub(super) fn installed_summary(
    id: &str,
    kind: LoaderKind,
    i: &installation::Installation,
) -> String {
    let c = i.prepared.counts();
    format!(
        "{kind} {} prepared for {id}; {} installation files ({} materialized, {} native, {} internal); no game launched and no API mods installed.",
        i.loader.as_ref().map_or("", |l| l.version.as_str()),
        c.total_files,
        c.materialized_files,
        c.extracted_native_files,
        c.internal_files
    )
}
pub(super) fn installed_json(id: &str, i: &installation::Installation) -> serde_json::Value {
    serde_json::json!({"instance":id,"loader":i.loader.as_ref().map(|l|serde_json::json!({"kind":l.kind,"version":l.version,"stable":l.stable,"minimum_java":l.minimum_java,"minimum_java_source":l.minimum_java_source,"generated_files":l.files.len()})),"prepared":true,"launched":false,"files":i.prepared.counts().total_files,"counts":i.prepared.counts()})
}
pub(super) fn inspect(
    cli: &Cli,
    paths: &AppPaths,
    store: &InstanceStore,
    id: &str,
    verify: bool,
) -> Result<ExitCode> {
    let (reporter, receiver) = tui_mc_core::progress::Progress::channel();
    let report = observe(cli, reporter.clone(), receiver, |cancel| async move {
        installation::inspect(store, id, verify, &cancel, Some(&reporter)).await
    })?;
    let good = !verify || report.installation_status == "verified_content";
    output(cli, &report, || {
        format!(
            "{} ({})\nMinecraft: {}\nLoader: {}\nInstallation: {}\n{} files; {} damaged; {} verified bytes in this command\nMain class: {}\nJava major: {:?}\nRecorded playtime: {} ms\nCurrent integrity checked: {}\nLast historical check (not a current guarantee): {:?}",
            report.instance.name,
            id,
            report.instance.minecraft_version,
            report.loader.as_deref().unwrap_or("vanilla"),
            report.installation_status,
            report.files,
            report.damaged.len(),
            report.verified_bytes,
            report.main_class.as_deref().unwrap_or("unavailable"),
            report.java_major,
            report.playtime_ms,
            report.integrity_checked_now,
            report
                .last_verification
                .as_ref()
                .map(|r| r.checked_at_unix_ms)
        )
    })?;
    let _ = paths;
    Ok(if good {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
#[derive(serde::Serialize, Clone, Debug)]
pub(crate) struct VersionRow {
    pub version: String,
    pub stable: bool,
    pub channel: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
}
/// Loader versions for a Minecraft version (official loader metadata;
/// `recommended` only where the loader publishes it). Shared by the CLI and
/// the TUI creation screen.
pub(crate) async fn loader_versions(
    dm: DownloadManager,
    kind: LoaderKind,
    mc: &str,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Vec<VersionRow>> {
    let rows: Vec<VersionRow> = match kind {
        LoaderKind::Fabric | LoaderKind::Quilt => {
            let list = if kind == LoaderKind::Quilt {
                Quilt { downloads: dm }
                    .versions(mc, offline, cancel)
                    .await?
            } else {
                Fabric { downloads: dm }
                    .versions(mc, offline, cancel)
                    .await?
            };
            list.into_iter()
                .map(|v| VersionRow {
                    channel: v
                        .channel
                        .map_or(if v.stable { "stable" } else { "experimental" }, |c| {
                            c.label()
                        }),
                    stable: v.stable,
                    version: v.version,
                    recommended: false,
                })
                .collect()
        }
        LoaderKind::Forge | LoaderKind::NeoForge => {
            installer_plan::versions(&dm, kind, Some(mc), offline, cancel)
                .await?
                .into_iter()
                .map(|v| VersionRow {
                    channel: v.channel.label(),
                    stable: v.stable,
                    version: v.version,
                    recommended: v.recommended,
                })
                .collect()
        }
    };
    Ok(rows)
}

pub(super) fn run(cli: &Cli, paths: &AppPaths, command: &Commands) -> Result<ExitCode> {
    let (kind, command) = match command {
        Commands::Fabric { command } => (LoaderKind::Fabric, command),
        Commands::Quilt { command } => (LoaderKind::Quilt, command),
        Commands::Forge { command } => (LoaderKind::Forge, command),
        Commands::NeoForge { command } => (LoaderKind::NeoForge, command),
    };
    match command {
        LoaderCommand::Versions {
            minecraft,
            offline,
            limit,
        } => {
            let rows = progress_operation(cli, paths, |dm, cancel| async move {
                let mc = VersionService::new(dm.clone())
                    .resolve(minecraft, *offline, &cancel)
                    .await?
                    .id;
                let rows = loader_versions(dm, kind, &mc, *offline, &cancel).await?;
                Ok(rows)
            })?;
            let list: Vec<_> = rows.into_iter().take(usize::from(*limit)).collect();
            output(cli, &list, || {
                if list.is_empty() {
                    return format!("No {kind} versions are listed for this Minecraft version.");
                }
                list.iter()
                    .map(|v| {
                        format!(
                            "{}\t{}{}",
                            v.version,
                            v.channel,
                            if v.recommended { "\trecommended" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })?;
        }
        LoaderCommand::Inspect {
            minecraft,
            loader_version,
            offline,
        } => {
            if !kind.uses_installer() {
                return Err(Error::Invalid(format!(
                    "{kind} has no installer to inspect; use `tui-mc {} versions`",
                    kind.id()
                )));
            }
            let plan = progress_operation(cli, paths, |dm, cancel| async move {
                let mc = VersionService::new(dm.clone())
                    .resolve(minecraft, *offline, &cancel)
                    .await?
                    .id;
                installer_plan::inspect(
                    &dm,
                    kind,
                    loader_version.as_deref(),
                    &mc,
                    *offline,
                    &cancel,
                )
                .await
            })?;
            output(cli, &plan, || {
                format!(
                    "{kind} {} for Minecraft {} ({})\nInstaller: {} ({} bytes, SHA-1 {})\nMain class: {}\nClient processors: {}; runtime libraries: {}; installer libraries: {}\nSandbox available: {}\nNothing was executed.",
                    plan.version,
                    plan.minecraft,
                    plan.channel.label(),
                    plan.installer.url,
                    plan.installer.size,
                    plan.installer.sha1,
                    plan.main_class.as_deref().unwrap_or("unavailable"),
                    plan.client_processors,
                    plan.runtime_libraries,
                    plan.install_libraries,
                    plan.sandbox_available
                )
            })?;
        }
        LoaderCommand::Install {
            id,
            loader_version,
            offline,
            java,
        } => {
            let i = install_loader(
                cli,
                paths,
                id,
                kind,
                loader_version.as_deref(),
                java.as_deref(),
                *offline,
            )?;
            output(cli, &installed_json(id, &i), || {
                installed_summary(id, kind, &i)
            })?;
        }
        LoaderCommand::Remove { id, yes, offline } => {
            if !yes {
                return Err(Error::Invalid("loader removal requires --yes".into()));
            }
            let i = progress_operation(cli, paths, |downloads, cancel| async move {
                installation::remove_loader(
                    &VanillaInstaller {
                        downloads,
                        shared: paths.data_dir.join("minecraft"),
                    },
                    &store(paths)?,
                    id,
                    kind,
                    *offline,
                    &cancel,
                )
                .await
            })?;
            output(
                cli,
                &serde_json::json!({"instance":id,"loader":i.loader,"removed":kind,"prepared":true}),
                || {
                    format!(
                        "{kind} removed; Vanilla prepared. User mods/saves were preserved and may be incompatible with Vanilla."
                    )
                },
            )?;
        }
        LoaderCommand::Rollback { id, yes } => {
            if !yes {
                return Err(Error::Invalid("rollback requires --yes".into()));
            }
            let i = async_operation(|cancel| async move {
                installation::rollback(&store(paths)?, id, &cancel).await
            })?;
            output(
                cli,
                &serde_json::json!({"instance":id,"loader":i.loader.as_ref().map(|l|(l.kind,&l.version)),"rolled_back":true}),
                || {
                    format!(
                        "Previous verified installation restored ({}).",
                        i.loader.as_ref().map_or_else(
                            || "Vanilla".into(),
                            |l| format!("{} {}", l.kind, l.version)
                        )
                    )
                },
            )?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
