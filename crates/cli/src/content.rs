//! `tui-mc mod|shader|resourcepack|modpack ...`: Modrinth content through the
//! shared core engine. Content is untrusted: verified and copied, never
//! executed by the launcher.
use super::{Cli, output};
use clap::{Args, Subcommand, ValueEnum};
use std::{io::Write, path::PathBuf, process::ExitCode};
use tui_mc_core::{
    Error, Result,
    config::Config,
    content::{self, ChannelPolicy, ContentKind, ContentManager, Plan, Policy},
    downloads::{Cancellation, DownloadManager},
    instances::InstanceStore,
    modrinth::{ContentProvider, Modrinth, SearchQuery, Sort},
    mrpack,
    paths::AppPaths,
    resourcepacks, shader_settings, shaders,
};

#[derive(Debug, Subcommand)]
pub(super) enum Commands {
    /// Search, install, update and manage Modrinth mods for an instance with a mod loader.
    Mod {
        #[command(subcommand)]
        command: ModCommand,
    },
    /// Manage shader packs, the active pack (Iris) and per-pack settings.
    Shader {
        #[command(subcommand)]
        command: ShaderCommand,
    },
    /// Manage resource packs and their order in options.txt.
    Resourcepack {
        #[command(subcommand)]
        command: PackCommand,
    },
    /// Search, inspect, install, verify and export Modrinth modpacks (.mrpack).
    Modpack {
        #[command(subcommand)]
        command: ModpackCommand,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(super) enum SortArg {
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}
/// Installation policy (`release` = Strict Release, `alpha` = Allow All).
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(super) enum ChannelArg {
    #[value(alias = "strict", alias = "strict-release")]
    Release,
    #[value(name = "prefer-release", alias = "prefer")]
    PreferRelease,
    Beta,
    #[value(alias = "all", alias = "allow-all")]
    Alpha,
}
impl From<ChannelArg> for ChannelPolicy {
    fn from(c: ChannelArg) -> Self {
        match c {
            ChannelArg::Release => Self::Release,
            ChannelArg::PreferRelease => Self::PreferRelease,
            ChannelArg::Beta => Self::Beta,
            ChannelArg::Alpha => Self::Alpha,
        }
    }
}
#[derive(Debug, Args)]
pub(super) struct PolicyArgs {
    /// Installation policy for this command: release (Strict Release),
    /// prefer-release, beta or alpha (Allow All). Default: the instance's,
    /// then the launcher default, then prefer-release.
    #[arg(long, visible_alias = "policy", value_enum)]
    channel: Option<ChannelArg>,
    /// Refuse dependency pins outside the policy and installed-version pin mismatches.
    #[arg(long)]
    strict: bool,
    /// One-time exception: let PROJECT use a pre-release (PROJECT, PROJECT@beta,
    /// PROJECT@alpha or PROJECT@<version>). Repeatable; does not change the policy.
    #[arg(long = "allow-prerelease", value_name = "PROJECT[@CHANNEL|@VERSION]")]
    allow: Vec<String>,
    /// Approve every pre-release exception shown in this plan (one time).
    #[arg(long)]
    approve_prerelease: bool,
    /// Also record each --allow-prerelease exception as a persistent rule for
    /// this instance (explicit; one-time approvals are never remembered).
    #[arg(long, requires = "allow")]
    remember: bool,
}
impl PolicyArgs {
    fn policy(&self, paths: &AppPaths) -> Result<Policy> {
        Ok(Policy {
            channel: self.channel.map(Into::into),
            default: content::policy::load_default(&paths.config_dir)?,
            strict: self.strict,
            allow: self
                .allow
                .iter()
                .map(|a| content::Allowance::parse(a))
                .collect::<Result<_>>()?,
        })
    }
}

/// Exit status when a plan needs pre-release approval (nothing changed).
const EXIT_APPROVAL_REQUIRED: u8 = 3;

/// Apply `--approve-prerelease`, or refuse a plan whose pre-release
/// exceptions nobody approved. Returns false when the caller must stop.
fn approve_or_refuse(cli: &Cli, plan: &mut Plan, args: &PolicyArgs, dry_run: bool) -> Result<bool> {
    if plan.pending_exceptions().is_empty() || dry_run {
        return Ok(true);
    }
    if args.approve_prerelease {
        plan.approve_all();
        return Ok(true);
    }
    let pending: Vec<serde_json::Value> = plan
        .pending_exceptions()
        .iter()
        .map(|i| {
            serde_json::json!({
                "project_id": i.project_id, "title": i.title, "version_id": i.version_id,
                "version": i.version_number, "version_type": i.version_type,
                "required_by": i.required_by, "reason": i.reason,
            })
        })
        .collect();
    if cli.json {
        output(
            cli,
            &serde_json::json!({"applied": false, "approval_required": pending, "plan": plan}),
            String::new,
        )?;
    } else {
        let mut err = std::io::stderr().lock();
        let _ = writeln!(
            err,
            "{}\nNot applied: {} pre-release exception(s) need approval. Rerun with --approve-prerelease to approve them for this plan, or --allow-prerelease PROJECT for individual projects; nothing changed.",
            plan_text(plan, false, "install"),
            pending.len()
        );
    }
    Ok(false)
}
/// After a successful apply with `--remember`: record each allowance that
/// was used as a persistent rule (explicit request only).
fn remember_rules<P: ContentProvider>(
    m: &ContentManager<'_, P>,
    instance: &str,
    plan: &Plan,
    args: &PolicyArgs,
) -> Result<Vec<String>> {
    let mut saved = Vec::new();
    if !args.remember {
        return Ok(saved);
    }
    for a in args.allow.iter().map(|a| content::Allowance::parse(a)) {
        let a = a?;
        if let Some(i) = plan
            .items
            .iter()
            .find(|i| i.project_id == a.project || i.slug.eq_ignore_ascii_case(&a.project))
        {
            m.set_rule(
                instance,
                &i.project_id,
                Some(content::Rule {
                    channel: a.channel,
                    version: a.version.clone(),
                }),
            )?;
            saved.push(format!("{} ({})", i.title, a.channel.label()));
        }
    }
    Ok(saved)
}
#[derive(Debug, Args)]
pub(super) struct SearchArgs {
    query: String,
    #[arg(long)]
    minecraft: Option<String>,
    /// Loader/category facet (fabric, quilt, forge, neoforge, iris, optifine, minecraft).
    #[arg(long)]
    loader: Option<String>,
    #[arg(long)]
    category: Option<String>,
    #[arg(long, value_enum, default_value = "relevance")]
    sort: SortArg,
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u8).range(1..=100))]
    limit: u8,
    #[arg(long, default_value_t = 0)]
    offset: u32,
}

/// Operations shared by mods, shader packs and resource packs.
#[derive(Debug, Subcommand)]
pub(super) enum Common {
    /// Search Modrinth projects of this kind.
    Search(SearchArgs),
    /// Show a project's description, sides, license and supported versions.
    Info { project: String },
    /// List project versions; with --instance, only those compatible with it.
    Versions {
        project: String,
        #[arg(long)]
        instance: Option<String>,
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=500))]
        limit: u16,
    },
    /// Install a compatible version plus required dependencies (verified size, SHA-1, SHA-512).
    /// Several projects are resolved together (shared dependencies, one
    /// preview, one transaction). `project@version` selects an exact version.
    Install {
        #[arg(required = true, num_args = 1..)]
        projects: Vec<String>,
        #[arg(long)]
        instance: String,
        /// Exact version id or number for a single project (pinned).
        #[arg(long)]
        version: Option<String>,
        #[command(flatten)]
        policy: PolicyArgs,
        /// Show the resolved plan, optional dependencies and notes without changes.
        #[arg(long)]
        dry_run: bool,
    },
    /// Install a local file as managed content (provider "local"; not updatable).
    Import {
        file: PathBuf,
        #[arg(long)]
        instance: String,
    },
    /// Check and apply updates (all unpinned entries when no project is named).
    Update {
        projects: Vec<String>,
        #[arg(long)]
        instance: String,
        /// Exact target version (single project only; pins it).
        #[arg(long)]
        version: Option<String>,
        #[command(flatten)]
        policy: PolicyArgs,
        /// Only report available updates.
        #[arg(long, alias = "check")]
        dry_run: bool,
    },
    /// Restore the previously installed version (pinned afterwards).
    Rollback {
        project: String,
        #[arg(long)]
        instance: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Exclude an entry from automatic updates.
    Pin {
        project: String,
        #[arg(long)]
        instance: String,
    },
    Unpin {
        project: String,
        #[arg(long)]
        instance: String,
    },
    /// Show or set the installation policy: for one instance and kind
    /// (`--instance`), or the launcher-wide default (`--launcher`).
    #[command(visible_alias = "policy")]
    Channel {
        #[arg(
            long,
            required_unless_present = "launcher",
            conflicts_with = "launcher"
        )]
        instance: Option<String>,
        /// The launcher-wide default for instances that set none.
        #[arg(long)]
        launcher: bool,
        #[arg(value_enum)]
        channel: Option<ChannelArg>,
        /// Clear back to inheriting (instance) or the built-in default (launcher).
        #[arg(long, conflicts_with = "channel")]
        reset: bool,
    },
    /// Persistent per-project pre-release rules for an instance (explicit).
    /// Without a project, lists them.
    Allow {
        project: Option<String>,
        #[arg(long)]
        instance: String,
        /// Highest channel allowed for this project (default beta).
        #[arg(long, value_enum)]
        channel: Option<ChannelArg>,
        /// Allow exactly this version id or number.
        #[arg(long)]
        version: Option<String>,
        /// Remove the project's rule.
        #[arg(long, conflicts_with_all = ["channel", "version"])]
        remove: bool,
    },
    /// List managed entries.
    List {
        #[arg(long)]
        instance: String,
    },
    /// Remove a managed entry (refused while others require it). Unmanaged files are never touched.
    Remove {
        project: String,
        #[arg(long)]
        instance: String,
        #[arg(long)]
        yes: bool,
        /// Remove even if other managed entries require it.
        #[arg(long)]
        force: bool,
        /// Also remove automatically installed dependencies nothing else needs.
        #[arg(long)]
        prune: bool,
    },
    /// Detect missing/modified managed files, unmanaged files and duplicate mod ids.
    Scan {
        #[arg(long)]
        instance: String,
        /// Also verify SHA-512 of managed files.
        #[arg(long)]
        deep: bool,
        /// Send SHA-1 hashes of unmanaged files to Modrinth to identify them.
        #[arg(long)]
        identify: bool,
        /// With --identify: register identified files (verified SHA-512) as managed.
        #[arg(long, requires = "identify")]
        adopt: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum ModCommand {
    #[command(flatten)]
    Common(Common),
    /// Enable a managed mod (renames *.jar.disabled to *.jar).
    Enable {
        project: String,
        #[arg(long)]
        instance: String,
    },
    /// Disable a managed mod (renames *.jar to *.jar.disabled).
    Disable {
        project: String,
        #[arg(long)]
        instance: String,
    },
}
#[derive(Debug, Subcommand)]
pub(super) enum ShaderCommand {
    #[command(flatten)]
    Common(Common),
    /// Copy a local shader pack directory (no links) into shaderpacks/ (not managed).
    ImportDir {
        directory: PathBuf,
        #[arg(long)]
        instance: String,
    },
    /// List installed packs (ZIP and directory) with the active selection.
    Packs {
        #[arg(long)]
        instance: String,
    },
    /// Report detected shader-loader mods and confirmed problems.
    Check {
        #[arg(long)]
        instance: String,
    },
    /// Make a pack active and enable shaders (Iris config/iris.properties).
    Select {
        pack: String,
        #[arg(long)]
        instance: String,
    },
    /// Turn shaders on with the current selection (Iris).
    Enable {
        #[arg(long)]
        instance: String,
    },
    /// Turn shaders off, keeping the selection (Iris).
    Disable {
        #[arg(long)]
        instance: String,
    },
    /// Inspect and change a pack's settings (discovered from the pack itself).
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
}
#[derive(Debug, Args)]
pub(super) struct PackTarget {
    /// Pack entry name in shaderpacks/ (e.g. ComplementaryReimagined_r5.10.zip).
    pack: String,
    #[arg(long)]
    instance: String,
    /// Language for display names (falls back to en_us).
    #[arg(long, default_value = "en_us")]
    locale: String,
}
#[derive(Debug, Subcommand)]
pub(super) enum SettingsCommand {
    /// Show settings, screens and profiles (use --json for the full model).
    Show {
        #[command(flatten)]
        target: PackTarget,
        /// Only settings under this screen (menu id).
        #[arg(long)]
        screen: Option<String>,
        /// Only modified settings.
        #[arg(long)]
        modified: bool,
        /// Also list internal macros and informational entries (read-only).
        #[arg(long)]
        all: bool,
    },
    /// Set values: NAME=VALUE ... (validated against the pack's declared values).
    Set {
        #[command(flatten)]
        target: PackTarget,
        #[arg(required = true)]
        assignments: Vec<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Reset named settings, or all with --all.
    Reset {
        #[command(flatten)]
        target: PackTarget,
        names: Vec<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Apply one of the pack's profiles (e.g. LOW, HIGH).
    Profile {
        #[command(flatten)]
        target: PackTarget,
        profile: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Write non-default values as an Iris-compatible options file (stdout without --output).
    Export {
        #[command(flatten)]
        target: PackTarget,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Replace values with those in an options file (unknown keys reported, not applied).
    Import {
        #[command(flatten)]
        target: PackTarget,
        file: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Debug, Subcommand)]
pub(super) enum PackCommand {
    #[command(flatten)]
    Common(Common),
    /// List packs with descriptions, format compatibility and enabled order.
    Packs {
        #[arg(long)]
        instance: String,
    },
    /// Enable (or move) a pack: --top (highest priority, default), --bottom or --position N.
    Enable {
        pack: String,
        #[arg(long)]
        instance: String,
        #[arg(long, conflicts_with_all = ["top", "position"])]
        bottom: bool,
        #[arg(long, conflicts_with = "position")]
        top: bool,
        #[arg(long)]
        position: Option<usize>,
        /// Enable a pack whose declared format does not match the game.
        #[arg(long)]
        force: bool,
    },
    /// Disable a pack (other options.txt lines are preserved).
    Disable {
        pack: String,
        #[arg(long)]
        instance: String,
    },
}
#[derive(Debug, Subcommand)]
pub(super) enum ModpackCommand {
    /// Search Modrinth modpacks.
    Search(SearchArgs),
    Info {
        project: String,
    },
    Versions {
        project: String,
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=500))]
        limit: u16,
    },
    /// Validate a local .mrpack and show what it would install (writes nothing).
    Inspect {
        file: PathBuf,
        #[arg(long = "optional")]
        optional: Vec<String>,
    },
    /// Create a new instance from a local .mrpack or a Modrinth modpack project. Packs that need a mod loader are temporarily refused in this pre-alpha (needs Minecraft's game files).
    Install {
        /// Local .mrpack file or Modrinth project (with --version for a specific one).
        source: String,
        /// New instance identifier.
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        version: Option<String>,
        /// Optional client files to include (path from `inspect`, or `all`).
        #[arg(long = "optional")]
        optional: Vec<String>,
        #[command(flatten)]
        policy: PolicyArgs,
        /// Processor Java for Forge/NeoForge packs.
        #[arg(long)]
        java: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Verify pack files; --repair restores downloads (and --overrides restores edited overrides).
    Verify {
        id: String,
        #[arg(long)]
        repair: bool,
        #[arg(long, requires = "repair")]
        overrides: bool,
        #[arg(long)]
        offline: bool,
    },
    /// Export an instance as .mrpack (managed Modrinth content by reference; --include adds overrides).
    Export {
        id: String,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "1.0.0")]
        version_id: String,
        /// Game-directory paths to embed as overrides (e.g. config, options.txt).
        #[arg(long = "include")]
        include: Vec<String>,
    },
    /// Update an installed modpack to its newest (or a chosen) version: shows added,
    /// removed and changed files first; user changes are kept. Requires --yes to apply.
    Update {
        id: String,
        #[arg(long)]
        version: Option<String>,
        #[arg(long = "optional")]
        optional: Vec<String>,
        #[command(flatten)]
        policy: PolicyArgs,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Return to the previously installed pack version (from the verified cache).
    Rollback {
        id: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        yes: bool,
    },
    /// List incomplete modpack installations; with --yes remove them.
    Recover {
        #[arg(long)]
        yes: bool,
    },
}

fn store(paths: &AppPaths) -> Result<InstanceStore> {
    Ok(InstanceStore::new(
        Config::load(&paths.config_file())?.instances_path(paths),
    ))
}
/// The command's Modrinth provider, with a metadata cache for this process:
/// identical requests repeated while planning (e.g. across exact-pin
/// re-resolutions) reach the network once.
fn provider(paths: &AppPaths) -> Result<Modrinth> {
    Ok(Modrinth {
        downloads: DownloadManager::new(paths.cache_dir.clone(), 4)?.with_metadata_cache(
            std::sync::Arc::new(tui_mc_core::modrinth::cache::MetadataCache::default()),
        ),
    })
}
fn sort(s: SortArg) -> Sort {
    match s {
        SortArg::Relevance => Sort::Relevance,
        SortArg::Downloads => Sort::Downloads,
        SortArg::Follows => Sort::Follows,
        SortArg::Newest => Sort::Newest,
        SortArg::Updated => Sort::Updated,
    }
}
fn lines<T>(items: &[T], empty: &str, f: impl Fn(&T) -> String) -> String {
    if items.is_empty() {
        empty.into()
    } else {
        items.iter().map(f).collect::<Vec<_>>().join("\n")
    }
}

pub(super) fn run(cli: &Cli, paths: &AppPaths, command: &Commands) -> Result<ExitCode> {
    let store = store(paths)?;
    match command {
        Commands::Mod { command } => match command {
            ModCommand::Common(c) => common(cli, paths, &store, ContentKind::Mod, c),
            ModCommand::Enable { project, instance }
            | ModCommand::Disable { project, instance } => {
                let enable = matches!(command, ModCommand::Enable { .. });
                let p = provider(paths)?;
                let m = manager(&p, &store, ContentKind::Mod);
                let e = m.set_enabled(instance, project, enable)?;
                output(cli, &e, || {
                    format!(
                        "{} {}",
                        e.filename,
                        if enable { "enabled" } else { "disabled" }
                    )
                })?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Commands::Shader { command } => shader(cli, paths, &store, command),
        Commands::Resourcepack { command } => match command {
            PackCommand::Common(c) => common(cli, paths, &store, ContentKind::ResourcePack, c),
            PackCommand::Packs { instance } => {
                let listing = super::async_operation(|cancel| async move {
                    resourcepacks::list(&store, instance, &cancel)
                })?;
                output(cli, &listing, || {
                    format!(
                        "Game resource format: {}\nEnabled (lowest → highest): {}\n{}",
                        listing.game_format.map_or(
                            "unknown (prepare the instance)".into(),
                            |f| format!("{}.{}", f.0, f.1)
                        ),
                        if listing.order.is_empty() {
                            "-".into()
                        } else {
                            listing.order.join(", ")
                        },
                        lines(&listing.packs, "No resource packs installed.", |p| format!(
                            "{}\t{}\t{:?}\t{}{}",
                            p.name,
                            p.position.map_or("disabled".into(), |i| format!("#{i}")),
                            p.compatibility,
                            p.description,
                            p.problem
                                .as_deref()
                                .map(|e| format!("\t[{e}]"))
                                .unwrap_or_default()
                        ))
                    )
                })?;
                Ok(ExitCode::SUCCESS)
            }
            PackCommand::Enable {
                pack,
                instance,
                bottom,
                top: _,
                position,
                force,
            } => {
                let placement = match (bottom, position) {
                    (true, _) => resourcepacks::Placement::Bottom,
                    (_, Some(i)) => resourcepacks::Placement::At(*i),
                    _ => resourcepacks::Placement::Top,
                };
                let order = resourcepacks::enable(
                    &store,
                    instance,
                    pack,
                    placement,
                    *force,
                    &Cancellation::default(),
                )?;
                output(cli, &order, || {
                    format!(
                        "Enabled {pack}. Order (lowest → highest): {}\nFormat compatibility is not a visual validation.",
                        order.join(", ")
                    )
                })?;
                Ok(ExitCode::SUCCESS)
            }
            PackCommand::Disable { pack, instance } => {
                let order = resourcepacks::disable(&store, instance, pack)?;
                output(cli, &order, || {
                    format!("Disabled {pack}. Order: {}", order.join(", "))
                })?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Commands::Modpack { command } => modpack(cli, paths, &store, command),
    }
}

fn manager<'a>(
    p: &'a Modrinth,
    store: &'a InstanceStore,
    kind: ContentKind,
) -> ContentManager<'a, Modrinth> {
    ContentManager {
        provider: p,
        downloads: &p.downloads,
        store,
        kind,
    }
}

fn plan_text(plan: &Plan, applied: bool, verb: &str) -> String {
    let mut out = Vec::new();
    if !plan.items.is_empty() {
        out.push(format!(
            "{} file(s), {:.1} MiB to download (cached files are reused)",
            plan.download_files,
            plan.download_bytes as f64 / 1_048_576.0
        ));
    }
    if !plan.already_installed.is_empty() {
        out.push(format!(
            "Already installed (skipped): {}",
            plan.already_installed.join(", ")
        ));
    }
    if plan.items.is_empty() {
        out.push(format!("Nothing to {verb}."));
    } else {
        out.push(format!(
            "{} (policy: {}):",
            if applied {
                "Applied and verified (size, SHA-1, SHA-512)"
            } else {
                "Plan"
            },
            plan.channel.label()
        ));
        for i in &plan.items {
            out.push(format!(
                "  {:?} {} {} ({}){}{}{}\n      reason: {}",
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
                    .map(|p| format!(" replacing {}", p.version_number))
                    .unwrap_or_default(),
                if i.dependency {
                    " [required dependency]"
                } else {
                    ""
                },
                match i.approval {
                    content::Approval::Required
                        if !plan
                            .unapproved()
                            .iter()
                            .any(|u| u.version_id == i.version_id) =>
                    {
                        " [pre-release: approved for this plan]"
                    }
                    content::Approval::Required => " [PRE-RELEASE: needs approval]",
                    content::Approval::UserChosen if i.channel_exception =>
                        " [pre-release: your exact choice]",
                    content::Approval::Allowance => " [pre-release: one-time exception]",
                    content::Approval::Rule => " [pre-release: allowed by a persistent rule]",
                    _ => "",
                },
                i.reason
            ));
        }
    }
    for o in &plan.optional {
        out.push(format!(
            "  optional: {} ({}) wanted by {}{}",
            o.title,
            o.slug,
            o.wanted_by,
            if o.installed {
                " — installed"
            } else {
                " — not installed"
            }
        ));
    }
    for n in &plan.notes {
        out.push(format!("  note: {n}"));
    }
    if !plan.up_to_date.is_empty() {
        out.push(format!("  up to date: {}", plan.up_to_date.join(", ")));
    }
    if !plan.skipped_pinned.is_empty() {
        out.push(format!(
            "  pinned (skipped): {}",
            plan.skipped_pinned.join(", ")
        ));
    }
    let pending = plan.pending_exceptions();
    if !applied && !pending.is_empty() {
        out.push(format!(
            "Pre-release exception(s) needing approval: {} (approve with --approve-prerelease)",
            pending
                .iter()
                .map(|i| format!("{} {} ({})", i.title, i.version_number, i.version_type))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if applied && !plan.items.is_empty() {
        out.push("Content was not executed or inspected for safety.".into());
    }
    out.join("\n")
}

fn common(
    cli: &Cli,
    paths: &AppPaths,
    store: &InstanceStore,
    kind: ContentKind,
    c: &Common,
) -> Result<ExitCode> {
    let p = provider(paths)?;
    let m = manager(&p, store, kind);
    let (p, m) = (&p, &m);
    match c {
        Common::Search(a) => {
            let q = SearchQuery {
                text: a.query.clone(),
                project_type: Some(kind.project_type().into()),
                minecraft: a.minecraft.clone(),
                loader: a.loader.clone(),
                category: a.category.clone(),
                sort: sort(a.sort),
                limit: a.limit,
                offset: a.offset,
            };
            let hits = super::async_operation(|cancel| async move { p.search(&q, &cancel).await })?;
            output(cli, &hits, || {
                lines(&hits, "No Modrinth projects matched.", |h| {
                    format!(
                        "{}\t{}\t{} downloads\tclient:{} server:{}\t{}",
                        h.slug, h.title, h.downloads, h.client_side, h.server_side, h.author
                    )
                })
            })?;
        }
        Common::Info { project } => {
            let info =
                super::async_operation(|cancel| async move { p.project(project, &cancel).await })?;
            output(cli, &info, || {
                format!(
                    "{} ({}, id {})\n{}\nType: {}; client: {}; server: {}\nLicense: {}\nLoaders: {}\nMinecraft versions: {} listed (newest: {})\nDownloads: {}",
                    info.title,
                    info.slug,
                    info.id,
                    info.description,
                    info.project_type,
                    info.client_side,
                    info.server_side,
                    info.license
                        .as_ref()
                        .map_or("unavailable", |l| l.id.as_str()),
                    info.loaders.join(", "),
                    info.game_versions.len(),
                    info.game_versions
                        .iter()
                        .rev()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "),
                    info.downloads
                )
            })?;
        }
        Common::Versions {
            project,
            instance,
            limit,
        } => {
            let target = instance
                .as_deref()
                .map(|id| content::target(store, id, kind))
                .transpose()?;
            let mut versions = super::async_operation(|cancel| async move {
                p.versions(
                    project,
                    target.as_ref().map(|t| t.minecraft.as_str()),
                    target
                        .as_ref()
                        .map(|t| t.loaders.as_slice())
                        .unwrap_or_default(),
                    &cancel,
                )
                .await
            })?;
            content::sort_newest_first(&mut versions);
            versions.truncate(usize::from(*limit));
            output(cli, &versions, || {
                lines(&versions, "No compatible versions are listed.", |v| {
                    format!(
                        "{}\t{}\t{}\t{}\t{}",
                        v.id,
                        v.version_number,
                        v.version_type,
                        v.loaders.join(","),
                        v.game_versions.join(",")
                    )
                })
            })?;
        }
        Common::Install {
            projects,
            instance,
            version,
            policy,
            dry_run,
        } => {
            if version.is_some() && projects.len() != 1 {
                return Err(Error::Invalid(
                    "--version applies to a single project; use project@version for several".into(),
                ));
            }
            let requests: Vec<(String, Option<String>)> = projects
                .iter()
                .map(|p| match p.split_once('@') {
                    Some((name, v)) if !v.is_empty() => (name.to_owned(), Some(v.to_owned())),
                    _ => (p.clone(), version.clone()),
                })
                .collect();
            let single = requests.len() == 1 && !projects[0].contains('@');
            let resolved = policy.policy(paths)?;
            let mut plan = super::async_operation(|cancel| async move {
                if single {
                    m.plan_install(
                        instance,
                        &requests[0].0,
                        requests[0].1.as_deref(),
                        resolved,
                        &cancel,
                    )
                    .await
                } else {
                    m.plan_install_many(instance, &requests, resolved, &cancel)
                        .await
                }
            })?;
            if !approve_or_refuse(cli, &mut plan, policy, *dry_run)? {
                return Ok(ExitCode::from(EXIT_APPROVAL_REQUIRED));
            }
            let applied = !*dry_run && !plan.items.is_empty();
            if applied {
                // One transaction for the whole selection, with unified progress.
                let plan = &plan;
                super::milestone4::progress_operation(
                    cli,
                    paths,
                    |downloads, cancel| async move {
                        let p = Modrinth {
                            downloads: downloads.clone(),
                        };
                        ContentManager {
                            provider: &p,
                            downloads: &downloads,
                            store,
                            kind,
                        }
                        .apply(instance, plan, &cancel)
                        .await
                    },
                )?;
            }
            let remembered = if applied {
                remember_rules(m, instance, &plan, policy)?
            } else {
                Vec::new()
            };
            output(
                cli,
                &serde_json::json!({"dry_run": dry_run, "applied": applied, "plan": plan, "rules_saved": remembered}),
                || {
                    let mut t = plan_text(&plan, applied, "install");
                    if !remembered.is_empty() {
                        t.push_str(&format!(
                            "\nPersistent rule(s) saved: {}",
                            remembered.join(", ")
                        ));
                    }
                    t
                },
            )?;
        }
        Common::Import { file, instance } => {
            let entry = super::async_operation(|cancel| async move {
                content::install_local(store, &p.downloads, instance, kind, file, &cancel).await
            })?;
            output(cli, &entry, || {
                format!(
                    "Imported {} as a local {} (verified copy; not updatable from Modrinth).",
                    entry.filename,
                    kind.label()
                )
            })?;
        }
        Common::Update {
            projects,
            instance,
            version,
            policy,
            dry_run,
        } => {
            let resolved = policy.policy(paths)?;
            let mut plan = super::async_operation(|cancel| async move {
                m.plan_update(instance, projects, version.as_deref(), resolved, &cancel)
                    .await
            })?;
            if !approve_or_refuse(cli, &mut plan, policy, *dry_run)? {
                return Ok(ExitCode::from(EXIT_APPROVAL_REQUIRED));
            }
            let applied = !*dry_run;
            if applied && !plan.items.is_empty() {
                let plan = &plan;
                super::async_operation(
                    |cancel| async move { m.apply(instance, plan, &cancel).await },
                )?;
            }
            output(
                cli,
                &serde_json::json!({"dry_run": dry_run, "plan": plan}),
                || plan_text(&plan, applied, "update"),
            )?;
        }
        Common::Rollback {
            project,
            instance,
            dry_run,
        } => {
            let plan = m.plan_rollback(instance, project)?;
            if !*dry_run {
                super::async_operation(
                    |cancel| async move { m.apply(instance, &plan, &cancel).await },
                )?;
            }
            output(
                cli,
                &serde_json::json!({"dry_run": dry_run, "rolled_back": !dry_run, "project": project}),
                || {
                    if *dry_run {
                        format!("Would restore the previous version of {project}.")
                    } else {
                        format!(
                            "Restored the previous version of {project} (now pinned; `unpin` to allow updates)."
                        )
                    }
                },
            )?;
        }
        Common::Pin { project, instance } | Common::Unpin { project, instance } => {
            let pin = matches!(c, Common::Pin { .. });
            let e = m.set_pinned(instance, project, pin)?;
            output(cli, &e, || {
                format!(
                    "{} {}",
                    e.display(),
                    if pin { "pinned" } else { "unpinned" }
                )
            })?;
        }
        Common::Channel {
            instance,
            launcher,
            channel,
            reset,
        } => {
            let default = content::policy::load_default(&paths.config_dir)?;
            if *launcher {
                let set = if *reset || channel.is_some() {
                    let v = channel.map(Into::into);
                    content::policy::save_default(&paths.config_dir, v)?;
                    v
                } else {
                    default
                };
                let eff = ChannelPolicy::effective(None, None, set);
                output(
                    cli,
                    &serde_json::json!({"launcher_policy": set, "effective": eff}),
                    || {
                        format!(
                            "Launcher default policy: {}{}",
                            eff.label(),
                            if set.is_none() {
                                " (built-in default)"
                            } else {
                                ""
                            }
                        )
                    },
                )?;
            } else {
                let instance = instance.as_deref().unwrap_or_default();
                let record = if *reset || channel.is_some() {
                    m.set_channel(instance, channel.map(Into::into))?
                } else {
                    m.list(instance)?
                };
                let eff = ChannelPolicy::effective(None, record.channel, default);
                output(
                    cli,
                    &serde_json::json!({"channel": record.channel, "effective": eff}),
                    || {
                        format!(
                            "{} policy for {instance}: {}{}",
                            kind.label(),
                            eff.label(),
                            if record.channel.is_none() {
                                " (inherited)"
                            } else {
                                ""
                            }
                        )
                    },
                )?;
            }
        }
        Common::Allow {
            project,
            instance,
            channel,
            version,
            remove,
        } => {
            let record = match project {
                None => m.list(instance)?,
                Some(project) => {
                    // Canonical id: installed entry first, else one lookup.
                    let id = match m.list(instance)?.find(project) {
                        Ok(e) => e.project_id.clone(),
                        Err(_) => super::async_operation(|cancel| async move {
                            p.project(project, &cancel).await.map(|x| x.id)
                        })?,
                    };
                    let rule = (!*remove).then(|| content::Rule {
                        channel: channel.map_or(ChannelPolicy::Beta, Into::into),
                        version: version.clone(),
                    });
                    m.set_rule(instance, &id, rule)?
                }
            };
            output(cli, &serde_json::json!({"rules": record.rules}), || {
                lines(
                    &record.rules.iter().collect::<Vec<_>>(),
                    "No persistent pre-release rules.",
                    |(id, r)| {
                        format!(
                            "{id}\tup to {}{}",
                            r.channel.label(),
                            r.version
                                .as_ref()
                                .map(|v| format!("\texactly {v}"))
                                .unwrap_or_default()
                        )
                    },
                )
            })?;
        }
        Common::List { instance } => {
            let record = m.list(instance)?;
            output(cli, &record, || {
                lines(&record.entries, "No managed content.", |e| {
                    format!(
                        "{}\t{}\t{}\t{}{}{}{}",
                        if e.slug.is_empty() {
                            &e.project_id
                        } else {
                            &e.slug
                        },
                        e.version_number,
                        e.filename,
                        if e.enabled { "enabled" } else { "disabled" },
                        if e.dependency { "\tdependency" } else { "" },
                        if e.pinned { "\tpinned" } else { "" },
                        if e.provider != "modrinth" {
                            format!("\t{}", e.provider)
                        } else {
                            String::new()
                        }
                    )
                })
            })?;
        }
        Common::Remove {
            project,
            instance,
            yes,
            force,
            prune,
        } => {
            if !yes {
                return Err(Error::Invalid("removal requires --yes".into()));
            }
            let report = super::async_operation(|cancel| async move {
                m.remove(instance, project, *force, *prune, &cancel).await
            })?;
            output(cli, &report, || {
                let mut s = format!(
                    "Removed {}.",
                    report
                        .removed
                        .iter()
                        .map(|e| e.filename.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                if !report.kept_dependencies.is_empty() {
                    s.push_str(&format!(
                        " Kept dependencies still needed: {}.",
                        report.kept_dependencies.join(", ")
                    ));
                }
                if !report.unknown_dependents.is_empty() {
                    s.push_str(&format!(" Dependency information unknown for {} (installed by dev.5); dependencies were not pruned.", report.unknown_dependents.join(", ")));
                }
                s
            })?;
        }
        Common::Scan {
            instance,
            deep,
            identify,
            adopt,
        } => {
            let result = super::async_operation(|cancel| async move {
                let audit = m.audit(instance, *deep, &cancel)?;
                let mut identified = std::collections::BTreeMap::new();
                let mut adopted = Vec::new();
                if *identify {
                    let hashes: Vec<String> = audit
                        .unmanaged
                        .iter()
                        .filter(|u| !u.directory)
                        .map(|u| u.sha1.clone())
                        .collect();
                    let found = p.identify(&hashes, &cancel).await?;
                    for u in &audit.unmanaged {
                        if let Some(v) = found.get(&u.sha1) {
                            identified.insert(
                                u.filename.clone(),
                                (v.project_id.clone(), v.version_number.clone()),
                            );
                        }
                    }
                    if *adopt {
                        let candidates: Vec<_> = audit
                            .unmanaged
                            .iter()
                            .filter_map(|u| {
                                found.get(&u.sha1).map(|v| (u.filename.clone(), v.clone()))
                            })
                            .collect();
                        adopted = m.adopt(instance, &candidates, &cancel).await?;
                    }
                }
                Ok((audit, identified, adopted))
            })?;
            let (audit, identified, adopted) = &result;
            output(
                cli,
                &serde_json::json!({"audit": audit, "identified": identified, "adopted": adopted}),
                || {
                    let mut s = vec![format!("Managed: {}", audit.managed.len())];
                    for a in audit
                        .managed
                        .iter()
                        .filter(|a| a.state != content::AuditState::Ok)
                    {
                        s.push(format!("  {:?}: {} ({})", a.state, a.key, a.filename));
                    }
                    for u in &audit.unmanaged {
                        s.push(format!(
                            "  unmanaged: {}{}{}",
                            u.filename,
                            u.metadata
                                .as_ref()
                                .map(|m| format!(" [{} {} {}]", m.loader, m.id, m.version))
                                .unwrap_or_default(),
                            identified
                                .get(&u.filename)
                                .map(|(p, v)| format!(" = Modrinth {p} {v}"))
                                .unwrap_or_default()
                        ));
                    }
                    for d in &audit.duplicates {
                        s.push(format!(
                            "  duplicate mod id {}: {}",
                            d.id,
                            d.files.join(", ")
                        ));
                    }
                    for n in &audit.notes {
                        s.push(format!("  note: {n}"));
                    }
                    if !adopted.is_empty() {
                        s.push(format!(
                            "Adopted: {}",
                            adopted
                                .iter()
                                .map(|a| a.filename.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    s.join("\n")
                },
            )?;
            let damaged = audit
                .managed
                .iter()
                .any(|a| a.state != content::AuditState::Ok)
                || !audit.duplicates.is_empty();
            return Ok(if damaged {
                ExitCode::from(3)
            } else {
                ExitCode::SUCCESS
            });
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn shader(
    cli: &Cli,
    paths: &AppPaths,
    store: &InstanceStore,
    command: &ShaderCommand,
) -> Result<ExitCode> {
    match command {
        ShaderCommand::Common(c) => return common(cli, paths, store, ContentKind::Shader, c),
        ShaderCommand::ImportDir {
            directory,
            instance,
        } => {
            let name =
                shaders::install_directory(store, instance, directory, &Cancellation::default())?;
            output(cli, &serde_json::json!({"installed": name}), || {
                format!(
                    "Copied {name} into shaderpacks/ (directory packs are not managed or updatable)."
                )
            })?;
        }
        ShaderCommand::Packs { instance } => {
            let packs = shaders::list(store, instance)?;
            output(cli, &packs, || {
                lines(&packs, "No shader packs installed.", |p| {
                    format!(
                        "{}\t{}{}{}{}",
                        p.name,
                        if p.directory { "directory" } else { "zip" },
                        if p.active { "\tactive" } else { "" },
                        p.managed
                            .as_deref()
                            .map(|m| format!("\tmanaged: {m}"))
                            .unwrap_or_default(),
                        if p.has_settings {
                            "\tcustom settings"
                        } else {
                            ""
                        }
                    )
                })
            })?;
        }
        ShaderCommand::Check { instance } => {
            let info = shaders::detect(store, instance)?;
            let selection = shaders::selection(store, instance)?;
            output(
                cli,
                &serde_json::json!({"infrastructure": info, "selection": selection}),
                || {
                    let mut s = vec![format!(
                        "Loader: {}; shader loader: {}",
                        info.loader
                            .map_or("vanilla".into(), |l| l.display().to_string()),
                        info.shader_loader
                            .map_or("none".into(), |l| format!("{l:?}"))
                    )];
                    s.extend(info.mods.iter().map(|m| {
                        format!(
                            "  {} {}{}",
                            m.id,
                            m.filename,
                            if m.managed { " (managed)" } else { "" }
                        )
                    }));
                    s.push(format!(
                        "Active pack: {} (shaders {})",
                        selection.shader_pack.as_deref().unwrap_or("none"),
                        if selection.enabled { "on" } else { "off" }
                    ));
                    s.extend(info.issues.iter().map(|i| format!("  issue: {i}")));
                    s.push("Installation success does not prove visual compatibility.".into());
                    s.join("\n")
                },
            )?;
            return Ok(if info.issues.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            });
        }
        ShaderCommand::Select { pack, instance } => {
            let s = shaders::select(store, instance, Some(pack), true)?;
            output(cli, &s, || {
                format!("Active shader pack: {pack} (shaders on)")
            })?;
        }
        ShaderCommand::Enable { instance } | ShaderCommand::Disable { instance } => {
            let on = matches!(command, ShaderCommand::Enable { .. });
            let s = shaders::select(store, instance, None, on)?;
            output(cli, &s, || {
                format!("Shaders {}", if on { "on" } else { "off" })
            })?;
        }
        ShaderCommand::Settings { command } => return settings(cli, store, command),
    }
    Ok(ExitCode::SUCCESS)
}

fn settings(cli: &Cli, store: &InstanceStore, command: &SettingsCommand) -> Result<ExitCode> {
    let target = match command {
        SettingsCommand::Show { target, .. }
        | SettingsCommand::Set { target, .. }
        | SettingsCommand::Reset { target, .. }
        | SettingsCommand::Profile { target, .. }
        | SettingsCommand::Export { target, .. }
        | SettingsCommand::Import { target, .. } => target,
    };
    let pack = shaders::pack_path(store, &target.instance, &target.pack)?;
    let overrides = pack.with_file_name(format!("{}.txt", target.pack));
    let cancel = Cancellation::default();
    let analyzed = shader_settings::analyze(&pack, Some(&overrides), &target.locale, &cancel)?;
    let request = match command {
        SettingsCommand::Show {
            screen,
            modified,
            all,
            ..
        } => {
            if cli.json {
                output(cli, &analyzed, String::new)?;
                return Ok(ExitCode::SUCCESS);
            }
            let mut shown: Vec<_> = analyzed
                .settings
                .iter()
                .filter(|s| !modified || s.modified)
                .filter(|s| *all || s.editable)
                .filter(|s| {
                    screen
                        .as_ref()
                        .is_none_or(|w| s.menu_path.as_ref().is_some_and(|p| p.last() == Some(w)))
                })
                .collect();
            // Menu order: settings on screens first, hidden ones last.
            shown.sort_by_key(|s| s.menu_path.is_none());
            output(cli, &analyzed, || {
                let mut out = vec![format!(
                    "{}: {} settings, {} screens, {} profiles (current: {}), {} files scanned",
                    analyzed.pack,
                    analyzed.settings.len(),
                    analyzed.screens.len(),
                    analyzed.profiles.len(),
                    analyzed.current_profile.as_deref().unwrap_or("Custom"),
                    analyzed.files_scanned
                )];
                for s in shown {
                    out.push(format!(
                        "  {}\t{}\t{:?}\t{}{}\t[{}]{}",
                        match s.class {
                            shader_settings::SettingClass::Internal =>
                                "(internal macro, read-only)".into(),
                            shader_settings::SettingClass::Informational =>
                                "(informational, read-only)".into(),
                            _ => s.menu_path.as_ref().map_or("(hidden option)".into(), |p| {
                                if p.is_empty() {
                                    "/".into()
                                } else {
                                    p.join("/")
                                }
                            }),
                        },
                        s.id,
                        s.kind,
                        s.current,
                        if s.modified {
                            format!(" (default {})", s.default)
                        } else {
                            String::new()
                        },
                        if s.values.len() > 8 {
                            format!(
                                "{} … {} ({} values)",
                                s.values[0],
                                s.values[s.values.len() - 1],
                                s.values.len()
                            )
                        } else {
                            s.values.join(" ")
                        },
                        if s.display_name != s.id {
                            format!("\t{}", s.display_name)
                        } else {
                            String::new()
                        }
                    ));
                }
                if !analyzed.ambiguous.is_empty() {
                    out.push(format!(
                        "Ambiguous (ignored by Iris): {}",
                        analyzed
                            .ambiguous
                            .iter()
                            .map(|a| a.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                for d in &analyzed.diagnostics {
                    out.push(format!("  diagnostic: {d}"));
                }
                out.join("\n")
            })?;
            return Ok(ExitCode::SUCCESS);
        }
        SettingsCommand::Export { output: file, .. } => {
            let text = shader_settings::export(&analyzed);
            match file {
                Some(f) => {
                    tui_mc_core::storage::create_document(f, &text)?;
                    output(cli, &serde_json::json!({"exported": f}), || {
                        format!(
                            "Exported {} modified settings to {}",
                            analyzed.settings.iter().filter(|s| s.modified).count(),
                            f.display()
                        )
                    })?;
                }
                None => print!("{}", super::terminal_safe(&text)),
            }
            return Ok(ExitCode::SUCCESS);
        }
        SettingsCommand::Set { assignments, .. } => {
            let mut set = Vec::new();
            for a in assignments {
                let (k, v) = a
                    .split_once('=')
                    .ok_or_else(|| Error::Invalid(format!("{a:?} is not NAME=VALUE")))?;
                set.push((k.to_owned(), v.to_owned()));
            }
            shader_settings::Request {
                set,
                ..Default::default()
            }
        }
        SettingsCommand::Reset { names, all, .. } => {
            if names.is_empty() && !all {
                return Err(Error::Invalid(
                    "name settings to reset, or pass --all".into(),
                ));
            }
            shader_settings::Request {
                reset: names.clone(),
                reset_all: *all,
                ..Default::default()
            }
        }
        SettingsCommand::Profile { profile, .. } => shader_settings::Request {
            profile: Some(profile.clone()),
            ..Default::default()
        },
        SettingsCommand::Import { file, .. } => {
            let text = tui_mc_core::storage::read_document(file)?
                .ok_or_else(|| Error::Invalid("import file not found".into()))?;
            let (request, unknown) = shader_settings::import(&analyzed, &text);
            if !unknown.is_empty() && !cli.quiet && !cli.json {
                eprintln!(
                    "warning: not settings of this pack (skipped): {}",
                    super::terminal_safe(&unknown.join(", "))
                );
            }
            request
        }
    };
    let dry_run = matches!(
        command,
        SettingsCommand::Set { dry_run: true, .. }
            | SettingsCommand::Reset { dry_run: true, .. }
            | SettingsCommand::Profile { dry_run: true, .. }
            | SettingsCommand::Import { dry_run: true, .. }
    );
    let changes = shader_settings::plan(&analyzed, &request)?;
    if !dry_run && !changes.is_empty() {
        let root = store.root().join(&target.instance);
        let lock = tui_mc_core::storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
        lock.finish(shader_settings::write(&overrides, &analyzed, &changes))?;
    }
    output(
        cli,
        &serde_json::json!({"dry_run": dry_run, "changes": changes, "file": overrides}),
        || {
            let mut s = vec![if changes.is_empty() {
                "No changes.".to_owned()
            } else if dry_run {
                "Would change:".into()
            } else {
                format!("Changed (written to {}):", overrides.display())
            }];
            s.extend(
                changes
                    .iter()
                    .map(|c| format!("  {}: {} → {}", c.id, c.from, c.to)),
            );
            s.join("\n")
        },
    )?;
    Ok(ExitCode::SUCCESS)
}

fn modpack(
    cli: &Cli,
    paths: &AppPaths,
    store: &InstanceStore,
    command: &ModpackCommand,
) -> Result<ExitCode> {
    let p = provider(paths)?;
    match command {
        ModpackCommand::Search(a) => {
            let q = SearchQuery {
                text: a.query.clone(),
                project_type: Some("modpack".into()),
                minecraft: a.minecraft.clone(),
                loader: a.loader.clone(),
                category: a.category.clone(),
                sort: sort(a.sort),
                limit: a.limit,
                offset: a.offset,
            };
            let hits = super::async_operation(|cancel| async move { p.search(&q, &cancel).await })?;
            output(cli, &hits, || {
                lines(&hits, "No modpacks matched.", |h| {
                    format!(
                        "{}\t{}\t{} downloads\t{}",
                        h.slug,
                        h.title,
                        h.downloads,
                        h.categories.join(",")
                    )
                })
            })?;
        }
        ModpackCommand::Info { project } => {
            return common(
                cli,
                paths,
                store,
                ContentKind::Mod,
                &Common::Info {
                    project: project.clone(),
                },
            );
        }
        ModpackCommand::Versions { project, limit } => {
            let mut versions = super::async_operation(|cancel| async move {
                p.versions(project, None, &[], &cancel).await
            })?;
            content::sort_newest_first(&mut versions);
            versions.truncate(usize::from(*limit));
            output(cli, &versions, || {
                lines(&versions, "No versions.", |v| {
                    format!(
                        "{}\t{}\t{}\t{}\t{}",
                        v.id,
                        v.version_number,
                        v.version_type,
                        v.loaders.join(","),
                        v.game_versions.join(",")
                    )
                })
            })?;
        }
        ModpackCommand::Inspect { file, optional } => {
            let plan = mrpack::plan(file, optional, &Cancellation::default())?;
            output(cli, &plan, || pack_text(&plan))?;
        }
        ModpackCommand::Install {
            source,
            id,
            name,
            version,
            optional,
            policy,
            java,
            dry_run,
        } => {
            return install_pack(
                cli,
                paths,
                store,
                &p,
                source,
                id,
                name.as_deref(),
                version.as_deref(),
                optional,
                policy.policy(paths)?,
                java.as_deref(),
                *dry_run,
            );
        }
        ModpackCommand::Verify {
            id,
            repair,
            overrides,
            offline,
        } => {
            let v = super::async_operation(|cancel| async move {
                mrpack::verify(
                    store,
                    &p.downloads,
                    id,
                    *repair,
                    *overrides,
                    *offline,
                    &cancel,
                )
                .await
            })?;
            output(cli, &v, || {
                format!(
                    "{} intact; {} updated/removed through content management; repaired: {}; damaged: {}; modified overrides (kept): {}",
                    v.ok,
                    v.superseded.len(),
                    if v.repaired.is_empty() {
                        "-".into()
                    } else {
                        v.repaired.join(", ")
                    },
                    if v.damaged.is_empty() {
                        "-".into()
                    } else {
                        v.damaged.join(", ")
                    },
                    if v.modified_overrides.is_empty() {
                        "-".into()
                    } else {
                        v.modified_overrides.join(", ")
                    }
                )
            })?;
            return Ok(if v.damaged.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            });
        }
        ModpackCommand::Export {
            id,
            output: file,
            name,
            version_id,
            include,
        } => {
            let instance = store.get(id)?;
            let r = mrpack::export(
                store,
                id,
                file,
                name.as_deref().unwrap_or(&instance.name),
                version_id,
                include,
                &Cancellation::default(),
            )?;
            output(cli, &r, || {
                let mut s = format!(
                    "Exported {} ({} referenced files, {} override files).",
                    r.output.display(),
                    r.files,
                    r.overrides
                );
                for e in &r.excluded {
                    s.push_str(&format!("\n  excluded: {e}"));
                }
                s
            })?;
        }
        ModpackCommand::Update {
            id,
            version,
            optional,
            policy,
            dry_run,
            yes,
        } => {
            let record = mrpack::record(store, id)?.ok_or_else(|| {
                Error::Invalid(format!("instance '{id}' was not installed from a modpack"))
            })?;
            let project = record.project_id.clone().ok_or_else(|| Error::Invalid("this pack was installed from a local file; update it with `modpack update` only for Modrinth packs (or reinstall)".into()))?;
            let channel = policy.policy(paths)?.channel.unwrap_or_default();
            let minecraft = record.minecraft.clone();
            let (archive, _) = super::async_operation(|cancel| async move {
                resolve_pack(
                    &p,
                    &project,
                    version.as_deref(),
                    channel,
                    Some(&minecraft),
                    &cancel,
                )
                .await
            })?;
            return pack_update(cli, paths, store, id, &archive, optional, *dry_run, *yes);
        }
        ModpackCommand::Rollback { id, dry_run, yes } => {
            let archive = mrpack::previous_archive(store, &p.downloads, id)?;
            return pack_update(cli, paths, store, id, &archive, &[], *dry_run, *yes);
        }
        ModpackCommand::Recover { yes } => {
            let pending = mrpack::pending(store)?;
            if *yes {
                for id in &pending {
                    mrpack::abandon(store, id)?;
                }
            }
            output(
                cli,
                &serde_json::json!({"incomplete": pending, "removed": yes}),
                || {
                    if pending.is_empty() {
                        "No incomplete modpack installations.".into()
                    } else if *yes {
                        format!("Removed incomplete installations: {}", pending.join(", "))
                    } else {
                        format!(
                            "Incomplete modpack installations: {} (rerun with --yes to remove them)",
                            pending.join(", ")
                        )
                    }
                },
            )?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn pack_text(plan: &mrpack::PackPlan) -> String {
    let mut s = vec![
        format!(
            "{} {} — Minecraft {}{}",
            plan.name,
            plan.version_id,
            plan.minecraft,
            plan.loader
                .as_ref()
                .map(|(k, v)| format!(" + {} {v}", k.display()))
                .unwrap_or_default()
        ),
        format!(
            "{} files to download ({} bytes), {} override files",
            plan.files.iter().filter(|f| f.selected).count(),
            plan.download_bytes,
            plan.overrides.len()
        ),
    ];
    s.extend(plan.files.iter().filter(|f| f.optional).map(|f| {
        format!(
            "  optional: {}{}",
            f.path,
            if f.selected { " (selected)" } else { "" }
        )
    }));
    s.extend(plan.skipped.iter().map(|x| format!("  skipped: {x}")));
    s.extend(plan.notes.iter().map(|x| format!("  note: {x}")));
    s.join("\n")
}

/// Resolve a pack source: a local `.mrpack`, or a verified Modrinth download.
pub(super) async fn resolve_pack(
    p: &Modrinth,
    source: &str,
    version: Option<&str>,
    channel: ChannelPolicy,
    minecraft: Option<&str>,
    cancel: &Cancellation,
) -> Result<(PathBuf, Option<(String, String)>)> {
    let local = PathBuf::from(source);
    if local.extension().is_some_and(|e| e == "mrpack") {
        return Ok((local, None));
    }
    // Updates stay on the instance's Minecraft version unless a version is named.
    let mut versions = p
        .versions(
            source,
            if version.is_some() { None } else { minecraft },
            &[],
            cancel,
        )
        .await?;
    content::sort_newest_first(&mut versions);
    let v = match version {
        Some(want) => versions
            .into_iter()
            .find(|v| v.id == want || v.version_number == want),
        None => content::select(&versions, channel).cloned(),
    }
    .ok_or_else(|| {
        Error::Invalid(format!(
            "no matching {channel:?}-channel version of modpack {source}"
        ))
    })?;
    let file = v
        .primary_file()
        .ok_or(Error::Unsupported("modpack version has no files"))?;
    let artifact = p.artifact(file, ".mrpack")?;
    let path = p.downloads.obtain(&artifact, false, cancel).await?;
    if content::sha512_file(&path, cancel)? != file.hashes.sha512.to_ascii_lowercase() {
        return Err(Error::Integrity {
            path,
            reason: "modpack SHA-512 mismatch",
        });
    }
    Ok((path, Some((v.project_id.clone(), v.id.clone()))))
}

/// Shared by the CLI and the TUI: fetch and verify every file, then create
/// the instance pending, install content and the loader, clear the marker.
/// Any failure (or cancellation) removes the new instance.
#[allow(clippy::too_many_arguments)]
pub(super) async fn create_from_pack(
    paths: &AppPaths,
    downloads: DownloadManager,
    plan: &mrpack::PackPlan,
    origin: Option<(String, String)>,
    id: &str,
    name: Option<&str>,
    java: Option<&std::path::Path>,
    warn: &(dyn Fn(String) + Sync),
    cancel: &Cancellation,
) -> Result<Option<tui_mc_core::installation::Installation>> {
    let store = store(paths)?;
    if plan.loader.is_some() {
        // Game-file restriction: the pack's loader needs the game files; refused before any
        // download or instance is created.
        tui_mc_core::game_files::check("installing a modpack that uses a mod loader")?;
    }
    let instance = store.plan(id, Some(name.unwrap_or(&plan.name)), &plan.minecraft)?;
    mrpack::fetch(&downloads, plan, false, cancel).await?;
    store.create(&instance)?;
    let result = async {
        mrpack::mark_pending(&store, id)?;
        mrpack::install(&store, &downloads, id, plan, origin, cancel).await?;
        let installed = match &plan.loader {
            Some((kind, version)) => Some(
                super::milestone4::install_loader_task(
                    paths,
                    downloads.clone(),
                    id,
                    *kind,
                    Some(version),
                    java,
                    false,
                    warn,
                    cancel,
                )
                .await?,
            ),
            None => None,
        };
        mrpack::clear_pending(&store, id)?;
        let p = Modrinth {
            downloads: downloads.clone(),
        };
        for kind in [
            ContentKind::Mod,
            ContentKind::Shader,
            ContentKind::ResourcePack,
        ] {
            if let Err(e) = manager(&p, &store, kind).refresh_names(id, cancel).await {
                tracing::warn!(error = %e, "modpack installed; project names not refreshed");
            }
        }
        Ok(installed)
    }
    .await;
    match result {
        Ok(i) => Ok(i),
        Err(e) => match mrpack::abandon(&store, id) {
            Ok(()) if matches!(e, Error::Cancelled) => Err(Error::Cancelled),
            Ok(()) => Err(Error::Invalid(format!(
                "modpack installation failed and the new instance '{id}' was removed: {e}"
            ))),
            Err(cleanup) => Err(Error::Cleanup {
                operation: e.to_string(),
                cleanup: format!("{cleanup}; run `tui-mc modpack recover --yes`"),
            }),
        },
    }
}

/// TUI entry point: resolve, plan and create in one background task.
#[cfg(feature = "tui")]
pub(super) async fn install_pack_task(
    paths: &AppPaths,
    downloads: DownloadManager,
    project: &str,
    version: Option<&str>,
    id: &str,
    warn: &(dyn Fn(String) + Sync),
    cancel: &Cancellation,
) -> Result<String> {
    let p = Modrinth {
        downloads: downloads.clone(),
    };
    let (archive, origin) =
        resolve_pack(&p, project, version, ChannelPolicy::Release, None, cancel).await?;
    let plan = mrpack::plan(&archive, &[], cancel)?;
    create_from_pack(
        paths, downloads, &plan, origin, id, None, None, warn, cancel,
    )
    .await?;
    Ok(format!(
        "Installed modpack {} {} as '{id}' ({} verified files, {} overrides)",
        plan.name,
        plan.version_id,
        plan.files.iter().filter(|f| f.selected).count(),
        plan.overrides.len()
    ))
}

#[allow(clippy::too_many_arguments)]
fn install_pack(
    cli: &Cli,
    paths: &AppPaths,
    store: &InstanceStore,
    p: &Modrinth,
    source: &str,
    id: &str,
    name: Option<&str>,
    version: Option<&str>,
    optional: &[String],
    policy: Policy,
    java: Option<&std::path::Path>,
    dry_run: bool,
) -> Result<ExitCode> {
    let channel = policy.channel.unwrap_or_default();
    let (archive, origin) = super::async_operation(|cancel| async move {
        resolve_pack(p, source, version, channel, None, &cancel).await
    })?;
    let plan = mrpack::plan(&archive, optional, &Cancellation::default())?;
    store.plan(id, Some(name.unwrap_or(&plan.name)), &plan.minecraft)?;
    if dry_run {
        output(
            cli,
            &serde_json::json!({"dry_run": true, "plan": plan}),
            || format!("Dry run; would create '{id}':\n{}", pack_text(&plan)),
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let quiet = cli.quiet || cli.json;
    let plan = &plan;
    let installed =
        super::milestone4::progress_operation(cli, paths, |downloads, cancel| async move {
            let warn = |w: String| {
                if !quiet {
                    eprintln!("warning: {}", super::terminal_safe(&w));
                }
            };
            create_from_pack(
                paths, downloads, plan, origin, id, name, java, &warn, &cancel,
            )
            .await
        });
    let installed = match installed {
        Err(Error::Cancelled) => {
            eprintln!("modpack installation cancelled; the new instance '{id}' was removed");
            return Err(Error::Cancelled);
        }
        other => other?,
    };
    output(
        cli,
        &serde_json::json!({"instance": id, "pack": plan.name, "version": plan.version_id, "files": plan.files.iter().filter(|f| f.selected).count(), "overrides": plan.overrides.len(), "loader": installed.as_ref().map(|i| super::milestone4::installed_json(id, i))}),
        || {
            format!(
                "Installed modpack {} {} as '{id}': {} verified files, {} overrides.{}\nNo game was launched; mods were not executed.",
                plan.name,
                plan.version_id,
                plan.files.iter().filter(|f| f.selected).count(),
                plan.overrides.len(),
                match (&installed, &plan.loader) {
                    (Some(i), Some((k, _))) =>
                        format!("\n{}", super::milestone4::installed_summary(id, *k, i)),
                    _ =>
                        "\nVanilla pack: run `tui-mc instance prepare` to install Minecraft.".into(),
                }
            )
        },
    )?;
    Ok(ExitCode::SUCCESS)
}

/// The changes of a modpack update or rollback, for people (shared by
/// `tui-mc modpack update/rollback` and the TUI preview).
pub(crate) fn pack_update_lines(up: &mrpack::PackUpdate) -> Vec<String> {
    let mut s = vec![format!(
        "{}: {} → {}",
        up.name, up.from_version, up.to_version
    )];
    let list = |label: &str, v: &[String]| {
        if v.is_empty() {
            None
        } else {
            Some(format!("  {label} ({}): {}", v.len(), v.join(", ")))
        }
    };
    s.extend(
        [
            list("added", &up.added),
            list("removed", &up.removed),
            list("changed", &up.changed),
            list("overrides added", &up.overrides_added),
            list("overrides changed", &up.overrides_changed),
            list("overrides removed", &up.overrides_removed),
            list("kept (your changes)", &up.kept_user_changes),
            list("your added mods (kept)", &up.user_added_mods),
        ]
        .into_iter()
        .flatten(),
    );
    s.push(format!("  unchanged: {}", up.unchanged));
    if let Some((a, b)) = &up.minecraft_change {
        s.push(format!("  Minecraft {a} → {b}: not supported in place; install the new version as a new instance"));
    }
    if let Some((a, b)) = &up.loader_change {
        let f = |l: &Option<(tui_mc_core::loaders::LoaderKind, String)>| {
            l.as_ref()
                .map_or("Vanilla".into(), |(k, v)| format!("{k} {v}"))
        };
        s.push(format!(
            "  loader {} → {} (installed first; reverted if the update fails)",
            f(a),
            f(b)
        ));
    }
    s.push("Worlds, screenshots and files the pack never installed are not touched.".into());
    s
}

#[allow(clippy::too_many_arguments)]
fn pack_update(
    cli: &Cli,
    paths: &AppPaths,
    store: &InstanceStore,
    id: &str,
    archive: &std::path::Path,
    optional: &[String],
    dry_run: bool,
    yes: bool,
) -> Result<ExitCode> {
    let up = mrpack::plan_update(store, id, archive, optional, &Cancellation::default())?;
    if up.from_version == up.to_version
        && !up.destructive
        && up.added.is_empty()
        && up.overrides_added.is_empty()
    {
        output(
            cli,
            &serde_json::json!({"instance": id, "up_to_date": true, "version": up.to_version}),
            || {
                format!(
                    "{id} is already at {} ({} files unchanged); nothing to do.",
                    up.to_version, up.unchanged
                )
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let text = |up: &mrpack::PackUpdate| pack_update_lines(up).join("\n");
    if dry_run || (up.destructive && !yes) {
        output(
            cli,
            &serde_json::json!({"dry_run": true, "update": up}),
            || {
                let mut t = text(&up);
                if !dry_run {
                    t.push_str("\nThis update removes or replaces pack files: review, then rerun with --yes.");
                }
                t
            },
        )?;
        return Ok(if dry_run {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(3)
        });
    }
    if let Some((from, to)) = &up.minecraft_change {
        return Err(Error::Invalid(format!(
            "the new pack version needs Minecraft {to} (instance has {from}); install it as a new instance"
        )));
    }
    let loader_changed = match &up.loader_change {
        Some((_, Some((kind, version)))) => {
            super::milestone4::install_loader(cli, paths, id, *kind, Some(version), None, false)?;
            true
        }
        Some((_, None)) => {
            return Err(Error::Invalid(
                "the new pack version removes the mod loader; not supported in place".into(),
            ));
        }
        None => false,
    };
    let applied = super::milestone4::progress_operation(cli, paths, |downloads, cancel| {
        let up = &up;
        async move { mrpack::apply_update(store, &downloads, id, up, true, &cancel).await }
    });
    match applied {
        Ok(r) => {
            output(
                cli,
                &serde_json::json!({"instance": id, "version": r.version_id}),
                || format!("{}\nApplied: {} is now at {}.", text(&up), id, r.version_id),
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            if loader_changed {
                let restored = super::async_operation(|cancel| async move {
                    tui_mc_core::installation::rollback(store, id, &cancel).await
                });
                if let Err(r) = restored {
                    return Err(Error::Cleanup {
                        operation: e.to_string(),
                        cleanup: format!("loader rollback failed: {r}"),
                    });
                }
            }
            Err(e)
        }
    }
}
