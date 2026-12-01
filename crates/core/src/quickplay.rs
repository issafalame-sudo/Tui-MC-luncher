//! Direct joining ("Quick Play"): launch straight into a world or server.
//!
//! Evidence (dev.9 research, official Mojang metadata and client JARs):
//! - Version JSONs from snapshot 23w14a (1.20) on declare, in
//!   `arguments.game`, `--quickPlaySingleplayer ${quickPlaySingleplayer}`,
//!   `--quickPlayMultiplayer ${quickPlayMultiplayer}`, `--quickPlayRealms`
//!   and `--quickPlayPath`, each behind a launcher feature rule
//!   (`is_quick_play_singleplayer`, `is_quick_play_multiplayer`, …).
//!   23w13a and 1.19.4 declare none.
//! - Older clients' `net.minecraft.client.main.Main` accepts `--server` and
//!   `--port` (present in 1.7.10, 1.12.2 and 1.16.5; absent from 1.20.1).
//!   These are not declared in metadata, so support is detected from the
//!   class file's own option names, never assumed from a version number.
//!
//! Support is therefore decided per prepared instance from its metadata and
//! client JAR. Singleplayer joining needs Quick Play; multiplayer falls back
//! to `--server/--port` where the client has them. The world argument is
//! the world's folder name under `saves/` (what Minecraft looks up), never
//! its display name. Values are passed as separate process arguments; no
//! shell is involved.
use crate::{
    Error, Result, downloads::Cancellation, minecraft::VersionMetadata, vanilla::Prepared,
};
use serde::Serialize;
use std::{io::Read, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    /// World folder name under `saves/`.
    World { folder: String },
    /// Address exactly as configured (`host`, `host:port`, `[v6]:port`).
    Server { address: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub struct Support {
    pub singleplayer: bool,
    pub multiplayer: bool,
    /// `--server/--port` accepted by the client's main class.
    pub legacy_server: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    QuickPlaySingleplayer,
    QuickPlayMultiplayer,
    LegacyServer,
}

/// A validated join request, consumed by [`crate::launch::build`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Join {
    pub target: Target,
    pub method: Method,
    /// Feature flag to enable in the metadata rules (Quick Play).
    pub feature: Option<&'static str>,
    /// `(placeholder, value)` for the Quick Play argument.
    pub value: Option<(&'static str, String)>,
    /// Arguments appended after the game arguments (legacy join).
    pub extra_args: Vec<String>,
    pub notes: Vec<String>,
}

/// Quick Play features declared by the version's game arguments.
pub fn metadata_support(metadata: &VersionMetadata) -> (bool, bool) {
    let mut sp = false;
    let mut mp = false;
    let Some(game) = metadata
        .arguments
        .as_ref()
        .and_then(|a| a.get("game"))
        .and_then(|g| g.as_array())
    else {
        return (false, false);
    };
    for arg in game {
        let Some(obj) = arg.as_object() else { continue };
        let features: Vec<&str> = obj
            .get("rules")
            .and_then(|r| r.as_array())
            .into_iter()
            .flatten()
            .filter_map(|r| r.get("features")?.as_object())
            .flat_map(|f| f.keys().map(String::as_str))
            .collect();
        let values: Vec<&str> = match obj.get("value") {
            Some(serde_json::Value::String(s)) => vec![s.as_str()],
            Some(serde_json::Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).collect(),
            _ => Vec::new(),
        };
        if features.contains(&"is_quick_play_singleplayer")
            && values.contains(&"--quickPlaySingleplayer")
            && values.contains(&"${quickPlaySingleplayer}")
        {
            sp = true;
        }
        if features.contains(&"is_quick_play_multiplayer")
            && values.contains(&"--quickPlayMultiplayer")
            && values.contains(&"${quickPlayMultiplayer}")
        {
            mp = true;
        }
    }
    (sp, mp)
}

/// Exact UTF-8 constants of a class file's constant pool (bounded parser).
pub fn class_utf8_constants(class: &[u8]) -> Result<Vec<String>> {
    let bad = || Error::Unsupported("malformed class file");
    if class.len() < 10 || class[..4] != [0xca, 0xfe, 0xba, 0xbe] {
        return Err(bad());
    }
    let count = u16::from_be_bytes([class[8], class[9]]) as usize;
    let mut pos = 10;
    let mut out = Vec::new();
    let mut i = 1;
    while i < count {
        let tag = *class.get(pos).ok_or_else(bad)?;
        pos += 1;
        let skip = match tag {
            1 => {
                let n = u16::from_be_bytes([
                    *class.get(pos).ok_or_else(bad)?,
                    *class.get(pos + 1).ok_or_else(bad)?,
                ]) as usize;
                let b = class.get(pos + 2..pos + 2 + n).ok_or_else(bad)?;
                out.push(String::from_utf8_lossy(b).into_owned());
                2 + n
            }
            7 | 8 | 16 | 19 | 20 => 2,
            15 => 3,
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => 4,
            5 | 6 => {
                i += 1; // 8-byte constants take two slots
                8
            }
            _ => return Err(bad()),
        };
        pos += skip;
        i += 1;
    }
    Ok(out)
}

/// Whether the client JAR's main class declares `--server` and `--port`.
pub fn legacy_server_supported(client_jar: &Path) -> Result<bool> {
    let file = crate::storage::open_regular(client_jar, false)?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("client JAR unreadable"))?;
    let Ok(entry) = zip.by_name("net/minecraft/client/main/Main.class") else {
        return Ok(false);
    };
    if entry.size() > 4 * 1024 * 1024 {
        return Err(Error::Unsupported("client main class too large"));
    }
    let mut bytes = Vec::new();
    entry
        .take(4 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unsupported("client JAR unreadable"))?;
    let utf8 = class_utf8_constants(&bytes)?;
    Ok(utf8.iter().any(|s| s == "server") && utf8.iter().any(|s| s == "port"))
}

/// Support of a prepared instance.
pub fn support(prepared: &Prepared) -> Result<Support> {
    let (singleplayer, multiplayer) = metadata_support(&prepared.metadata);
    let client = prepared
        .metadata
        .downloads
        .get("client")
        .map(|c| c.sha1.clone());
    let jar = prepared
        .files
        .iter()
        .find(|f| Some(&f.artifact.sha1) == client.as_ref())
        .map(|f| f.path.clone());
    let legacy_server = match (&jar, multiplayer) {
        (_, true) => false,
        (Some(j), false) => legacy_server_supported(j)?,
        (None, false) => false,
    };
    Ok(Support {
        singleplayer,
        multiplayer,
        legacy_server,
    })
}

/// Validate a target against the instance and its support; no network
/// except the SRV lookup a legacy join needs (Quick Play passes the
/// configured address to Minecraft, which resolves it itself).
pub async fn plan(
    prepared: &Prepared,
    support: Support,
    target: Target,
    cancel: &Cancellation,
) -> Result<Join> {
    match &target {
        Target::World { folder } => {
            crate::worlds::valid_folder(folder)?;
            if !support.singleplayer {
                return Err(Error::Unsupported(
                    "this Minecraft version has no Quick Play singleplayer support (it starts with 1.20 / 23w14a); launch normally and open the world from the menu",
                ));
            }
            let dir = prepared.game_directory.join("saves").join(folder);
            let meta = std::fs::symlink_metadata(&dir)
                .map_err(|_| Error::Invalid(format!("world {folder:?} not found")))?;
            if !meta.is_dir() || !dir.join("level.dat").is_file() {
                return Err(Error::Invalid(format!(
                    "{folder:?} is not a world folder (links are refused)"
                )));
            }
            Ok(Join {
                target: target.clone(),
                method: Method::QuickPlaySingleplayer,
                feature: Some("is_quick_play_singleplayer"),
                value: Some(("quickPlaySingleplayer", folder.clone())),
                extra_args: Vec::new(),
                notes: Vec::new(),
            })
        }
        Target::Server { address } => {
            let (host, explicit) = crate::dns::parse_address(address)?;
            if support.multiplayer {
                return Ok(Join {
                    target: target.clone(),
                    method: Method::QuickPlayMultiplayer,
                    feature: Some("is_quick_play_multiplayer"),
                    value: Some(("quickPlayMultiplayer", address.clone())),
                    extra_args: Vec::new(),
                    notes: vec![
                        "Minecraft resolves the address itself (including SRV records)".into(),
                    ],
                });
            }
            if !support.legacy_server {
                return Err(Error::Unsupported(
                    "this Minecraft version supports neither Quick Play nor --server/--port; launch normally and join from the server list",
                ));
            }
            // Old clients connect to host:port directly (no SRV), so an SRV
            // record is resolved here when no port was given.
            let mut notes = Vec::new();
            let (connect_host, port) = if explicit.is_some() {
                (host.clone(), explicit.unwrap_or(crate::dns::DEFAULT_PORT))
            } else {
                let e = crate::dns::endpoint(address, cancel).await?;
                if e.via_srv {
                    notes.push(format!("SRV record: connecting to {}:{} (this client version cannot follow SRV itself)", e.connect_host, e.connect_port));
                }
                if let Some(n) = e.note {
                    notes.push(n);
                }
                (e.connect_host, e.connect_port)
            };
            Ok(Join {
                target: target.clone(),
                method: Method::LegacyServer,
                feature: None,
                value: None,
                extra_args: vec![
                    "--server".into(),
                    connect_host,
                    "--port".into(),
                    port.to_string(),
                ],
                notes,
            })
        }
    }
}

/// Local validation shared by the CLI and the TUI, before any
/// authentication: the instance is prepared and (unless `supervised`, i.e.
/// the supervisor re-checking its own launch) not running, the world exists
/// and is not open in Minecraft, and the version supports the join.
pub async fn preflight(
    store: &crate::instances::InstanceStore,
    id: &str,
    target: Target,
    prepared: Option<&Prepared>,
    check_running: bool,
    cancel: &Cancellation,
) -> Result<Join> {
    store.get(id)?;
    let root = store.root().join(id);
    let owned;
    let prepared = match prepared {
        Some(p) => p,
        None => {
            owned = crate::installation::current(&root)?
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "{id} is not prepared yet; run `tui-mc instance prepare {id}` first"
                    ))
                })?
                .prepared;
            &owned
        }
    };
    if check_running {
        match crate::storage::FileLock::acquire(&root.join(".prism-process.lock")) {
            Ok(lock) => lock.finish(Ok(()))?,
            Err(_) => {
                return Err(Error::Invalid(format!(
                    "{id} is already running; a second launch is refused"
                )));
            }
        }
    }
    if let Target::World { folder } = &target {
        crate::worlds::valid_folder(folder)?;
        let dir = prepared.game_directory.join("saves").join(folder);
        if dir.is_dir() && crate::worlds::session_locked(&dir)? {
            return Err(Error::Invalid(format!(
                "{folder:?} is already open in Minecraft (session.lock held)"
            )));
        }
    }
    let support = support(prepared)?;
    plan(prepared, support, target, cancel).await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn meta(game: serde_json::Value) -> VersionMetadata {
        serde_json::from_value(serde_json::json!({"id":"x","type":"release","mainClass":"net.minecraft.client.main.Main","arguments":{"game":game,"jvm":[]},"downloads":{},"libraries":[]}))
            .unwrap_or_else(|e| unreachable!("{e}"))
    }
    /// The exact rule shapes from the official 1.20.1/1.21.1/26.3 metadata.
    pub(crate) fn official_quick_play() -> serde_json::Value {
        serde_json::json!(["--username","${auth_player_name}",
            {"rules":[{"action":"allow","features":{"has_quick_plays_support":true}}],"value":["--quickPlayPath","${quickPlayPath}"]},
            {"rules":[{"action":"allow","features":{"is_quick_play_singleplayer":true}}],"value":["--quickPlaySingleplayer","${quickPlaySingleplayer}"]},
            {"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]},
            {"rules":[{"action":"allow","features":{"is_quick_play_realms":true}}],"value":["--quickPlayRealms","${quickPlayRealms}"]}])
    }
    #[test]
    fn support_is_read_from_metadata_not_versions() {
        assert_eq!(metadata_support(&meta(official_quick_play())), (true, true));
        assert_eq!(
            metadata_support(&meta(serde_json::json!([
                "--username",
                "${auth_player_name}"
            ]))),
            (false, false),
            "1.19.4 shape"
        );
        // A rule without the matching placeholder is not trusted.
        let odd = serde_json::json!([{"rules":[{"action":"allow","features":{"is_quick_play_singleplayer":true}}],"value":["--somethingElse"]}]);
        assert_eq!(metadata_support(&meta(odd)), (false, false));
    }
    fn class_with(strings: &[&str]) -> Vec<u8> {
        let mut c = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52];
        c.extend_from_slice(&((strings.len() + 3) as u16).to_be_bytes());
        for s in strings {
            c.push(1);
            c.extend_from_slice(&(s.len() as u16).to_be_bytes());
            c.extend_from_slice(s.as_bytes());
        }
        c.extend_from_slice(&[5, 0, 0, 0, 0, 0, 0, 0, 1]); // a long: two slots
        c
    }
    #[test]
    fn legacy_options_are_read_from_the_class_constant_pool()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        assert!(
            class_utf8_constants(&class_with(&["server", "port"]))?.contains(&"port".to_owned())
        );
        assert!(
            class_utf8_constants(b"\xca\xfe\xba\xbe\0\0\0\x34\0\x05\x01\xff").is_err(),
            "truncated"
        );
        let t = tempfile::tempdir()?;
        for (name, strs, want) in [
            ("old.jar", vec!["server", "port", "width"], true),
            (
                "new.jar",
                vec!["quickPlaySingleplayer", "serverName"],
                false,
            ),
        ] {
            let p = t.path().join(name);
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p)?);
            z.start_file(
                "net/minecraft/client/main/Main.class",
                zip::write::SimpleFileOptions::default(),
            )?;
            std::io::Write::write_all(&mut z, &class_with(&strs))?;
            z.finish()?;
            assert_eq!(legacy_server_supported(&p)?, want, "{name}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    use crate::launch::{LaunchSettings, build_joining};
    type R = std::result::Result<(), Box<dyn std::error::Error>>;
    fn prepared(
        game: serde_json::Value,
        dir: &Path,
    ) -> std::result::Result<Prepared, Box<dyn std::error::Error>> {
        let metadata: VersionMetadata = serde_json::from_value(
            serde_json::json!({"id":"1.21.1","type":"release","mainClass":"net.minecraft.client.main.Main","arguments":{"game":game,"jvm":["-cp","${classpath}"]},"downloads":{},"libraries":[]}),
        )?;
        Ok(Prepared {
            schema: 1,
            instance_id: "a".into(),
            game_directory: dir.to_owned(),
            metadata,
            classpath: vec![dir.join("client.jar")],
            natives_directory: dir.join("n"),
            assets_root: dir.join("assets"),
            legacy_assets: dir.join("assets"),
            logging_file: None,
            files: vec![],
            native_files: vec![],
        })
    }
    async fn session() -> Result<crate::auth::VerifiedSession> {
        crate::auth::VerifiedSession::acquire(
            &crate::auth::SyntheticProvider { owns: true },
            &Cancellation::default(),
        )
        .await
    }
    #[tokio::test]
    async fn quick_play_singleplayer_uses_the_folder_as_one_argument() -> R {
        let t = tempfile::tempdir()?;
        let folder = "My World 世界 $(rm -rf ~) 'x";
        std::fs::create_dir_all(t.path().join("saves").join(folder))?;
        std::fs::write(t.path().join("saves").join(folder).join("level.dat"), b"x")?;
        let p = prepared(tests::official_quick_play(), t.path())?;
        let s = Support {
            singleplayer: true,
            multiplayer: true,
            legacy_server: false,
        };
        let c = Cancellation::default();
        let join = plan(
            &p,
            s,
            Target::World {
                folder: folder.into(),
            },
            &c,
        )
        .await?;
        let cmd = build_joining(
            &p,
            "java".into(),
            &LaunchSettings::default(),
            &session().await?,
            Some(&join),
        )?;
        let args = cmd.preview().args;
        let i = args
            .iter()
            .position(|a| a == "--quickPlaySingleplayer")
            .ok_or("flag")?;
        assert_eq!(
            args[i + 1],
            folder,
            "exactly one argument, unmodified, no shell"
        );
        assert!(
            !args.iter().any(|a| a == "--quickPlayMultiplayer"
                || a == "--quickPlayPath"
                || a == "--quickPlayRealms"),
            "only the requested feature"
        );
        // A normal launch of the same metadata has no Quick Play argument.
        let normal = build_joining(
            &p,
            "java".into(),
            &LaunchSettings::default(),
            &session().await?,
            None,
        )?;
        assert!(
            !normal
                .preview()
                .args
                .iter()
                .any(|a| a.starts_with("--quickPlay"))
        );
        // Custom game arguments naming a target conflict with a join, and
        // can never stand in for the metadata's own Quick Play argument.
        let custom = LaunchSettings {
            game_args: vec!["--quickPlaySingleplayer".into(), "Other".into()],
            ..LaunchSettings::default()
        };
        assert!(build_joining(&p, "java".into(), &custom, &session().await?, Some(&join)).is_err());
        assert!(build_joining(&p, "java".into(), &custom, &session().await?, None).is_ok());
        for args in [
            ["--server=mc.example".to_owned()],
            ["--port=25566".to_owned()],
        ] {
            let custom = LaunchSettings {
                game_args: args.to_vec(),
                ..LaunchSettings::default()
            };
            assert!(
                build_joining(&p, "java".into(), &custom, &session().await?, Some(&join)).is_err(),
                "{args:?} conflicts with a join"
            );
        }
        // Missing world, unsafe names, display-name confusion.
        for bad in ["Missing", "../escape", ".hidden", "a/b"] {
            assert!(
                plan(&p, s, Target::World { folder: bad.into() }, &c)
                    .await
                    .is_err(),
                "{bad}"
            );
        }
        // Unsupported version: refused with a normal-launch hint.
        let old = Support::default();
        let e = plan(
            &p,
            old,
            Target::World {
                folder: folder.into(),
            },
            &c,
        )
        .await
        .err()
        .ok_or("refused")?;
        assert!(e.to_string().contains("launch normally"), "{e}");
        // A join whose metadata lacks the argument is refused at build time.
        let bare = prepared(
            serde_json::json!(["--username", "${auth_player_name}"]),
            t.path(),
        )?;
        assert!(
            build_joining(
                &bare,
                "java".into(),
                &LaunchSettings::default(),
                &session().await?,
                Some(&join)
            )
            .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn multiplayer_quick_play_keeps_the_address_and_legacy_appends_server_port() -> R {
        let t = tempfile::tempdir()?;
        let p = prepared(tests::official_quick_play(), t.path())?;
        let c = Cancellation::default();
        for addr in [
            "play.example.org",
            "play.example.org:25570",
            "[2001:db8::5]:25566",
            "192.0.2.9",
            "mïnecraft.example",
        ] {
            let j = plan(
                &p,
                Support {
                    singleplayer: true,
                    multiplayer: true,
                    legacy_server: false,
                },
                Target::Server {
                    address: addr.into(),
                },
                &c,
            )
            .await?;
            let args = build_joining(
                &p,
                "java".into(),
                &LaunchSettings::default(),
                &session().await?,
                Some(&j),
            )?
            .preview()
            .args;
            let i = args
                .iter()
                .position(|a| a == "--quickPlayMultiplayer")
                .ok_or("flag")?;
            assert_eq!(
                args[i + 1],
                addr,
                "the configured address is passed unchanged"
            );
        }
        let legacy = Support {
            singleplayer: false,
            multiplayer: false,
            legacy_server: true,
        };
        let j = plan(
            &p,
            legacy,
            Target::Server {
                address: "[2001:db8::5]:25566".into(),
            },
            &c,
        )
        .await?;
        assert_eq!(j.extra_args, ["--server", "2001:db8::5", "--port", "25566"]);
        let bare = prepared(
            serde_json::json!(["--username", "${auth_player_name}"]),
            t.path(),
        )?;
        let args = build_joining(
            &bare,
            "java".into(),
            &LaunchSettings::default(),
            &session().await?,
            Some(&j),
        )?
        .preview()
        .args;
        assert_eq!(
            &args[args.len() - 4..],
            ["--server", "2001:db8::5", "--port", "25566"]
        );
        assert!(
            plan(
                &p,
                Support::default(),
                Target::Server {
                    address: "x.example:1".into()
                },
                &c
            )
            .await
            .is_err()
        );
        for bad in ["", "a b", "x:0", "h/x", "u@h"] {
            assert!(
                plan(
                    &p,
                    legacy,
                    Target::Server {
                        address: bad.into()
                    },
                    &c
                )
                .await
                .is_err(),
                "{bad}"
            );
        }
        Ok(())
    }
    /// Opt-in: real official client JARs (`PRISM_REAL_CLIENT_JARS=old.jar:...`
    /// paired with `PRISM_REAL_CLIENT_EXPECT=1:0:...`).
    #[test]
    fn real_client_jars_when_provided() -> R {
        let (Ok(jars), Ok(want)) = (
            std::env::var("PRISM_REAL_CLIENT_JARS"),
            std::env::var("PRISM_REAL_CLIENT_EXPECT"),
        ) else {
            return Ok(());
        };
        for (jar, w) in jars.split(':').zip(want.split(':')) {
            assert_eq!(legacy_server_supported(Path::new(jar))?, w == "1", "{jar}");
        }
        Ok(())
    }
}
