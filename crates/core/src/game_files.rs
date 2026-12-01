//! Temporary restriction on Minecraft's proprietary game files (owner
//! decision D9, 0.1.0-dev.13).
//!
//! Until Microsoft sign-in and game-ownership verification are available,
//! the launcher does not download Minecraft's client or server JARs, their
//! obfuscation mappings, Mojang's libraries or the game assets. Every path
//! that would (Vanilla preparation and repair, mod-loader installation and
//! removal, modpack creation, `version fetch`, background TUI tasks)
//! calls [`check`] before it creates, locks or downloads anything, and
//! the download manager refuses the hosts and objects in
//! [`restricted_url`] as a second line of defence.
//!
//! Not restricted: version and loader metadata, metadata-only instances,
//! official Java runtimes, Modrinth content, worlds, servers, settings and
//! local inspection of existing installations (`instance verify`/`info`).
//!
//! There is no runtime switch: no environment variable, option or
//! configuration lifts it. Only this crate's own unit tests may run the
//! preparation engine against synthetic local fixtures (`cfg(test)`,
//! compiled out of every build). Lifting the restriction for real is a
//! source change, made only once authentication and ownership checks
//! exist (see KNOWN_ISSUES.md and docs/RELEASE-DECISIONS.md, D9).
use crate::{Error, Result};

/// The restriction is part of this build.
pub const RESTRICTED: bool = true;

/// Short explanation shown by the CLI and TUI (English; the TUI has its own
/// localized text).
pub const EXPLANATION: &str = "temporarily disabled in this technical pre-alpha: TUI MC Launcher does not download Minecraft's game files (client, libraries, assets) until Microsoft sign-in and game-ownership verification are available. Nothing was downloaded or changed";

#[cfg(test)]
thread_local! {
    /// Core unit tests run the engine on synthetic fixtures unless a test
    /// asks for the production behaviour with [`enforce_for_test`].
    static ENFORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether game-file downloads are refused right now.
pub fn restricted() -> bool {
    #[cfg(test)]
    {
        RESTRICTED && ENFORCED.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        RESTRICTED
    }
}

/// Refuse `operation` while the restriction applies.
pub fn check(operation: &'static str) -> Result<()> {
    if restricted() {
        Err(Error::Restricted { operation })
    } else {
        Ok(())
    }
}

/// Mojang hosts and objects that are proprietary game files: libraries,
/// assets, and client or server JARs and mappings. Metadata (version
/// manifests, version JSON, asset indexes) and Java runtimes stay allowed.
pub fn restricted_url(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if matches!(
        host.as_str(),
        "libraries.minecraft.net" | "resources.download.minecraft.net"
    ) {
        return true;
    }
    let mojang = host == "mojang.com" || host.ends_with(".mojang.com");
    let name = url.path().rsplit('/').next().unwrap_or_default();
    mojang
        && matches!(
            name,
            "client.jar" | "server.jar" | "client.txt" | "server.txt" | "windows_server.exe"
        )
}

/// Production behaviour inside this crate's tests, for the current thread.
#[cfg(test)]
pub fn enforce_for_test() -> EnforceGuard {
    ENFORCED.with(|e| e.set(true));
    EnforceGuard
}
#[cfg(test)]
pub struct EnforceGuard;
#[cfg(test)]
impl Drop for EnforceGuard {
    fn drop(&mut self) {
        ENFORCED.with(|e| e.set(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        downloads::{Artifact, Cancellation, DownloadManager},
        installation,
        instances::InstanceStore,
        loaders::LoaderKind,
        vanilla::VanillaInstaller,
    };

    #[test]
    fn the_build_restricts_and_names_the_restriction() {
        // A build with the restriction off must fail this test.
        const { assert!(RESTRICTED) };
        let e = Error::Restricted { operation: "x" };
        assert_eq!(e.code(), "game_files_restricted");
        assert!(e.to_string().contains("ownership verification"));
    }

    #[test]
    fn proprietary_game_files_are_recognized_and_metadata_is_not() {
        let r = |u: &str| reqwest::Url::parse(u).is_ok_and(|u| restricted_url(&u));
        for blocked in [
            "https://libraries.minecraft.net/com/mojang/brigadier/1.0.18/brigadier-1.0.18.jar",
            "https://resources.download.minecraft.net/ab/abcdef0123456789abcdef0123456789abcdef01",
            "https://piston-data.mojang.com/v1/objects/0123456789abcdef0123456789abcdef01234567/client.jar",
            "https://piston-data.mojang.com/v1/objects/0123456789abcdef0123456789abcdef01234567/server.jar",
            "https://piston-data.mojang.com/v1/objects/0123456789abcdef0123456789abcdef01234567/client.txt",
            "https://launcher.mojang.com/v1/objects/0123456789abcdef0123456789abcdef01234567/client.jar",
            "https://LIBRARIES.minecraft.net/x.jar",
        ] {
            assert!(
                reqwest::Url::parse(blocked).is_ok() && r(blocked),
                "{blocked}"
            );
        }
        for allowed in [
            "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
            "https://piston-meta.mojang.com/v1/packages/0123/1.21.1.json",
            "https://piston-meta.mojang.com/v1/packages/0123/17.json",
            "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0/all.json",
            "https://piston-data.mojang.com/v1/objects/0123456789abcdef0123456789abcdef01234567/java",
            "https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium.jar",
            "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.16.0/fabric-loader-0.16.0.jar",
            "https://example.com/client.jar",
        ] {
            assert!(!r(allowed), "{allowed}");
        }
    }

    /// Every core path to the game files refuses before creating, locking
    /// or downloading anything, and the download manager refuses the
    /// files themselves even when called directly.
    #[tokio::test]
    async fn every_core_path_refuses_before_touching_anything() -> Result<()> {
        let _enforced = enforce_for_test();
        let t = tempfile::tempdir().map_err(|e| Error::io("create", "tempdir", e))?;
        let store = InstanceStore::new(t.path().join("instances"));
        store.create(&store.plan("v", None, "1.21.1")?)?;
        let cache = t.path().join("cache");
        let installer = VanillaInstaller {
            downloads: DownloadManager::new(cache.clone(), 2)?,
            shared: t.path().join("shared"),
        };
        let c = Cancellation::default();
        let before: Vec<_> = walk(t.path());
        let restricted = |r: Result<()>| matches!(r, Err(Error::Restricted { .. }));
        assert!(restricted(
            installer.prepare(&store, "v", false, &c).await.map(|_| ())
        ));
        assert!(restricted(
            installer.prepare(&store, "v", true, &c).await.map(|_| ())
        ));
        assert!(restricted(
            installer
                .prepare(&store, "missing", false, &c)
                .await
                .map(|_| ())
        ));
        let fabric = installation::LoaderRequest {
            kind: LoaderKind::Fabric,
            version: None,
            processor_java: None,
        };
        assert!(restricted(
            installation::change_loader(&installer, &store, "v", Some(fabric), false, &c)
                .await
                .map(|_| ())
        ));
        assert!(restricted(
            installation::remove_loader(&installer, &store, "v", LoaderKind::Fabric, false, &c)
                .await
                .map(|_| ())
        ));
        for url in [
            "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar",
            "https://resources.download.minecraft.net/00/0000000000000000000000000000000000000000",
            "https://piston-data.mojang.com/v1/objects/0000000000000000000000000000000000000000/client.jar",
        ] {
            let a = Artifact {
                url: url.into(),
                sha1: "0".repeat(40),
                size: 1,
            };
            assert!(restricted(
                installer.downloads.fetch(&a, &c).await.map(|_| ())
            ));
            assert!(restricted(
                installer
                    .downloads
                    .fetch_many(vec![a], &c)
                    .await
                    .map(|_| ())
            ));
        }
        assert_eq!(walk(t.path()), before, "nothing was created or changed");
        assert!(!cache.exists(), "no cache, lease or download");
        Ok(())
    }

    fn walk(p: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
            out.push(e.path());
            if e.path().is_dir() {
                out.extend(walk(&e.path()));
            }
        }
        out.sort();
        out
    }
}
