//! Fuzz targets for the parsers that read untrusted input, shared by the
//! cargo-fuzz harnesses (`fuzz/`, nightly toolchain, libFuzzer) and by a
//! bounded stable-toolchain mutation campaign (`campaign`, run with
//! `PRISM_FUZZ_SECONDS=<n> cargo test --release -p tui-mc-core
//! fuzzing::tests::campaign -- --ignored --nocapture`).
//!
//! Every target works on bytes only, inside a fresh temporary directory
//! when files are needed; nothing reads instances, worlds, credentials or
//! the user's home, and nothing touches the network. A target must never
//! panic: errors are expected results, panics are bugs. File-based targets
//! also check that nothing was written outside their temporary directory.

use crate::downloads::Cancellation;

/// The targets, by name.
pub const TARGETS: [&str; 10] = [
    "nbt",
    "mrpack_archive",
    "mrpack_index",
    "mod_jar",
    "shader_properties",
    "prism_cfg",
    "settings_toml",
    "pack_metadata",
    "provider_json",
    "crash_log",
];

/// Inputs larger than this are not tried (the parsers have their own,
/// larger bounds; the campaign tests behaviour, not memory exhaustion).
pub const MAX_INPUT: usize = 64 * 1024;

/// Run target `name` on `data`. Returns false for an unknown target.
pub fn run(name: &str, data: &[u8]) -> bool {
    if data.len() > MAX_INPUT {
        return true;
    }
    let text = String::from_utf8_lossy(data);
    match name {
        "nbt" => {
            let _ = crate::nbt::read(data);
        }
        "mrpack_archive" => in_temp(|dir| {
            let p = dir.join("pack.mrpack");
            if std::fs::write(&p, data).is_ok() {
                let _ = crate::mrpack::plan(&p, &[], &Cancellation::default());
            }
        }),
        "mrpack_index" => {
            // Structure-aware: a valid zip whose index is the input.
            if let Some(zip) = zip_with(&[("modrinth.index.json", data)]) {
                in_temp(|dir| {
                    let p = dir.join("pack.mrpack");
                    if std::fs::write(&p, &zip).is_ok() {
                        let _ = crate::mrpack::plan(&p, &[], &Cancellation::default());
                    }
                });
            }
        }
        "mod_jar" => {
            if let Some(zip) = zip_with(&[("fabric.mod.json", data), ("META-INF/mods.toml", data)])
            {
                in_temp(|dir| {
                    let p = dir.join("mod.jar");
                    if std::fs::write(&p, &zip).is_ok() {
                        let _ = crate::mod_metadata::read(&p, &Cancellation::default());
                    }
                });
            }
        }
        "shader_properties" => {
            let _ = crate::properties::parse(&text);
            let _ = crate::properties::effective(&text);
            let _ = crate::shader_settings::sanitize(&text);
        }
        "prism_cfg" => {
            let _ = crate::prism_import::parse_cfg(&text);
        }
        "settings_toml" => {
            let _ = crate::config::parse_launch_settings(&text);
            let _ = toml::from_str::<crate::config::Config>(&text);
            if let Ok(t) = text.parse::<toml::Table>() {
                let _ = crate::launch_edit::validate_global(&t.to_string());
            }
        }
        "pack_metadata" => {
            let _ = crate::resourcepacks::parse_mcmeta(data);
            let _ = crate::resourcepacks::game_format(data);
            let _ = crate::servers::parse_status("example.invalid", data, Some(1));
        }
        "provider_json" => {
            let _ = serde_json::from_slice::<crate::modrinth::Version>(data);
            let _ = serde_json::from_slice::<crate::modrinth::Project>(data);
            let _ = serde_json::from_slice::<Vec<crate::modrinth::ProjectSummary>>(data);
            let _ = crate::minecraft::VersionMetadata::parse(data, "fuzz");
        }
        "crash_log" => {
            let lines: Vec<String> = text.lines().take(10_000).map(str::to_owned).collect();
            let _ = crate::crash::analyze_lines("fuzz", &lines, false);
        }
        _ => return false,
    }
    true
}

/// Seeds: small valid examples of each input (no binary files needed).
pub fn seeds(name: &str) -> Vec<Vec<u8>> {
    let s = |v: &str| v.as_bytes().to_vec();
    match name {
        // TAG_Compound "" { TAG_Int "a" = 1, TAG_String "n" = "w" } TAG_End
        "nbt" => vec![
            vec![
                10, 0, 0, 3, 0, 1, b'a', 0, 0, 0, 1, 8, 0, 1, b'n', 0, 1, b'w', 0,
            ],
            vec![10, 0, 4, b'D', b'a', b't', b'a', 9, 0, 1, b'l', 1, 0, 0, 0, 2, 7, 8, 0],
        ],
        "mrpack_index" => vec![s(
            r#"{"formatVersion":1,"game":"minecraft","versionId":"1","name":"Pack","files":[{"path":"mods/a.jar","hashes":{"sha1":"0000000000000000000000000000000000000000","sha512":"00"},"downloads":["https://cdn.modrinth.com/a.jar"],"fileSize":1}],"dependencies":{"minecraft":"1.20.1","fabric-loader":"0.16.0"}}"#,
        )],
        "mrpack_archive" => zip_with(&[(
            "modrinth.index.json",
            br#"{"formatVersion":1,"game":"minecraft","versionId":"1","name":"P","files":[],"dependencies":{"minecraft":"1.20.1"}}"#,
        ), ("overrides/config/a.txt", b"x")])
        .into_iter()
        .collect(),
        "mod_jar" => vec![
            s(r#"{"schemaVersion":1,"id":"m","version":"1.0","depends":{"minecraft":">=1.20"}}"#),
            s("modLoader=\"javafml\"\n[[mods]]\nmodId=\"m\"\nversion=\"1\"\n"),
        ],
        "shader_properties" => vec![s(
            "screen=QUALITY [LIGHT] BLOOM\nsliders=QUALITY\nprofile.LOW=!BLOOM QUALITY=1\n# comment\nscreen.LIGHT=SUN \\\n MOON\n",
        )],
        "prism_cfg" => vec![s(
            "[General]\nname=\"My \\\"Pack\\\"\"\nJvmArgs=-Xss2m\nMaxMemAlloc=4096\n[UI]\nx=@ByteArray()\n",
        )],
        "settings_toml" => vec![
            s("schema_version = 1\n[launch]\nmax_ram_mib = 4096\njvm_args = [\"-XX:+UseG1GC\"]\n[launch.environment]\nA = \"b\"\n"),
            s("min_ram_mib = 1024\nwidth = 1280\nfullscreen = true\n"),
        ],
        "pack_metadata" => vec![
            s(r#"{"pack":{"pack_format":15,"description":[{"text":"x","color":"red"}],"supported_formats":[15,34]}}"#),
            s(r#"{"version":{"name":"1.21.1","protocol":767},"players":{"max":20,"online":1},"description":{"text":"motd"}}"#),
            s(r#"{"id":"1.21.1","pack_version":{"resource":34,"data":48}}"#),
        ],
        "provider_json" => vec![
            s(r#"{"id":"AANobbMI","project_id":"AANobbMI","name":"x","version_number":"1","version_type":"release","loaders":["fabric"],"game_versions":["1.20.1"],"date_published":"2024-01-01T00:00:00Z","dependencies":[],"files":[{"url":"https://cdn.modrinth.com/x.jar","filename":"x.jar","primary":true,"size":1,"hashes":{"sha1":"00","sha512":"00"}}]}"#),
            s(r#"{"id":"fuzz","type":"release","mainClass":"M","arguments":{"jvm":["-cp","${classpath}"],"game":[{"rules":[{"action":"allow","features":{"is_demo_user":true}}],"value":"--demo"}]}}"#),
        ],
        "crash_log" => vec![s(
            "---- Minecraft Crash Report ----\njava.lang.OutOfMemoryError: Java heap space\n\tat x.y(Z.java:1)\nCaused by: java.lang.NoClassDefFoundError: net/fabricmc/X\nMissing or unsupported mandatory dependencies:\n\t - Mod 'A' (a) requires mod b\n",
        )],
        _ => Vec::new(),
    }
}

/// A zip archive in memory with the given entries.
fn zip_with(entries: &[(&str, &[u8])]) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut out = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut out));
        for (name, data) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .ok()?;
            w.write_all(data).ok()?;
        }
        w.finish().ok()?;
    }
    Some(out)
}

/// Run `f` in a fresh temporary directory and check that it wrote nothing
/// outside it (the directory's parent gains no new entries).
fn in_temp(f: impl FnOnce(&std::path::Path)) {
    let Ok(dir) = tempfile::tempdir() else { return };
    let parent = dir.path().parent().map(std::path::Path::to_path_buf);
    let before = parent.as_ref().map(|p| count(p));
    f(dir.path());
    if let (Some(p), Some(b)) = (parent, before) {
        // Other processes may create files in the shared temporary
        // directory; only a write *into our sibling space by us* matters,
        // which shows as a new entry named like our outputs.
        let after = count(&p);
        if after > b {
            let leaked = std::fs::read_dir(&p)
                .into_iter()
                .flatten()
                .flatten()
                .any(|e| {
                    let n = e.file_name();
                    let n = n.to_string_lossy();
                    n.ends_with(".jar") || n.ends_with(".mrpack") || n == "overrides" || n == "mods"
                });
            assert!(
                !leaked,
                "a fuzz target wrote outside its temporary directory"
            );
        }
    }
}
fn count(p: &std::path::Path) -> usize {
    std::fs::read_dir(p).map_or(0, Iterator::count)
}

/// Deterministic mutation campaign on the stable toolchain (no coverage
/// guidance): starting from the seeds, each round applies byte flips,
/// insertions, deletions, duplications, splices of other seeds and
/// interesting values. Returns (executions, corpus size, findings), where a
/// finding is a panicking input.
pub fn campaign(name: &str, budget: std::time::Duration, seed: u64) -> (u64, usize, Vec<Vec<u8>>) {
    let mut corpus = seeds(name);
    if corpus.is_empty() {
        corpus.push(Vec::new());
    }
    let mut rng = seed | 1;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let start = std::time::Instant::now();
    let (mut execs, mut findings) = (0u64, Vec::new());
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    while start.elapsed() < budget && findings.len() < 5 {
        let base = &corpus[(next() as usize) % corpus.len()];
        let mut input = base.clone();
        for _ in 0..(1 + next() % 8) {
            let len = input.len();
            match next() % 7 {
                0 if len > 0 => {
                    let i = (next() as usize) % len;
                    input[i] ^= 1 << (next() % 8);
                }
                1 => {
                    let i = if len == 0 {
                        0
                    } else {
                        (next() as usize) % (len + 1)
                    };
                    input.insert(i, (next() & 0xff) as u8);
                }
                2 if len > 0 => {
                    let i = (next() as usize) % len;
                    let n = ((next() as usize) % 16).min(len - i);
                    input.drain(i..i + n);
                }
                3 if len > 0 => {
                    let i = (next() as usize) % len;
                    let n = ((next() as usize) % 32).min(len - i);
                    let chunk = input[i..i + n].to_vec();
                    input.splice(i..i, chunk);
                }
                4 => {
                    let other = &corpus[(next() as usize) % corpus.len()];
                    if !other.is_empty() {
                        let i = (next() as usize) % other.len();
                        input.extend_from_slice(&other[i..]);
                    }
                }
                5 if len > 0 => {
                    let vals: [&[u8]; 8] = [
                        &[0xff, 0xff, 0xff, 0x7f],
                        &[0x80, 0, 0, 0],
                        &[0, 0, 0, 0],
                        b"../",
                        b"\\..\\",
                        b"\x1b[2J",
                        b"{\"",
                        b"[[",
                    ];
                    let v = vals[(next() as usize) % vals.len()];
                    let i = (next() as usize) % len;
                    input.splice(i..i, v.iter().copied());
                }
                _ => {}
            }
        }
        input.truncate(MAX_INPUT);
        execs += 1;
        let ok = std::panic::catch_unwind(|| run(name, &input)).is_ok();
        if !ok {
            findings.push(input);
        } else if execs % 97 == 0 && corpus.len() < 256 {
            // Keep some mutated inputs so mutations compound.
            corpus.push(input);
        }
    }
    std::panic::set_hook(hook);
    (execs, corpus.len(), findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_accepts_its_seeds_and_short_garbage() {
        for name in TARGETS {
            for s in seeds(name) {
                assert!(run(name, &s), "{name}");
            }
            for g in [&b""[..], b"\0", b"\xff\xfe", b"{", b"PK\x03\x04", b"\n\n[["] {
                assert!(run(name, g), "{name}");
            }
        }
        assert!(!run("unknown", b""));
    }

    /// Opt-in bounded campaign: PRISM_FUZZ_SECONDS per target (default 0:
    /// skipped). Findings are written to target/fuzz-findings/<target>/.
    #[test]
    #[ignore = "bounded fuzzing campaign; set PRISM_FUZZ_SECONDS"]
    fn campaign_all_targets() {
        let secs: u64 = std::env::var("PRISM_FUZZ_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if secs == 0 {
            return;
        }
        let only = std::env::var("PRISM_FUZZ_TARGET").ok();
        let mut total = 0;
        for name in TARGETS
            .iter()
            .filter(|n| only.as_deref().is_none_or(|o| o == **n))
        {
            let (execs, corpus, findings) = campaign(
                name,
                std::time::Duration::from_secs(secs),
                0x9e37_79b9_7f4a_7c15,
            );
            println!(
                "FUZZ {name}: {secs} s, {execs} executions, corpus {corpus}, {} crash(es)",
                findings.len()
            );
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/fuzz-findings")
                .join(name);
            for (i, f) in findings.iter().enumerate() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join(format!("crash-{i}")), f);
            }
            total += findings.len();
        }
        assert_eq!(
            total, 0,
            "fuzzing found panicking inputs (see target/fuzz-findings)"
        );
    }
}
