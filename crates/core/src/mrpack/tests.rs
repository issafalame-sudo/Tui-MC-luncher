use super::*;
use std::io::Write;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn sha512(b: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA512, b)
        .as_ref()
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}
fn file_entry(path: &str, bytes: &[u8], env: Option<(&str, &str)>, url: &str) -> serde_json::Value {
    let mut v = serde_json::json!({
        "path": path,
        "hashes": {"sha1": crate::downloads::sha1_hex(bytes), "sha512": sha512(bytes)},
        "downloads": [url],
        "fileSize": bytes.len(),
    });
    if let Some((c, s)) = env {
        v["env"] = serde_json::json!({"client": c, "server": s});
    }
    v
}
fn pack(
    dir: &Path,
    index: &serde_json::Value,
    extra: &[(&str, &[u8])],
) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
    let p = dir.join(format!("p{}.mrpack", extra.len() + index.to_string().len()));
    let mut w = zip::ZipWriter::new(std::fs::File::create(&p)?);
    w.start_file(
        "modrinth.index.json",
        zip::write::SimpleFileOptions::default(),
    )?;
    w.write_all(index.to_string().as_bytes())?;
    for (n, b) in extra {
        w.start_file(*n, zip::write::SimpleFileOptions::default())?;
        w.write_all(b)?;
    }
    w.finish()?;
    Ok(p)
}
fn index(files: Vec<serde_json::Value>, deps: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"formatVersion":1,"game":"minecraft","versionId":"1.0","name":"Test Pack","files":files,"dependencies":deps})
}
const MOD: &[u8] = b"PK-not-really-a-jar";

#[test]
fn hostile_packs_are_refused_before_any_write() -> TestResult {
    let t = tempfile::tempdir()?;
    let c = Cancellation::default();
    let ok_url = "https://cdn.modrinth.com/data/AAAAAAAA/versions/BBBBBBBB/a.jar";
    let deps = serde_json::json!({"minecraft":"1.20.1","fabric-loader":"0.16.0"});
    for bad in [
        "../escape.jar",
        "/abs.jar",
        "\\\\server\\x",
        "C:/x.jar",
        "mods/../../x",
        "mods//x.jar",
        ".prism-installation.json",
        "mods/.prism-mods.json",
        "instance.toml",
        "mods\\x.jar",
    ] {
        let p = pack(
            t.path(),
            &index(vec![file_entry(bad, MOD, None, ok_url)], deps.clone()),
            &[],
        )?;
        assert!(plan(&p, &[], &c).is_err(), "path {bad:?} accepted");
    }
    for url in [
        "http://cdn.modrinth.com/x.jar",
        "https://evil.example/x.jar",
        "https://cdn.modrinth.com:444/x",
        "https://user@cdn.modrinth.com/x",
        "file:///etc/passwd",
    ] {
        let p = pack(
            t.path(),
            &index(vec![file_entry("mods/a.jar", MOD, None, url)], deps.clone()),
            &[],
        )?;
        assert!(plan(&p, &[], &c).is_err(), "url {url} accepted");
    }
    let dup = index(
        vec![
            file_entry("mods/a.jar", MOD, None, ok_url),
            file_entry("mods/A.jar", MOD, None, ok_url),
        ],
        deps.clone(),
    );
    assert!(
        plan(&pack(t.path(), &dup, &[])?, &[], &c).is_err(),
        "case-insensitive duplicate"
    );
    let conflict = index(
        vec![file_entry("mods/a.jar", MOD, None, ok_url)],
        deps.clone(),
    );
    assert!(
        plan(
            &pack(t.path(), &conflict, &[("overrides/mods/a.jar", b"x")])?,
            &[],
            &c
        )
        .is_err()
    );
    let mut nohash = index(
        vec![file_entry("mods/a.jar", MOD, None, ok_url)],
        deps.clone(),
    );
    nohash["files"][0]["hashes"]
        .as_object_mut()
        .ok_or("o")?
        .remove("sha512");
    assert!(plan(&pack(t.path(), &nohash, &[])?, &[], &c).is_err());
    for d in [
        serde_json::json!({"fabric-loader":"1"}),
        serde_json::json!({"minecraft":"1","forge":"1","fabric-loader":"1"}),
        serde_json::json!({"minecraft":"1","liteloader":"1"}),
    ] {
        assert!(plan(&pack(t.path(), &index(vec![], d), &[])?, &[], &c).is_err());
    }
    let mut v2 = index(vec![], deps.clone());
    v2["formatVersion"] = 2.into();
    assert!(plan(&pack(t.path(), &v2, &[])?, &[], &c).is_err());
    assert!(
        plan(
            &pack(
                t.path(),
                &index(vec![], deps.clone()),
                &[("overrides/../x", b"x")]
            )?,
            &[],
            &c
        )
        .is_err(),
        "zip-slip override"
    );
    // A highly compressible bomb entry above 1 MiB.
    let bomb = vec![0u8; 8 * 1024 * 1024];
    assert!(
        plan(
            &pack(
                t.path(),
                &index(vec![], deps.clone()),
                &[("overrides/bomb.bin", &bomb)]
            )?,
            &[],
            &c
        )
        .is_err()
    );
    // Symlink entries.
    let p = t.path().join("link.mrpack");
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&p)?);
        w.start_file(
            "modrinth.index.json",
            zip::write::SimpleFileOptions::default(),
        )?;
        w.write_all(index(vec![], deps).to_string().as_bytes())?;
        w.add_symlink(
            "overrides/config",
            "/etc",
            zip::write::SimpleFileOptions::default(),
        )?;
        w.finish()?;
    }
    assert!(plan(&p, &[], &c).is_err(), "symlink entry");
    Ok(())
}

#[test]
fn env_optional_selection_and_override_precedence() -> TestResult {
    let t = tempfile::tempdir()?;
    let c = Cancellation::default();
    let u = |n: &str| format!("https://cdn.modrinth.com/data/AAAAAAAA/versions/BBBBBBBB/{n}");
    let idx = index(
        vec![
            file_entry("mods/req.jar", b"r", None, &u("req.jar")),
            file_entry(
                "mods/opt.jar",
                b"o",
                Some(("optional", "optional")),
                &u("opt.jar"),
            ),
            file_entry(
                "mods/server.jar",
                b"s",
                Some(("unsupported", "required")),
                &u("server.jar"),
            ),
        ],
        serde_json::json!({"minecraft":"1.20.1","quilt-loader":"0.30.2"}),
    );
    let p = pack(
        t.path(),
        &idx,
        &[
            ("overrides/config/a.txt", b"base"),
            ("client-overrides/config/a.txt", b"client"),
            ("server-overrides/s.txt", b"x"),
            ("overrides/options.txt", b"o"),
        ],
    )?;
    let plan_default = plan(&p, &[], &c)?;
    assert_eq!(
        plan_default.loader,
        Some((LoaderKind::Quilt, "0.30.2".into()))
    );
    assert_eq!(plan_default.files.iter().filter(|f| f.selected).count(), 1);
    assert_eq!(plan_default.skipped.len(), 2);
    assert_eq!(
        plan_default.overrides,
        ["config/a.txt", "options.txt"],
        "server overrides ignored"
    );
    let all = plan(&p, &["all".into()], &c)?;
    assert_eq!(all.files.iter().filter(|f| f.selected).count(), 2);
    assert!(
        plan(&p, &["mods/req.jar".into()], &c).is_err(),
        "only optional files are selectable"
    );
    // Install from the cache into a pending instance; client override wins.
    let store = InstanceStore::new(t.path().join("i"));
    store.create(&store.plan("pk", None, "1.20.1")?)?;
    let downloads = DownloadManager::new(t.path().join("cache"), 2)?;
    for b in [b"r".as_slice(), b"o"] {
        downloads.store_bytes(&crate::downloads::sha1_hex(b), b)?;
    }
    run(fetch(&downloads, &all, true, &c))??;
    assert!(
        run(install(&store, &downloads, "pk", &all, None, &c))?.is_err(),
        "requires pending marker"
    );
    mark_pending(&store, "pk")?;
    let rec = run(install(
        &store,
        &downloads,
        "pk",
        &all,
        Some(("PROJ".into(), "VER".into())),
        &c,
    ))??;
    let game = t.path().join("i/pk/minecraft");
    assert_eq!(std::fs::read(game.join("config/a.txt"))?, b"client");
    assert_eq!(rec.files.len(), 2);
    assert_eq!(
        content::read_record(&store, "pk", ContentKind::Mod)?
            .entries
            .len(),
        1,
        "same CDN project deduplicated"
    );
    // Verification and offline repair.
    std::fs::write(game.join("mods/req.jar"), b"tampered")?;
    std::fs::write(game.join("config/a.txt"), b"user edit")?;
    let v = run(verify(&store, &downloads, "pk", false, false, true, &c))??;
    assert_eq!((v.damaged.len(), v.modified_overrides.len()), (1, 1));
    let v = run(verify(&store, &downloads, "pk", true, false, true, &c))??;
    assert_eq!(v.repaired, ["mods/req.jar"]);
    assert_eq!(
        std::fs::read(game.join("config/a.txt"))?,
        b"user edit",
        "user edits kept without --overrides"
    );
    let v = run(verify(&store, &downloads, "pk", true, true, true, &c))??;
    assert_eq!(v.repaired, ["config/a.txt"]);
    assert_eq!(std::fs::read(game.join("config/a.txt"))?, b"client");
    // Export round trip.
    let out = t.path().join("out.mrpack");
    std::fs::write(
        t.path().join("i/pk/.prism-installation.json"),
        serde_json::to_vec(
            &serde_json::json!({"schema":1,"loader":{"kind":"quilt","version":"0.30.2","stable":true,"minecraft":"1.20.1","minimum_java":17,"overlay":{"id":"x","type":"release"}}}),
        )?,
    )?;
    assert!(
        export(&store, "pk", &out, "Export", "2", &["mods".into()], &c).is_err(),
        "content dirs are referenced, not embedded"
    );
    let report = export(&store, "pk", &out, "Export", "2", &["config".into()], &c)?;
    assert_eq!((report.files, report.overrides), (1, 1));
    assert!(
        export(&store, "pk", &out, "Export", "2", &[], &c).is_err(),
        "never overwrites"
    );
    let again = plan(&out, &[], &c)?;
    assert_eq!(
        (again.minecraft.as_str(), again.loader.clone()),
        ("1.20.1", Some((LoaderKind::Quilt, "0.30.2".into())))
    );
    assert_eq!(again.overrides, ["config/a.txt"]);
    // Pending instances can be abandoned; completed ones cannot.
    clear_pending(&store, "pk")?;
    assert!(abandon(&store, "pk").is_err());
    store.create(&store.plan("half", None, "1.20.1")?)?;
    mark_pending(&store, "half")?;
    assert_eq!(pending(&store)?, ["half"]);
    abandon(&store, "half")?;
    assert!(!t.path().join("i/half").exists() && t.path().join("i/pk").exists());
    Ok(())
}
fn run<T>(
    f: impl std::future::Future<Output = T>,
) -> std::result::Result<T, Box<dyn std::error::Error>> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(f))
}

#[test]
fn whole_pack_update_preserves_user_changes_and_rolls_back() -> TestResult {
    let t = tempfile::tempdir()?;
    let c = Cancellation::default();
    let u =
        |n: &str| format!("https://cdn.modrinth.com/data/PROJ{n}0000/versions/V{n}000000/{n}.jar");
    let deps = serde_json::json!({"minecraft":"1.20.1","fabric-loader":"0.16.0"});
    let v1 = index(
        vec![
            file_entry("mods/keep.jar", b"keep", None, &u("keep")),
            file_entry("mods/old.jar", b"old-v1", None, &u("old")),
            file_entry("mods/gone.jar", b"gone", None, &u("gone")),
        ],
        deps.clone(),
    );
    let mut v2 = index(
        vec![
            file_entry("mods/keep.jar", b"keep", None, &u("keep")),
            file_entry("mods/old.jar", b"old-v2", None, &u("old2")),
            file_entry("mods/new.jar", b"new", None, &u("new")),
        ],
        deps.clone(),
    );
    v2["versionId"] = "2.0".into();
    let p1 = pack(
        t.path(),
        &v1,
        &[
            ("overrides/config/a.txt", b"a1"),
            ("overrides/config/b.txt", b"b1"),
            ("overrides/config/gone.txt", b"g"),
        ],
    )?;
    let p2 = pack(
        t.path(),
        &v2,
        &[
            ("overrides/config/a.txt", b"a2"),
            ("overrides/config/b.txt", b"b2"),
            ("overrides/config/c.txt", b"c"),
        ],
    )?;
    let store = InstanceStore::new(t.path().join("i"));
    store.create(&store.plan("pk", None, "1.20.1")?)?;
    let downloads = DownloadManager::new(t.path().join("cache"), 2)?;
    for b in [b"keep".as_slice(), b"old-v1", b"gone", b"old-v2", b"new"] {
        downloads.store_bytes(&crate::downloads::sha1_hex(b), b)?;
    }
    let plan1 = plan(&p1, &[], &c)?;
    mark_pending(&store, "pk")?;
    run(install(&store, &downloads, "pk", &plan1, None, &c))??;
    clear_pending(&store, "pk")?;
    let game = t.path().join("i/pk/minecraft");
    std::fs::write(game.join("config/b.txt"), b"user edit")?;
    std::fs::write(game.join("mods/mine.jar"), b"user mod")?;
    std::fs::create_dir_all(game.join("saves/W"))?;
    std::fs::write(game.join("saves/W/level.dat"), b"world")?;
    let up = plan_update(&store, "pk", &p2, &[], &c)?;
    assert_eq!(
        (up.added.clone(), up.removed.clone(), up.changed.clone()),
        (
            vec!["mods/new.jar".to_string()],
            vec!["mods/gone.jar".to_string()],
            vec!["mods/old.jar".to_string()]
        )
    );
    assert_eq!(up.overrides_changed, ["config/a.txt"]);
    assert_eq!(up.overrides_added, ["config/c.txt"]);
    assert_eq!(up.overrides_removed, ["config/gone.txt"]);
    assert!(
        up.kept_user_changes
            .iter()
            .any(|k| k.contains("config/b.txt"))
    );
    assert_eq!(up.user_added_mods, ["mine.jar"]);
    assert!(up.destructive && up.minecraft_change.is_none());
    assert!(
        run(apply_update(&store, &downloads, "pk", &up, false, &c))?.is_err(),
        "consent required"
    );
    // An edit made after planning (dev.8 review): apply refuses, edit kept.
    std::fs::write(game.join("config/a.txt"), b"edited after planning")?;
    let err = run(apply_update(&store, &downloads, "pk", &up, true, &c))?
        .err()
        .ok_or("refused")?;
    assert!(err.to_string().contains("plan again"), "{err}");
    assert_eq!(
        std::fs::read(game.join("config/a.txt"))?,
        b"edited after planning"
    );
    std::fs::write(game.join("config/a.txt"), b"a1")?;
    // Failure mid-apply (a directory now occupies an added path) rolls back.
    std::fs::create_dir_all(game.join("mods/new.jar"))?;
    assert!(run(apply_update(&store, &downloads, "pk", &up, true, &c))?.is_err());
    assert_eq!(std::fs::read(game.join("mods/old.jar"))?, b"old-v1");
    assert!(game.join("mods/gone.jar").is_file() && game.join("config/gone.txt").is_file());
    assert_eq!(record(&store, "pk")?.ok_or("r")?.version_id, "1.0");
    assert!(
        !t.path()
            .join("i/pk/.prism/modpack-transaction.json")
            .exists()
    );
    std::fs::remove_dir(game.join("mods/new.jar"))?;
    let rec = run(apply_update(&store, &downloads, "pk", &up, true, &c))??;
    assert_eq!(rec.version_id, "2.0");
    assert_eq!(std::fs::read(game.join("mods/old.jar"))?, b"old-v2");
    assert!(!game.join("mods/gone.jar").exists() && game.join("mods/new.jar").is_file());
    assert_eq!(std::fs::read(game.join("config/a.txt"))?, b"a2");
    assert_eq!(
        std::fs::read(game.join("config/b.txt"))?,
        b"user edit",
        "edited config kept"
    );
    assert!(game.join("mods/mine.jar").is_file() && game.join("saves/W/level.dat").is_file());
    assert!(
        run(verify(&store, &downloads, "pk", false, false, true, &c))??
            .damaged
            .is_empty()
    );
    // Re-applying the same version is a no-op and keeps the rollback target
    // (live dev.7 finding).
    let again = plan_update(&store, "pk", &p2, &[], &c)?;
    run(apply_update(&store, &downloads, "pk", &again, true, &c))??;
    assert_eq!(
        record(&store, "pk")?
            .ok_or("r")?
            .previous_archive
            .map(|a| a.sha1),
        Some(crate::files::fingerprint(&p1, &c)?.sha1)
    );
    // Rollback to the previous pack version from the verified cache.
    let prev = previous_archive(&store, &downloads, "pk")?;
    let back = plan_update(&store, "pk", &prev, &[], &c)?;
    run(apply_update(&store, &downloads, "pk", &back, true, &c))??;
    assert_eq!(std::fs::read(game.join("mods/old.jar"))?, b"old-v1");
    assert!(game.join("mods/gone.jar").is_file() && !game.join("mods/new.jar").exists());
    assert_eq!(std::fs::read(game.join("config/b.txt"))?, b"user edit");
    // A Minecraft change is refused.
    let mut v3 = v2.clone();
    v3["dependencies"]["minecraft"] = "1.21.1".into();
    let p3 = pack(t.path(), &v3, &[])?;
    let up3 = plan_update(&store, "pk", &p3, &[], &c)?;
    assert!(up3.minecraft_change.is_some());
    assert!(run(apply_update(&store, &downloads, "pk", &up3, true, &c))?.is_err());
    Ok(())
}
