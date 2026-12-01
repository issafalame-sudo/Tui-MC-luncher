use super::*;
use crate::{
    downloads::{Artifact, DownloadManager},
    minecraft::{Library, LibraryArtifact, LibraryDownloads, VersionMetadata},
};
use std::collections::BTreeMap;

/// Fabric-or-Vanilla shorthand used by the dev.4 regression tests.
async fn change(
    installer: &VanillaInstaller,
    store: &InstanceStore,
    id: &str,
    fabric: Option<Option<&str>>,
    offline: bool,
    cancel: &Cancellation,
) -> Result<Installation> {
    let request = fabric.map(|version| LoaderRequest {
        kind: LoaderKind::Fabric,
        version,
        processor_java: None,
    });
    change_loader(installer, store, id, request, offline, cancel).await
}

#[tokio::test]
async fn unwritable_verification_metadata_never_fails_committed_installation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let (s, i) = fixture(t.path())?;
    let c = Cancellation::default();
    i.prepare(&s, "test", true, &c).await?;
    let root = s.root().join("test");
    // A directory where the record file belongs makes every record write fail.
    let record = root.join(".prism/verification.json");
    std::fs::remove_file(&record)?;
    std::fs::create_dir(&record)?;
    let installed = change(&i, &s, "test", Some(None), true, &c).await?;
    assert!(installed.loader.is_some());
    let current = load(&root)?.ok_or("pointer missing")?;
    assert!(
        current.loader.is_some(),
        "commit must be durable and reported as success"
    );
    current.prepared.verify(&c).await?;
    // Rollback is likewise reported by its pointer write, not its metadata.
    let old = rollback(&s, "test", &c).await?;
    assert!(old.loader.is_none());
    assert!(load(&root)?.is_some_and(|i| i.loader.is_none()));
    // Verification still reports results when its record cannot be saved.
    let report = inspect(&s, "test", true, &c, None).await?;
    assert_eq!(report.installation_status, "verified_content");
    assert!(report.last_verification.is_none());
    Ok(())
}

#[tokio::test]
async fn removal_refuses_a_different_installed_loader()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let (s, i) = fixture(t.path())?;
    let c = Cancellation::default();
    change(&i, &s, "test", Some(None), true, &c).await?;
    let before = std::fs::read(s.root().join("test/.prism-installation.json"))?;
    assert!(matches!(
        remove_loader(&i, &s, "test", LoaderKind::Quilt, true, &c).await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        before,
        std::fs::read(s.root().join("test/.prism-installation.json"))?
    );
    let removed = remove_loader(&i, &s, "test", LoaderKind::Fabric, true, &c).await?;
    assert!(removed.loader.is_none());
    Ok(())
}

#[tokio::test]
async fn historical_verification_is_not_current_integrity_and_counts_are_consistent()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let (s, i) = fixture(t.path())?;
    let c = Cancellation::default();
    let prepared = i.prepare(&s, "test", true, &c).await?;
    let counts = prepared.counts();
    assert_eq!(
        counts.total_files,
        counts.materialized_files + counts.extracted_native_files + counts.internal_files
    );
    assert_eq!(counts.internal_files, 1);
    let report = inspect(&s, "test", false, &c, None).await?;
    assert!(!report.integrity_checked_now);
    assert!(!report.verified);
    assert!(report.last_verification.is_some());
    std::fs::write(
        &prepared.files[0].path,
        "corruption after recorded verification",
    )?;
    let report = inspect(&s, "test", false, &c, None).await?;
    assert!(!report.verified);
    assert!(report.last_verification.is_some());
    let report = inspect(&s, "test", true, &c, None).await?;
    assert_eq!(report.installation_status, "repair_required");
    assert!(
        report
            .last_verification
            .is_some_and(|r| r.damaged_entries > 0)
    );
    i.prepare(&s, "test", true, &c).await?;
    assert_eq!(
        inspect(&s, "test", true, &c, None)
            .await?
            .installation_status,
        "verified_content"
    );
    Ok(())
}
#[tokio::test]
async fn quilt_reuses_transaction_repair_removal_and_rollback()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let (s, i) = fixture(t.path())?;
    let dm = &i.downloads;
    let mut plan: ResolvedLoader =
        files::read_json(&dm.root().join("metadata/fabric/resolved-fixture-1.0.json"))?;
    plan.kind = LoaderKind::Quilt;
    plan.version = "1.0.0".into();
    plan.overlay.main_class = Some("org.quiltmc.loader.impl.launch.knot.KnotClient".into());
    files::json(
        &dm.root().join("metadata/quilt/resolved-fixture-1.0.0.json"),
        &plan,
    )?;
    files::json(
        &dm.root().join("metadata/quilt/versions-fixture.json"),
        &serde_json::json!([{"loader":{"version":"1.0.0"}}]),
    )?;
    let c = Cancellation::default();
    let quilt = LoaderRequest {
        kind: LoaderKind::Quilt,
        version: None,
        processor_java: None,
    };
    let installed = change_loader(&i, &s, "test", Some(quilt), true, &c).await?;
    assert_eq!(
        installed.loader.as_ref().map(|l| l.kind.id()),
        Some("quilt")
    );
    std::fs::write(&installed.prepared.files[0].path, "damaged")?;
    i.prepare(&s, "test", true, &c).await?;
    change_loader(&i, &s, "test", None, true, &c).await?;
    let old = rollback(&s, "test", &c).await?;
    assert_eq!(old.loader.as_ref().map(|l| l.kind.id()), Some("quilt"));
    Ok(())
}
fn cache(dm: &DownloadManager, data: &[u8]) -> Result<Artifact> {
    let sha1 = crate::downloads::sha1_hex(data);
    dm.store_bytes(&sha1, data)?;
    Ok(Artifact {
        url: "https://maven.fabricmc.net/fixture.jar".into(),
        sha1,
        size: data.len() as u64,
    })
}
fn fixture(root: &Path) -> Result<(InstanceStore, VanillaInstaller)> {
    let dm = DownloadManager::new(root.join("cache"), 2)?;
    let client = cache(&dm, b"test-only client")?;
    let meta = serde_json::json!({"id":"fixture","type":"release","mainClass":"example.Vanilla","javaVersion":{"majorVersion":25,"component":"test-runtime"},"downloads":{"client":client},"arguments":{"jvm":["-cp","${classpath}"],"game":["--username","${auth_player_name}"]}});
    let descriptor = cache(&dm, meta.to_string().as_bytes())?;
    files::json(
        &dm.root().join("metadata/version-index.json"),
        &serde_json::json!({"latest":{"release":"fixture","snapshot":"fixture"},"versions":[{"id":"fixture","type":"release","url":"https://piston-meta.mojang.com/fixture.json","sha1":descriptor.sha1,"releaseTime":"fixture"}]}),
    )?;
    let a = cache(&dm, b"test-only Fabric JAR")?;
    let mut overlay=VersionMetadata::parse(br#"{"id":"fabric-fixture","type":"release","inheritsFrom":"fixture","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","arguments":{"jvm":["-Dfabric.fixture=true"],"game":[]}}"#,"fabric-fixture")?;
    overlay.libraries.push(Library {
        name: "net.fabricmc:fabric-loader:1.0".into(),
        downloads: LibraryDownloads {
            artifact: Some(LibraryArtifact {
                path: "net/fabricmc/fabric-loader/1.0/fabric-loader-1.0.jar".into(),
                artifact: a,
            }),
            classifiers: BTreeMap::new(),
        },
        rules: vec![],
        natives: BTreeMap::new(),
        extract: None,
    });
    let plan = ResolvedLoader {
        kind: LoaderKind::Fabric,
        version: "1.0".into(),
        stable: true,
        minecraft: "fixture".into(),
        minimum_java: 8,
        minimum_java_source: crate::loaders::JavaSource::LauncherMeta,
        overlay,
        files: Vec::new(),
    };
    files::json(
        &dm.root().join("metadata/fabric/versions-fixture.json"),
        &serde_json::json!([{"loader":{"version":"1.0","stable":true}}]),
    )?;
    files::json(
        &dm.root().join("metadata/fabric/resolved-fixture-1.0.json"),
        &plan,
    )?;
    let store = InstanceStore::new(root.join("instances"));
    if !store.root().join("test").exists() {
        store.create(&store.plan("test", None, "fixture")?)?;
    }
    Ok((
        store,
        VanillaInstaller {
            downloads: dm,
            shared: root.join("shared"),
        },
    ))
}
#[tokio::test]
async fn fabric_inheritance_offline_repair_removal_rollback_and_status()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let (store, installer) = fixture(t.path())?;
    let c = Cancellation::default();
    assert_eq!(
        inspect(&store, "test", true, &c, None)
            .await?
            .installation_status,
        "not_prepared"
    );
    installer.prepare(&store, "test", true, &c).await?;
    let i = change(&installer, &store, "test", Some(None), true, &c).await?;
    assert_eq!(
        i.prepared.metadata.main_class.as_deref(),
        Some("net.fabricmc.loader.impl.launch.knot.KnotClient")
    );
    assert!(
        i.prepared
            .metadata
            .arguments
            .as_ref()
            .is_some_and(|a| a["game"].as_array().is_some_and(|a| !a.is_empty()))
    );
    assert_eq!(
        inspect(&store, "test", false, &c, None)
            .await?
            .installation_status,
        "prepared_unverified"
    );
    let lib = &i.prepared.files[0].path;
    std::fs::write(lib, "damaged")?;
    assert_eq!(
        inspect(&store, "test", true, &c, None)
            .await?
            .installation_status,
        "repair_required"
    );
    installer.prepare(&store, "test", true, &c).await?;
    assert_eq!(
        inspect(&store, "test", true, &c, None)
            .await?
            .installation_status,
        "verified_content"
    );
    let user = store.root().join("test/minecraft/user-world-marker");
    std::fs::write(&user, "preserve")?;
    change(&installer, &store, "test", None, true, &c).await?;
    assert!(load(&store.root().join("test"))?.is_some_and(|i| i.loader.is_none()));
    rollback(&store, "test", &c).await?;
    assert!(load(&store.root().join("test"))?.is_some_and(|i| i.loader.is_some()));
    assert_eq!(std::fs::read_to_string(user)?, "preserve");
    let cancelled = Cancellation::default();
    cancelled.cancel();
    let before = std::fs::read(store.root().join("test/.prism-installation.json"))?;
    assert!(
        change(&installer, &store, "test", None, true, &cancelled)
            .await
            .is_err()
    );
    assert_eq!(
        before,
        std::fs::read(store.root().join("test/.prism-installation.json"))?
    );
    Ok(())
}
#[tokio::test]
async fn failed_loader_change_preserves_committed_pointer()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let (s, i) = fixture(t.path())?;
    i.prepare(&s, "test", true, &Cancellation::default())
        .await?;
    let path = s.root().join("test/.prism-installation.json");
    let bytes = std::fs::read(&path)?;
    assert!(
        change(
            &i,
            &s,
            "test",
            Some(Some("unavailable")),
            true,
            &Cancellation::default()
        )
        .await
        .is_err()
    );
    assert_eq!(bytes, std::fs::read(path)?);
    let lock = storage::FileLock::acquire(&s.root().join("test/.prism-operation.lock"))?;
    assert!(matches!(
        change(&i, &s, "test", None, true, &Cancellation::default()).await,
        Err(Error::Busy { .. })
    ));
    lock.finish(Ok(()))?;
    Ok(())
}
#[tokio::test]
async fn install_worker() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let Some(root) = std::env::var_os("PRISM_INSTALL_TEST_ROOT") else {
        return Ok(());
    };
    let (s, i) = fixture(Path::new(&root))?;
    change(&i, &s, "test", Some(None), true, &Cancellation::default()).await?;
    Err("checkpoint not reached".into())
}
#[test]
fn killed_loader_transaction_retains_old_or_complete_new_generation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    for step in ["candidate", "committed"] {
        let t = tempfile::tempdir()?;
        let (s, i) = fixture(t.path())?;
        runtime.block_on(i.prepare(&s, "test", true, &Cancellation::default()))?;
        let mut child = Command::new(std::env::current_exe()?)
            .args(["--exact", "installation::tests::install_worker"])
            .env("PRISM_INSTALL_TEST_ROOT", t.path())
            .env("PRISM_INSTALL_TEST_STEP", step)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let ready = s.root().join("test/ready");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() && Instant::now() < deadline {
            if child.try_wait()?.is_some() {
                return Err("worker exited early".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let reached = ready.exists();
        child.kill()?;
        child.wait()?;
        assert!(reached);
        let installed = load(&s.root().join("test"))?.ok_or("missing installation")?;
        assert_eq!(installed.loader.is_some(), step == "committed");
        runtime.block_on(installed.prepared.verify(&Cancellation::default()))?;
        runtime.block_on(change(
            &i,
            &s,
            "test",
            Some(None),
            true,
            &Cancellation::default(),
        ))?;
    }
    Ok(())
}

#[test]
fn unreadable_previous_record_does_not_block_a_repairing_commit()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let root = t.path().join("instance");
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join(".prism-installation.json"), b"{ corrupt")?;
    let prepared: crate::vanilla::Prepared = serde_json::from_value(serde_json::json!({
        "schema":1,"instance_id":"i","game_directory":root.join("minecraft"),
        "metadata":{"id":"x","type":"release"},"classpath":[],"natives_directory":root.join(".prism/natives/none"),
        "assets_root":root.join("a"),"legacy_assets":root.join("a"),"logging_file":null,"files":[]}))?;
    let committed = commit(&root, prepared, None)?;
    assert!(committed.previous.is_none());
    assert!(root.join(".prism-installation.json.unreadable").is_file());
    assert!(current(&root)?.is_some());
    Ok(())
}

fn sorted_files(i: &Installation) -> Vec<(std::path::PathBuf, String, String, u64)> {
    let mut v: Vec<_> = i
        .prepared
        .files
        .iter()
        .chain(&i.prepared.native_files)
        .map(|f| {
            (
                f.path.clone(),
                f.artifact.url.clone(),
                f.artifact.sha1.clone(),
                f.artifact.size,
            )
        })
        .collect();
    v.sort();
    v
}

/// Schema-1 (dev.5) records are read unchanged and rewritten as compact
/// schema 2 with identical file descriptors; unknown future schemas fail.
#[test]
fn schema1_records_migrate_losslessly_to_compact_schema2()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let root = t.path().join("instances/i");
    std::fs::create_dir_all(&root)?;
    let shared = t.path().join("data/minecraft");
    let h = "0123456789abcdef0123456789abcdef01234567";
    let asset = |sha: &str| serde_json::json!({"path": shared.join("assets/objects").join(&sha[..2]).join(sha), "artifact": {"url": format!("https://resources.download.minecraft.net/{}/{sha}", &sha[..2]), "sha1": sha, "size": 5}});
    let prepared = |generation: &str| {
        serde_json::json!({
        "schema":1,"instance_id":"i","game_directory":root.join("minecraft"),
        "metadata":{"id":"1.20.1","type":"release"},"classpath":[shared.join("libraries/a.jar")],
        "natives_directory":root.join(format!(".prism/natives/{generation}")),"assets_root":shared.join("assets"),
        "legacy_assets":shared.join("assets"),"logging_file":null,
        "native_files":[{"path": root.join(format!(".prism/natives/{generation}/liblwjgl.so")), "artifact":{"url":"","sha1":h,"size":9}}],
        "files":[asset(h), asset("fedcba9876543210fedcba9876543210fedcba98"),
            {"path": shared.join("libraries/a.jar"), "artifact":{"url":"https://libraries.minecraft.net/a.jar","sha1":h,"size":7}},
            {"path": "/elsewhere/x.jar", "artifact":{"url":"https://maven.fabricmc.net/x.jar","sha1":h,"size":8}}]})
    };
    let v1 = serde_json::json!({"schema":1,"loader":null,"prepared":prepared("b"),"previous":{"schema":1,"loader":null,"prepared":prepared("a"),"previous":null}});
    let path = root.join(".prism-installation.json");
    std::fs::write(&path, serde_json::to_vec(&v1)?)?;
    let old = load(&root)?.ok_or("missing")?;
    assert!(old.previous.is_some());
    assert_eq!(current(&root)?.ok_or("c")?.prepared.files.len(), 4);
    let before = sorted_files(&old);
    record::write(&path, &old)?;
    let text = std::fs::read_to_string(&path)?;
    assert!(text.starts_with("{\"schema\":2"), "{}", &text[..40]);
    assert!(
        !text.contains("resources.download.minecraft.net"),
        "asset URLs are derived, not stored"
    );
    let new = load(&root)?.ok_or("missing")?;
    assert_eq!(sorted_files(&new), before);
    assert_eq!(
        sorted_files(new.previous.as_deref().ok_or("prev")?),
        sorted_files(old.previous.as_deref().ok_or("prev")?)
    );
    assert_eq!(new.prepared.classpath, old.prepared.classpath);
    std::fs::write(&path, br#"{"schema":3}"#)?;
    assert!(current(&root).is_err() && loader(&root).is_err());
    Ok(())
}

/// Opt-in: `PRISM_REAL_INSTALLATION_RECORD=<a dev.5 .prism-installation.json>`.
#[test]
fn real_record_compaction_is_lossless() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let Some(src) = std::env::var_os("PRISM_REAL_INSTALLATION_RECORD") else {
        return Ok(());
    };
    let t = tempfile::tempdir()?;
    std::fs::copy(&src, t.path().join(".prism-installation.json"))?;
    let before_size = std::fs::metadata(t.path().join(".prism-installation.json"))?.len();
    let old = load(t.path())?.ok_or("missing")?;
    record::write(&t.path().join(".prism-installation.json"), &old)?;
    let after_size = std::fs::metadata(t.path().join(".prism-installation.json"))?.len();
    let new = load(t.path())?.ok_or("missing")?;
    assert_eq!(sorted_files(&new), sorted_files(&old));
    eprintln!(
        "record {before_size} -> {after_size} bytes ({} files)",
        new.prepared.files.len()
    );
    Ok(())
}
