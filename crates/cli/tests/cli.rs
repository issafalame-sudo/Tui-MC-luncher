use std::{
    error::Error,
    path::Path,
    process::{Command, Output},
};

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn inspection_verification_and_settings_validation_are_honest_and_offline() -> TestResult {
    let t = tempfile::tempdir()?;
    let root = t.path();
    assert!(
        prism(
            root,
            &["instance", "create", "test", "--version", "fixture"]
        )?
        .status
        .success()
    );
    let out = prism(root, &["--json", "instance", "info", "test"])?;
    let value: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(value["installation_status"], "not_prepared");
    let out = prism(
        root,
        &["--json", "--progress", "instance", "verify", "test"],
    )?;
    assert!(!out.status.success());
    assert!(out.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout)?["verified"],
        false
    );
    let path = root.join("data/instances/test/launch.toml");
    std::fs::write(&path, "jvm_args = ['--class-path=evil']")?;
    let out = prism(root, &["--json", "instance", "validate", "test"])?;
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stderr).contains("evil"));
    std::fs::write(path, "max_ram_mib = 4096")?;
    assert!(
        prism(root, &["instance", "validate", "test"])?
            .status
            .success()
    );
    assert!(
        prism(root, &["fabric", "remove", "test"])?
            .status
            .code()
            .is_some_and(|c| c != 0)
    );
    Ok(())
}

fn prism(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_tui-mc"))
        .arg("--root")
        .arg(root)
        .args(args)
        .env("NO_COLOR", "1")
        .output()
}

#[test]
fn help_version_and_empty_state_are_read_only() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("not created 世界");
    for args in [
        &["--help"][..],
        &["--version"],
        &["config", "paths"],
        &["config", "show"],
        &["instance", "list"],
        &["doctor"],
        &["system", "info"],
    ] {
        let out = prism(&root, args)?;
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty());
        assert!(!out.stdout.contains(&0x1b));
        assert!(out.stderr.is_empty());
    }
    assert!(!root.exists());
    Ok(())
}

#[test]
fn init_create_info_list_and_dry_run_work() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("space 世界");
    for args in [
        &["config", "init", "--dry-run"][..],
        &[
            "instance",
            "create",
            "survival",
            "--version",
            "1.21.1",
            "--dry-run",
        ],
    ] {
        assert!(prism(&root, args)?.status.success());
        assert!(!root.exists());
    }
    assert!(prism(&root, &["config", "init"])?.status.success());
    assert!(!prism(&root, &["config", "init"])?.status.success());
    let out = prism(
        &root,
        &[
            "--json",
            "instance",
            "create",
            "survival",
            "--name",
            "世界 Survival",
            "--version",
            "1.21.1",
        ],
    )?;
    assert!(out.status.success());
    let response: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(response["operation"], "create_local_metadata");
    assert_eq!(response["dry_run"], false);
    let info = prism(&root, &["instance", "info", "survival", "--json"])?;
    assert!(info.status.success());
    let record: serde_json::Value = serde_json::from_slice(&info.stdout)?;
    assert_eq!(record["name"], "世界 Survival");
    let list = prism(&root, &["--quiet", "--json", "instance", "list"])?;
    assert!(list.status.success());
    let records: serde_json::Value = serde_json::from_slice(&list.stdout)?;
    assert_eq!(records.as_array().map(Vec::len), Some(1));
    assert!(root.join("data/instances/survival/minecraft").is_dir());
    assert!(
        !prism(
            &root,
            &["instance", "create", "survival", "--version", "1.21.1"]
        )?
        .status
        .success()
    );
    assert!(prism(&root, &["doctor"])?.status.success());
    Ok(())
}

#[test]
fn malformed_configuration_fails_without_leaking_or_overwriting() -> TestResult {
    let root = tempfile::tempdir()?;
    assert!(prism(root.path(), &["config", "init"])?.status.success());
    let path = root.path().join("config/config.toml");
    let text = "unexpected = 'sensitive-test-value'";
    std::fs::write(&path, text)?;
    let out = prism(root.path(), &["--json", "instance", "list"])?;
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&out.stderr)?;
    assert_eq!(error["error"]["code"], "invalid_document");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("sensitive-test-value"));
    assert_eq!(std::fs::read_to_string(&path)?, text);
    assert!(!prism(root.path(), &["doctor"])?.status.success());
    assert!(prism(root.path(), &["config", "paths"])?.status.success());
    Ok(())
}

#[test]
fn invalid_input_and_quiet_mode_have_correct_streams_and_exit_codes() -> TestResult {
    let root = tempfile::tempdir()?;
    for args in [
        &["instance", "create", "../escape", "--version", "1.21.1"][..],
        &["instance", "info", "missing"],
        &["not-a-command"],
        &["instance", "create", "survival"],
    ] {
        let out = prism(root.path(), args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
    let out = prism(root.path(), &["--quiet", "instance", "list"])?;
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
    assert!(out.stderr.is_empty());
    Ok(())
}

#[test]
fn concurrent_creators_never_overwrite_each_other() -> TestResult {
    let root = tempfile::tempdir()?;
    let spawn = |name: &str| {
        Command::new(env!("CARGO_BIN_EXE_tui-mc"))
            .arg("--root")
            .arg(root.path())
            .args([
                "instance",
                "create",
                "shared",
                "--version",
                "1.21.1",
                "--name",
                name,
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
    };
    let a = spawn("creator-a")?;
    let b = spawn("creator-b")?;
    let a = a.wait_with_output()?;
    let b = b.wait_with_output()?;
    assert_ne!(a.status.success(), b.status.success());
    let out = prism(root.path(), &["--json", "instance", "info", "shared"])?;
    assert!(out.status.success());
    let record: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert!(record["name"] == "creator-a" || record["name"] == "creator-b");
    Ok(())
}

#[test]
fn recovery_cleans_only_known_scratch_and_corrupt_config_is_preserved() -> TestResult {
    let root = tempfile::tempdir()?;
    let stage = root
        .path()
        .join("data/instances/.prism-transactions/create-survival");
    std::fs::create_dir_all(stage.join("minecraft"))?;
    std::fs::write(stage.join("instance.toml"), "truncated = [")?;
    assert!(prism(root.path(), &["instance", "list"])?.status.success());
    let recovery = prism(root.path(), &["instance", "recover", "--json"])?;
    assert!(recovery.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&recovery.stdout)?,
        serde_json::json!(["survival"])
    );
    assert!(!stage.exists());
    assert!(prism(root.path(), &["config", "init"])?.status.success());
    let config = root.path().join("config/config.toml");
    for text in [
        "",
        "# no schema",
        "schema_version = 2",
        "schema_version = 'bad'",
        "schema_version = 1\ninstances_dir = 'relative'",
        "not TOML",
    ] {
        std::fs::write(&config, text)?;
        let result = prism(root.path(), &["--json", "instance", "list"])?;
        assert!(!result.status.success(), "accepted {text:?}");
        assert!(result.stdout.is_empty());
        assert_eq!(std::fs::read_to_string(&config)?, text);
    }
    Ok(())
}

#[test]
fn new_commands_fail_cleanly_without_cache_or_runtime() -> TestResult {
    let root = tempfile::tempdir()?;
    let absent = root.path().join("absent-root");
    for args in [
        &["--json", "version", "list", "--offline"][..],
        &["--json", "version", "info", "latest-release", "--offline"],
        &["java", "test", "definitely-absent-java"],
        &["java", "resolve", "--major", "0"],
    ] {
        let output = prism(&absent, args)?;
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    assert!(!absent.exists());
    Ok(())
}

#[test]
fn phase1_commands_and_authentication_gate_do_not_fabricate_success() -> TestResult {
    let root = tempfile::tempdir()?;
    let absent = root.path().join("absent");
    for args in [
        &["--json", "launch", "missing"][..],
        &["--json", "launch", "missing", "--detach"],
        &["--json", "account", "login"],
        &["--json", "instance", "prepare", "missing", "--offline"],
        &[
            "--json",
            "java",
            "remove",
            "rt-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ],
    ] {
        let out = prism(&absent, args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let error: serde_json::Value = serde_json::from_slice(&out.stderr)?;
        assert!(error["error"]["code"].is_string());
    }
    assert!(!absent.exists());
    let out = prism(&absent, &["--json", "account", "list"])?;
    assert!(out.status.success());
    let registry: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(registry["accounts"], serde_json::json!([]));
    assert_eq!(registry["selected"], serde_json::Value::Null);
    assert!(!absent.exists());
    assert!(prism(&absent, &["java", "managed"])?.status.success());
    assert!(!absent.exists());
    assert!(prism(&absent, &["account", "setup"])?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn termination_signal_cancels_and_reaps_a_java_probe() -> TestResult {
    use std::{
        os::unix::fs::PermissionsExt,
        process::Stdio,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir()?;
    let java = root.path().join("java");
    std::fs::write(
        &java,
        "#!/bin/sh\nprintf '%s' $$ > \"$0.pid\"\nexec /bin/sleep 30\n",
    )?;
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o700))?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_tui-mc"))
        .arg("--root")
        .arg(root.path())
        .args(["--json", "java", "test"])
        .arg(&java)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    let registered = loop {
        let status = std::fs::read_to_string(format!("/proc/{}/status", child.id()))?;
        let mask = status
            .lines()
            .find_map(|line| line.strip_prefix("SigCgt:\t"))
            .and_then(|value| u64::from_str_radix(value.trim(), 16).ok())
            .unwrap_or(0);
        if java.with_extension("pid").exists() && mask & (1 << 14) != 0 {
            break true;
        }
        if child.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(2) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if !registered {
        child.kill()?;
        child.wait()?;
        return Err("probe/signal registration did not become ready".into());
    }
    let java_pid = std::fs::read_to_string(java.with_extension("pid"))?.parse::<u32>()?;
    let sent = Command::new("/usr/bin/kill")
        .args(["-TERM", &child.id().to_string()])
        .status()?;
    assert!(sent.success());
    let start = Instant::now();
    while child.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    if child.try_wait()?.is_none() {
        child.kill()?;
        child.wait()?;
        return Err("interrupted CLI did not exit".into());
    }
    let result = child.wait_with_output()?;
    assert_eq!(result.status.code(), Some(130));
    assert!(!Path::new("/proc").join(java_pid.to_string()).exists());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(error["error"]["code"], "cancelled");
    Ok(())
}

#[test]
fn completions_and_system_report_need_no_network_or_subprocess() -> TestResult {
    let t = tempfile::tempdir()?;
    for (shell, marker) in [
        ("bash", "_tui__mc()"),
        ("zsh", "#compdef tui-mc"),
        ("fish", "complete -c tui-mc"),
    ] {
        let out = prism(t.path(), &["completions", shell])?;
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout)?;
        assert!(
            text.contains(marker) && text.contains("modpack") && text.contains("resourcepack"),
            "{shell}"
        );
    }
    let out = prism(t.path(), &["--json", "system", "info"])?;
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert!(
        v["system"]["architecture"].is_string() && v["system"]["sandbox"]["bwrap"].is_boolean()
    );
    assert!(v["java"].is_null(), "Java probing is opt-in");
    Ok(())
}

#[test]
fn content_commands_refuse_unsafe_input_offline() -> TestResult {
    let t = tempfile::tempdir()?;
    let root = t.path();
    assert!(
        prism(root, &["instance", "create", "van", "--version", "fixture"])?
            .status
            .success()
    );
    // Mods are never installed into Vanilla; the failure needs no network.
    let out = prism(
        root,
        &["--json", "mod", "import", "x.jar", "--instance", "van"],
    )?;
    assert!(!out.status.success());
    // Hostile modpack paths are refused before anything is written.
    let pack = root.join("evil.mrpack");
    {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::fs::File::create(&pack)?);
        w.start_file(
            "modrinth.index.json",
            zip::write::SimpleFileOptions::default(),
        )?;
        w.write_all(br#"{"formatVersion":1,"game":"minecraft","versionId":"1","name":"x","dependencies":{"minecraft":"1.20.1"},"files":[{"path":"../../escape.jar","hashes":{"sha1":"0123456789abcdef0123456789abcdef01234567","sha512":"aa"},"downloads":["https://cdn.modrinth.com/x"],"fileSize":1}]}"#)?;
        w.finish()?;
    }
    let out = prism(
        root,
        &[
            "modpack",
            "install",
            pack.to_str().ok_or("utf8")?,
            "--id",
            "evil",
        ],
    )?;
    assert!(!out.status.success());
    assert!(!root.join("data/instances/evil").exists());
    assert!(!root.join("escape.jar").exists());
    // Shader settings on a synthetic directory pack: discover, set, export.
    let sp = root.join("data/instances/van/minecraft/shaderpacks/Synthetic/shaders");
    std::fs::create_dir_all(&sp)?;
    std::fs::write(
        sp.join("final.fsh"),
        "#define BLOOM\n#ifdef BLOOM\n#endif\n#define QUALITY 2 // [1 2 3]\n",
    )?;
    let out = prism(
        root,
        &[
            "--json",
            "shader",
            "settings",
            "show",
            "Synthetic",
            "--instance",
            "van",
        ],
    )?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(v["settings"].as_array().map(Vec::len), Some(2));
    assert!(
        !prism(
            root,
            &[
                "shader",
                "settings",
                "set",
                "Synthetic",
                "--instance",
                "van",
                "QUALITY=9"
            ]
        )?
        .status
        .success()
    );
    assert!(
        prism(
            root,
            &[
                "shader",
                "settings",
                "set",
                "Synthetic",
                "--instance",
                "van",
                "QUALITY=3",
                "BLOOM=off"
            ]
        )?
        .status
        .success()
    );
    let txt = std::fs::read_to_string(
        root.join("data/instances/van/minecraft/shaderpacks/Synthetic.txt"),
    )?;
    assert!(txt.contains("QUALITY=3") && txt.contains("BLOOM=false"));
    let out = prism(
        root,
        &[
            "shader",
            "settings",
            "export",
            "Synthetic",
            "--instance",
            "van",
        ],
    )?;
    assert!(String::from_utf8(out.stdout)?.contains("QUALITY=3"));
    assert!(
        !prism(
            root,
            &["shader", "settings", "show", "../../x", "--instance", "van"]
        )?
        .status
        .success()
    );
    // Selecting a pack without Iris is refused rather than guessed.
    assert!(
        !prism(
            root,
            &["shader", "select", "Synthetic", "--instance", "van"]
        )?
        .status
        .success()
    );
    Ok(())
}

#[test]
fn prism_import_copies_a_synthetic_instance_without_touching_it() -> TestResult {
    let t = tempfile::tempdir()?;
    let src = t.path().join("prism/instances/Old World");
    std::fs::create_dir_all(src.join("minecraft/saves/W"))?;
    std::fs::create_dir_all(src.join("minecraft/logs"))?;
    std::fs::write(
        src.join("instance.cfg"),
        "[General]\nInstanceType=OneSix\nname=Old World\nWrapperCommand=evil\n",
    )?;
    std::fs::write(
        src.join("mmc-pack.json"),
        r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.20.1"}]}"#,
    )?;
    std::fs::write(src.join("minecraft/saves/W/level.dat"), "w")?;
    std::fs::write(src.join("minecraft/logs/latest.log"), "secret")?;
    std::fs::write(src.join("minecraft/options.txt"), "fov:0.5\n")?;
    let root = t.path().join("root");
    let source = t.path().join("prism/instances");
    let s = source.to_str().ok_or("utf8")?;
    let out = prism(
        &root,
        &["--json", "import", "prism", "--list", "--source", s],
    )?;
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout)?.contains("Old World"));
    let out = prism(
        &root,
        &[
            "import",
            "prism",
            "Old World",
            "--id",
            "old",
            "--source",
            s,
            "--dry-run",
        ],
    )?;
    let text = String::from_utf8(out.stdout)?;
    assert!(
        text.contains("WrapperCommand is not imported") && text.contains("logs"),
        "{text}"
    );
    assert!(
        !root.join("data/instances/old").exists(),
        "dry run writes nothing"
    );
    assert!(
        prism(
            &root,
            &["import", "prism", "Old World", "--id", "old", "--source", s]
        )?
        .status
        .success()
    );
    assert!(
        root.join("data/instances/old/minecraft/saves/W/level.dat")
            .is_file()
    );
    assert!(!root.join("data/instances/old/minecraft/logs").exists());
    assert_eq!(
        std::fs::read_to_string(src.join("minecraft/logs/latest.log"))?,
        "secret",
        "source untouched"
    );
    assert!(
        !prism(
            &root,
            &["import", "prism", "Old World", "--id", "old", "--source", s]
        )?
        .status
        .success(),
        "never overwrites"
    );
    Ok(())
}

#[test]
fn tui_refuses_without_a_terminal_and_cli_json_is_unchanged() -> TestResult {
    let t = tempfile::tempdir()?;
    let out = prism(t.path(), &["tui"])?;
    if out.status.code() == Some(2)
        && String::from_utf8_lossy(&out.stderr).contains("unrecognized subcommand")
    {
        return Ok(()); // CLI-only build (--no-default-features)
    }
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("interactive terminal"));
    let out = prism(t.path(), &["--json", "instance", "list"])?;
    assert_eq!(String::from_utf8(out.stdout)?.trim(), "[]");
    Ok(())
}

/// Game-file restriction (0.1.0-dev.13): the release binary never downloads Minecraft's game
/// files. Every CLI route that would (preparation, repair, loader
/// installation or removal, creating with a loader, a modpack with a
/// loader, a Prism import with a loader, `version fetch`) is refused with a
/// typed error before anything is created, and nothing needs the network
/// to refuse. Metadata-only creation and local inspection keep working.
#[test]
fn game_file_downloads_are_refused_on_every_route_and_nothing_is_created() -> TestResult {
    let t = tempfile::tempdir()?;
    let root = t.path().join("root");
    let restricted = |args: &[&str]| -> TestResult {
        let mut full = vec!["--json"];
        full.extend_from_slice(args);
        let out = prism(&root, &full)?;
        assert!(!out.status.success(), "{args:?} must fail");
        assert!(out.stdout.is_empty());
        let e: serde_json::Value = serde_json::from_slice(&out.stderr)?;
        assert_eq!(e["error"]["code"], "game_files_restricted", "{args:?}: {e}");
        assert!(
            e["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("ownership verification")),
            "{e}"
        );
        Ok(())
    };
    // Creating with a loader: refused, and the instance does not exist.
    restricted(&[
        "instance",
        "create",
        "fab",
        "--version",
        "1.20.1",
        "--loader",
        "fabric",
    ])?;
    restricted(&[
        "instance",
        "create",
        "neo",
        "--version",
        "1.21.1",
        "--loader",
        "neoforge",
    ])?;
    let list = prism(&root, &["--json", "instance", "list"])?;
    assert!(!String::from_utf8(list.stdout)?.contains("\"fab\""));
    // Metadata-only creation still works...
    assert!(
        prism(&root, &["instance", "create", "v", "--version", "1.20.1"])?
            .status
            .success()
    );
    // ...but preparing, repairing or adding a loader to it does not.
    restricted(&["instance", "prepare", "v"])?;
    restricted(&["instance", "prepare", "v", "--offline"])?;
    restricted(&["fabric", "install", "v"])?;
    restricted(&["quilt", "install", "v"])?;
    restricted(&["forge", "install", "v"])?;
    restricted(&["version", "fetch", "1.20.1", "--assets", "--libraries"])?;
    // Local inspection of the instance needs no download and still works.
    let info = prism(&root, &["--json", "instance", "info", "v"])?;
    assert!(
        info.status.success(),
        "{}",
        String::from_utf8_lossy(&info.stderr)
    );
    // A local modpack with a loader: refused before any download or instance.
    let pack = t.path().join("pack.mrpack");
    {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::fs::File::create(&pack)?);
        z.start_file(
            "modrinth.index.json",
            zip::write::SimpleFileOptions::default(),
        )?;
        z.write_all(br#"{"formatVersion":1,"game":"minecraft","versionId":"1","name":"P","files":[],"dependencies":{"minecraft":"1.20.1","fabric-loader":"0.16.0"}}"#)?;
        z.finish()?;
    }
    restricted(&[
        "modpack",
        "install",
        pack.to_str().ok_or("utf8")?,
        "--id",
        "pk",
    ])?;
    // A Prism Launcher instance that uses a loader: refused before creating.
    let src = t.path().join("prism/instances/Modded");
    std::fs::create_dir_all(src.join("minecraft"))?;
    std::fs::write(
        src.join("instance.cfg"),
        "[General]\nInstanceType=OneSix\nname=Modded\n",
    )?;
    std::fs::write(
        src.join("mmc-pack.json"),
        r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.0"}]}"#,
    )?;
    let s = t.path().join("prism/instances");
    restricted(&[
        "import",
        "prism",
        "Modded",
        "--id",
        "md",
        "--source",
        s.to_str().ok_or("utf8")?,
    ])?;
    // Only the metadata-only instance exists; no game file reached the cache.
    let list = String::from_utf8(prism(&root, &["--json", "instance", "list"])?.stdout)?;
    for absent in ["\"fab\"", "\"neo\"", "\"pk\"", "\"md\""] {
        assert!(!list.contains(absent), "{absent} was created: {list}");
    }
    assert!(list.contains("\"v\""));
    let objects = root.join("cache/objects");
    assert!(
        !objects.exists() || std::fs::read_dir(&objects)?.next().is_none(),
        "nothing was downloaded"
    );
    Ok(())
}

/// Game-file restriction: the help never advertises a restricted operation as an example, and
/// every restricted command says so in its own help.
#[test]
fn help_does_not_advertise_the_restricted_game_file_commands() -> TestResult {
    let t = tempfile::tempdir()?;
    let help = |args: &[&str]| -> std::io::Result<String> {
        let out = prism(t.path(), args)?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let top = help(&["--help"])?;
    let examples = top.split("Examples:").nth(1).ok_or("no examples")?;
    let examples_only = examples.split("\n\n").next().unwrap_or_default();
    for restricted in [
        "instance prepare",
        "version fetch",
        "fabric install",
        "--loader",
    ] {
        assert!(
            !examples_only.contains(restricted),
            "example advertises {restricted}: {examples_only}"
        );
    }
    assert!(top.contains("not downloaded") && top.contains("docs/AUTH_SETUP.md"));
    assert!(!top.contains("TUI is not implemented"));
    for args in [
        &["instance", "prepare", "--help"][..],
        &["version", "fetch", "--help"],
        &["instance", "create", "--help"],
        &["fabric", "install", "--help"],
        &["quilt", "install", "--help"],
        &["forge", "install", "--help"],
        &["neoforge", "install", "--help"],
        &["modpack", "install", "--help"],
        &["import", "prism", "--help"],
    ] {
        let h = help(args)?;
        assert!(
            h.contains("temporarily"),
            "{args:?} must say it is restricted: {h}"
        );
    }
    Ok(())
}

/// Bare `tui-mc` opens the TUI only in an interactive terminal; from a
/// script or pipe (and with --json/--quiet) it prints the help instead and
/// succeeds, without touching any launcher directory.
#[test]
fn bare_command_prints_help_without_a_terminal() -> TestResult {
    let t = tempfile::tempdir()?;
    let root = t.path().join("never created");
    for args in [&[][..], &["--json"], &["--quiet"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_tui-mc"))
            .arg("--root")
            .arg(&root)
            .args(args)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()?;
        assert!(out.status.success(), "{args:?}");
        let stdout = String::from_utf8(out.stdout)?;
        assert!(stdout.contains("Usage: tui-mc"), "{args:?}: {stdout}");
        assert!(!stdout.contains("\u{1b}[?1049h"), "no alternate screen");
    }
    assert!(!root.exists(), "help creates nothing");
    Ok(())
}
