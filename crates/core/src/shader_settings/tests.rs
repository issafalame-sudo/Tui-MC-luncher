use super::*;
use std::io::Write;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

/// Synthetic pack written by these tests (no third-party content).
const FILES: &[(&str, &str)] = &[
    (
        "composite.fsh",
        "#version 120\n#include \"/lib/settings.glsl\"\n#include \"lib/../lib/extra.glsl\"\n#ifdef BLOOM\n#endif\n#ifndef SHADOWS\n#endif\n#ifdef FOG // comment makes this not a reference\n#endif\n",
    ),
    (
        "final.fsh",
        "#include \"/lib/settings.glsl\"\n#define DUP_SAME 2 // [1 2 3]\n#define CONFLICT 1 // [1 2]\nconst float sunPathRotation = -40.0; // [-40.0 0.0 40.0] Sun angle\n",
    ),
    (
        "world-1/composite.fsh",
        "#include \"../lib/settings.glsl\"\n#define CONFLICT 2 // [1 2]\n",
    ),
    (
        "lib/settings.glsl",
        concat!(
            "#define BLOOM // Glow around lights\n",
            "  //#define SHADOWS\n",
            "#define FOG\n",
            "#define UNREFERENCED\n",
            "#define QUALITY 2 // [1 2 3] Render quality\n",
            "#define STYLE fancy // [fast fancy] Look\n",
            "#define NOLIST 4 // just a comment\n",
            "#define BARE 4\n",
            "//#define COMMENTED_VALUE 1 // [1 2]\n",
            "#define DUP_SAME 2 // [1 2 3]\n",
            "#define MISSING_DEFAULT 5 // [1 2]\n",
            "const int shadowMapResolution = 2048; // [1024 2048 4096]\n",
            "const int notWhitelisted = 3; // [1 2 3]\n",
            "const float sunPathRotation = -40.0; // [-40.0 0.0 40.0] Sun angle\n",
        ),
    ),
    ("lib/extra.glsl", "#include \"/lib/settings.glsl\"\n"),
    (
        "shaders.properties",
        concat!(
            "screen=<profile> <empty> BLOOM [LIGHTING] *\n",
            "screen.LIGHTING=QUALITY SHADOWS [DEEP] NOT_AN_OPTION\n",
            "screen.LIGHTING.columns=1\n",
            "screen.DEEP=STYLE\n",
            "#ifdef BLOOM\n",
            "sliders=QUALITY sunPathRotation\n",
            "#endif\n",
            "profile.LOW=!BLOOM QUALITY=1 !program.composite1\n",
            "profile.HIGH=profile.LOW BLOOM QUALITY:3 SHADOWS ghost=1\n",
        ),
    ),
    (
        "lang/en_US.lang",
        "option.BLOOM=Bloom\noption.BLOOM.comment=Light glow.\nvalue.QUALITY.1=Low\nscreen.LIGHTING=Lighting\nprofile.LOW=Potato\nsuffix.QUALITY=x\n",
    ),
    ("lang/fr_fr.lang", "option.BLOOM=Éclat\n"),
];

fn write_dir(root: &Path, files: &[(&str, &str)]) -> std::io::Result<()> {
    for (name, text) in files {
        let p = root.join("shaders").join(name);
        std::fs::create_dir_all(p.parent().ok_or_else(|| std::io::Error::other("parent"))?)?;
        std::fs::write(p, text)?;
    }
    Ok(())
}

#[test]
fn discovers_options_screens_profiles_and_translations() -> TestResult {
    let t = tempfile::tempdir()?;
    let pack = t.path().join("Synthetic");
    write_dir(&pack, FILES)?;
    let s = analyze(&pack, None, "fr_fr", &Cancellation::default())?;
    let ids: Vec<&str> = s.settings.iter().map(|x| x.id.as_str()).collect();
    for want in [
        "BLOOM",
        "SHADOWS",
        "QUALITY",
        "STYLE",
        "DUP_SAME",
        "MISSING_DEFAULT",
        "shadowMapResolution",
        "sunPathRotation",
    ] {
        assert!(ids.contains(&want), "{want} missing from {ids:?}");
    }
    for absent in [
        "FOG",
        "UNREFERENCED",
        "NOLIST",
        "BARE",
        "COMMENTED_VALUE",
        "notWhitelisted",
        "CONFLICT",
    ] {
        assert!(!ids.contains(&absent), "{absent} must not be an option");
    }
    assert!(
        s.unreferenced.contains(&"FOG".to_string())
            && s.unreferenced.contains(&"UNREFERENCED".to_string())
    );
    assert_eq!(s.ambiguous.len(), 1);
    assert_eq!(s.ambiguous[0].id, "CONFLICT");
    let bloom = s.get("BLOOM").ok_or("BLOOM")?;
    assert_eq!(
        (bloom.kind, bloom.default.as_str()),
        (SettingType::Boolean, "true")
    );
    assert_eq!(bloom.display_name, "Éclat", "requested locale wins");
    assert_eq!(
        bloom.description.as_deref(),
        Some("Light glow."),
        "falls back to en_us"
    );
    assert_eq!(s.get("SHADOWS").ok_or("S")?.default, "false");
    let q = s.get("QUALITY").ok_or("Q")?;
    assert_eq!(
        (q.kind, q.slider, q.values.len()),
        (SettingType::Number, true, 3)
    );
    assert_eq!(q.value_labels.get("1").map(String::as_str), Some("Low"));
    assert_eq!(q.suffix.as_deref(), Some("x"));
    assert_eq!(q.menu_path.as_deref(), Some(&["LIGHTING".to_string()][..]));
    assert_eq!(
        s.get("STYLE").ok_or("ST")?.menu_path.as_deref(),
        Some(&["LIGHTING".to_string(), "DEEP".to_string()][..])
    );
    assert_eq!(s.get("STYLE").ok_or("ST")?.kind, SettingType::Enum);
    assert_eq!(s.get("MISSING_DEFAULT").ok_or("M")?.values, ["1", "2", "5"]);
    let sun = s.get("sunPathRotation").ok_or("sun")?;
    assert_eq!(
        (sun.source, sun.locations.len(), sun.description.as_deref()),
        ("const", 2, Some("Sun angle"))
    );
    assert_eq!(s.get("DUP_SAME").ok_or("D")?.locations.len(), 2);
    // `*` placed the rest on the main screen; the LIGHTING screen has 1 column.
    let main = &s.screens[0];
    assert!(matches!(main.elements[0], Element::Profile));
    assert!(
        main.elements
            .iter()
            .any(|e| matches!(e, Element::Option { id } if id == "DUP_SAME"))
    );
    assert_eq!(
        s.screens
            .iter()
            .find(|x| x.id == "LIGHTING")
            .ok_or("L")?
            .columns,
        1
    );
    assert!(s.diagnostics.iter().any(|d| d.contains("NOT_AN_OPTION")));
    // Profiles: inheritance, `!`, `:` and unknown entries.
    let high = s.profiles.iter().find(|p| p.id == "HIGH").ok_or("HIGH")?;
    assert_eq!(high.values.get("QUALITY").map(String::as_str), Some("3"));
    assert_eq!(high.values.get("BLOOM").map(String::as_str), Some("true"));
    assert_eq!(high.disabled_programs, ["composite1"]);
    assert_eq!(high.unknown_entries, ["ghost=1"]);
    assert_eq!(s.profiles[0].label, "Potato");
    assert_eq!(
        s.current_profile, None,
        "defaults match no profile → Custom"
    );
    Ok(())
}

#[test]
fn overrides_round_trip_preserving_unknown_entries() -> TestResult {
    let t = tempfile::tempdir()?;
    let pack = t.path().join("Synthetic");
    write_dir(&pack, FILES)?;
    let txt = t.path().join("Synthetic.txt");
    std::fs::write(&txt, "#Iris header\nQUALITY=9\nSHADOWS=yes\nstale=1\n")?;
    let c = Cancellation::default();
    let s = analyze(&pack, Some(&txt), "en_us", &c)?;
    assert!(s.get("QUALITY").ok_or("Q")?.override_issue.is_some());
    assert_eq!(
        s.get("SHADOWS").ok_or("S")?.current,
        "false",
        "non-boolean override ignored like Iris"
    );
    assert_eq!(s.unknown_overrides, ["stale"]);
    assert!(
        plan(
            &s,
            &Request {
                set: vec![("QUALITY".into(), "7".into())],
                ..Request::default()
            }
        )
        .is_err()
    );
    assert!(
        plan(
            &s,
            &Request {
                set: vec![("CONFLICT".into(), "1".into())],
                ..Request::default()
            }
        )
        .is_err()
    );
    assert!(
        plan(
            &s,
            &Request {
                set: vec![("nope".into(), "1".into())],
                ..Request::default()
            }
        )
        .is_err()
    );
    let changes = plan(
        &s,
        &Request {
            set: vec![
                ("QUALITY".into(), "2".into()),
                ("SHADOWS".into(), "on".into()),
                ("STYLE".into(), "fast".into()),
            ],
            ..Request::default()
        },
    )?;
    write(&txt, &s, &changes)?;
    let text = std::fs::read_to_string(&txt)?;
    assert!(
        text.contains("#Iris header") && text.contains("stale=1"),
        "{text}"
    );
    assert!(!text.contains("QUALITY"), "default values are removed");
    assert!(text.contains("SHADOWS=true") && text.contains("STYLE=fast"));
    // Profile application and current-profile detection.
    let s = analyze(&pack, Some(&txt), "en_us", &c)?;
    let changes = plan(
        &s,
        &Request {
            profile: Some("LOW".into()),
            ..Request::default()
        },
    )?;
    write(&txt, &s, &changes)?;
    let s = analyze(&pack, Some(&txt), "en_us", &c)?;
    assert_eq!(s.current_profile.as_deref(), Some("LOW"));
    // Export/import and reset-all.
    let exported = export(&s);
    let (request, unknown) = import(&s, &format!("{exported}junk=1\n"));
    assert_eq!(unknown, ["junk"]);
    assert!(
        plan(&s, &request)?.is_empty(),
        "importing the export is a no-op"
    );
    let changes = plan(
        &s,
        &Request {
            reset_all: true,
            ..Request::default()
        },
    )?;
    write(&txt, &s, &changes)?;
    let s = analyze(&pack, Some(&txt), "en_us", &c)?;
    assert!(s.settings.iter().all(|x| !x.modified));
    Ok(())
}

#[test]
fn include_cycles_missing_includes_and_traversal_are_contained() -> TestResult {
    let t = tempfile::tempdir()?;
    let pack = t.path().join("Bad");
    write_dir(
        &pack,
        &[
            (
                "final.fsh",
                "#include \"/a.glsl\"\n#include \"/missing.glsl\"\n#include \"../../../../etc/passwd\"\n",
            ),
            ("a.glsl", "#include \"b.glsl\"\n"),
            ("b.glsl", "#include \"a.glsl\"\n"),
        ],
    )?;
    std::fs::write(t.path().join("passwd"), "secret")?;
    let s = analyze(&pack, None, "en_us", &Cancellation::default())?;
    assert!(
        s.diagnostics.iter().any(|d| d.contains("include cycle")),
        "{:?}",
        s.diagnostics
    );
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.contains("missing include missing.glsl"))
    );
    // `..` is clamped at shaders/, so the target is shaders/etc/passwd.
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.contains("missing include etc/passwd"))
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(t.path().join("passwd"), pack.join("shaders/link.glsl"))?;
        std::fs::write(pack.join("shaders/final.fsh"), "#include \"/link.glsl\"\n")?;
        assert!(
            analyze(&pack, None, "en_us", &Cancellation::default()).is_err(),
            "symlinks are refused"
        );
    }
    Ok(())
}

#[test]
fn zip_packs_with_nested_roots_parse_like_directories() -> TestResult {
    let t = tempfile::tempdir()?;
    let zip_path = t.path().join("Synthetic.zip");
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zip_path)?);
        for (name, text) in FILES {
            w.start_file(
                format!("Pack-main/shaders/{name}"),
                zip::write::SimpleFileOptions::default(),
            )?;
            w.write_all(text.as_bytes())?;
        }
        w.finish()?;
    }
    let t2 = tempfile::tempdir()?;
    write_dir(t2.path(), FILES)?;
    let c = Cancellation::default();
    let a = analyze(&zip_path, None, "en_us", &c)?;
    let b = analyze(t2.path(), None, "en_us", &c)?;
    assert_eq!(
        serde_json::to_value(&a.settings)?,
        serde_json::to_value(&b.settings)?
    );
    assert_eq!(a.files_scanned, b.files_scanned);
    Ok(())
}

#[test]
fn line_parser_follows_iris_rules() {
    assert_eq!(parse_line("#ifdef X"), Some(Parsed::Reference("X".into())));
    assert_eq!(parse_line("#ifdef X // c"), None);
    assert!(matches!(
        parse_line("   //   #define X // desc"),
        Some(Parsed::Bool { default: false, .. })
    ));
    assert!(matches!(
        parse_line("#define X 1.5f // [1.5f 2.0f]"),
        Some(Parsed::Value { .. })
    ));
    assert!(matches!(
        parse_line("#define X vec3(1) // [a]"),
        Some(Parsed::Rejected(_))
    ));
    assert!(matches!(
        parse_line("const bool shadowHardwareFiltering = true;"),
        Some(Parsed::Bool { constant: true, .. })
    ));
    assert!(matches!(
        parse_line("const vec3 x = vec3(1);"),
        Some(Parsed::Rejected(_))
    ));
    assert_eq!(
        resolve_include("a/b.fsh", "../../../x.glsl").as_deref(),
        Some("x.glsl")
    );
    assert_eq!(
        resolve_include("a/b.fsh", "/lib/x.glsl").as_deref(),
        Some("lib/x.glsl")
    );
    assert_eq!(
        include_target("#include \"/lib/x.glsl\"").as_deref(),
        Some("/lib/x.glsl")
    );
}

/// Opt-in: `PRISM_REAL_SHADER_PACKS=<dir of .zip packs>`. Third-party packs
/// are never committed; this runs against downloaded copies.
#[test]
fn real_shader_packs_parse_and_round_trip() -> TestResult {
    let Some(dir) = std::env::var_os("PRISM_REAL_SHADER_PACKS") else {
        return Ok(());
    };
    let c = Cancellation::default();
    let mut checked = 0;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "zip") {
            continue;
        }
        let t = tempfile::tempdir()?;
        let txt = t.path().join("pack.txt");
        let started = std::time::Instant::now();
        let s = analyze(&path, Some(&txt), "en_us", &c)?;
        let elapsed = started.elapsed();
        let booleans = s
            .settings
            .iter()
            .filter(|x| x.kind == SettingType::Boolean)
            .count();
        let placed = s.settings.iter().filter(|x| x.menu_path.is_some()).count();
        let nested = s
            .settings
            .iter()
            .filter(|x| x.menu_path.as_ref().is_some_and(|p| p.len() >= 2))
            .count();
        let translated = s.settings.iter().filter(|x| x.display_name != x.id).count();
        eprintln!(
            "{}: {} files, {} settings ({} toggles, {} sliders), {} screens, {} placed, {} nested>=2, {} translated, {} profiles (current {:?}), {} ambiguous, {} unreferenced, {} diagnostics, {:?}",
            s.pack,
            s.files_scanned,
            s.settings.len(),
            booleans,
            s.settings.iter().filter(|x| x.slider).count(),
            s.screens.len(),
            placed,
            nested,
            translated,
            s.profiles.len(),
            s.current_profile,
            s.ambiguous.len(),
            s.unreferenced.len(),
            s.diagnostics.len(),
            elapsed
        );
        let count = |c: SettingClass| s.settings.iter().filter(|x| x.class == c).count();
        eprintln!(
            "  classes: {} visible, {} hidden, {} internal macros, {} informational",
            count(SettingClass::Visible),
            count(SettingClass::Hidden),
            count(SettingClass::Internal),
            count(SettingClass::Informational)
        );
        let hidden: Vec<&str> = s
            .settings
            .iter()
            .filter(|x| x.class == SettingClass::Hidden)
            .map(|x| x.id.as_str())
            .take(12)
            .collect();
        eprintln!("  hidden sample: {hidden:?}");
        for d in s.diagnostics.iter().take(5) {
            eprintln!("  diagnostic: {d}");
        }
        assert!(s.settings.len() >= 20 && s.screens.len() >= 2 && booleans > 0 && translated > 0);
        // Round trip: flip a toggle and pick another value of a value option.
        let toggle = s
            .settings
            .iter()
            .find(|x| x.kind == SettingType::Boolean && x.editable)
            .ok_or("toggle")?;
        let value = s
            .settings
            .iter()
            .find(|x| x.kind != SettingType::Boolean && x.values.len() > 1 && x.editable)
            .ok_or("value")?;
        let other = value
            .values
            .iter()
            .find(|v| **v != value.current)
            .ok_or("other")?
            .clone();
        let flipped = if toggle.current == "true" {
            "false"
        } else {
            "true"
        };
        let changes = plan(
            &s,
            &Request {
                set: vec![
                    (toggle.id.clone(), flipped.into()),
                    (value.id.clone(), other.clone()),
                ],
                ..Request::default()
            },
        )?;
        assert_eq!(changes.len(), 2);
        write(&txt, &s, &changes)?;
        let again = analyze(&path, Some(&txt), "en_us", &c)?;
        assert_eq!(again.get(&toggle.id).ok_or("t")?.current, flipped);
        assert_eq!(again.get(&value.id).ok_or("v")?.current, other);
        assert_eq!(again.settings.iter().filter(|x| x.modified).count(), 2);
        if let Some(p) = s.profiles.first() {
            let changes = plan(
                &again,
                &Request {
                    reset_all: true,
                    profile: Some(p.id.clone()),
                    ..Request::default()
                },
            )?;
            write(&txt, &again, &changes)?;
            let applied = analyze(&path, Some(&txt), "en_us", &c)?;
            eprintln!(
                "  profile {} applied; detected current = {:?}",
                p.id, applied.current_profile
            );
        }
        checked += 1;
    }
    assert!(checked > 0, "no .zip packs found");
    Ok(())
}

/// Owner's dev.6 finding: Complementary's 407 entries included technical
/// macros (FRAGMENT_SHADER, GBUFFERS_TERRAIN, OVERWORLD...). They are now
/// classified from evidence and refused for editing; documented hidden
/// options stay editable; single-value entries are informational.
#[test]
fn technical_macros_hidden_options_and_info_entries_are_classified() -> TestResult {
    let t = tempfile::tempdir()?;
    let pack = t.path().join("Classes");
    write_dir(
        &pack,
        &[
            (
                "composite.fsh",
                "#define FRAGMENT_SHADER\n#define COMPOSITE\n#include \"/lib/common.glsl\"\n",
            ),
            (
                "composite.vsh",
                "#define VERTEX_SHADER\n#include \"/lib/common.glsl\"\n",
            ),
            (
                "lib/common.glsl",
                concat!(
                    "#ifdef FRAGMENT_SHADER\n#endif\n#ifdef VERTEX_SHADER\n#endif\n#ifdef COMPOSITE\n#endif\n",
                    "#define SHOWN // Shown option\n#ifdef SHOWN\n#endif\n",
                    "#define SECRET_TWEAK // Documented but not on a screen\n#ifdef SECRET_TWEAK\n#endif\n",
                    "#define info0 0 // [0]\n",
                    "#define LEVEL 1 // [1 2]\n",
                    "#ifndef INCLUDE_GUARD\n    #define INCLUDE_GUARD\n#endif\n",
                    "#if defined MC_GL_X\n#define HAS_X\n#endif\n#ifdef HAS_X\n#endif\n",
                    "#define TOP_LEVEL_VALUE 1.0 //[0.5 1.0]\n",
                ),
            ),
            (
                "shaders.properties",
                "screen=SHOWN info0 LEVEL\nprofile.LOW=LEVEL=1\n",
            ),
            (
                "lang/en_us.lang",
                "option.info0=\u{a7}bHover \u{a7}lhere\u{1b}[31m\nvalue.LEVEL.2=\u{a7}aHigh\n",
            ),
        ],
    )?;
    let s = analyze(&pack, None, "en_us", &Cancellation::default())?;
    let class = |id: &str| s.get(id).map(|x| (x.class, x.editable));
    assert_eq!(
        class("FRAGMENT_SHADER"),
        Some((SettingClass::Internal, false))
    );
    assert_eq!(
        class("VERTEX_SHADER"),
        Some((SettingClass::Internal, false))
    );
    assert_eq!(class("COMPOSITE"), Some((SettingClass::Internal, false)));
    assert_eq!(class("SHOWN"), Some((SettingClass::Visible, true)));
    assert_eq!(class("SECRET_TWEAK"), Some((SettingClass::Hidden, true)));
    assert_eq!(class("info0"), Some((SettingClass::Informational, false)));
    assert_eq!(class("LEVEL"), Some((SettingClass::Visible, true)));
    assert_eq!(
        class("INCLUDE_GUARD"),
        Some((SettingClass::Internal, false)),
        "include guard"
    );
    assert_eq!(
        class("HAS_X"),
        Some((SettingClass::Internal, false)),
        "capability define"
    );
    assert_eq!(
        class("TOP_LEVEL_VALUE"),
        Some((SettingClass::Hidden, true)),
        "genuine hidden value option"
    );
    let info = s.get("info0").ok_or("info0")?;
    assert_eq!(
        info.display_name, "Hover here[31m",
        "section codes and ESC removed"
    );
    assert!(!info.display_name.contains('\u{1b}'));
    assert_eq!(
        s.get("LEVEL")
            .ok_or("L")?
            .value_labels
            .get("2")
            .map(String::as_str),
        Some("High")
    );
    for bad in ["FRAGMENT_SHADER", "info0"] {
        let err = plan(
            &s,
            &Request {
                set: vec![(bad.into(), "false".into())],
                ..Request::default()
            },
        );
        assert!(err.is_err(), "{bad} must be read-only");
    }
    assert!(
        plan(
            &s,
            &Request {
                set: vec![("SECRET_TWEAK".into(), "false".into())],
                ..Request::default()
            }
        )?
        .len()
            == 1
    );
    assert!(
        plan(
            &s,
            &Request {
                reset_all: true,
                ..Request::default()
            }
        )?
        .is_empty()
    );
    Ok(())
}
