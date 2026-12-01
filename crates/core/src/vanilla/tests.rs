use super::*;
use std::io::Write;

fn cached(dm: &DownloadManager, bytes: &[u8]) -> Result<Artifact> {
    let hash = crate::downloads::sha1_hex(bytes);
    dm.store_bytes(&hash, bytes)?;
    Ok(Artifact {
        url: "https://piston-data.mojang.com/fixture".into(),
        sha1: hash,
        size: bytes.len() as u64,
    })
}

#[tokio::test]
async fn offline_preparation_native_legacy_layout_repair_and_launch_arguments()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let dm = DownloadManager::new(root.path().join("cache 世界"), 2)?;
    let client = cached(&dm, b"fixture client not a real Minecraft JAR")?;
    let library = cached(&dm, b"fixture library")?;
    let asset = cached(&dm, b"fixture asset")?;
    let index = serde_json::json!({"objects":{"sounds/test.ogg":{"hash":asset.sha1,"size":asset.size}},"virtual":true,"map_to_resources":true});
    let index_descriptor = cached(&dm, index.to_string().as_bytes())?;
    let mut native_zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    native_zip.start_file("libfixture.so", zip::write::SimpleFileOptions::default())?;
    native_zip.write_all(b"fixture native")?;
    let native = cached(&dm, &native_zip.finish()?.into_inner())?;
    let metadata = serde_json::json!({"id":"fixture","type":"release","mainClass":"example.Main","javaVersion":{"component":"fixture-runtime","majorVersion":25},"downloads":{"client":client},
      "assetIndex":{"id":"fixture","url":index_descriptor.url,"sha1":index_descriptor.sha1,"size":index_descriptor.size},
      "libraries":[{"name":"test:lib:1","downloads":{"artifact":{"path":"test/lib.jar","url":library.url,"sha1":library.sha1,"size":library.size},"classifiers":{"test-native":{"path":"test/native.jar","url":native.url,"sha1":native.sha1,"size":native.size}}},"natives":{RuleContext::host().os:"test-native"}}],
      "arguments":{"jvm":["-Djava.library.path=${natives_directory}","-cp","${classpath}"],"game":["--username","${auth_player_name}","--accessToken","${auth_access_token}","--gameDir","${game_directory}",{"rules":[{"action":"allow","features":{"has_custom_resolution":true}}],"value":["--width","${resolution_width}"]}]}});
    let meta = cached(&dm, metadata.to_string().as_bytes())?;
    files::json(
        &dm.root().join("metadata/version-index.json"),
        &serde_json::json!({"latest":{"release":"fixture","snapshot":"fixture"},"versions":[{"id":"fixture","type":"release","url":"https://piston-meta.mojang.com/fixture.json","sha1":meta.sha1,"releaseTime":"fixture"}]}),
    )?;
    let store = InstanceStore::new(root.path().join("instances with spaces 世界"));
    store.create(&store.plan("fixture", None, "fixture")?)?;
    let installer = VanillaInstaller {
        downloads: dm,
        shared: root.path().join("shared minecraft 世界"),
    };
    let cancellation = Cancellation::default();
    let future = installer.prepare(&store, "fixture", true, &cancellation);
    assert!(
        std::mem::size_of_val(&future) < 128 * 1024,
        "preparation future has excessive inline stack storage"
    );
    let prepared = future.await?;
    assert_eq!(
        std::fs::read(prepared.natives_directory.join("libfixture.so"))?,
        b"fixture native"
    );
    assert_eq!(
        std::fs::read(prepared.game_directory.join("resources/sounds/test.ogg"))?,
        b"fixture asset"
    );
    assert_eq!(
        std::fs::read(prepared.assets_root.join("virtual/fixture/sounds/test.ogg"))?,
        b"fixture asset"
    );
    let session = crate::auth::VerifiedSession::acquire(
        &crate::auth::SyntheticProvider { owns: true },
        &Cancellation::default(),
    )
    .await?;
    let command = crate::launch::build(
        &prepared,
        PathBuf::from("java"),
        &crate::launch::LaunchSettings::default(),
        &session,
    )?;
    let preview = command.preview();
    let json = serde_json::to_string(&preview)?;
    assert!(!json.contains("synthetic-test-only-credential"));
    assert!(
        preview
            .args
            .contains(&prepared.game_directory.display().to_string())
    );
    let path = prepared.classpath.last().ok_or("classpath empty")?;
    std::fs::write(path, "damaged")?;
    assert!(matches!(
        crate::process::run(
            command,
            &store.root().join("fixture"),
            &root.path().join("runtimes"),
            crate::process::RunOptions {
                prepared: Some(prepared.clone()),
                ..crate::process::RunOptions::default()
            },
            &Cancellation::default(),
            |_| Ok(())
        )
        .await,
        Err(Error::Integrity { .. })
    ));
    assert!(!store.root().join("fixture/.prism/process.json").exists());
    assert!(prepared.verify(&Cancellation::default()).await.is_err());
    let repaired = installer
        .prepare(&store, "fixture", true, &Cancellation::default())
        .await?;
    repaired.verify(&Cancellation::default()).await?;
    // Custom legacy resources must be preserved instead of silently repaired.
    std::fs::write(
        prepared.game_directory.join("resources/sounds/test.ogg"),
        "user resource",
    )?;
    assert!(
        installer
            .prepare(&store, "fixture", true, &Cancellation::default())
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(prepared.game_directory.join("resources/sounds/test.ogg"))?,
        "user resource"
    );
    Ok(())
}
