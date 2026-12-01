use super::*;

fn index_bytes(metadata: &[u8]) -> Vec<u8> {
    serde_json::json!({"latest":{"release":"fixture","snapshot":"fixture"},"versions":[{"id":"fixture","type":"release","url":"https://piston-meta.mojang.com/fixture.json","sha1":downloads::sha1_hex(metadata),"releaseTime":"test timestamp"}]}).to_string().into_bytes()
}

#[test]
fn manifest_validates_duplicates_latest_and_official_urls()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes = index_bytes(b"metadata");
    let index = VersionIndex::parse(&bytes)?;
    assert_eq!(index.find("latest-release")?.id, "fixture");
    assert!(index.find("missing").is_err());
    let mut value: serde_json::Value = serde_json::from_slice(&bytes)?;
    let duplicate = value["versions"][0].clone();
    value["versions"]
        .as_array_mut()
        .ok_or("fixture array missing")?
        .push(duplicate);
    assert!(VersionIndex::parse(value.to_string().as_bytes()).is_err());
    assert!(official_metadata_url("http://piston-meta.mojang.com/file").is_err());
    assert!(official_metadata_url("https://piston-meta.mojang.com.evil.test/file").is_err());
    assert!(official_metadata_url("https://user:secret@piston-meta.mojang.com/file").is_err());
    Ok(())
}

#[tokio::test]
async fn offline_resolution_requires_verified_metadata_and_never_rewrites_corruption()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let metadata = br#"{"id":"fixture","type":"release","mainClass":"example.Main","javaVersion":{"component":"fixture-runtime","majorVersion":25}}"#;
    let manager = DownloadManager::new(root.path().into(), 1)?;
    let service = VersionService::new(manager);
    write_index_snapshot(
        &root.path().join("metadata/version-index.json"),
        &index_bytes(metadata),
    )?;
    let hash = downloads::sha1_hex(metadata);
    let path = service.downloads().store_bytes(&hash, metadata)?;
    assert_eq!(
        service
            .resolve("latest-release", true, &Cancellation::default())
            .await?
            .java_version
            .ok_or("Java requirement missing")?
            .major_version,
        25
    );
    std::fs::write(&path, "corrupt cached metadata")?;
    assert!(matches!(
        service
            .resolve("fixture", true, &Cancellation::default())
            .await,
        Err(Error::Integrity { .. })
    ));
    assert_eq!(std::fs::read_to_string(&path)?, "corrupt cached metadata");
    Ok(())
}

#[test]
fn metadata_paths_ids_and_java_requirements_are_validated()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    for text in [
        "../escape",
        "a/../escape",
        "/absolute",
        "a\\escape",
        "C:/escape",
        "a//b",
        "./a",
    ] {
        assert!(safe_relative_path(text).is_err(), "accepted {text}");
    }
    assert_eq!(
        safe_relative_path("org/example/test.jar")?,
        PathBuf::from("org/example/test.jar")
    );
    assert!(VersionMetadata::parse(br#"{"id":"other","type":"release"}"#, "fixture").is_err());
    assert!(VersionMetadata::parse(br#"{"id":"fixture","type":"release","javaVersion":{"component":"runtime","majorVersion":0}}"#, "fixture").is_err());
    assert!(VersionMetadata::parse(b"corrupt", "fixture").is_err());
    Ok(())
}

#[test]
fn library_rules_apply_in_order_and_refuse_unknown_host_version_matching() -> Result<()> {
    let rules = vec![
        serde_json::json!({"action":"allow"}),
        serde_json::json!({"action":"disallow","os":{"name":"linux"}}),
    ];
    assert!(!rules_allow(&rules, "linux", "x86_64")?);
    assert!(rules_allow(&rules, "windows", "x86_64")?);
    assert!(
        rules_allow(
            &[serde_json::json!({"action":"allow","os":{"name":"linux","version":".*"}})],
            "linux",
            "x86_64"
        )
        .is_err()
    );
    assert!(!rules_allow(
        &[serde_json::json!({"action":"allow","features":{"is_demo_user":true}})],
        "linux",
        "x86_64"
    )?);
    Ok(())
}
