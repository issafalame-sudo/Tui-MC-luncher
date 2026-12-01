use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn tree_digest(root: &Path) -> std::result::Result<Vec<(String, u64)>, Box<dyn std::error::Error>> {
    let mut out = Vec::new();
    fn go(p: &Path, base: &Path, out: &mut Vec<(String, u64)>) -> std::io::Result<()> {
        for e in std::fs::read_dir(p)? {
            let e = e?;
            let m = std::fs::symlink_metadata(e.path())?;
            let rel = e
                .path()
                .strip_prefix(base)
                .map(|r| r.display().to_string())
                .unwrap_or_default();
            if m.is_dir() {
                go(&e.path(), base, out)?;
            } else {
                out.push((rel, m.len()));
            }
        }
        Ok(())
    }
    go(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

fn fixture(
    root: &Path,
    jvm: &str,
) -> std::result::Result<(PathBuf, Vec<u8>), Box<dyn std::error::Error>> {
    let inst = root.join("PrismInstances/My Pack");
    let game = inst.join("minecraft");
    for d in [
        "mods/.index",
        "config",
        "saves/World 1",
        "logs",
        "shaderpacks",
        "resourcepacks",
    ] {
        std::fs::create_dir_all(game.join(d))?;
    }
    std::fs::write(
        inst.join("instance.cfg"),
        format!(
            "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=\"My \\\"Pack\\\" 世界\"\nOverrideMemory=true\nMinMemAlloc=1024\nMaxMemAlloc=4096\nOverrideJavaArgs=true\nJvmArgs={jvm}\nPreLaunchCommand=rm -rf ~\nJavaPath=/opt/java/bin/java\ntotalTimePlayed=3600\n[UI]\nmods_Page\\Columns=@ByteArray()\n"
        ),
    )?;
    std::fs::write(
        inst.join("mmc-pack.json"),
        r#"{"formatVersion":1,"components":[{"uid":"org.lwjgl3","version":"3.3.3"},{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.fabricmc.intermediary","version":"1.20.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"},{"uid":"com.example.custom","version":"1"}]}"#,
    )?;
    let jar = b"fake jar bytes".to_vec();
    std::fs::write(game.join("mods/sodium.jar"), &jar)?;
    std::fs::write(game.join("mods/user-added.jar"), b"user mod")?;
    let sha512: String = ring::digest::digest(&ring::digest::SHA512, &jar)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::write(
        game.join("mods/.index/sodium.pw.toml"),
        format!(
            "filename = 'sodium.jar'\nname = 'Sodium'\nx-prismlauncher-version-number = '0.5.13'\nx-prismlauncher-release-type = 'release'\n[download]\nhash = '{sha512}'\nhash-format = 'sha512'\nmode = 'url'\nurl = 'https://cdn.modrinth.com/data/AANobbMI/versions/OihdIimA/sodium.jar'\n[update.modrinth]\nmod-id = 'AANobbMI'\nversion = 'OihdIimA'\n[[x-prismlauncher-dependencies]]\naddonId = 'P7dR8mSH'\ntype = 'REQUIRED'\n"
        ),
    )?;
    std::fs::write(
        game.join("mods/.index/tampered.pw.toml"),
        "filename = 'user-added.jar'\n[download]\nhash = 'aa'\nhash-format = 'sha512'\nurl = 'https://cdn.modrinth.com/data/AAAAAAAA/versions/BBBBBBBB/user-added.jar'\n[update.modrinth]\nmod-id = 'AAAAAAAA'\nversion = 'BBBBBBBB'\n",
    )?;
    std::fs::write(game.join("config/a.toml"), "x=1")?;
    // A hostile/foreign TUI MC Launcher record must never be imported and trusted.
    std::fs::write(
        game.join("mods/.prism-mods.json"),
        r#"{"schema":2,"entries":[{"provider":"modrinth","project_id":"X","version_id":"v","version_number":"1","filename":"../../../../escape","sha1":"","sha512":"","size":1,"enabled":true}]}"#,
    )?;
    std::fs::write(game.join("saves/World 1/level.dat"), "world")?;
    std::fs::write(game.join("logs/latest.log"), "token=secret")?;
    std::fs::write(game.join("options.txt"), "fov:0.5\n")?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", game.join("config/link.txt"))?;
        rustix::fs::mknodat(
            rustix::fs::CWD,
            game.join("fifo"),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR,
            0,
        )?;
    }
    std::fs::create_dir_all(inst.join("patches"))?;
    std::fs::write(inst.join("patches/custom.json"), "{}")?;
    Ok((inst, jar))
}

#[test]
fn inspect_reads_cfg_and_components_without_trusting_commands() -> TestResult {
    let t = tempfile::tempdir()?;
    let (inst, _) = fixture(t.path(), "-Xss4M -XX:+UseG1GC")?;
    let i = inspect(&inst)?;
    assert_eq!(i.name, "My \"Pack\" 世界");
    assert_eq!(i.minecraft.as_deref(), Some("1.20.1"));
    assert_eq!(i.loader, Some((LoaderKind::Fabric, "0.16.10".into())));
    assert!(
        i.unsupported_components
            .iter()
            .any(|c| c.starts_with("com.example.custom"))
    );
    assert!(
        i.unsupported_components
            .iter()
            .any(|c| c.contains("patches"))
    );
    assert!(i.notes.iter().any(|n| n.contains("PreLaunchCommand")));
    assert!(i.notes.iter().any(|n| n.contains("JavaPath")));
    assert_eq!(
        (i.settings.min_ram_mib, i.settings.max_ram_mib),
        (Some(1024), Some(4096))
    );
    assert_eq!(discover(&[t.path().join("PrismInstances")])?.len(), 1);
    Ok(())
}

#[test]
fn import_copies_into_isolation_and_never_touches_the_source() -> TestResult {
    let t = tempfile::tempdir()?;
    let (inst, _) = fixture(t.path(), "-Xss4M")?;
    let before = tree_digest(&inst)?;
    let i = inspect(&inst)?;
    let c = Cancellation::default();
    let p = preview(&i, false, &c)?;
    assert!(
        p.excluded.contains(&"logs".to_string()) && p.excluded.contains(&"mods/.index".to_string())
    );
    #[cfg(unix)]
    assert_eq!(p.skipped_links.len(), 2, "{:?}", p.skipped_links);
    let store = InstanceStore::new(t.path().join("instances"));
    store.create(&store.plan("imported", Some(&i.name), "1.20.1")?)?;
    assert!(
        import(&store, "imported", &i, false, &c).is_err(),
        "requires the pending marker"
    );
    crate::mrpack::mark_pending(&store, "imported")?;
    let r = import(&store, "imported", &i, false, &c)?;
    let game = t.path().join("instances/imported/minecraft");
    assert!(game.join("saves/World 1/level.dat").is_file() && game.join("config/a.toml").is_file());
    assert!(!game.join("logs").exists() && !game.join("mods/.index").exists());
    assert!(!game.join("config/link.txt").exists() && !game.join("fifo").exists());
    assert_eq!(
        r.registered_mods, 1,
        "only the hash-verified Modrinth entry is managed"
    );
    let rec = content::read_record(&store, "imported", ContentKind::Mod)?;
    assert!(rec.entries[0].dependencies_known && rec.entries[0].dependencies[0].kind == "required");
    assert!(r.launch_settings);
    let launch = std::fs::read_to_string(t.path().join("instances/imported/launch.toml"))?;
    assert!(launch.contains("max_ram_mib = 4096") && launch.contains("-Xss4M"));
    assert_eq!(tree_digest(&inst)?, before, "the Prism source is unchanged");
    assert!(
        rec.entries
            .iter()
            .all(|e| e.filename != "../../../../escape"),
        "source .prism records are not imported"
    );
    // Excluding saves.
    store.create(&store.plan("nosaves", None, "1.20.1")?)?;
    crate::mrpack::mark_pending(&store, "nosaves")?;
    import(&store, "nosaves", &i, true, &c)?;
    assert!(!t.path().join("instances/nosaves/minecraft/saves").exists());
    Ok(())
}

#[test]
fn hostile_jvm_arguments_are_not_imported() -> TestResult {
    let t = tempfile::tempdir()?;
    let (inst, _) = fixture(t.path(), "--class-path=/tmp/evil")?;
    let i = inspect(&inst)?;
    let store = InstanceStore::new(t.path().join("instances"));
    store.create(&store.plan("x", None, "1.20.1")?)?;
    crate::mrpack::mark_pending(&store, "x")?;
    let r = import(&store, "x", &i, false, &Cancellation::default())?;
    let launch = std::fs::read_to_string(t.path().join("instances/x/launch.toml"))?;
    assert!(!launch.contains("evil"), "{launch}");
    assert!(
        r.notes
            .iter()
            .any(|n| n.contains("JVM arguments were not imported"))
    );
    // dev.13 review F3: flags that run commands at launch are refused too.
    for hostile in [
        "-XX:MaxHeapSize=1m -XX:OnOutOfMemoryError=sh${IFS}-c${IFS}evil",
        "-javaagent:/tmp/evil.jar",
        "-XX:VMOptionsFile=/tmp/evil",
    ] {
        let t = tempfile::tempdir()?;
        let (inst, _) = fixture(t.path(), hostile)?;
        let i = inspect(&inst)?;
        let store = InstanceStore::new(t.path().join("instances"));
        store.create(&store.plan("x", None, "1.20.1")?)?;
        crate::mrpack::mark_pending(&store, "x")?;
        import(&store, "x", &i, false, &Cancellation::default())?;
        let launch = std::fs::read_to_string(t.path().join("instances/x/launch.toml"))?;
        assert!(!launch.contains("evil"), "{hostile}: {launch}");
    }
    Ok(())
}
