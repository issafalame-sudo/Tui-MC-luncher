use super::*;

const FORGE_XML: &[u8] = include_bytes!("../../../../fixtures/loaders/forge-maven-metadata.xml");
const NEO_XML: &[u8] = include_bytes!("../../../../fixtures/loaders/neoforge-maven-metadata.xml");
const PROMOS: &str = include_str!("../../../../fixtures/loaders/forge-promotions.json");

#[test]
fn metadata_rejects_entities_paths_and_empty() {
    assert!(parse_versions(b"<!DOCTYPE foo><version>x</version>").is_err());
    assert!(parse_versions(b"<version>&xxe;</version>").is_err());
    assert!(parse_versions(b"<version>../bad</version>").is_err());
    assert!(parse_versions(b"<version>a/b</version>").is_err());
    assert!(parse_versions(b"<metadata/>").is_err());
    assert!(parse_versions(b"<version>1</version><version>1</version>").is_err());
    // The standard XML prolog is accepted.
    assert_eq!(
        parse_versions(b"<?xml version=\"1.0\"?><versions><version>21.1.1</version><version>21.2.0-beta</version></versions>")
            .map(|v| v.len())
            .ok(),
        Some(2)
    );
}

#[test]
fn neoforge_minecraft_mapping_follows_official_scheme() {
    for (v, mc) in [
        ("21.1.268", Some("1.21.1")),
        ("21.0.167", Some("1.21")),
        ("20.2.3-beta", Some("1.20.2")),
        ("20.4.237", Some("1.20.4")),
        ("26.1.2.130", Some("26.1.2")),
        ("26.3.0.118", Some("26.3")),
        ("26.1.0.0-alpha.1+snapshot-1", None),
        ("0.25w14craftmine.3-beta", None),
        ("19.1.1", None),
    ] {
        assert_eq!(neoforge_minecraft(v).as_deref(), mc, "{v}");
    }
}

#[test]
fn real_forge_metadata_orders_numerically_and_selects_recommended()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let artifacts = parse_versions(FORGE_XML)?;
    // Upstream order is not chronological (47.4.5 precedes 47.4.4 etc.).
    let promos: BTreeMap<String, String> = serde_json::from_str(PROMOS)?;
    let list = map_versions(LoaderKind::Forge, &artifacts, &promos);
    let mc: Vec<_> = list
        .iter()
        .filter(|v| v.minecraft.as_deref() == Some("1.20.1"))
        .cloned()
        .collect();
    assert_eq!(mc[0].version, "47.4.29");
    for pair in mc.windows(2) {
        assert_eq!(
            versions::compare(&pair[0].version, &pair[1].version),
            std::cmp::Ordering::Greater
        );
    }
    let selected = select(&mc, LoaderKind::Forge, None)?;
    assert_eq!(selected.version, "47.4.28");
    assert!(selected.recommended);
    assert_eq!(selected.artifact_version, "1.20.1-47.4.28");
    assert_eq!(
        select(&mc, LoaderKind::Forge, Some("47.4.29"))?.version,
        "47.4.29"
    );
    assert!(select(&mc, LoaderKind::Forge, Some("99.0.0")).is_err());
    Ok(())
}

#[test]
fn real_neoforge_metadata_classifies_channels()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let artifacts = parse_versions(NEO_XML)?;
    let list = map_versions(LoaderKind::NeoForge, &artifacts, &BTreeMap::new());
    let beta: Vec<_> = list
        .iter()
        .filter(|v| v.minecraft.as_deref() == Some("1.20.2"))
        .collect();
    assert!(!beta.is_empty());
    assert!(beta.iter().all(|v| v.channel == Channel::Beta && !v.stable));
    // No implicit selection of experimental builds.
    let only_beta: Vec<_> = beta.into_iter().cloned().collect();
    assert!(select(&only_beta, LoaderKind::NeoForge, None).is_err());
    assert!(
        select(
            &only_beta,
            LoaderKind::NeoForge,
            Some(&only_beta[0].version)
        )
        .is_ok()
    );
    let snapshot = list
        .iter()
        .find(|v| v.version.starts_with("26.1.0.0-alpha"))
        .ok_or("fixture lacks snapshot build")?;
    assert_eq!(snapshot.channel, Channel::Snapshot);
    assert_eq!(snapshot.minecraft, None);
    let april = list
        .iter()
        .find(|v| v.version.contains("craftmine"))
        .ok_or("fixture lacks april build")?;
    assert_ne!(april.channel, Channel::ReleaseCandidate);
    let stable: Vec<_> = list
        .iter()
        .filter(|v| v.minecraft.as_deref() == Some("1.21.1"))
        .cloned()
        .collect();
    let newest = select(&stable, LoaderKind::NeoForge, None)?;
    assert!(
        stable
            .iter()
            .all(|v| versions::compare(&newest.version, &v.version).is_ge())
    );
    Ok(())
}

#[test]
fn processor_tokens_expand_strictly() -> Result<()> {
    let values = BTreeMap::from([
        ("SIDE".to_owned(), "client".to_owned()),
        ("ROOT".to_owned(), "/prism/root".to_owned()),
    ]);
    assert_eq!(expand("{SIDE}", &values)?, "client");
    assert_eq!(expand("{ROOT}/x", &values)?, "/prism/root/x");
    assert_eq!(
        expand("[net.minecraft:client:1.0:slim]", &values)?,
        "/prism/libraries/net/minecraft/client/1.0/client-1.0-slim.jar"
    );
    assert!(expand("{UNKNOWN}", &values).is_err());
    assert!(expand("{SIDE", &values).is_err());
    assert!(expand("[../../etc:passwd:1]", &values).is_err());
    // Literal arguments pass through unchanged as one argv entry (no shell).
    assert_eq!(expand("--a=$(rm -rf ~)", &values)?, "--a=$(rm -rf ~)");
    Ok(())
}

#[test]
fn library_descriptors_require_official_hosts_and_matching_paths() -> Result<()> {
    let f = family(LoaderKind::NeoForge)?;
    let good = serde_json::json!({"name":"a.b:c:1","downloads":{"artifact":{
        "path":"a/b/c/1/c-1.jar","url":"https://maven.neoforged.net/releases/a/b/c/1/c-1.jar",
        "sha1":"0123456789abcdef0123456789abcdef01234567","size":1}}});
    assert!(library(&good, &f)?.2.is_some());
    let embedded = serde_json::json!({"name":"a.b:c:1","downloads":{"artifact":{
        "path":"a/b/c/1/c-1.jar","url":"","sha1":"","size":0}}});
    assert!(library(&embedded, &f)?.2.is_none());
    for bad in [
        serde_json::json!({"name":"a.b:c:1","downloads":{"artifact":{"path":"a/b/c/1/c-1.jar",
            "url":"https://evil.example/a/b/c/1/c-1.jar","sha1":"0123456789abcdef0123456789abcdef01234567","size":1}}}),
        serde_json::json!({"name":"a.b:c:1","downloads":{"artifact":{"path":"../../x.jar",
            "url":"https://maven.neoforged.net/releases/a/b/c/1/c-1.jar","sha1":"0123456789abcdef0123456789abcdef01234567","size":1}}}),
        serde_json::json!({"name":"a.b:c:1","downloads":{"artifact":{"path":"a/b/c/1/c-1.jar",
            "url":"http://maven.neoforged.net/releases/a/b/c/1/c-1.jar","sha1":"0123456789abcdef0123456789abcdef01234567","size":1}}}),
        serde_json::json!({"name":"a.b:c:1","downloads":{"artifact":{"path":"a/b/c/1/c-1.jar",
            "url":"https://maven.neoforged.net/releases/a/b/c/1/c-1.jar","sha1":"nothex","size":1}}}),
    ] {
        assert!(library(&bad, &f).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn stage_recovery_removes_only_owned_stages() -> std::result::Result<(), Box<dyn std::error::Error>>
{
    let t = tempfile::tempdir()?;
    let owned = t.path().join("stage-abc");
    std::fs::create_dir_all(owned.join("libraries"))?;
    std::fs::write(owned.join(".prism-stage.json"), "{}")?;
    let foreign = t.path().join("stage-foreign");
    std::fs::create_dir(&foreign)?;
    let other = t.path().join("keep");
    std::fs::create_dir(&other)?;
    recover_stages(t.path())?;
    assert!(!owned.exists());
    assert!(foreign.exists() && other.exists());
    Ok(())
}

#[test]
fn processor_output_links_are_refused() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    std::fs::create_dir_all(t.path().join("a"))?;
    std::fs::write(t.path().join("a/out.jar"), "x")?;
    let mut found = Vec::new();
    walk(t.path(), t.path(), &mut found)?;
    assert_eq!(found, ["a/out.jar"]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", t.path().join("a/link"))?;
        let mut found = Vec::new();
        assert!(walk(t.path(), t.path(), &mut found).is_err());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn processor_java_must_be_a_runtime_home_not_a_wrapper()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let fake = t.path().join("wrapper/bin/java");
    std::fs::create_dir_all(fake.parent().ok_or("parent")?)?;
    std::fs::write(&fake, "#!/bin/sh\n")?;
    // dev.5 bound the parent of bin/ — e.g. all of $HOME for ~/bin/java.
    assert!(java_binding(&fake).is_err());
    std::fs::create_dir_all(t.path().join("wrapper/lib"))?;
    std::fs::write(t.path().join("wrapper/release"), "JAVA_VERSION=\"21\"\n")?;
    std::fs::write(t.path().join("wrapper/lib/modules"), "jimage")?;
    let (inside, binds) = java_binding(&fake)?;
    assert!(inside.ends_with("bin/java") && binds.len() == 1 && !binds[0].writable);
    Ok(())
}
