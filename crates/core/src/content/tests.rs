use super::*;
use crate::modrinth::{Dependency, Hashes, Project, ProjectSummary, SearchQuery, VersionFile};
use std::sync::Mutex;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

/// In-memory catalog. Files are placed in the verified cache so `apply`
/// never touches the network (fetch returns early for intact objects).
#[derive(Default)]
struct Fake {
    versions: Vec<Version>,
    projects: Vec<(String, String)>,
    calls: Mutex<usize>,
    /// Emulate `POST /v2/version_files/update`.
    batch: bool,
    version_lists: Mutex<usize>,
    /// Version-list lookups of this project fail with a network timeout.
    fail_versions_of: Option<String>,
}
impl ContentProvider for Fake {
    fn id(&self) -> &'static str {
        "modrinth"
    }
    async fn search(&self, _: &SearchQuery, _: &Cancellation) -> Result<Vec<ProjectSummary>> {
        Ok(Vec::new())
    }
    async fn project(&self, id: &str, _: &Cancellation) -> Result<Project> {
        *self.calls.lock().map_err(|_| Error::Cancelled)? += 1;
        self.projects
            .iter()
            .find(|(pid, slug)| pid == id || slug == id)
            .map(|(pid, slug)| project(pid, slug))
            .ok_or_else(|| Error::Invalid("not found".into()))
    }
    async fn projects(&self, ids: &[String], _: &Cancellation) -> Result<Vec<Project>> {
        Ok(self
            .projects
            .iter()
            .filter(|(pid, slug)| ids.contains(pid) || ids.contains(slug))
            .map(|(pid, slug)| project(pid, slug))
            .collect())
    }
    async fn versions(
        &self,
        id: &str,
        mc: Option<&str>,
        loaders: &[String],
        _: &Cancellation,
    ) -> Result<Vec<Version>> {
        *self.version_lists.lock().map_err(|_| Error::Cancelled)? += 1;
        if self.fail_versions_of.as_deref() == Some(id) {
            return Err(Error::Network {
                operation: "versions",
                kind: "timeout",
            });
        }
        Ok(self
            .versions
            .iter()
            .filter(|v| v.project_id == id && modrinth::compatible(v, mc, loaders))
            .cloned()
            .collect())
    }
    async fn version(&self, id: &str, _: &Cancellation) -> Result<Version> {
        self.versions
            .iter()
            .find(|v| v.id == id)
            .cloned()
            .ok_or_else(|| Error::Invalid("version not found".into()))
    }
    fn artifact(&self, file: &VersionFile, ext: &str) -> Result<Artifact> {
        modrinth::cdn_artifact(file, ext)
    }
    async fn latest_versions(
        &self,
        hashes: &[String],
        loaders: &[String],
        mc: &str,
        types: &[String],
        _: &Cancellation,
    ) -> Result<std::collections::BTreeMap<String, Version>> {
        let mut out = std::collections::BTreeMap::new();
        if !self.batch {
            return Ok(out);
        }
        for h in hashes {
            let Some(owner) = self
                .versions
                .iter()
                .find(|v| v.files.iter().any(|f| &f.hashes.sha1 == h))
            else {
                continue;
            };
            let mut c: Vec<Version> = self
                .versions
                .iter()
                .filter(|v| {
                    v.project_id == owner.project_id
                        && modrinth::compatible(v, Some(mc), loaders)
                        && types.contains(&v.version_type)
                })
                .cloned()
                .collect();
            sort_newest_first(&mut c);
            if let Some(v) = c.into_iter().next() {
                out.insert(h.clone(), v);
            }
        }
        Ok(out)
    }
}
fn project(id: &str, slug: &str) -> Project {
    Project {
        id: id.into(),
        slug: slug.into(),
        title: slug.to_uppercase(),
        description: String::new(),
        project_type: "mod".into(),
        client_side: String::new(),
        server_side: String::new(),
        downloads: 0,
        categories: Vec::new(),
        loaders: Vec::new(),
        game_versions: Vec::new(),
        license: None,
        team: String::new(),
        updated: String::new(),
    }
}

struct Env {
    _t: tempfile::TempDir,
    store: InstanceStore,
    downloads: DownloadManager,
}
fn env(loader: &str) -> std::result::Result<Env, Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let store = InstanceStore::new(t.path().join("instances"));
    store.create(&store.plan("i", None, "1.20.1")?)?;
    std::fs::write(
        t.path().join("instances/i/.prism-installation.json"),
        serde_json::to_vec(&serde_json::json!({"schema":1,"loader":{
            "kind":loader,"version":"1","stable":true,"minecraft":"1.20.1","minimum_java":17,
            "overlay":{"id":"x","type":"release"}}}))?,
    )?;
    let downloads = DownloadManager::new(t.path().join("cache"), 2)?;
    Ok(Env {
        _t: t,
        store,
        downloads,
    })
}

/// A version whose single file is placed in the cache. The bytes form a
/// minimal JAR so metadata scans work.
fn version(
    env: &Env,
    project: &str,
    id: &str,
    number: &str,
    kind: &str,
    date: &str,
    deps: Vec<Dependency>,
) -> std::result::Result<Version, Box<dyn std::error::Error>> {
    use std::io::Write;
    let mut bytes = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
        w.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
        w.write_all(format!(r#"{{"id":"{project}-mod","version":"{number}"}}"#).as_bytes())?;
        w.finish()?;
    }
    let sha1 = crate::downloads::sha1_hex(&bytes);
    env.downloads.store_bytes(&sha1, &bytes)?;
    let sha512: String = ring::digest::digest(&ring::digest::SHA512, &bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let filename = format!("{project}-{number}.jar");
    Ok(Version {
        id: id.into(),
        project_id: project.into(),
        name: project.into(),
        version_number: number.into(),
        version_type: kind.into(),
        loaders: vec!["fabric".into(), "quilt".into()],
        game_versions: vec!["1.20.1".into()],
        date_published: date.into(),
        changelog: None,
        dependencies: deps,
        files: vec![VersionFile {
            url: format!("https://cdn.modrinth.com/data/{project}/versions/{id}/{filename}"),
            filename,
            primary: true,
            size: bytes.len() as u64,
            hashes: Hashes { sha1, sha512 },
            file_type: None,
        }],
        status: None,
    })
}
fn required(project: &str, version: Option<&str>) -> Dependency {
    Dependency {
        project_id: Some(project.into()),
        version_id: version.map(Into::into),
        file_name: None,
        dependency_type: "required".into(),
    }
}
fn dep(kind: &str, project: &str) -> Dependency {
    Dependency {
        project_id: Some(project.into()),
        version_id: None,
        file_name: None,
        dependency_type: kind.into(),
    }
}
fn manager<'a>(env: &'a Env, fake: &'a Fake) -> ContentManager<'a, Fake> {
    ContentManager {
        provider: fake,
        downloads: &env.downloads,
        store: &env.store,
        kind: ContentKind::Mod,
    }
}
fn run<T>(
    f: impl std::future::Future<Output = T>,
) -> std::result::Result<T, Box<dyn std::error::Error>> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(f))
}

/// The real 2025 Modrinth graph: Iris 1.7.6+1.20.1 (release) pins Sodium
/// `ryOMVRuG` = mc1.20.1-0.5.12-beta.2-fabric; a newer Sodium release
/// (0.5.13) exists. The beta comes from Iris's exact pin, not the resolver.
fn iris_world(env: &Env) -> std::result::Result<Fake, Box<dyn std::error::Error>> {
    Ok(Fake {
        versions: vec![
            version(
                env,
                "YL57xq9U",
                "s5eFLITc",
                "1.7.6+1.20.1",
                "release",
                "2025-03-03T00:22:55.778804Z",
                vec![required("AANobbMI", Some("ryOMVRuG"))],
            )?,
            version(
                env,
                "YL57xq9U",
                "iris175",
                "1.7.5+1.20.1",
                "release",
                "2024-10-06T18:27:05Z",
                vec![required("AANobbMI", None)],
            )?,
            version(
                env,
                "AANobbMI",
                "OihdIimA",
                "mc1.20.1-0.5.13-fabric",
                "release",
                "2025-03-03T17:45:49.132919Z",
                vec![],
            )?,
            version(
                env,
                "AANobbMI",
                "ryOMVRuG",
                "mc1.20.1-0.5.12-beta.2-fabric",
                "beta",
                "2025-02-26T00:54:03.278312Z",
                vec![],
            )?,
            version(
                env,
                "AANobbMI",
                "ygf8cVZg",
                "mc1.20.1-0.5.11",
                "release",
                "2024-06-29T13:43:41.842195Z",
                vec![],
            )?,
        ],
        projects: vec![
            ("YL57xq9U".into(), "iris".into()),
            ("AANobbMI".into(), "sodium".into()),
        ],
        calls: Mutex::new(0),
        batch: false,
        version_lists: Mutex::new(0),
        fail_versions_of: None,
    })
}

#[test]
fn iris_pinned_sodium_beta_is_an_explained_exception_not_a_resolver_choice() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = run(m.plan_install("i", "iris", None, Policy::default(), &c))??;
    assert_eq!(plan.items.len(), 2);
    let sodium = &plan.items[1];
    assert_eq!(sodium.version_id, "ryOMVRuG");
    assert!(sodium.channel_exception && sodium.dependency);
    assert!(
        sodium
            .reason
            .starts_with("exact version required by IRIS (iris) 1.7.6+1.20.1 (release)"),
        "{}",
        sodium.reason
    );
    // --strict refuses rather than installing a beta.
    let strict = run(m.plan_install(
        "i",
        "iris",
        None,
        Policy {
            channel: None,
            strict: true,
            ..Policy::default()
        },
        &c,
    ))?;
    assert!(strict.is_err());
    // Without a pin (Iris 1.7.5), the release channel selects 0.5.13.
    let plan = run(m.plan_install("i", "iris", Some("1.7.5+1.20.1"), Policy::default(), &c))??;
    assert_eq!(plan.items[1].version_id, "OihdIimA");
    assert!(!plan.items[1].channel_exception);
    assert!(plan.items[0].pin, "explicit versions are pinned");
    Ok(())
}

#[test]
fn install_update_rollback_and_pinning_are_transactional() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let dir = m.dir("i");
    let plan = run(m.plan_install("i", "sodium", Some("ygf8cVZg"), Policy::default(), &c))??;
    run(m.apply("i", &plan, &c))??;
    assert!(dir.join("AANobbMI-mc1.20.1-0.5.11.jar").is_file());
    // Explicit version → pinned → update --all skips it.
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    assert!(plan.items.is_empty() && plan.skipped_pinned == ["SODIUM"]);
    m.set_pinned("i", "sodium", false)?;
    m.set_enabled("i", "sodium", false)?;
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    assert_eq!(plan.items[0].version_id, "OihdIimA");
    run(m.apply("i", &plan, &c))??;
    // The old file is gone (no duplicate JARs), the disabled state is kept.
    assert!(!dir.join("AANobbMI-mc1.20.1-0.5.11.jar.disabled").exists());
    assert!(
        dir.join("AANobbMI-mc1.20.1-0.5.13-fabric.jar.disabled")
            .is_file()
    );
    let record = m.list("i")?;
    assert_eq!(record.entries[0].history.len(), 1);
    assert!(!journal_path(&env.store.root().join("i")).exists());
    // Up to date now; beta channel would not downgrade to the older beta.
    let plan = run(m.plan_update(
        "i",
        &[],
        None,
        Policy {
            channel: Some(ChannelPolicy::Beta),
            strict: false,
            ..Policy::default()
        },
        &c,
    ))??;
    assert!(plan.items.is_empty() && plan.up_to_date.len() == 1);
    // Rollback restores 0.5.11 offline from the cache and pins it.
    let plan = m.plan_rollback("i", "sodium")?;
    run(m.apply("i", &plan, &c))??;
    let e = m.list("i")?.entries[0].clone();
    assert_eq!(
        (e.version_id.as_str(), e.pinned, e.enabled, e.history.len()),
        ("ygf8cVZg", true, false, 0)
    );
    assert!(dir.join("AANobbMI-mc1.20.1-0.5.11.jar.disabled").is_file());
    assert!(
        !dir.join("AANobbMI-mc1.20.1-0.5.13-fabric.jar.disabled")
            .exists()
    );
    assert!(
        m.plan_rollback("i", "sodium").is_err(),
        "no further history"
    );
    Ok(())
}

#[test]
fn failed_transaction_restores_files_and_record() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let dir = m.dir("i");
    let plan = run(m.plan_install("i", "sodium", Some("ygf8cVZg"), Policy::default(), &c))??;
    run(m.apply("i", &plan, &c))??;
    m.set_pinned("i", "sodium", false)?;
    let before = std::fs::read(dir.join(".prism-mods.json"))?;
    // An unmanaged file occupies the new name: the update must fail after
    // moving the old file aside, and roll everything back.
    std::fs::write(
        dir.join("AANobbMI-mc1.20.1-0.5.13-fabric.jar"),
        b"user file",
    )?;
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    assert!(run(m.apply("i", &plan, &c))?.is_err());
    assert_eq!(std::fs::read(dir.join(".prism-mods.json"))?, before);
    assert!(dir.join("AANobbMI-mc1.20.1-0.5.11.jar").is_file());
    assert_eq!(
        std::fs::read(dir.join("AANobbMI-mc1.20.1-0.5.13-fabric.jar"))?,
        b"user file"
    );
    assert!(!journal_path(&env.store.root().join("i")).exists());
    Ok(())
}

#[test]
fn interrupted_transaction_is_rolled_back_on_next_operation() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let root = env.store.root().join("i");
    let dir = m.dir("i");
    let plan = run(m.plan_install("i", "sodium", Some("ygf8cVZg"), Policy::default(), &c))??;
    run(m.apply("i", &plan, &c))??;
    let before = m.list("i")?;
    // Simulate a crash mid-update: journal written, old file moved aside,
    // new file and new record written, journal never removed.
    let old = "AANobbMI-mc1.20.1-0.5.11.jar";
    std::fs::create_dir_all(backup_dir(&root))?;
    std::fs::rename(dir.join(old), backup_dir(&root).join(old))?;
    std::fs::write(dir.join("new.jar"), b"partial")?;
    let print = files::fingerprint(&dir.join("new.jar"), &c)?;
    files::json(
        &journal_path(&root),
        &Journal {
            schema: 1,
            kind: ContentKind::Mod,
            instance: "i".into(),
            previous: before.clone(),
            previous_existed: true,
            moved: vec![old.into()],
            added: vec![AddedFile {
                name: "new.jar".into(),
                sha1: print.sha1,
                size: print.size,
            }],
        },
    )?;
    files::json(&dir.join(".prism-mods.json"), &ContentRecord::default())?;
    // Any locked operation recovers first.
    m.set_pinned("i", "sodium", false)?;
    assert!(dir.join(old).is_file() && !dir.join("new.jar").exists());
    assert_eq!(m.list("i")?.entries.len(), 1);
    assert!(!journal_path(&root).exists() && !backup_dir(&root).exists());
    Ok(())
}

#[test]
fn reverse_dependencies_guard_removal_and_prune_only_orphans() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let dir = m.dir("i");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("unmanaged.jar"), b"user")?;
    let plan = approved(run(m.plan_install(
        "i",
        "iris",
        None,
        Policy::default(),
        &c,
    ))??);
    run(m.apply("i", &plan, &c))??;
    let err = run(m.remove("i", "sodium", false, false, &c))?
        .err()
        .ok_or("expected refusal")?;
    assert!(err.to_string().contains("required by"), "{err}");
    let report = run(m.remove("i", "iris", false, true, &c))??;
    assert_eq!(
        report.removed.len(),
        2,
        "orphaned automatic dependency pruned"
    );
    assert!(m.list("i")?.entries.is_empty());
    assert!(
        dir.join("unmanaged.jar").is_file(),
        "unmanaged files are never touched"
    );
    Ok(())
}

#[test]
fn incompatibilities_conflicting_pins_and_installed_pin_mismatch() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "OPTIFAB0",
        "of1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![dep("incompatible", "AANobbMI")],
    )?);
    fake.versions.push(version(
        &env,
        "PINAAAA0",
        "p1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![
            required("AANobbMI", Some("ygf8cVZg")),
            required("YL57xq9U", None),
        ],
    )?);
    fake.projects.push(("OPTIFAB0".into(), "optifab".into()));
    fake.projects.push(("PINAAAA0".into(), "pinner".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    // pinner pins Sodium 0.5.11 but its Iris dependency pins the beta.
    let err = run(m.plan_install("i", "pinner", None, Policy::default(), &c))?
        .err()
        .ok_or("expected conflict")?;
    assert!(is_conflict(&err), "{err}");
    let plan = run(m.plan_install("i", "sodium", None, Policy::default(), &c))??;
    run(m.apply("i", &plan, &c))??;
    // optifab declares Sodium incompatible.
    assert!(run(m.plan_install("i", "optifab", None, Policy::default(), &c))?.is_err());
    // Iris pins the beta but 0.5.13 is installed: kept, reported; strict refuses.
    let plan = run(m.plan_install("i", "iris", None, Policy::default(), &c))??;
    assert_eq!(plan.items.len(), 1);
    assert!(
        plan.notes.iter().any(|n| n.contains("is kept")),
        "{:?}",
        plan.notes
    );
    assert!(
        run(m.plan_install(
            "i",
            "iris",
            None,
            Policy {
                channel: None,
                strict: true,
                ..Policy::default()
            },
            &c
        ))?
        .is_err()
    );
    Ok(())
}

#[test]
fn channel_policies_and_deterministic_dates() {
    assert!(ChannelPolicy::Release.allows("release") && !ChannelPolicy::Release.allows("beta"));
    assert!(ChannelPolicy::Beta.allows("beta") && !ChannelPolicy::Beta.allows("alpha"));
    assert!(ChannelPolicy::Alpha.allows("alpha") && !ChannelPolicy::Alpha.allows("unknown"));
    // Plain string order would put "...55Z" after "...55.7Z".
    assert_eq!(
        compare_dates("2025-01-01T00:00:55.7Z", "2025-01-01T00:00:55Z"),
        Ordering::Greater
    );
    assert_eq!(
        compare_dates("2025-01-01T00:00:55.700Z", "2025-01-01T00:00:55.7Z"),
        Ordering::Equal
    );
}

#[test]
fn dev5_records_migrate_and_vanilla_is_refused() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let dir = m.dir("i");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join(".prism-mods.json"),
        r#"{"schema":1,"mods":[{"provider":"modrinth","project_id":"AANobbMI","slug":"sodium","version_id":"v","version_number":"1","filename":"s.jar","sha1":"","sha512":"","size":1,"enabled":true,"dependency":false}]}"#,
    )?;
    std::fs::write(dir.join("s.jar"), b"x")?;
    let r = m.list("i")?;
    assert_eq!(r.entries[0].slug, "sodium");
    assert!(!r.entries[0].dependencies_known);
    m.set_enabled("i", "sodium", false)?;
    let text = std::fs::read_to_string(dir.join(".prism-mods.json"))?;
    assert!(text.contains("\"schema\":2") && text.contains("\"entries\""));
    // Future schema refused, file untouched.
    std::fs::write(dir.join(".prism-mods.json"), r#"{"schema":9,"entries":[]}"#)?;
    assert!(m.list("i").is_err());
    let vanilla = self::env("fabric")?;
    std::fs::remove_file(vanilla.store.root().join("i/.prism-installation.json"))?;
    assert!(target(&vanilla.store, "i", ContentKind::Mod).is_err());
    assert!(target(&vanilla.store, "../x", ContentKind::Mod).is_err());
    Ok(())
}

#[test]
fn audit_reports_missing_modified_unmanaged_and_duplicates() -> TestResult {
    let env = env("quilt")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = approved(run(m.plan_install(
        "i",
        "iris",
        None,
        Policy::default(),
        &c,
    ))??);
    assert_eq!(
        m.target("i")?.loaders,
        ["quilt", "fabric"],
        "Quilt accepts Fabric builds"
    );
    run(m.apply("i", &plan, &c))??;
    let dir = m.dir("i");
    std::fs::write(dir.join("YL57xq9U-1.7.6+1.20.1.jar"), b"tampered")?;
    std::fs::remove_file(dir.join("AANobbMI-mc1.20.1-0.5.12-beta.2-fabric.jar"))?;
    std::fs::copy(
        env.downloads
            .object_path(&fake.versions[3].files[0].hashes.sha1)?,
        dir.join("copy-a.jar"),
    )?;
    std::fs::copy(
        env.downloads
            .object_path(&fake.versions[2].files[0].hashes.sha1)?,
        dir.join("copy-b.jar"),
    )?;
    let audit = m.audit("i", true, &c)?;
    let states: Vec<_> = audit.managed.iter().map(|a| a.state).collect();
    assert!(states.contains(&AuditState::Modified) && states.contains(&AuditState::Missing));
    assert_eq!(audit.unmanaged.len(), 2);
    assert_eq!(audit.duplicates.len(), 1, "{:?}", audit.duplicates);
    // Adoption by hash registers the unmanaged copy without moving it.
    let adopted = run(m.adopt("i", &[("copy-b.jar".into(), fake.versions[2].clone())], &c))??;
    assert!(
        adopted.is_empty(),
        "sodium is already managed, so adoption is refused"
    );
    Ok(())
}

/// Live dev.6 finding: `update --all` proposed Sodium 0.5.13 although the
/// installed Iris 1.7.6 requires exactly 0.5.12-beta.2.
#[test]
fn updates_hold_dependencies_pinned_by_installed_dependents() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = approved(run(m.plan_install(
        "i",
        "iris",
        None,
        Policy::default(),
        &c,
    ))??);
    run(m.apply("i", &plan, &c))??;
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    assert!(plan.items.is_empty(), "{:?}", plan.items);
    assert!(
        plan.notes.iter().any(|n| n.contains("held at")),
        "{:?}",
        plan.notes
    );
    // An explicit version is honoured, with the conflict reported.
    let plan = run(m.plan_update(
        "i",
        &["sodium".into()],
        Some("OihdIimA"),
        Policy::default(),
        &c,
    ))??;
    assert_eq!(plan.items.len(), 1);
    assert!(plan.notes.iter().any(|n| n.contains("overridden")));
    Ok(())
}

/// Live dev.6 finding (Fabulously Optimized): records from a modpack carry no
/// dependency data, so update --all queued Sodium 0.5.13 before learning that
/// the newer Indium pins the installed 0.5.11. The Sodium update is dropped.
#[test]
fn later_exact_pins_drop_conflicting_queued_updates() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "INDIUM00",
        "ind1",
        "1.0.35",
        "release",
        "2024-01-01T00:00:00Z",
        vec![],
    )?);
    fake.versions.push(version(
        &env,
        "INDIUM00",
        "ind2",
        "1.0.36",
        "release",
        "2024-07-01T00:00:00Z",
        vec![required("AANobbMI", Some("ygf8cVZg"))],
    )?);
    fake.projects.push(("INDIUM00".into(), "indium".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    for (p, v) in [("sodium", "ygf8cVZg"), ("indium", "ind1")] {
        let plan = run(m.plan_install("i", p, Some(v), Policy::default(), &c))??;
        run(m.apply("i", &plan, &c))??;
        m.set_pinned("i", p, false)?;
    }
    // Simulate modpack-origin records (no dependency information).
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    let ids: Vec<&str> = plan.items.iter().map(|i| i.version_id.as_str()).collect();
    assert_eq!(ids, ["ind2"], "{:?} {:?}", ids, plan.notes);
    assert!(plan.notes.iter().any(|n| n.contains("stays at")));
    // Installed Sodium older than the pin: the queued update is retargeted.
    let mut r = m.list("i")?;
    if let Some(e) = r.entries.iter_mut().find(|e| e.slug == "sodium") {
        e.version_id = "older".into();
    }
    write_record(&env.store, "i", ContentKind::Mod, &r)?;
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    let sodium = plan
        .items
        .iter()
        .find(|i| i.project_id == "AANobbMI")
        .ok_or("sodium")?;
    assert_eq!(sodium.version_id, "ygf8cVZg", "{:?}", plan.notes);
    assert!(plan.notes.iter().any(|n| n.contains("instead of")));
    Ok(())
}

/// Live dev.6 finding (Cobblemon pack): one installed beta-only mod made
/// `update --all` fail for every other mod. It is now kept with a note.
#[test]
fn update_all_keeps_entries_without_channel_builds() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "BETAONLY",
        "b1",
        "0.1-beta",
        "beta",
        "2024-01-01T00:00:00Z",
        vec![],
    )?);
    fake.projects.push(("BETAONLY".into(), "betaonly".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    for (p, v) in [("betaonly", "b1"), ("sodium", "ygf8cVZg")] {
        let plan = run(m.plan_install("i", p, Some(v), Policy::default(), &c))??;
        run(m.apply("i", &plan, &c))??;
        m.set_pinned("i", p, false)?;
    }
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    assert_eq!(plan.items.len(), 1, "sodium still updates");
    assert!(
        plan.notes.iter().any(|n| n.contains("kept at 0.1-beta")),
        "{:?}",
        plan.notes
    );
    Ok(())
}

#[test]
fn batched_update_check_matches_per_project_results_with_fewer_requests() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "LITHIUM0",
        "l1",
        "0.11.1",
        "release",
        "2024-01-01T00:00:00Z",
        vec![],
    )?);
    fake.versions.push(version(
        &env,
        "LITHIUM0",
        "l2",
        "0.11.2",
        "release",
        "2024-06-01T00:00:00Z",
        vec![],
    )?);
    fake.projects.push(("LITHIUM0".into(), "lithium".into()));
    let c = Cancellation::default();
    let install = |m: &ContentManager<'_, Fake>| -> TestResult {
        for (p, v) in [("lithium", "l1"), ("sodium", "ygf8cVZg")] {
            let plan = run(m.plan_install("i", p, Some(v), Policy::default(), &c))??;
            run(m.apply("i", &plan, &c))??;
            m.set_pinned("i", p, false)?;
        }
        Ok(())
    };
    let m = manager(&env, &fake);
    install(&m)?;
    let before = *fake.version_lists.lock().map_err(|_| "lock")?;
    let slow = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    let per_project = *fake.version_lists.lock().map_err(|_| "lock")? - before;
    let env2 = self::env("fabric")?;
    let mut fake2 = iris_world(&env2)?;
    fake2.versions.extend(fake.versions[5..].iter().cloned());
    fake2.projects = fake.projects.clone();
    fake2.batch = true;
    // Same cached files: reuse the first environment's store and cache.
    let m2 = ContentManager {
        provider: &fake2,
        downloads: &env.downloads,
        store: &env.store,
        kind: ContentKind::Mod,
    };
    let before = *fake2.version_lists.lock().map_err(|_| "lock")?;
    let fast = run(m2.plan_update("i", &[], None, Policy::default(), &c))??;
    let batched = *fake2.version_lists.lock().map_err(|_| "lock")? - before;
    let ids = |p: &Plan| {
        p.items
            .iter()
            .map(|i| i.version_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&slow), ids(&fast));
    assert_eq!(ids(&fast), ["OihdIimA", "l2"]);
    assert!(
        batched < per_project,
        "batched {batched} vs per-project {per_project}"
    );
    Ok(())
}

/// Live dev.7 finding (Prism import): imported entries have no publication
/// date, so update --all proposed Fabric API 0.167.0 → 0.166.2. Dates are now
/// fetched first and automatic downgrades are refused.
#[test]
fn undated_entries_are_never_downgraded_automatically() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "FAPI0000",
        "f-old",
        "0.166.2",
        "release",
        "2025-01-01T00:00:00Z",
        vec![],
    )?);
    fake.versions.push(version(
        &env,
        "FAPI0000",
        "f-new",
        "0.167.0",
        "beta",
        "2025-02-01T00:00:00Z",
        vec![],
    )?);
    fake.projects.push(("FAPI0000".into(), "fabric-api".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = run(m.plan_install("i", "fabric-api", Some("f-new"), Policy::default(), &c))??;
    run(m.apply("i", &plan, &c))??;
    m.set_pinned("i", "fabric-api", false)?;
    let mut r = m.list("i")?;
    r.entries[0].date_published.clear(); // as written by an import
    write_record(&env.store, "i", ContentKind::Mod, &r)?;
    let plan = run(m.plan_update("i", &[], None, Policy::default(), &c))??;
    assert!(
        plan.items.is_empty(),
        "{:?}",
        plan.items
            .iter()
            .map(|i| &i.version_number)
            .collect::<Vec<_>>()
    );
    assert!(plan.up_to_date.iter().any(|u| u.contains("no newer")));
    Ok(())
}

/// dev.7 review finding (high): a collided add was journaled before it was
/// written, so rollback deleted the user's identical pre-existing file.
#[test]
fn collisions_never_delete_the_users_identical_file() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let dir = m.dir("i");
    std::fs::create_dir_all(&dir)?;
    // The user already has the exact same bytes under the planned name.
    let v = &fake.versions[4];
    let cached = env.downloads.object_path(&v.files[0].hashes.sha1)?;
    std::fs::copy(&cached, dir.join(&v.files[0].filename))?;
    let plan = run(m.plan_install("i", "sodium", Some("ygf8cVZg"), Policy::default(), &c))??;
    assert!(run(m.apply("i", &plan, &c))?.is_err());
    assert!(
        dir.join(&v.files[0].filename).is_file(),
        "the user's file survives"
    );
    // Importing a file that already sits in mods/ under its own name.
    let local = dir.join("mine.jar");
    std::fs::copy(&cached, &local)?;
    assert!(
        run(install_local(
            &env.store,
            &env.downloads,
            "i",
            ContentKind::Mod,
            &local,
            &c
        ))?
        .is_err()
    );
    assert!(
        local.is_file(),
        "importing a file onto itself never deletes it"
    );
    assert!(m.list("i")?.entries.is_empty());
    Ok(())
}

/// The test approves every pre-release exception the plan proposes.
fn approved(mut plan: Plan) -> Plan {
    plan.approve_all();
    plan
}
fn kinds(err: &crate::Error) -> Vec<ConflictKind> {
    match err {
        crate::Error::Conflicts(r) => r.diagnostics.iter().map(|d| d.kind).collect(),
        _ => Vec::new(),
    }
}
fn is_conflict(err: &crate::Error) -> bool {
    kinds(err).iter().any(|k| {
        matches!(
            k,
            ConflictKind::ConflictingPins
                | ConflictKind::UserPinConflict
                | ConflictKind::DeclaredIncompatible
                | ConflictKind::InstalledIncompatible
        )
    })
}
fn batch(v: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
    v.iter()
        .map(|(p, x)| ((*p).to_owned(), x.map(str::to_owned)))
        .collect()
}

/// dev.8: one shared graph for a whole selection — Iris and a second mod
/// both needing Sodium resolve to one Sodium item, one transaction.
#[test]
fn batch_shares_dependencies_and_installs_in_one_transaction() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "EXTRA000",
        "e1",
        "1.0",
        "release",
        "2025-01-01T00:00:00Z",
        vec![required("AANobbMI", None)],
    )?);
    fake.versions.push(version(
        &env,
        "LITHIUM0",
        "l1",
        "0.11",
        "release",
        "2025-01-01T00:00:00Z",
        vec![],
    )?);
    fake.projects
        .push(("EXTRA000".into(), "sodium-extra".into()));
    fake.projects.push(("LITHIUM0".into(), "lithium".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let dir = m.dir("i");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("user.jar"), b"user mod")?;
    let plan = run(m.plan_install_many(
        "i",
        &batch(&[
            ("iris", None),
            ("sodium-extra", None),
            ("lithium", None),
            ("iris", None),
        ]),
        Policy::default(),
        &c,
    ))??;
    let projects: Vec<&str> = plan.items.iter().map(|i| i.project_id.as_str()).collect();
    assert_eq!(
        projects.iter().filter(|p| **p == "AANobbMI").count(),
        1,
        "Sodium deduplicated: {projects:?}"
    );
    assert_eq!(plan.items.len(), 4);
    let sodium = plan
        .items
        .iter()
        .find(|i| i.project_id == "AANobbMI")
        .ok_or("sodium")?;
    assert_eq!(
        sodium.version_id, "ryOMVRuG",
        "Iris's exact pin wins and is explained"
    );
    assert!(
        sodium.channel_exception && sodium.required_by.len() == 2,
        "{:?}",
        sodium.required_by
    );
    assert_eq!(
        (plan.download_files, plan.download_bytes),
        (4, plan.items.iter().map(|i| i.file.size).sum())
    );
    // The beta Sodium that Iris pins is an exception: listed, required by
    // both dependents, and refused until this exact plan is approved.
    let pending: Vec<&str> = plan
        .pending_exceptions()
        .iter()
        .map(|i| i.project_id.as_str())
        .collect();
    assert_eq!(pending, ["AANobbMI"]);
    let refused = run(m.apply("i", &plan, &c))?
        .err()
        .ok_or("needs approval")?;
    assert_eq!(
        explain(&refused).problem,
        Problem::ApprovalRequired,
        "{refused}"
    );
    assert!(
        m.list("i")?.entries.is_empty(),
        "nothing installed without approval"
    );
    // An approval is bound to the plan: changing a resolved version voids it.
    let mut plan = plan;
    plan.approve_all();
    let mut tampered = plan.clone();
    if let Some(i) = tampered
        .items
        .iter_mut()
        .find(|i| i.project_id == "LITHIUM0")
    {
        i.version_id = "other".into();
    }
    assert!(
        tampered.check_approved().is_err(),
        "a changed plan needs a new approval"
    );
    assert!(plan.check_approved().is_ok());
    run(m.apply("i", &plan, &c))??;
    assert_eq!(m.list("i")?.entries.len(), 4);
    assert!(
        dir.join("user.jar").is_file(),
        "user-installed mods preserved"
    );
    // Already-installed selections are skipped, not errors.
    let again = run(m.plan_install_many(
        "i",
        &batch(&[("iris", None), ("lithium", None)]),
        Policy::default(),
        &c,
    ))??;
    assert!(again.items.is_empty() && again.already_installed.len() == 2);
    Ok(())
}

#[test]
fn batch_conflicts_duplicates_and_mixed_channels_are_explained() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "PINAAAA0",
        "p1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![required("AANobbMI", Some("ygf8cVZg"))],
    )?);
    fake.versions.push(version(
        &env,
        "BETAONLY",
        "b1",
        "0.1-beta",
        "beta",
        "2024-01-01T00:00:00Z",
        vec![],
    )?);
    fake.versions.push(version(
        &env,
        "NEEDSBE0",
        "n1",
        "2",
        "release",
        "2025-01-01T00:00:00Z",
        vec![required("BETAONLY", None)],
    )?);
    fake.projects.push(("PINAAAA0".into(), "pinner".into()));
    fake.projects.push(("BETAONLY".into(), "betaonly".into()));
    fake.projects.push(("NEEDSBE0".into(), "needsbeta".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    // Iris pins Sodium beta, pinner pins Sodium 0.5.11: refused as a whole.
    let err = run(m.plan_install_many(
        "i",
        &batch(&[("iris", None), ("pinner", None)]),
        Policy::default(),
        &c,
    ))?
    .err()
    .ok_or("conflict")?;
    assert!(is_conflict(&err), "{err}");
    assert_eq!(explain(&err).problem, Problem::DependencyConflict, "{err}");
    let err = run(m.plan_install_many(
        "i",
        &batch(&[("iris", None), ("no-such-mod", None)]),
        Policy::default(),
        &c,
    ))?
    .err()
    .ok_or("unknown")?;
    assert!(err.to_string().contains("not found"), "{err}");
    assert_eq!(explain(&err).problem, Problem::NotFound);
    // Same project twice with different versions.
    assert!(
        run(m.plan_install_many(
            "i",
            &batch(&[("sodium", Some("ygf8cVZg")), ("AANobbMI", Some("OihdIimA"))]),
            Policy::default(),
            &c
        ))?
        .is_err()
    );
    // Strict Release: an unpinned beta-only project is refused, named, and
    // every independent restriction is reported together (both the selected
    // beta-only project and the beta-only dependency of another one).
    let strict = || Policy {
        channel: Some(ChannelPolicy::Release),
        ..Policy::default()
    };
    let err = run(m.plan_install_many(
        "i",
        &batch(&[("betaonly", None), ("sodium", None), ("needsbeta", None)]),
        strict(),
        &c,
    ))?
    .err()
    .ok_or("refused")?;
    assert_eq!(kinds(&err), [ConflictKind::ChannelRestricted], "{err}");
    let crate::Error::Conflicts(report) = &err else {
        return Err("typed report".into());
    };
    assert!(report.complete, "nothing stopped discovery");
    let d = &report.diagnostics[0];
    assert_eq!(d.project, "BETAONLY (betaonly)");
    assert_eq!(d.available_channels, ["beta"]);
    assert!(
        err.to_string()
            .contains("BETAONLY (betaonly) has only beta builds"),
        "{err}"
    );
    let ex = explain(&err);
    assert_eq!(ex.problem, Problem::ChannelExcluded);
    assert!(ex.advice.iter().any(|a| a.contains("Prefer Release")));
    // The dependency case names the selected project needing it.
    let err = run(m.plan_install_many("i", &batch(&[("needsbeta", None)]), strict(), &c))?
        .err()
        .ok_or("dependency refused")?;
    assert!(
        err.to_string().contains(
            "BETAONLY (betaonly) (required by NEEDSBETA (needsbeta) 2 (release)) has only beta builds"
        ),
        "{err}"
    );
    assert!(explain(&err).advice[0].contains("required dependency"));
    // Prefer Release (the default): the same selection plans, with the
    // beta proposed as one exception needing approval; release builds of
    // the other projects are kept.
    let plan = run(m.plan_install_many(
        "i",
        &batch(&[("betaonly", None), ("sodium", None), ("needsbeta", None)]),
        Policy::default(),
        &c,
    ))??;
    assert_eq!(plan.channel, ChannelPolicy::PreferRelease);
    let pending: Vec<&str> = plan
        .pending_exceptions()
        .iter()
        .map(|i| i.project_id.as_str())
        .collect();
    assert_eq!(pending, ["BETAONLY"], "one exception, shared by both needs");
    assert!(
        plan.items
            .iter()
            .filter(|i| i.project_id != "BETAONLY")
            .all(|i| i.version_type == "release" && i.approval == Approval::NotNeeded)
    );
    // A one-time exception approves just that project under Strict Release.
    let plan = run(m.plan_install_many(
        "i",
        &batch(&[("needsbeta", None)]),
        Policy {
            allow: vec![Allowance::parse("betaonly")?],
            ..strict()
        },
        &c,
    ))??;
    let beta = plan
        .items
        .iter()
        .find(|i| i.project_id == "BETAONLY")
        .ok_or("beta")?;
    assert_eq!(beta.approval, Approval::Allowance);
    assert!(plan.unapproved().is_empty());
    // A persistent rule does the same, only once explicitly recorded.
    let mut r = m.list("i")?;
    r.rules.insert(
        "BETAONLY".into(),
        Rule {
            channel: ChannelPolicy::Beta,
            version: None,
        },
    );
    write_record(&env.store, "i", ContentKind::Mod, &r)?;
    let plan = run(m.plan_install_many("i", &batch(&[("needsbeta", None)]), strict(), &c))??;
    assert!(plan.items.iter().any(|i| i.approval == Approval::Rule));
    r.rules.clear();
    write_record(&env.store, "i", ContentKind::Mod, &r)?;
    let plan = run(m.plan_install_many(
        "i",
        &batch(&[("betaonly", Some("b1")), ("sodium", None)]),
        Policy::default(),
        &c,
    ))??;
    assert_eq!(plan.items.len(), 2);
    assert!(plan.items.iter().any(|i| i.version_type == "beta" && i.pin));
    Ok(())
}

#[test]
fn cancelled_or_failed_batches_leave_existing_content_untouched() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "LITHIUM0",
        "l1",
        "0.11",
        "release",
        "2025-01-01T00:00:00Z",
        vec![],
    )?);
    fake.projects.push(("LITHIUM0".into(), "lithium".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = run(m.plan_install_many("i", &batch(&[("lithium", None)]), Policy::default(), &c))??;
    run(m.apply("i", &plan, &c))??;
    let before = std::fs::read(m.dir("i").join(".prism-mods.json"))?;
    let plan = approved(run(m.plan_install_many(
        "i",
        &batch(&[("iris", None)]),
        Policy::default(),
        &c,
    ))??);
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(matches!(
        run(m.apply("i", &plan, &cancelled))?,
        Err(Error::Cancelled)
    ));
    assert_eq!(std::fs::read(m.dir("i").join(".prism-mods.json"))?, before);
    // A collision halfway: nothing of the batch remains, lithium intact.
    std::fs::write(m.dir("i").join(&plan.items[1].file.filename), b"occupied")?;
    assert!(run(m.apply("i", &plan, &c))?.is_err());
    assert_eq!(std::fs::read(m.dir("i").join(".prism-mods.json"))?, before);
    assert!(
        !m.dir("i").join(&plan.items[0].file.filename).exists(),
        "no partial batch"
    );
    assert_eq!(
        std::fs::read(m.dir("i").join(&plan.items[1].file.filename))?,
        b"occupied"
    );
    Ok(())
}

/// dev.9 review: [iris, sodium] together must behave like installing Iris
/// alone — Iris's exact Sodium pin wins over "newest Sodium".
#[test]
fn batch_honours_a_pin_on_another_selected_project() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let alone = run(m.plan_install_many("i", &batch(&[("iris", None)]), Policy::default(), &c))??;
    let pinned = alone
        .items
        .iter()
        .find(|i| i.project_id == "AANobbMI")
        .ok_or("sodium")?
        .version_id
        .clone();
    for order in [
        [("iris", None), ("sodium", None)],
        [("sodium", None), ("iris", None)],
    ] {
        let plan = run(m.plan_install_many("i", &batch(&order), Policy::default(), &c))??;
        let sodium = plan
            .items
            .iter()
            .filter(|i| i.project_id == "AANobbMI")
            .collect::<Vec<_>>();
        assert_eq!(sodium.len(), 1);
        assert_eq!(sodium[0].version_id, pinned, "{order:?}");
    }
    // An exact version the user chose is never overridden: that conflict is refused.
    assert_ne!(
        pinned, "OihdIimA",
        "fixture: the user's choice differs from Iris's pin"
    );
    let err = run(m.plan_install_many(
        "i",
        &batch(&[("sodium", Some("OihdIimA")), ("iris", None)]),
        Policy::default(),
        &c,
    ))?
    .err()
    .ok_or("refused")?;
    assert!(is_conflict(&err), "{err}");
    Ok(())
}

#[test]
fn errors_are_classified_by_variant_and_planner_wording() {
    use crate::Error as E;
    for (e, p) in [
        (
            E::Network {
                operation: "x",
                kind: "timeout",
            },
            Problem::Timeout,
        ),
        (
            E::Network {
                operation: "x",
                kind: "connection",
            },
            Problem::Connection,
        ),
        (
            E::Network {
                operation: "x",
                kind: "transport",
            },
            Problem::Network,
        ),
        (E::Http { status: 429 }, Problem::RateLimited),
        (E::Http { status: 404 }, Problem::Unavailable),
        (E::Http { status: 503 }, Problem::ServiceError),
        (E::Http { status: 418 }, Problem::Http),
        (
            E::Unsupported("provider returned a version of a different project"),
            Problem::InvalidResponse,
        ),
        (E::Busy { path: "l".into() }, Problem::Busy),
        (E::Cancelled, Problem::Cancelled),
        (
            E::Invalid("content changed since this plan was made; plan again".into()),
            Problem::StalePlan,
        ),
        (E::Invalid("something new".into()), Problem::Other),
        (
            E::Partial {
                applied: vec!["mod".into()],
                failed: Box::new(E::Http { status: 429 }),
            },
            Problem::RateLimited,
        ),
    ] {
        let ex = explain(&e);
        assert_eq!(ex.problem, p, "{e}");
        assert!(!ex.advice.is_empty() && !ex.summary.is_empty());
    }
    // Typed planner reports: the category comes from the diagnostic kind,
    // a provider failure keeps its own category, and an incomplete report
    // says so.
    let report = |d: Diagnostic, complete: bool| {
        E::Conflicts(Box::new(
            ConflictReport {
                instance: "i".into(),
                kind: ContentKind::Mod,
                policy: ChannelPolicy::PreferRelease,
                minecraft: "26.3".into(),
                loaders: vec!["fabric".into()],
                diagnostics: vec![d],
                complete,
                unexplored: Vec::new(),
            }
            .finish(),
        ))
    };
    for (k, p) in [
        (ConflictKind::NoCompatibleVersion, Problem::Incompatible),
        (ConflictKind::ChannelRestricted, Problem::ChannelExcluded),
        (ConflictKind::ConflictingPins, Problem::DependencyConflict),
        (
            ConflictKind::InstalledIncompatible,
            Problem::DependencyConflict,
        ),
        (ConflictKind::MissingDependency, Problem::NotFound),
        (ConflictKind::FileCollision, Problem::DependencyConflict),
    ] {
        assert_eq!(
            explain(&report(Diagnostic::new(k, "X", "d"), true)).problem,
            p
        );
    }
    let timeout = super::diagnostics::from_provider(
        &E::Network {
            operation: "x",
            kind: "timeout",
        },
        "X",
        None,
    );
    let e = report(timeout, true);
    assert_eq!(explain(&e).problem, Problem::Timeout);
    let crate::Error::Conflicts(r) = &e else {
        panic!("report")
    };
    assert!(
        !r.complete,
        "a provider failure marks the report incomplete"
    );
    assert!(e.to_string().contains("other problems may exist"));
    let missing =
        super::diagnostics::from_provider(&E::Http { status: 404 }, "Y", Some("Z 1".into()));
    assert_eq!(missing.kind, ConflictKind::MissingDependency);
    // Whole-word id replacement only.
    let names = vec![("AANobbMI".to_owned(), "Sodium (sodium)".to_owned())];
    assert_eq!(
        super::name_ids("AANobbMI needs XAANobbMI and AANobbMI.", &names),
        "Sodium (sodium) needs XAANobbMI and Sodium (sodium)."
    );
}

/// The owner's 26.3 Fabric case, as a deterministic fixture (same graph
/// shape on the fixture's Minecraft version): JEI has a release that
/// requires MezzConfig, which has only beta builds; Sodium is a release.
fn jei_world(env: &Env) -> std::result::Result<Fake, Box<dyn std::error::Error>> {
    let mut f = Fake::default();
    f.versions.push(version(
        env,
        "JEIJEIJE",
        "jei31",
        "31.14.0.72",
        "release",
        "2025-06-01T00:00:00Z",
        vec![required("MEZZCONF", None), dep("optional", "MEZZGUI0")],
    )?);
    f.versions.push(version(
        env,
        "MEZZCONF",
        "mz071",
        "0.7.1",
        "beta",
        "2025-05-01T00:00:00Z",
        vec![],
    )?);
    f.versions.push(version(
        env,
        "MEZZCONF",
        "mz070",
        "0.7.0",
        "alpha",
        "2025-04-01T00:00:00Z",
        vec![],
    )?);
    f.versions.push(version(
        env,
        "AANobbMI",
        "sod093",
        "mc-0.9.3",
        "release",
        "2025-06-01T00:00:00Z",
        vec![],
    )?);
    f.projects.push(("JEIJEIJE".into(), "jei".into()));
    f.projects.push(("MEZZCONF".into(), "mezzconfig".into()));
    f.projects.push(("MEZZGUI0".into(), "mezzconfiggui".into()));
    f.projects.push(("AANobbMI".into(), "sodium".into()));
    Ok(f)
}

#[test]
fn prefer_release_proposes_the_least_experimental_dependency_for_one_approval() -> TestResult {
    let env = env("fabric")?;
    let fake = jei_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let selection = batch(&[("jei", None), ("sodium", None)]);
    // Strict Release: blocked, and the report names the dependency, the
    // project needing it and the channels that exist.
    let strict = Policy {
        channel: Some(ChannelPolicy::Release),
        ..Policy::default()
    };
    let err = run(m.plan_install_many("i", &selection, strict.clone(), &c))?
        .err()
        .ok_or("strict refuses")?;
    let crate::Error::Conflicts(r) = &err else {
        return Err("typed".into());
    };
    let d = &r.diagnostics[0];
    assert_eq!(
        (d.kind, d.project.as_str()),
        (ConflictKind::ChannelRestricted, "MEZZCONFIG (mezzconfig)")
    );
    assert!(
        d.required_by.as_deref().is_some_and(|b| b.contains("JEI")),
        "{d:?}"
    );
    assert_eq!(d.available_channels, ["alpha", "beta"]);
    // Prefer Release: one plan; JEI and Sodium are releases, MezzConfig is
    // the beta (not the alpha), flagged, explained and needing approval.
    let mut plan = run(m.plan_install_many("i", &selection, Policy::default(), &c))??;
    assert_eq!(plan.items.len(), 3);
    let mezz = plan
        .items
        .iter()
        .find(|i| i.project_id == "MEZZCONF")
        .ok_or("mezz")?;
    assert_eq!(
        (mezz.version_id.as_str(), mezz.approval),
        ("mz071", Approval::Required)
    );
    assert!(
        mezz.reason.contains("no release build exists") && mezz.reason.contains("JEI"),
        "{}",
        mezz.reason
    );
    assert!(
        plan.items
            .iter()
            .filter(|i| i.project_id != "MEZZCONF")
            .all(|i| i.version_type == "release" && i.approval == Approval::NotNeeded)
    );
    assert_eq!(plan.prereleases().len(), 1);
    // Applying needs the approval; one approval of the whole plan suffices.
    assert!(run(m.apply("i", &plan, &c))?.is_err());
    assert!(m.list("i")?.entries.is_empty());
    plan.approve_all();
    run(m.apply("i", &plan, &c))??;
    assert_eq!(m.list("i")?.entries.len(), 3);
    // A one-time approval never becomes a persistent rule.
    assert!(m.list("i")?.rules.is_empty());
    Ok(())
}

#[test]
fn one_beta_only_project_among_many_does_not_block_the_others() -> TestResult {
    let env = env("fabric")?;
    let mut fake = Fake::default();
    let mut selection = Vec::new();
    for n in 0..23 {
        let id = format!("REL{n:05}");
        fake.versions.push(version(
            &env,
            &id,
            &format!("r{n}"),
            "1.0",
            "release",
            "2025-01-01T00:00:00Z",
            vec![],
        )?);
        fake.projects.push((id.clone(), format!("rel{n}")));
        selection.push((format!("rel{n}"), None));
    }
    fake.versions.push(version(
        &env,
        "NVIDIUM0",
        "nv1",
        "0.4.1-beta",
        "beta",
        "2025-01-01T00:00:00Z",
        vec![],
    )?);
    fake.projects.push(("NVIDIUM0".into(), "nvidium".into()));
    selection.push(("nvidium".into(), None));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = run(m.plan_install_many("i", &selection, Policy::default(), &c))??;
    assert_eq!(plan.items.len(), 24);
    let pending: Vec<&str> = plan
        .pending_exceptions()
        .iter()
        .map(|i| i.project_id.as_str())
        .collect();
    assert_eq!(pending, ["NVIDIUM0"]);
    // Under Strict Release, exactly that one project is reported.
    let err = run(m.plan_install_many(
        "i",
        &selection,
        Policy {
            channel: Some(ChannelPolicy::Release),
            ..Policy::default()
        },
        &c,
    ))?
    .err()
    .ok_or("strict")?;
    assert_eq!(kinds(&err), [ConflictKind::ChannelRestricted]);
    Ok(())
}

#[test]
fn independent_conflicts_are_reported_together_and_incomplete_reports_say_so() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    // pinner pins Sodium 0.5.11 while Iris pins the beta: conflicting pins.
    fake.versions.push(version(
        &env,
        "PINAAAA0",
        "p1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![required("AANobbMI", Some("ygf8cVZg"))],
    )?);
    // forgeonly has no Fabric build at all.
    let mut forge = version(
        &env,
        "FORGEONL",
        "fo1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![],
    )?;
    forge.loaders = vec!["forge".into()];
    fake.versions.push(forge);
    // betaonly has only a beta build.
    fake.versions.push(version(
        &env,
        "BETAONLY",
        "b1",
        "0.1",
        "beta",
        "2025-01-01T00:00:00Z",
        vec![],
    )?);
    // hater declares Lithium incompatible, and Lithium is selected too.
    fake.versions.push(version(
        &env,
        "LITHIUM0",
        "l1",
        "0.11",
        "release",
        "2025-01-01T00:00:00Z",
        vec![],
    )?);
    fake.versions.push(version(
        &env,
        "HATER000",
        "h1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![dep("incompatible", "LITHIUM0")],
    )?);
    for (id, slug) in [
        ("PINAAAA0", "pinner"),
        ("FORGEONL", "forgeonly"),
        ("BETAONLY", "betaonly"),
        ("LITHIUM0", "lithium"),
        ("HATER000", "hater"),
    ] {
        fake.projects.push((id.into(), slug.into()));
    }
    let selection = batch(&[
        ("iris", None),
        ("pinner", None),
        ("forgeonly", None),
        ("betaonly", None),
        ("lithium", None),
        ("hater", None),
        ("nosuchmod", None),
    ]);
    let strict = Policy {
        channel: Some(ChannelPolicy::Release),
        ..Policy::default()
    };
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let err = run(m.plan_install_many("i", &selection, strict.clone(), &c))?
        .err()
        .ok_or("refused")?;
    let mut k = kinds(&err);
    k.sort();
    assert_eq!(
        k,
        [
            ConflictKind::NoCompatibleVersion,
            ConflictKind::ChannelRestricted,
            ConflictKind::ConflictingPins,
            ConflictKind::DeclaredIncompatible,
            ConflictKind::NotFound,
        ],
        "{err}"
    );
    let crate::Error::Conflicts(r) = &err else {
        return Err("typed".into());
    };
    assert!(r.complete, "every conflict was discoverable");
    let json = serde_json::to_value(r.as_ref())?;
    assert_eq!(json["diagnostics"].as_array().map(Vec::len), Some(5));
    assert!(
        json["diagnostics"][0]["actions"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
    // A provider failure stops discovery: reported, and marked incomplete.
    fake.fail_versions_of = Some("LITHIUM0".into());
    let m = manager(&env, &fake);
    let err = run(m.plan_install_many("i", &selection, strict, &c))?
        .err()
        .ok_or("refused")?;
    let crate::Error::Conflicts(r) = &err else {
        return Err("typed".into());
    };
    assert!(!r.complete);
    assert!(
        r.diagnostics
            .iter()
            .any(|d| d.kind == ConflictKind::Provider
                && d.provider_problem == Some(Problem::Timeout))
    );
    assert!(err.to_string().contains("other problems may exist"));
    Ok(())
}

#[test]
fn a_version_the_user_chose_for_an_installed_project_is_never_retargeted() -> TestResult {
    let env = env("fabric")?;
    let fake = iris_world(&env)?;
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = run(m.plan_install("i", "sodium", Some("ygf8cVZg"), Policy::default(), &c))??;
    run(m.apply("i", &plan, &c))??;
    // Sodium installed at 0.5.11; the user now asks for 0.5.13 exactly
    // together with Iris (which pins the beta): refused, not switched.
    let err = run(m.plan_install_many(
        "i",
        &batch(&[("sodium", Some("OihdIimA")), ("iris", None)]),
        Policy::default(),
        &c,
    ))?
    .err()
    .ok_or("refused")?;
    assert_eq!(kinds(&err), [ConflictKind::UserPinConflict], "{err}");
    Ok(())
}

/// Large selections: shared dependencies resolve once, requests stay at one
/// version list per project, and planning is deterministic.
#[test]
fn large_selections_resolve_deterministically_with_one_lookup_per_project() -> TestResult {
    let env = env("fabric")?;
    for (projects, libs) in [(100usize, 10usize), (250, 25)] {
        let mut fake = Fake::default();
        for l in 0..libs {
            let id = format!("LIB{l:05}");
            fake.versions.push(version(
                &env,
                &id,
                &format!("lib{l}"),
                "1",
                "release",
                "2025-01-01T00:00:00Z",
                vec![],
            )?);
            fake.projects.push((id, format!("lib{l}")));
        }
        let mut selection = Vec::new();
        for n in 0..(projects - libs) {
            let id = format!("P{n:07}");
            let deps = vec![
                required(&format!("LIB{:05}", n % libs), None),
                required(&format!("LIB{:05}", (n * 7 + 3) % libs), None),
            ];
            fake.versions.push(version(
                &env,
                &id,
                &format!("v{n}"),
                "1",
                "release",
                "2025-01-01T00:00:00Z",
                deps,
            )?);
            fake.projects.push((id, format!("p{n}")));
            selection.push((format!("p{n}"), None));
        }
        let m = manager(&env, &fake);
        let c = Cancellation::default();
        let started = std::time::Instant::now();
        let plan = run(m.plan_install_many("i", &selection, Policy::default(), &c))??;
        let elapsed = started.elapsed();
        assert_eq!(plan.items.len(), projects, "every project once");
        let lists = *fake.version_lists.lock().map_err(|_| "lock")?;
        assert_eq!(
            lists, projects,
            "one version list per project, shared libraries once"
        );
        let again = run(m.plan_install_many("i", &selection, Policy::default(), &c))??;
        let ids = |p: &Plan| {
            p.items
                .iter()
                .map(|i| i.version_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&plan), ids(&again), "deterministic");
        assert_eq!(plan.fingerprint(), again.fingerprint());
        if std::env::var_os("PRISM_PLAN_BENCH").is_some() {
            eprintln!(
                "plan of {projects} projects: {elapsed:?}, {lists} version lists, {} cache hits",
                plan.cache_hits
            );
        }
    }
    // Over the bound: a clear diagnostic, never a truncated plan.
    let mut selection = Vec::new();
    for n in 0..=MAX_PLAN_ITEMS {
        selection.push((format!("x{n}"), None));
    }
    let empty = Fake::default();
    let m = manager(&env, &empty);
    let err =
        run(m.plan_install_many("i", &selection, Policy::default(), &Cancellation::default()))?
            .err()
            .ok_or("bounded")?;
    assert!(err.to_string().contains("at most"), "{err}");
    Ok(())
}

/// Live measurement of the shared metadata cache (network; run explicitly
/// with `cargo test -p tui-mc-core live_shared_cache -- --ignored
/// --nocapture`). Plans the most downloaded Fabric mods for 1.20.1 in
/// selections of 5, 25, 50 and 100 projects, first with an empty cache and
/// then again, and reports the provider requests actually sent (cache
/// misses), cache hits, time and cached bytes. Conflicts are expected and
/// do not matter: only the requests are counted.
#[tokio::test]
#[ignore = "network: live Modrinth measurement"]
async fn live_shared_cache_request_counts() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use crate::modrinth::{ContentProvider, Modrinth, SearchQuery, Sort, cache::MetadataCache};
    let e = env("fabric")?;
    let cache = std::sync::Arc::new(MetadataCache::default());
    let dm = e.downloads.clone().with_metadata_cache(cache.clone());
    let p = Modrinth {
        downloads: dm.clone(),
    };
    let c = Cancellation::default();
    let q = SearchQuery {
        text: String::new(),
        project_type: Some("mod".into()),
        minecraft: Some("1.20.1".into()),
        loader: Some("fabric".into()),
        category: None,
        sort: Sort::Downloads,
        limit: 100,
        offset: 0,
    };
    let t = std::time::Instant::now();
    let hits = p.search(&q, &c).await?;
    let first = t.elapsed();
    let t = std::time::Instant::now();
    p.search(&q, &c).await?;
    let again = t.elapsed();
    println!(
        "LIVE search (100 hits): first {:.0} ms, repeated {:.2} ms; {:?}",
        first.as_secs_f64() * 1000.0,
        again.as_secs_f64() * 1000.0,
        cache.stats()
    );
    let ids: Vec<String> = hits.iter().map(|h| h.project_id.clone()).collect();
    let m = ContentManager {
        provider: &p,
        downloads: &dm,
        store: &e.store,
        kind: ContentKind::Mod,
    };
    for n in [5usize, 25, 50, 100] {
        let n = n.min(ids.len());
        let req: Vec<(String, Option<String>)> =
            ids[..n].iter().map(|i| (i.clone(), None)).collect();
        cache.clear();
        for pass in ["first", "repeated"] {
            let before = cache.stats();
            let t = std::time::Instant::now();
            let r = m.plan_install_many("i", &req, Policy::default(), &c).await;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            let after = cache.stats();
            println!(
                "LIVE plan {n} projects ({pass}): {} requests, {} cache hits, {ms:.0} ms, cache {} entries / {} KiB, result {}",
                after.misses - before.misses,
                after.hits - before.hits,
                after.entries,
                after.bytes / 1024,
                match &r {
                    Ok(pl) => format!("{} items", pl.items.len()),
                    Err(Error::Conflicts(rep)) => format!("{} conflicts", rep.diagnostics.len()),
                    Err(e) => format!("error {e}"),
                }
            );
        }
    }
    // Control: the same 25-project plan with storage disabled (every GET
    // reaches the network), to check that "requests + hits" above equals
    // what an uncached planner sends.
    let off = std::sync::Arc::new(MetadataCache::new(
        std::time::Duration::from_secs(600),
        0,
        1,
    ));
    let dm0 = e.downloads.clone().with_metadata_cache(off.clone());
    let p0 = Modrinth {
        downloads: dm0.clone(),
    };
    let m0 = ContentManager {
        provider: &p0,
        downloads: &dm0,
        store: &e.store,
        kind: ContentKind::Mod,
    };
    let req: Vec<(String, Option<String>)> = ids[..25.min(ids.len())]
        .iter()
        .map(|i| (i.clone(), None))
        .collect();
    let t = std::time::Instant::now();
    let _ = m0.plan_install_many("i", &req, Policy::default(), &c).await;
    println!(
        "LIVE plan 25 projects (no shared cache): {} requests, {:.0} ms",
        off.stats().misses,
        t.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

/// dev.12: provider metadata that is unsafe for one project (a file name
/// with a path, an invalid project identifier) blocks only that project;
/// the planner continues and reports independent problems together.
#[test]
fn unsafe_provider_metadata_blocks_one_project_and_planning_continues() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    // A project whose only version names its file "../evil.jar".
    let mut bad = version(
        &env,
        "BADFILE0",
        "bad1",
        "1.0",
        "release",
        "2025-01-01T00:00:00Z",
        vec![],
    )?;
    bad.files[0].filename = "../evil.jar".into();
    fake.versions.push(bad);
    fake.projects.push(("BADFILE0".into(), "badfile".into()));
    // A project with an incompatible (beta-only under Strict) build: an
    // independent problem that must still be reported.
    fake.versions.push(version(
        &env,
        "BETAONLY",
        "b1",
        "0.1-beta",
        "beta",
        "2025-01-01T00:00:00Z",
        vec![],
    )?);
    fake.projects.push(("BETAONLY".into(), "betaonly".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let strict = Policy {
        channel: Some(ChannelPolicy::Release),
        ..Policy::default()
    };
    let err = run(m.plan_install_many(
        "i",
        &batch(&[("badfile", None), ("betaonly", None), ("sodium", None)]),
        strict,
        &c,
    ))?
    .err()
    .ok_or("conflicts expected")?;
    let crate::Error::Conflicts(r) = &err else {
        return Err(format!("not a conflict report: {err}").into());
    };
    let kinds: Vec<ConflictKind> = r.diagnostics.iter().map(|d| d.kind).collect();
    assert!(kinds.contains(&ConflictKind::InvalidMetadata), "{kinds:?}");
    assert!(
        kinds.contains(&ConflictKind::ChannelRestricted),
        "independent problems still found: {kinds:?}"
    );
    assert!(r.complete, "metadata problems do not stop discovery");
    let d = r
        .diagnostics
        .iter()
        .find(|d| d.kind == ConflictKind::InvalidMetadata)
        .ok_or("diag")?;
    assert!(d.project.contains("badfile"), "{d:?}");
    assert!(!d.actions.is_empty());
    // Nothing unsafe reaches a plan: alone, the bad project is refused.
    assert!(
        run(m.plan_install("i", "badfile", None, Policy::default(), &c))?.is_err(),
        "never planned"
    );
    Ok(())
}

/// Cyclic dependency graphs (A requires B, B requires A) resolve once each.
#[test]
fn cyclic_dependencies_resolve_once_each() -> TestResult {
    let env = env("fabric")?;
    let mut fake = iris_world(&env)?;
    fake.versions.push(version(
        &env,
        "CYCLEA00",
        "ca1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![required("CYCLEB00", None)],
    )?);
    fake.versions.push(version(
        &env,
        "CYCLEB00",
        "cb1",
        "1",
        "release",
        "2025-01-01T00:00:00Z",
        vec![required("CYCLEA00", None)],
    )?);
    fake.projects.push(("CYCLEA00".into(), "cyclea".into()));
    fake.projects.push(("CYCLEB00".into(), "cycleb".into()));
    let m = manager(&env, &fake);
    let c = Cancellation::default();
    let plan = run(m.plan_install("i", "cyclea", None, Policy::default(), &c))??;
    let mut ids: Vec<&str> = plan.items.iter().map(|i| i.project_id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["CYCLEA00", "CYCLEB00"]);
    run(m.apply("i", &plan, &c))??;
    Ok(())
}
