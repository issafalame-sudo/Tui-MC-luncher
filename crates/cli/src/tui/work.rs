//! Background operations for the TUI. Each runs on the TUI's Tokio runtime,
//! never on the render thread, and calls core services directly (no CLI
//! subprocesses). Results come back as typed [`Output`] messages.
use super::{
    i18n::{t, tf},
    shader_editor::ShaderEditor,
};
use std::path::{Path, PathBuf};
use tui_mc_core::{
    Error, Result,
    accounts::AccountStore,
    config::Config,
    content::{self, AuditState, ChannelPolicy, ContentKind, ContentManager, Plan, Policy},
    downloads::{Cancellation, DownloadManager},
    instances::InstanceStore,
    java,
    loaders::LoaderKind,
    modrinth::{ContentProvider, Modrinth, Project, ProjectSummary, SearchQuery, Sort, Version},
    mrpack,
    paths::AppPaths,
    prism_import, shader_settings, shaders,
    system::SystemInfo,
    vanilla::VanillaInstaller,
};

pub fn store(paths: &AppPaths) -> Result<InstanceStore> {
    Ok(InstanceStore::new(
        Config::load(&paths.config_file())?.instances_path(paths),
    ))
}
pub fn provider(downloads: DownloadManager) -> Modrinth {
    Modrinth { downloads }
}

#[derive(Debug, Clone)]
pub struct InstanceRow {
    pub id: String,
    pub name: String,
    pub minecraft: String,
    pub loader: Option<(LoaderKind, String)>,
    pub prepared: bool,
    pub last_verified_ms: Option<u64>,
    pub damaged: Option<usize>,
    pub playtime_ms: u64,
    pub launches: usize,
    pub running: bool,
    pub modpack: Option<String>,
    pub warnings: Vec<String>,
    /// Scheduled backup interval from backup-policy.toml (0 = off).
    pub backup_interval_minutes: u32,
    /// From the instance record (Unix seconds).
    pub created_unix: u64,
    /// Start of the most recent launch.
    pub last_played_ms: Option<u64>,
}

/// Instance summaries from cheap reads only (record header, small JSON).
/// Instance rows, and the instance directories that could not be read
/// (reported, never hiding the others).
pub fn instances(
    paths: &AppPaths,
) -> Result<(Vec<InstanceRow>, Vec<tui_mc_core::instances::Unreadable>)> {
    let store = store(paths)?;
    let mut rows = Vec::new();
    let (list, problems) = store.list_lenient()?;
    for i in list {
        let root = store.root().join(&i.id);
        let mut warnings = Vec::new();
        let loader = match tui_mc_core::installation::loader(&root) {
            Ok(l) => l.map(|l| (l.kind, l.version)),
            Err(e) => {
                warnings.push(tf("work.install_record", &[("error", &e)]));
                None
            }
        };
        let verification: Option<tui_mc_core::installation::VerificationRecord> =
            tui_mc_core::files::read_json(&root.join(".prism/verification.json")).ok();
        let history = tui_mc_core::process::history(&root).unwrap_or_default();
        let running = tui_mc_core::process::state(&root)
            .ok()
            .is_some_and(|r| r.finished_at_unix_ms.is_none() && r.state == "running");
        if mrpack::is_pending(&store, &i.id) {
            warnings.push(t("work.pending_install").into());
        }
        if root.join(".prism-installation.json.unreadable").exists() {
            warnings.push(t("work.record_set_aside").into());
        }
        let backup_interval_minutes =
            tui_mc_core::worlds::policy::load(&store, &i.id).map_or(0, |p| p.interval_minutes);
        rows.push(InstanceRow {
            prepared: root.join(".prism-installation.json").is_file(),
            last_verified_ms: verification.as_ref().map(|v| v.checked_at_unix_ms),
            damaged: verification.as_ref().map(|v| v.damaged_entries),
            playtime_ms: history.iter().map(|h| h.playtime_ms).sum(),
            last_played_ms: history.iter().map(|h| h.started_at_unix_ms).max(),
            created_unix: i.created_at_unix,
            launches: history.len(),
            modpack: mrpack::record(&store, &i.id)
                .ok()
                .flatten()
                .map(|r| format!("{} {}", r.name, r.version_id)),
            id: i.id,
            name: i.name,
            minecraft: i.minecraft_version,
            loader,
            running,
            warnings,
            backup_interval_minutes,
        });
    }
    Ok((rows, problems))
}

/// Create an instance from the creation screen: the record, then the
/// loader (which prepares the game) or, when asked, Vanilla preparation.
/// A failed loader installation leaves the created instance and says so.
#[allow(clippy::too_many_arguments)]
pub async fn create_instance(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    name: &str,
    version: &str,
    loader: Option<LoaderKind>,
    loader_version: Option<&str>,
    prepare: bool,
    warn: &(dyn Fn(String) + Sync),
    cancel: &Cancellation,
) -> Result<String> {
    let store = store(paths)?;
    let plan = store.plan(id, Some(name), version)?;
    // Resolve the version against the official index before creating.
    tui_mc_core::minecraft::VersionService::new(downloads.clone())
        .resolve(version, false, cancel)
        .await?;
    store.create(&plan)?;
    match loader {
        Some(kind) => {
            super::super::milestone4::install_loader_task(
                paths,
                downloads,
                id,
                kind,
                loader_version,
                None,
                false,
                warn,
                cancel,
            )
            .await
            .map_err(|e| {
                Error::Invalid(tf(
                    "work.created_loader_failed",
                    &[("id", &id), ("loader", &kind), ("error", &e)],
                ))
            })?;
        }
        None if prepare => {
            VanillaInstaller {
                downloads,
                shared: paths.data_dir.join("minecraft"),
            }
            .prepare(&store, id, false, cancel)
            .await
            .map_err(|e| {
                Error::Invalid(tf(
                    "work.created_prepare_failed",
                    &[("id", &id), ("error", &e)],
                ))
            })?;
        }
        None => {
            return Ok(tf(
                "work.created_unprepared",
                &[("id", &id), ("version", &version)],
            ));
        }
    }
    Ok(tf(
        "work.created_prepared",
        &[
            ("id", &id),
            ("version", &version),
            (
                "loader",
                &loader.map(|k| format!(" + {k}")).unwrap_or_default(),
            ),
        ],
    ))
}

/// Set (or with `None`, clear to inherit) the instance's policy for a kind.
pub fn set_policy(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: ContentKind,
    policy: Option<ChannelPolicy>,
) -> Result<()> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind,
    }
    .set_channel(id, policy)
    .map(|_| ())
}

/// Verify/repair: re-run preparation (repairs damaged files from the cache
/// or official sources). The loader, if any, is preserved.
pub async fn prepare(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    offline: bool,
    cancel: &Cancellation,
) -> Result<String> {
    let store = store(paths)?;
    let p = VanillaInstaller {
        downloads,
        shared: paths.data_dir.join("minecraft"),
    }
    .prepare(&store, id, offline, cancel)
    .await?;
    Ok(tf(
        "work.prepared",
        &[("id", &id), ("n", &p.counts().total_files)],
    ))
}
pub async fn verify(
    paths: &AppPaths,
    downloads: &DownloadManager,
    id: &str,
    cancel: &Cancellation,
) -> Result<String> {
    let store = store(paths)?;
    let i =
        tui_mc_core::installation::inspect(&store, id, true, cancel, downloads.reporter()).await?;
    Ok(if i.installation_status == "not_prepared" {
        tf("work.verify_unprepared", &[("id", &id)])
    } else if i.verified {
        tf(
            "work.verify_ok",
            &[("id", &id), ("n", &i.files), ("bytes", &i.verified_bytes)],
        )
    } else {
        tf(
            "work.verify_damaged",
            &[("id", &id), ("n", &i.damaged.len())],
        )
    })
}

#[derive(Debug, Clone)]
pub struct ModRow {
    pub key: String,
    pub title: String,
    pub filename: String,
    pub version: String,
    pub enabled: bool,
    pub managed: bool,
    pub dependency: bool,
    pub pinned: bool,
    pub state: Option<AuditState>,
    pub requires: Vec<String>,
    pub required_by: Vec<String>,
    pub metadata: Option<String>,
}
#[derive(Debug, Clone)]
pub struct ModsView {
    pub instance: String,
    pub kind: ContentKind,
    /// The policy in effect for this instance and kind.
    pub channel: ChannelPolicy,
    /// Whether the instance sets it (otherwise it is inherited).
    pub channel_set: bool,
    pub rows: Vec<ModRow>,
    pub duplicates: Vec<String>,
    pub notes: Vec<String>,
    pub updates: Option<Plan>,
}
pub fn mods(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: ContentKind,
    cancel: &Cancellation,
) -> Result<ModsView> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    let m = ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind,
    };
    let record = m.list(id)?;
    let audit = m.audit(id, false, cancel)?;
    let name = |pid: &str| {
        record
            .entries
            .iter()
            .find(|e| e.project_id == pid)
            .map_or(pid.to_owned(), |e| e.display().to_owned())
    };
    let mut rows: Vec<ModRow> = record
        .entries
        .iter()
        .map(|e| ModRow {
            key: if e.slug.is_empty() {
                e.project_id.clone()
            } else {
                e.slug.clone()
            },
            title: e.display().to_owned(),
            filename: e.filename.clone(),
            version: e.version_number.clone(),
            enabled: e.enabled,
            managed: true,
            dependency: e.dependency,
            pinned: e.pinned,
            state: audit
                .managed
                .iter()
                .find(|a| a.filename == e.filename)
                .map(|a| a.state),
            requires: e
                .dependencies
                .iter()
                .filter(|d| d.kind == "required")
                .filter_map(|d| d.project_id.as_deref())
                .map(name)
                .collect(),
            required_by: record
                .dependents(&e.project_id)
                .iter()
                .map(|d| d.display().to_owned())
                .collect(),
            metadata: None,
        })
        .collect();
    rows.extend(audit.unmanaged.iter().map(|u| {
        ModRow {
            key: u.filename.clone(),
            title: u.metadata.as_ref().map_or(u.filename.clone(), |m| {
                if m.name.is_empty() {
                    m.id.clone()
                } else {
                    m.name.clone()
                }
            }),
            filename: u.filename.clone(),
            version: u
                .metadata
                .as_ref()
                .map(|m| m.version.clone())
                .unwrap_or_default(),
            enabled: u.enabled,
            managed: false,
            dependency: false,
            pinned: false,
            state: None,
            requires: Vec::new(),
            required_by: Vec::new(),
            metadata: u
                .metadata
                .as_ref()
                .map(|m| format!("{} {}", m.loader, m.id)),
        }
    }));
    rows.sort_by_key(|r| r.title.to_lowercase());
    Ok(ModsView {
        instance: id.into(),
        kind,
        channel: ChannelPolicy::effective(
            None,
            record.channel,
            content::policy::load_default(&paths.config_dir).unwrap_or(None),
        ),
        channel_set: record.channel.is_some(),
        rows,
        duplicates: audit
            .duplicates
            .iter()
            .map(|d| format!("{}: {}", d.id, d.files.join(", ")))
            .collect(),
        notes: audit.notes,
        updates: None,
    })
}
pub async fn plan_updates(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: ContentKind,
    keys: Vec<String>,
    cancel: &Cancellation,
) -> Result<Plan> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind,
    }
    .plan_update(id, &keys, None, Policy::default(), cancel)
    .await
}
#[allow(clippy::too_many_arguments)]
pub async fn plan_install(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: ContentKind,
    project: &str,
    version: Option<&str>,
    how: BatchPolicy,
    cancel: &Cancellation,
) -> Result<Plan> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind,
    }
    .plan_install(
        id,
        project,
        version,
        Policy {
            channel: how.policy,
            default: content::policy::load_default(&paths.config_dir)?,
            strict: false,
            allow: how.allow,
        },
        cancel,
    )
    .await
}
/// One content kind's requests: (project, optional exact version).
pub type BatchGroup = (ContentKind, Vec<(String, Option<String>)>);
/// What planning a selection produced: a plan for each content kind that
/// resolved, and the typed report of each kind that did not.
pub struct BatchOutcome {
    pub instance: String,
    pub ids: Vec<String>,
    pub plans: Vec<Plan>,
    pub conflicts: Vec<tui_mc_core::content::ConflictReport>,
    /// The policy actually used (after the session override).
    pub policy: ChannelPolicy,
}
/// How a batch is planned: the session's policy override and one-time
/// exceptions (never persisted).
#[derive(Clone, Default)]
pub struct BatchPolicy {
    pub policy: Option<ChannelPolicy>,
    pub allow: Vec<tui_mc_core::content::Allowance>,
}
/// Plan a whole selection: one shared-graph plan per content kind. Kinds
/// with blocking problems are reported, not fatal, so every kind's problems
/// show together; other failures (network, cancellation) are returned.
pub async fn plan_batch(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    groups: &[BatchGroup],
    how: BatchPolicy,
    cancel: &Cancellation,
) -> Result<BatchOutcome> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    let launcher = tui_mc_core::content::policy::load_default(&paths.config_dir)?;
    let mut out = BatchOutcome {
        instance: id.to_owned(),
        ids: Vec::new(),
        plans: Vec::new(),
        conflicts: Vec::new(),
        policy: ChannelPolicy::effective(how.policy, None, launcher),
    };
    for (kind, requests) in groups {
        let m = ContentManager {
            provider: &p,
            downloads: &downloads,
            store: &store,
            kind: *kind,
        };
        let result = m
            .plan_install_many(
                id,
                requests,
                Policy {
                    channel: how.policy,
                    default: launcher,
                    strict: false,
                    allow: how.allow.clone(),
                },
                cancel,
            )
            .await;
        match result {
            Ok(plan) => {
                out.policy = plan.channel;
                out.plans.push(plan);
            }
            Err(Error::Conflicts(report)) => {
                out.policy = report.policy;
                out.conflicts.push(*report);
            }
            // Keep the error's variant (network, rate limit, …) so it can be
            // explained; only planner refusals get the kind as context.
            Err(Error::Invalid(m)) => {
                return Err(Error::Invalid(format!("{}: {m}", kind.label())));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}
/// Apply a confirmed batch: each kind's plan is one verified transaction.
/// When a later kind fails (or is paused) after earlier ones were applied,
/// the error keeps its own category inside [`Error::Partial`].
pub async fn apply_batch(
    paths: &AppPaths,
    downloads: DownloadManager,
    plans: &[Plan],
    cancel: &Cancellation,
) -> Result<String> {
    let mut done: Vec<String> = Vec::new();
    let mut changes = 0;
    for plan in plans.iter().filter(|p| !p.items.is_empty()) {
        if let Err(e) = apply(paths, downloads.clone(), plan, cancel).await {
            return Err(if done.is_empty() {
                e
            } else {
                Error::Partial {
                    applied: done,
                    failed: Box::new(e),
                }
            });
        }
        changes += plan.items.len();
        done.push(plan.kind.label().to_owned());
    }
    let instance = plans.first().map_or("", |p| p.instance.as_str());
    Ok(tf(
        "work.batch_installed",
        &[("n", &changes), ("instance", &instance)],
    ))
}
/// Check restored selection entries: projects still published, chosen
/// versions still available and compatible, content installed meanwhile.
/// Two bulk provider requests at most (projects, exact versions); nothing is
/// downloaded or changed. Returns (instance, project id, why) per entry.
pub async fn check_selection(
    paths: &AppPaths,
    downloads: DownloadManager,
    queues: &[(String, Vec<super::selection::QueueItem>)],
    cancel: &Cancellation,
) -> Result<Vec<(String, String, String)>> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    let mut ids: Vec<String> = queues
        .iter()
        .flat_map(|(_, q)| q.iter().map(|i| i.project_id.clone()))
        .collect();
    ids.sort();
    ids.dedup();
    let published: std::collections::BTreeSet<String> = p
        .projects(&ids, cancel)
        .await?
        .into_iter()
        .map(|x| x.id)
        .collect();
    let mut wanted: Vec<String> = queues
        .iter()
        .flat_map(|(_, q)| {
            q.iter()
                .filter_map(|i| i.version.as_ref().map(|v| v.0.clone()))
        })
        .collect();
    wanted.sort();
    wanted.dedup();
    let versions: std::collections::BTreeMap<String, Version> = if wanted.is_empty() {
        Default::default()
    } else {
        p.versions_by_id(&wanted, cancel)
            .await?
            .into_iter()
            .map(|v| (v.id.clone(), v))
            .collect()
    };
    let mut stale = Vec::new();
    for (inst, q) in queues {
        for item in q {
            let m = ContentManager {
                provider: &p,
                downloads: &downloads,
                store: &store,
                kind: item.kind,
            };
            let why = if m
                .list(inst)
                .is_ok_and(|r| r.entries.iter().any(|e| e.project_id == item.project_id))
            {
                Some(t("work.stale_installed").to_owned())
            } else if !published.contains(&item.project_id) {
                Some(t("work.stale_unpublished").to_owned())
            } else if let Some((vid, number)) = &item.version {
                match (versions.get(vid), m.target(inst)) {
                    (None, _) => Some(tf("work.stale_version_gone", &[("version", number)])),
                    (Some(v), Ok(t))
                        if !tui_mc_core::modrinth::compatible(
                            v,
                            Some(&t.minecraft),
                            &t.loaders,
                        ) =>
                    {
                        Some(tf(
                            "work.stale_version_incompatible",
                            &[
                                ("version", number),
                                ("minecraft", &t.minecraft),
                                ("loaders", &t.loaders.join("/")),
                            ],
                        ))
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some(why) = why {
                stale.push((inst.clone(), item.project_id.clone(), why));
            }
        }
    }
    Ok(stale)
}
/// Project ids recorded for an instance's content kind (no network).
pub fn installed_ids(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: ContentKind,
) -> Result<std::collections::BTreeSet<String>> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    let record = ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind,
    }
    .list(id)?;
    Ok(record
        .entries
        .iter()
        .map(|e| e.project_id.clone())
        .collect())
}
pub async fn apply(
    paths: &AppPaths,
    downloads: DownloadManager,
    plan: &Plan,
    cancel: &Cancellation,
) -> Result<String> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    let m = ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind: plan.kind,
    };
    m.apply(&plan.instance, plan, cancel).await?;
    Ok(tf(
        "work.applied",
        &[("n", &plan.items.len()), ("instance", &plan.instance)],
    ))
}
pub fn rollback_plan(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: ContentKind,
    key: &str,
) -> Result<Plan> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind,
    }
    .plan_rollback(id, key)
}
pub enum ModAction {
    Enable(bool),
    Pin(bool),
    Remove { prune: bool },
    Channel(ChannelPolicy),
    Import(PathBuf),
    Identify,
}
pub async fn mod_action(
    paths: &AppPaths,
    downloads: DownloadManager,
    id: &str,
    kind: ContentKind,
    key: &str,
    action: ModAction,
    cancel: &Cancellation,
) -> Result<String> {
    let store = store(paths)?;
    let p = provider(downloads.clone());
    let m = ContentManager {
        provider: &p,
        downloads: &downloads,
        store: &store,
        kind,
    };
    Ok(match action {
        ModAction::Enable(on) => format!(
            "{} {}",
            m.set_enabled(id, key, on)?.filename,
            if on {
                t("work.enabled")
            } else {
                t("work.disabled")
            }
        ),
        ModAction::Pin(on) => format!(
            "{} {}",
            m.set_pinned(id, key, on)?.display(),
            if on {
                t("work.pinned")
            } else {
                t("work.unpinned")
            }
        ),
        ModAction::Remove { prune } => {
            let r = m.remove(id, key, false, prune, cancel).await?;
            tf(
                "work.removed",
                &[(
                    "files",
                    &r.removed
                        .iter()
                        .map(|e| e.filename.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                )],
            )
        }
        ModAction::Channel(c) => {
            m.set_channel(id, Some(c))?;
            tf(
                "work.channel_set",
                &[("kind", &kind.label()), ("channel", &format!("{c:?}"))],
            )
        }
        ModAction::Import(path) => tf(
            "work.imported_file",
            &[(
                "file",
                &content::install_local(&store, &downloads, id, kind, &path, cancel)
                    .await?
                    .filename,
            )],
        ),
        ModAction::Identify => {
            let audit = m.audit(id, false, cancel)?;
            let hashes: Vec<String> = audit
                .unmanaged
                .iter()
                .filter(|u| !u.directory)
                .map(|u| u.sha1.clone())
                .collect();
            let found = p.identify(&hashes, cancel).await?;
            let candidates: Vec<_> = audit
                .unmanaged
                .iter()
                .filter_map(|u| found.get(&u.sha1).map(|v| (u.filename.clone(), v.clone())))
                .collect();
            let adopted = m.adopt(id, &candidates, cancel).await?;
            tf(
                "work.identified",
                &[
                    ("found", &candidates.len()),
                    ("total", &hashes.len()),
                    ("adopted", &adopted.len()),
                ],
            )
        }
    })
}

pub async fn search(
    downloads: DownloadManager,
    query: SearchQuery,
    cancel: &Cancellation,
) -> Result<Vec<ProjectSummary>> {
    provider(downloads).search(&query, cancel).await
}
pub async fn project(
    downloads: DownloadManager,
    id: &str,
    target: Option<(String, Vec<String>)>,
    cancel: &Cancellation,
) -> Result<(Project, Vec<Version>)> {
    let p = provider(downloads);
    let project = p.project(id, cancel).await?;
    let mut versions = p
        .versions(
            &project.id,
            target.as_ref().map(|t| t.0.as_str()),
            target.as_ref().map(|t| t.1.as_slice()).unwrap_or_default(),
            cancel,
        )
        .await?;
    content::sort_newest_first(&mut versions);
    versions.truncate(50);
    Ok((project, versions))
}
pub fn sort_for(i: usize) -> Sort {
    [
        Sort::Relevance,
        Sort::Downloads,
        Sort::Follows,
        Sort::Newest,
        Sort::Updated,
    ][i % 5]
}

pub struct ShaderView {
    pub instance: String,
    pub packs: Vec<shaders::PackInfo>,
    pub infrastructure: shaders::Infrastructure,
    pub selection: shaders::Selection,
}
pub fn shader_view(paths: &AppPaths, id: &str) -> Result<ShaderView> {
    let store = store(paths)?;
    Ok(ShaderView {
        instance: id.into(),
        packs: shaders::list(&store, id)?,
        infrastructure: shaders::detect(&store, id)?,
        selection: shaders::selection(&store, id)?,
    })
}
pub fn open_editor(
    paths: &AppPaths,
    id: &str,
    pack: &str,
    cancel: &Cancellation,
) -> Result<ShaderEditor> {
    let store = store(paths)?;
    let path = shaders::pack_path(&store, id, pack)?;
    let overrides = path.with_file_name(format!("{pack}.txt"));
    let locale = std::env::var("PRISM_SHADER_LOCALE").unwrap_or_else(|_| "en_us".into());
    let settings = shader_settings::analyze(&path, Some(&overrides), &locale, cancel)?;
    Ok(ShaderEditor::new(
        id.into(),
        pack.into(),
        overrides,
        settings,
    ))
}
/// Write staged changes after re-checking for external modification.
pub fn apply_shader(paths: &AppPaths, editor: &ShaderEditor) -> Result<usize> {
    if editor.externally_modified() {
        return Err(Error::Invalid(t("work.shader_changed_outside").into()));
    }
    let changes = editor.changes()?;
    let store = store(paths)?;
    let root = store.root().join(&editor.instance);
    let lock = tui_mc_core::storage::FileLock::acquire(&root.join(".prism-operation.lock"))?;
    lock.finish(shader_settings::write(
        &editor.overrides,
        &editor.settings,
        &changes,
    ))?;
    Ok(changes.len())
}
pub fn export_shader(editor: &ShaderEditor, path: &Path) -> Result<()> {
    tui_mc_core::storage::create_document(path, &shader_settings::export(&editor.settings))
}
/// Values to stage, and keys that are not settings of the pack.
pub type ImportedSettings = (Vec<(String, String)>, Vec<String>);
pub fn import_shader(editor: &ShaderEditor, path: &Path) -> Result<ImportedSettings> {
    let text = tui_mc_core::storage::read_document(path)?
        .ok_or_else(|| Error::Invalid(t("work.file_not_found").into()))?;
    let (request, unknown) = shader_settings::import(&editor.settings, &text);
    Ok((request.set, unknown))
}

pub fn accounts(paths: &AppPaths) -> Result<Vec<(String, String, bool)>> {
    let r = AccountStore {
        path: paths.data_dir.join("accounts/metadata.json"),
    }
    .list()?;
    Ok(r.accounts
        .iter()
        .map(|a| {
            (
                a.profile.name.clone(),
                a.profile.uuid.clone(),
                r.selected.as_deref() == Some(a.profile.uuid.as_str()),
            )
        })
        .collect())
}
pub async fn system(
    paths: &AppPaths,
    probe: bool,
    cancel: &Cancellation,
) -> Result<(SystemInfo, Option<java::JavaInventory>)> {
    let mut info = SystemInfo::detect_with(&[paths.data_dir.as_path(), paths.cache_dir.as_path()]);
    let mut runtimes = None;
    if probe {
        info.sandbox.probe = Some(match tui_mc_core::sandbox::Sandbox::detect() {
            Ok(s) => s.probe(cancel).await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        });
        runtimes = Some(java::discover(&paths.data_dir.join("runtimes"), cancel).await?);
    }
    Ok((info, runtimes))
}

/// Install, or verify and repair, the official Java runtime that
/// `minecraft` declares (the same core path as `tui-mc java install`).
pub async fn install_runtime(
    paths: &AppPaths,
    downloads: DownloadManager,
    minecraft: &str,
    cancel: &Cancellation,
) -> Result<java::JavaRuntime> {
    let metadata = tui_mc_core::minecraft::VersionService::new(downloads.clone())
        .resolve(minecraft, false, cancel)
        .await?;
    tui_mc_core::runtimes::RuntimeStore::new(paths.data_dir.join("runtimes"), downloads)
        .install(
            metadata
                .java_version
                .as_ref()
                .ok_or(Error::Unsupported(t("work.no_java_requirement")))?,
            false,
            cancel,
        )
        .await
}
pub fn prism_instances() -> Result<Vec<prism_import::PrismInstance>> {
    prism_import::discover(&[])
}
pub async fn import_prism(
    paths: &AppPaths,
    downloads: DownloadManager,
    source: &prism_import::PrismInstance,
    id: &str,
    exclude_saves: bool,
    warn: &(dyn Fn(String) + Sync),
    cancel: &Cancellation,
) -> Result<String> {
    let store = store(paths)?;
    let mc = source
        .minecraft
        .clone()
        .ok_or_else(|| Error::Invalid(t("work.prism_no_version").into()))?;
    let plan = store.plan(id, Some(&source.name), &mc)?;
    if source.loader.is_some() {
        // Game-file restriction: refused before the instance is created.
        tui_mc_core::game_files::check("importing an instance that uses a mod loader")?;
    }
    store.create(&plan)?;
    let result = async {
        mrpack::mark_pending(&store, id)?;
        let report = prism_import::import(&store, id, source, exclude_saves, cancel)?;
        match &source.loader {
            Some((kind, version)) => {
                super::super::milestone4::install_loader_task(
                    paths,
                    downloads,
                    id,
                    *kind,
                    Some(version),
                    None,
                    false,
                    warn,
                    cancel,
                )
                .await?;
            }
            // Game-file restriction: a Vanilla import keeps its files; the game is prepared
            // later, once preparation is available (like the CLI import).
            None if tui_mc_core::game_files::restricted() => {}
            None => {
                VanillaInstaller {
                    downloads,
                    shared: paths.data_dir.join("minecraft"),
                }
                .prepare(&store, id, false, cancel)
                .await?;
            }
        }
        mrpack::clear_pending(&store, id)?;
        Ok(report)
    }
    .await;
    match result {
        Ok(r) => Ok(tf(
            "work.prism_imported",
            &[
                ("name", &source.name),
                ("id", &id),
                ("files", &r.preview.files),
                ("mods", &r.registered_mods),
                (
                    "skipped",
                    &if r.preview.skipped_links.is_empty() {
                        String::new()
                    } else {
                        tf(
                            "work.links_skipped",
                            &[("n", &r.preview.skipped_links.len())],
                        )
                    },
                ),
            ],
        )),
        Err(e) => {
            let _ = mrpack::abandon(&store, id);
            Err(e)
        }
    }
}
