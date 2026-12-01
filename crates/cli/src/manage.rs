//! dev.8 commands: worlds, multiplayer servers and crash analysis.
use super::{Cli, output};
use clap::Subcommand;
use std::{path::PathBuf, process::ExitCode, time::Duration};
use tui_mc_core::{
    Error, Result, crash, downloads::Cancellation, instances::InstanceStore, paths::AppPaths,
    process, servers, worlds,
};

#[derive(Debug, Subcommand)]
pub(super) enum Commands {
    /// Worlds of an instance: list, back up, restore, copy, import, export.
    /// Refused while the instance's game is running; nothing is overwritten.
    World {
        #[command(subcommand)]
        command: WorldCommand,
    },
    /// The multiplayer server list (servers.dat; unknown fields preserved).
    Server {
        #[command(subcommand)]
        command: ServerCommand,
    },
    /// Analyse a crash report or log (read-only; causes are marked
    /// confirmed, probable or hypothesis, with the lines they are based on).
    Crash {
        #[command(subcommand)]
        command: CrashCommand,
    },
    /// Datapacks of a world: list, import, install from Modrinth, remove,
    /// enable/disable (level.dat). Never while the world is open.
    Datapack {
        #[command(subcommand)]
        command: DatapackCommand,
    },
    /// Export an instance for another launcher (read-only on the source).
    Export {
        #[command(subcommand)]
        command: ExportCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum DatapackCommand {
    List {
        instance: String,
        world: String,
    },
    /// Import a local datapack (.zip or folder with pack.mcmeta and data/).
    Import {
        instance: String,
        world: String,
        source: PathBuf,
    },
    /// Download from Modrinth (verified) and install.
    Install {
        instance: String,
        world: String,
        project: String,
        /// Exact Modrinth version id.
        #[arg(long)]
        version: Option<String>,
    },
    /// Move a datapack out of the world (kept in world-backups/datapacks-removed).
    Remove {
        instance: String,
        world: String,
        name: String,
    },
    /// Mark enabled in level.dat (backed up first; applied when the world loads).
    Enable {
        instance: String,
        world: String,
        name: String,
    },
    Disable {
        instance: String,
        world: String,
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum ExportCommand {
    /// Prism Launcher layout (instance.cfg, mmc-pack.json, minecraft/) as a
    /// new directory, or a ZIP when OUTPUT ends in .zip. No credentials,
    /// launcher records, logs or machine-specific paths are exported.
    Prism {
        instance: String,
        output: PathBuf,
        /// Include worlds (saves/).
        #[arg(long)]
        include_saves: bool,
        /// Show what would be exported without writing anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum WorldCommand {
    /// List worlds with level.dat metadata (name, mode, version, last played, size).
    List { instance: String },
    /// Show one world.
    Info { instance: String, world: String },
    /// ZIP backup into <instance>/world-backups/.
    Backup { instance: String, world: String },
    /// List backups (optionally of one world).
    Backups {
        instance: String,
        world: Option<String>,
    },
    /// Restore a backup as a NEW world folder (the original is never replaced).
    Restore {
        instance: String,
        backup: PathBuf,
        #[arg(long = "as")]
        folder: String,
    },
    /// Copy a world to a new folder.
    Duplicate {
        instance: String,
        world: String,
        new_folder: String,
    },
    /// Rename the folder and/or the in-game name (level.dat; previous kept).
    Rename {
        instance: String,
        world: String,
        #[arg(long)]
        folder: Option<String>,
        #[arg(long)]
        name: Option<String>,
    },
    /// Copy (default) or move a world to another instance, with a preview of
    /// version, loader, mod and datapack warnings. Nothing is overwritten.
    Transfer {
        instance: String,
        world: String,
        destination: String,
        /// Destination folder name (default: the same name).
        #[arg(long = "as")]
        folder: Option<String>,
        /// Move instead of copy: the source is deleted after the copy is
        /// verified and backed up. Requires --yes.
        #[arg(long = "move")]
        move_world: bool,
        #[arg(long)]
        yes: bool,
        /// Show the preview and warnings only.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show or change the automatic backup policy (backup-policy.toml).
    BackupPolicy {
        instance: String,
        #[arg(long)]
        before_launch: Option<bool>,
        #[arg(long)]
        after_session: Option<bool>,
        #[arg(long)]
        before_risky: Option<bool>,
        /// Minutes between scheduled backups while the TUI runs (0 = off, min 5).
        #[arg(long)]
        interval_minutes: Option<u32>,
        #[arg(long)]
        max_count: Option<u32>,
        #[arg(long)]
        max_total_mib: Option<u64>,
        #[arg(long)]
        max_age_days: Option<u32>,
        /// Allow retention to delete MANUAL backups too (off by default).
        #[arg(long)]
        prune_manual: Option<bool>,
    },
    /// Make automatic backups now (worlds open in Minecraft are skipped).
    AutoBackup {
        instance: String,
        world: Option<String>,
    },
    /// Apply the retention policy to one world's backups.
    Prune {
        instance: String,
        world: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Launch Minecraft straight into a world (Quick Play, 1.20+). Uses the
    /// world's folder name; authentication is still required.
    Join {
        instance: String,
        world: String,
        /// Validate and print the plan without launching.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        detach: bool,
    },
    /// Delete a world after an automatic backup. Requires --yes.
    Delete {
        instance: String,
        world: String,
        #[arg(long)]
        yes: bool,
    },
    /// Export as a ZIP archive (never overwrites).
    Export {
        instance: String,
        world: String,
        output: PathBuf,
    },
    /// Import a world folder or ZIP archive (untrusted: validated, no links).
    Import {
        instance: String,
        source: PathBuf,
        #[arg(long = "as")]
        folder: String,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum ServerCommand {
    List {
        instance: String,
    },
    /// Add a server (`host`, `host:port` or `[v6]:port`).
    Add {
        instance: String,
        name: String,
        address: String,
    },
    /// Change a server's name or address (by list number or name).
    Edit {
        instance: String,
        server: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        address: Option<String>,
    },
    Remove {
        instance: String,
        server: String,
    },
    /// Launch Minecraft straight into a server from the list (by number or
    /// name): Quick Play where supported, else --server/--port.
    Join {
        instance: String,
        server: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        detach: bool,
    },
    /// Move a server to a 1-based position.
    Move {
        instance: String,
        server: String,
        position: usize,
    },
    /// Print the list as JSON (names and addresses only).
    Export {
        instance: String,
    },
    /// Add servers from a JSON export or another servers.dat (duplicates skipped).
    Import {
        instance: String,
        source: PathBuf,
    },
    /// Query one server's status (version, players, MOTD, latency).
    /// Contacts only that server; it does not test that you can join.
    Ping {
        /// Instance + list number/name, or a literal address with --address.
        instance: Option<String>,
        server: Option<String>,
        #[arg(long)]
        address: Option<String>,
        #[arg(long, default_value_t = 5)]
        timeout: u64,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum CrashCommand {
    /// Analyse a file, or an instance's newest crash report and latest launch log.
    Analyze {
        instance: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

fn store(paths: &AppPaths) -> Result<InstanceStore> {
    Ok(InstanceStore::new(
        tui_mc_core::config::Config::load(&paths.config_file())?.instances_path(paths),
    ))
}
pub(super) fn size(b: u64) -> String {
    match b {
        0..1_048_576 => format!("{:.0} KiB", b as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MiB", b as f64 / 1_048_576.0),
        _ => format!("{:.2} GiB", b as f64 / 1_073_741_824.0),
    }
}
fn when(ms: Option<i64>) -> String {
    ms.map_or("never".into(), tui_mc_core::console::format_utc)
}
fn world_line(w: &worlds::WorldInfo) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}{}",
        w.folder,
        w.name.as_deref().unwrap_or("?"),
        w.game_mode.as_deref().unwrap_or("?").to_owned()
            + if w.hardcore == Some(true) {
                " (hardcore)"
            } else {
                ""
            },
        w.version.as_deref().unwrap_or("?"),
        when(w.last_played_unix_ms),
        size(w.size_bytes),
        w.metadata_error
            .as_ref()
            .map(|e| format!("\tmetadata unavailable: {e}"))
            .unwrap_or_default()
    )
}

pub(super) fn run(cli: &Cli, paths: &AppPaths, command: &Commands) -> Result<ExitCode> {
    let store = store(paths)?;
    let c = Cancellation::default();
    match command {
        Commands::World { command } => match command {
            WorldCommand::List { instance } => {
                let l = worlds::list(&store, instance, &c)?;
                output(cli, &l, || {
                    if l.is_empty() {
                        format!("No worlds in {instance}.")
                    } else {
                        l.iter().map(world_line).collect::<Vec<_>>().join("\n")
                    }
                })?;
            }
            WorldCommand::Info { instance, world } => {
                let w = worlds::get(&store, instance, world, &c)?;
                output(cli, &w, || world_line(&w))?;
            }
            WorldCommand::Backup { instance, world } => {
                let b = worlds::backup(&store, instance, world, &c)?;
                output(cli, &b, || {
                    format!(
                        "Backed up {world} to {} ({})",
                        b.path.display(),
                        size(b.size_bytes)
                    )
                })?;
            }
            WorldCommand::Backups { instance, world } => {
                let l = worlds::backups(&store, instance, world.as_deref())?;
                output(cli, &l, || {
                    if l.is_empty() {
                        "No backups.".into()
                    } else {
                        l.iter()
                            .map(|b| {
                                format!("{}\t{}\t{}", b.world, b.path.display(), size(b.size_bytes))
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                })?;
            }
            WorldCommand::Restore {
                instance,
                backup,
                folder,
            } => {
                let w = worlds::restore(&store, instance, backup, folder, &c)?;
                output(cli, &w, || {
                    format!("Restored as a new world {}: {}", w.folder, world_line(&w))
                })?;
            }
            WorldCommand::Duplicate {
                instance,
                world,
                new_folder,
            } => {
                let w = worlds::duplicate(&store, instance, world, new_folder, &c)?;
                output(cli, &w, || format!("Copied {world} to {}", w.folder))?;
            }
            WorldCommand::Rename {
                instance,
                world,
                folder,
                name,
            } => {
                if folder.is_none() && name.is_none() {
                    return Err(Error::Invalid("give --folder and/or --name".into()));
                }
                let w =
                    worlds::rename(&store, instance, world, folder.as_deref(), name.as_deref())?;
                output(cli, &w, || format!("Renamed: {}", world_line(&w)))?;
            }
            WorldCommand::BackupPolicy {
                instance,
                before_launch,
                after_session,
                before_risky,
                interval_minutes,
                max_count,
                max_total_mib,
                max_age_days,
                prune_manual,
            } => {
                use worlds::policy;
                let mut p = policy::load(&store, instance)?;
                let before = p.clone();
                if let Some(v) = before_launch {
                    p.before_launch = *v;
                }
                if let Some(v) = after_session {
                    p.after_session = *v;
                }
                // Backups before deletions, moves and level.dat edits are
                // always made (they cannot be turned off).
                if *before_risky == Some(false) {
                    return Err(Error::Invalid(
                        "backups before deletions, moves and level.dat edits are always made and cannot be turned off".into(),
                    ));
                }
                p.before_risky = true;
                if let Some(v) = interval_minutes {
                    p.interval_minutes = *v;
                }
                if let Some(v) = max_count {
                    p.max_count = *v;
                }
                if let Some(v) = max_total_mib {
                    p.max_total_mib = *v;
                }
                if let Some(v) = max_age_days {
                    p.max_age_days = *v;
                }
                if let Some(v) = prune_manual {
                    p.prune_manual = *v;
                }
                if p != before {
                    policy::save(&store, instance, &p)?;
                }
                output(cli, &p, || {
                    format!(
                        "Backup policy for {instance}{}:\n  before launch: {}\n  after session: {}\n  before risky operations: {}\n  scheduled: {}\n  retention (automatic backups): {} per world{}{}\n  prune manual backups: {}\nScheduled backups run only while the TUI is open.",
                        if p != before { " (saved)" } else { "" },
                        p.before_launch,
                        p.after_session,
                        p.before_risky,
                        if p.interval_minutes == 0 {
                            "off".into()
                        } else {
                            format!("every {} min", p.interval_minutes)
                        },
                        if p.max_count == 0 {
                            "unlimited".into()
                        } else {
                            p.max_count.to_string()
                        },
                        if p.max_total_mib > 0 {
                            format!(", ≤ {} MiB", p.max_total_mib)
                        } else {
                            String::new()
                        },
                        if p.max_age_days > 0 {
                            format!(", ≤ {} days", p.max_age_days)
                        } else {
                            String::new()
                        },
                        p.prune_manual
                    )
                })?;
            }
            WorldCommand::Transfer {
                instance,
                world,
                destination,
                folder,
                move_world,
                yes,
                dry_run,
            } => {
                use worlds::transfer;
                let world = resolve_world(&store, instance, world, &c)?;
                let folder = folder.clone().unwrap_or_else(|| world.clone());
                let mode = if *move_world {
                    transfer::Mode::Move
                } else {
                    transfer::Mode::Copy
                };
                let p =
                    transfer::preview(&store, instance, &world, destination, &folder, mode, &c)?;
                let describe = |p: &transfer::Preview| {
                    let mut out = vec![format!(
                        "{} {world} ({}) from {instance} to {destination} as {folder}{}",
                        if p.mode == transfer::Mode::Move {
                            "Move"
                        } else {
                            "Copy"
                        },
                        size(p.size_bytes),
                        if p.name_conflict {
                            " — a world with that folder name already exists (refused)"
                        } else {
                            ""
                        }
                    )];
                    out.extend(p.warnings.iter().map(|w| format!("warning: {w}")));
                    out.push("A successful copy does not mean the world works in the destination; open it in a copy first if unsure.".into());
                    out.join("\n")
                };
                if *dry_run {
                    output(cli, &p, || describe(&p))?;
                } else {
                    let o = transfer::transfer(
                        &store,
                        transfer::Request {
                            source: instance,
                            world: &world,
                            destination,
                            folder: &folder,
                            mode,
                        },
                        *yes,
                        &c,
                    )?;
                    output(cli, &o, || {
                        format!(
                            "{}\nDone: {} in {destination}{}",
                            describe(&p),
                            o.destination.folder,
                            o.source_backup
                                .as_ref()
                                .map(|b| format!("; source backup kept at {}", b.path.display()))
                                .unwrap_or_default()
                        )
                    })?;
                }
            }
            WorldCommand::AutoBackup { instance, world } => {
                let r = worlds::policy::run(&store, instance, world.as_deref(), &c)?;
                output(cli, &r, || {
                    r.iter()
                        .map(|x| match (&x.backup, &x.skipped) {
                            (Some(b), _) => format!(
                                "{}: {} ({}; {} old automatic backup(s) pruned)",
                                x.world,
                                b.path.display(),
                                size(b.size_bytes),
                                x.pruned.len()
                            ),
                            (None, Some(why)) => format!("{}: skipped — {why}", x.world),
                            _ => format!("{}: nothing done", x.world),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })?;
            }
            WorldCommand::Prune {
                instance,
                world,
                dry_run,
            } => {
                let p = worlds::policy::load(&store, instance)?;
                let gone = worlds::policy::prune(&store, instance, world, &p, *dry_run)?;
                output(cli, &gone, || {
                    if gone.is_empty() {
                        "Nothing to prune.".into()
                    } else {
                        format!(
                            "{} {}:\n{}",
                            if *dry_run { "Would delete" } else { "Deleted" },
                            gone.len(),
                            gone.iter()
                                .map(|g| format!("  {}", g.display()))
                                .collect::<Vec<_>>()
                                .join("\n")
                        )
                    }
                })?;
            }
            WorldCommand::Join {
                instance,
                world,
                dry_run,
                detach,
            } => {
                // The world must be identified by its folder; a display name
                // that matches exactly one world is accepted and mapped.
                let folder = resolve_world(&store, instance, world, &c)?;
                let args = super::phase1::LaunchArgs::join(
                    instance,
                    Some(folder),
                    None,
                    *dry_run,
                    *detach,
                );
                return super::phase1::launch_command(cli, paths, &args);
            }
            WorldCommand::Delete {
                instance,
                world,
                yes,
            } => {
                if !yes {
                    return Err(Error::Invalid(format!(
                        "deleting {world} requires --yes (a backup is made first)"
                    )));
                }
                let b = worlds::delete(&store, instance, world, true, &c)?;
                output(cli, &b, || {
                    format!("Deleted {world}; backup kept at {}", b.path.display())
                })?;
            }
            WorldCommand::Export {
                instance,
                world,
                output: dest,
            } => {
                let n = worlds::export(&store, instance, world, dest, &c)?;
                output(cli, &serde_json::json!({"path": dest, "bytes": n}), || {
                    format!("Exported {world} to {} ({})", dest.display(), size(n))
                })?;
            }
            WorldCommand::Import {
                instance,
                source,
                folder,
            } => {
                let w = worlds::import(&store, instance, source, folder, &c)?;
                output(cli, &w, || format!("Imported: {}", world_line(&w)))?;
            }
        },
        Commands::Server { command } => {
            let show = |cli: &Cli, l: &Vec<servers::Server>| {
                output(cli, l, || {
                    if l.is_empty() {
                        "No servers.".into()
                    } else {
                        l.iter()
                            .enumerate()
                            .map(|(i, s)| format!("{}\t{}\t{}", i + 1, s.name, s.address))
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                })
            };
            match command {
                ServerCommand::List { instance } => show(cli, &servers::list(&store, instance)?)?,
                ServerCommand::Add {
                    instance,
                    name,
                    address,
                } => show(cli, &servers::add(&store, instance, name, address)?)?,
                ServerCommand::Edit {
                    instance,
                    server,
                    name,
                    address,
                } => show(
                    cli,
                    &servers::update(
                        &store,
                        instance,
                        server,
                        name.as_deref(),
                        address.as_deref(),
                    )?,
                )?,
                ServerCommand::Remove { instance, server } => {
                    show(cli, &servers::remove(&store, instance, server)?)?
                }
                ServerCommand::Join {
                    instance,
                    server,
                    dry_run,
                    detach,
                } => {
                    let address = servers::find(&store, instance, server)?.address;
                    let args = super::phase1::LaunchArgs::join(
                        instance,
                        None,
                        Some(address),
                        *dry_run,
                        *detach,
                    );
                    return super::phase1::launch_command(cli, paths, &args);
                }
                ServerCommand::Move {
                    instance,
                    server,
                    position,
                } => show(cli, &servers::move_to(&store, instance, server, *position)?)?,
                ServerCommand::Export { instance } => {
                    let json = servers::export(&store, instance)?;
                    println!("{json}");
                }
                ServerCommand::Import { instance, source } => {
                    let n = servers::import(&store, instance, source)?;
                    output(cli, &serde_json::json!({"added": n}), || {
                        format!("{n} server(s) added; existing addresses skipped")
                    })?;
                }
                ServerCommand::Ping {
                    instance,
                    server,
                    address,
                    timeout,
                } => {
                    let target = match (address, instance, server) {
                        (Some(a), _, _) => a.clone(),
                        (None, Some(i), Some(s)) => {
                            let l = servers::list(&store, i)?;
                            let idx = s
                                .parse::<usize>()
                                .ok()
                                .filter(|n| (1..=l.len()).contains(n))
                                .map(|n| n - 1);
                            let found = idx
                                .or_else(|| l.iter().position(|x| x.name == *s || x.address == *s));
                            l.get(
                                found.ok_or_else(|| {
                                    Error::Invalid(format!("no server {s:?} in {i}"))
                                })?,
                            )
                            .map(|x| x.address.clone())
                            .ok_or_else(|| Error::Invalid("no such server".into()))?
                        }
                        _ => {
                            return Err(Error::Invalid(
                                "give an instance and server, or --address".into(),
                            ));
                        }
                    };
                    let t = Duration::from_secs((*timeout).clamp(1, 30));
                    let st = super::async_operation(|cancel| async move {
                        servers::status(&target, t, &cancel).await
                    })?;
                    output(cli, &st, || {
                        format!(
                            "{}: {} · {}/{} players · {} · {}\n(status only: this does not test that your account can join)",
                            st.address,
                            st.version.as_deref().unwrap_or("version unavailable"),
                            st.players_online.map_or("?".into(), |n| n.to_string()),
                            st.players_max.map_or("?".into(), |n| n.to_string()),
                            st.latency_ms
                                .map_or("latency unavailable".into(), |l| format!("{l} ms")),
                            st.motd.as_deref().unwrap_or("")
                        )
                    })?;
                }
            }
        }
        Commands::Export {
            command:
                ExportCommand::Prism {
                    instance,
                    output: dest,
                    include_saves,
                    dry_run,
                },
        } => {
            let r = tui_mc_core::prism_export::export(
                &store,
                instance,
                dest,
                *include_saves,
                *dry_run,
                &c,
            )?;
            output(cli, &r, || {
                let mut out = vec![format!(
                    "{} {instance} as a Prism instance {} {}: {} files, {} (Minecraft {}{})",
                    if r.dry_run {
                        "Would export"
                    } else {
                        "Exported"
                    },
                    if r.archive { "archive" } else { "directory" },
                    r.destination.display(),
                    r.files,
                    size(r.bytes),
                    r.minecraft,
                    r.loader
                        .as_ref()
                        .map(|(c, v)| format!(", {c} {v}"))
                        .unwrap_or_default()
                )];
                out.extend(r.notes.iter().map(|n| format!("note: {n}")));
                out.push(format!(
                    "excluded: {}",
                    if r.excluded.is_empty() {
                        "nothing".into()
                    } else {
                        r.excluded.join(", ")
                    }
                ));
                out.push("Verified by round trip with TUI MC Launcher's importer; not yet tested in Prism Launcher itself.".into());
                out.join("\n")
            })?;
        }
        Commands::Datapack { command } => {
            let show = |cli: &Cli, l: &Vec<tui_mc_core::datapacks::DatapackInfo>| {
                output(cli, l, || {
                    if l.is_empty() {
                        "No datapacks in this world.".into()
                    } else {
                        l.iter()
                            .map(|d| {
                                format!(
                                    "{}\t{:?}\t{:?}\t{}{}",
                                    d.name,
                                    d.state,
                                    d.compatibility,
                                    d.description,
                                    d.problem
                                        .as_ref()
                                        .map(|p| format!("\tproblem: {p}"))
                                        .unwrap_or_default()
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                })
            };
            use tui_mc_core::datapacks as dp;
            match command {
                DatapackCommand::List { instance, world } => {
                    let w = resolve_world(&store, instance, world, &c)?;
                    show(cli, &dp::list(&store, instance, &w, &c)?)?;
                }
                DatapackCommand::Import {
                    instance,
                    world,
                    source,
                } => {
                    let w = resolve_world(&store, instance, world, &c)?;
                    let d = dp::import(&store, instance, &w, source, &c)?;
                    output(cli, &d, || {
                        format!(
                            "Installed {} into {w} ({:?}, {:?}); files only — behaviour is not validated in-game",
                            d.name, d.state, d.compatibility
                        )
                    })?;
                }
                DatapackCommand::Install {
                    instance,
                    world,
                    project,
                    version,
                } => {
                    let w = resolve_world(&store, instance, world, &c)?;
                    let downloads =
                        tui_mc_core::downloads::DownloadManager::new(paths.cache_dir.clone(), 4)?;
                    let provider = tui_mc_core::modrinth::Modrinth {
                        downloads: downloads.clone(),
                    };
                    let d = super::async_operation(|cancel| async move {
                        dp::install_from_modrinth(
                            &store,
                            dp::Source {
                                provider: &provider,
                                downloads: &downloads,
                            },
                            (instance, &w),
                            project,
                            version.as_deref(),
                            &cancel,
                        )
                        .await
                    })?;
                    output(cli, &d, || {
                        format!(
                            "Installed {} (verified: size, SHA-1, SHA-512); nothing was executed",
                            d.name
                        )
                    })?;
                }
                DatapackCommand::Remove {
                    instance,
                    world,
                    name,
                } => {
                    let w = resolve_world(&store, instance, world, &c)?;
                    let kept = dp::remove(&store, instance, &w, name)?;
                    output(cli, &serde_json::json!({"kept": kept}), || {
                        format!("Removed {name} from {w}; kept at {}", kept.display())
                    })?;
                }
                DatapackCommand::Enable {
                    instance,
                    world,
                    name,
                }
                | DatapackCommand::Disable {
                    instance,
                    world,
                    name,
                } => {
                    let on = matches!(command, DatapackCommand::Enable { .. });
                    let w = resolve_world(&store, instance, world, &c)?;
                    let st = dp::set_enabled(&store, instance, &w, name, on)?;
                    output(cli, &st, || {
                        format!(
                            "{name}: {st:?} in level.dat (previous level.dat backed up); applied when the world loads"
                        )
                    })?;
                }
            }
        }
        Commands::Crash { command } => match command {
            CrashCommand::Analyze { instance, file } => {
                let mut files = Vec::new();
                match (file, instance) {
                    (Some(f), _) => files.push(f.clone()),
                    (None, Some(i)) => {
                        store.get(i)?;
                        let root = store.root().join(i);
                        let mut reports =
                            tui_mc_core::console::crash_reports(&root.join("minecraft"))?;
                        reports.sort();
                        if let Some(r) = reports.pop() {
                            files.push(r);
                        }
                        if let Ok(rec) = process::state(&root) {
                            files.push(rec.log_path);
                        } else if root.join("minecraft/logs/latest.log").is_file() {
                            files.push(root.join("minecraft/logs/latest.log"));
                        }
                        if files.is_empty() {
                            return Err(Error::Invalid(format!(
                                "{i} has no crash report or launch log to analyse"
                            )));
                        }
                    }
                    (None, None) => {
                        return Err(Error::Invalid("give an instance or --file".into()));
                    }
                }
                let analyses: Vec<crash::Analysis> = files
                    .iter()
                    .map(|f| crash::analyze_file(f))
                    .collect::<Result<_>>()?;
                output(cli, &analyses, || {
                    analyses
                        .iter()
                        .map(crash_text)
                        .collect::<Vec<_>>()
                        .join("\n\n")
                })?;
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}

/// A world by folder name, or by a display name matching exactly one world.
fn resolve_world(
    store: &InstanceStore,
    instance: &str,
    key: &str,
    c: &Cancellation,
) -> Result<String> {
    let all = worlds::list(store, instance, c)?;
    if all.iter().any(|w| w.folder == key) {
        return Ok(key.to_owned());
    }
    let named: Vec<&worlds::WorldInfo> = all
        .iter()
        .filter(|w| w.name.as_deref() == Some(key))
        .collect();
    match named.as_slice() {
        [one] => Ok(one.folder.clone()),
        [] => Err(Error::Invalid(format!(
            "no world {key:?} in {instance} (use the folder name from `tui-mc world list`)"
        ))),
        _ => Err(Error::Invalid(format!(
            "several worlds are named {key:?}; use the folder name from `tui-mc world list`"
        ))),
    }
}

pub(super) fn crash_text(a: &crash::Analysis) -> String {
    let mut out = vec![format!(
        "{} ({} lines{})",
        a.source,
        a.lines,
        if a.truncated { ", last 16 MiB" } else { "" }
    )];
    if let Some(d) = &a.description {
        out.push(format!("Crash report: {d}"));
    }
    out.push(format!("Summary: {}", a.summary));
    for f in &a.findings {
        out.push(format!("[{:?}] {}", f.certainty, f.title));
        for e in &f.evidence {
            out.push(format!("    line {}: {}", e.line, e.text));
        }
        for s in &f.suggestions {
            out.push(format!("    → {s}"));
        }
    }
    out.push("Nothing was changed. Confirmed = stated by the log; probable/hypothesis = leads to verify.".into());
    out.join("\n")
}
