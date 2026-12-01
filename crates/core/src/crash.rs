//! Crash and log analysis shared by the CLI and the TUI.
//!
//! Rules match explicit, well-known messages only, and every finding cites
//! the lines it is based on. Certainty is stated per finding:
//! - `Confirmed`: the log states the cause itself (e.g. the JVM's
//!   `UnsupportedClassVersionError` with class-file versions, a loader's
//!   "missing dependency" report, `OutOfMemoryError`).
//! - `Probable`: a specific error strongly associated with a cause, but
//!   other causes are possible (e.g. a mixin failure naming a mod config).
//! - `Hypothesis`: a lead worth checking (e.g. the game's own "suspected
//!   mods", a missing class).
//!
//! With no rule matching, the result says the cause is unknown instead of
//! guessing. Nothing is changed or deleted; suggestions are text only.
//! Input is bounded (tail of large files, long lines cut) and redacted.
use crate::{Error, Result, console::Redactor, storage};
use serde::Serialize;
use std::{
    io::{BufRead, Read, Seek, SeekFrom},
    path::Path,
};

/// Larger inputs are analysed from their last 16 MiB (where crashes are).
pub const MAX_INPUT: u64 = 16 * 1024 * 1024;
const MAX_LINE: usize = 16 * 1024;
const MAX_EVIDENCE: usize = 6;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Certainty {
    Confirmed,
    Probable,
    Hypothesis,
}

#[derive(Debug, Clone, Serialize)]
pub struct Evidence {
    /// 1-based line number in the analysed text.
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub id: &'static str,
    pub category: &'static str,
    pub certainty: Certainty,
    pub title: String,
    pub evidence: Vec<Evidence>,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Analysis {
    pub source: String,
    pub lines: usize,
    /// Only the end of the input was analysed.
    pub truncated: bool,
    /// The crash report's own `Description:` line, when present.
    pub description: Option<String>,
    pub findings: Vec<Finding>,
    /// One-line conclusion ("cause unknown" when nothing matched).
    pub summary: String,
}

struct Rule {
    id: &'static str,
    category: &'static str,
    certainty: Certainty,
    any: &'static [&'static str],
    title: &'static str,
    suggestions: &'static [&'static str],
}

const RULES: &[Rule] = &[
    Rule {
        id: "java-version",
        category: "java",
        certainty: Certainty::Confirmed,
        any: &[
            "UnsupportedClassVersionError",
            "has been compiled by a more recent version of the Java Runtime",
        ],
        title: "Java is too old for this game or a mod",
        suggestions: &[
            "Use the Java version Minecraft declares (`tui-mc java install --minecraft <version>`), or the one a mod requires",
        ],
    },
    Rule {
        id: "out-of-memory",
        category: "memory",
        certainty: Certainty::Confirmed,
        any: &["java.lang.OutOfMemoryError", "GC overhead limit exceeded"],
        title: "The game ran out of memory",
        suggestions: &[
            "Raise the instance's maximum memory (Instance settings, or `max_ram_mib` in launch.toml)",
            "Remove memory-heavy mods or shader packs if raising memory is not possible",
        ],
    },
    Rule {
        id: "jvm-init",
        category: "java",
        certainty: Certainty::Confirmed,
        any: &[
            "Could not create the Java Virtual Machine",
            "Error occurred during initialization of VM",
            "Unrecognized VM option",
            "Could not reserve enough space for",
            "Invalid maximum heap size",
            "Invalid initial heap size",
        ],
        title: "The Java virtual machine could not start",
        suggestions: &[
            "Check the custom JVM arguments and the memory values of this instance",
            "Test the runtime with `tui-mc java test`",
        ],
    },
    Rule {
        id: "fabric-dependency",
        category: "dependencies",
        certainty: Certainty::Confirmed,
        any: &[
            "which is missing!",
            "Incompatible mods found!",
            "Mod resolution failed",
            "requires any version of",
            "requires version",
        ],
        title: "Fabric/Quilt refused the mod set (missing or incompatible dependencies)",
        suggestions: &[
            "Install the missing dependency, or the version the error names",
            "`tui-mc mod install <project> --instance <id>` resolves required dependencies",
        ],
    },
    Rule {
        id: "forge-dependency",
        category: "dependencies",
        certainty: Certainty::Confirmed,
        any: &[
            "Missing or unsupported mandatory dependencies",
            "Missing mandatory dependencies",
        ],
        title: "Forge/NeoForge reports missing or unsupported mandatory dependencies",
        suggestions: &[
            "Install the dependency each line names, in a version within the stated range",
        ],
    },
    Rule {
        id: "duplicate-mods",
        category: "conflicts",
        certainty: Certainty::Confirmed,
        any: &[
            "Duplicate mods found",
            "Found duplicate mods",
            "duplicate mod id",
            "Duplicate mod",
        ],
        title: "The same mod is installed more than once",
        suggestions: &["Keep one copy of each mod (see `tui-mc mod list`); remove the other file"],
    },
    Rule {
        id: "loader-mismatch",
        category: "loader",
        certainty: Certainty::Confirmed,
        any: &[
            "needs language provider",
            "is not a valid mod file",
            "Mod file .* is for Fabric",
        ],
        title: "A mod was built for another loader or loader version",
        suggestions: &[
            "Install the build of the mod for this instance's loader and Minecraft version",
        ],
    },
    Rule {
        id: "incompatible-mods",
        category: "conflicts",
        certainty: Certainty::Probable,
        any: &["is incompatible with", "breaks"],
        title: "A mod declares itself incompatible with another installed mod",
        suggestions: &["Remove one of the two mods, or use versions that are declared compatible"],
    },
    Rule {
        id: "mixin",
        category: "mixin",
        certainty: Certainty::Probable,
        any: &[
            "Mixin apply failed",
            "MixinApplyError",
            "InvalidInjectionException",
            "MixinTransformerError",
            "Mixin transformation of",
        ],
        title: "A mod's mixin failed to apply (usually a mod/version mismatch or a conflict)",
        suggestions: &[
            "The mixin configuration named in the evidence identifies the mod: update or remove it",
            "Check that every mod targets this Minecraft and loader version",
        ],
    },
    Rule {
        id: "natives",
        category: "natives",
        certainty: Certainty::Confirmed,
        any: &[
            "UnsatisfiedLinkError",
            "Failed to locate library",
            "no lwjgl in java.library.path",
            "Can't load library",
        ],
        title: "A native library (LWJGL, OpenAL, GLFW…) could not be loaded",
        suggestions: &[
            "Repair the instance (`tui-mc instance repair <id>`) to re-extract natives",
            "Check that Java's architecture matches the system (64-bit)",
        ],
    },
    Rule {
        id: "main-class",
        category: "libraries",
        certainty: Certainty::Confirmed,
        any: &[
            "Could not find or load main class",
            "Error: Could not find or load main class",
        ],
        title: "The game's main class is missing from the classpath",
        suggestions: &["Repair the instance (`tui-mc instance repair <id>`)"],
    },
    Rule {
        id: "corrupt-archive",
        category: "files",
        certainty: Certainty::Probable,
        any: &[
            "java.util.zip.ZipException",
            "invalid LOC header",
            "zip END header not found",
            "error in opening zip file",
            "invalid CEN header",
            "Corrupted jar",
        ],
        title: "A JAR/ZIP file is corrupt or incomplete",
        suggestions: &[
            "Verify and repair the instance (`tui-mc instance verify` / `repair`)",
            "Reinstall the mod named in the evidence",
        ],
    },
    Rule {
        id: "shader-compile",
        category: "shaders",
        certainty: Certainty::Probable,
        any: &[
            "Failed to compile shader",
            "Shader compilation failed",
            "Failed to link program",
            "error compiling shader",
            "Failed to load shader pack",
            "Failed to create shader pack",
        ],
        title: "A shader program failed to compile or link",
        suggestions: &[
            "Disable shaders (`tui-mc shader disable`) to confirm, then try another version of the shader pack",
            "Reset the pack's settings if the failure started after a change",
        ],
    },
    Rule {
        id: "graphics-driver",
        category: "graphics",
        certainty: Certainty::Probable,
        any: &[
            "GLFW error 65542",
            "GLFW error 65543",
            "Pixel format not accelerated",
            "Failed to create the GLFW window",
            "No OpenGL context",
            "OpenGL 3.2 core profile",
            "GLX: Failed to create context",
        ],
        title: "The graphics driver could not provide the required OpenGL context",
        suggestions: &[
            "Install or update the GPU driver; on hybrid-GPU laptops select the discrete GPU",
            "On Wayland, try running under XWayland if the driver lacks support",
        ],
    },
    Rule {
        id: "network",
        category: "network",
        certainty: Certainty::Hypothesis,
        any: &[
            "java.net.UnknownHostException",
            "java.net.ConnectException",
            "Connection timed out",
            "SSLHandshakeException",
        ],
        title: "A network connection failed (may be unrelated to a crash)",
        suggestions: &["Check the network; mods that contact servers at start-up can fail offline"],
    },
    Rule {
        id: "missing-class",
        category: "libraries",
        certainty: Certainty::Hypothesis,
        any: &[
            "java.lang.ClassNotFoundException",
            "java.lang.NoClassDefFoundError",
        ],
        title: "A required class is missing (a missing dependency, a wrong mod version or a corrupt file)",
        suggestions: &[
            "The class's package usually names the mod or library it belongs to: install or update that mod",
        ],
    },
];

fn line_matches(line: &str, pat: &str) -> bool {
    if pat.contains(".*") {
        let mut rest = line;
        for part in pat.split(".*") {
            match rest.find(part) {
                Some(i) => rest = &rest[i + part.len()..],
                None => return false,
            }
        }
        true
    } else {
        line.contains(pat)
    }
}

/// Analyse already-redacted lines.
pub fn analyze_lines(source: &str, lines: &[String], truncated: bool) -> Analysis {
    let mut findings: Vec<Finding> = Vec::new();
    let mut description = None;
    let mut suspected: Vec<Evidence> = Vec::new();
    let mut in_suspects = false;
    for (n, line) in lines.iter().enumerate() {
        let line_no = n + 1;
        if description.is_none()
            && let Some(d) = line.strip_prefix("Description: ")
        {
            description = Some(d.trim().to_owned());
        }
        // Forge crash reports: "Suspected Mod(s):" / "Suspected Mods:" block.
        if line.starts_with("Suspected Mod") {
            in_suspects = true;
            if line.contains("NONE") || line.contains("None") {
                in_suspects = false;
            }
            continue;
        }
        if in_suspects {
            if line.trim().is_empty() || !line.starts_with(['\t', ' ']) {
                in_suspects = false;
            } else if suspected.len() < MAX_EVIDENCE {
                suspected.push(Evidence {
                    line: line_no,
                    text: line.trim().to_owned(),
                });
            }
        }
        for rule in RULES {
            if !rule.any.iter().any(|p| line_matches(line, p)) {
                continue;
            }
            // "breaks"/"requires version" are generic words: only on lines
            // that look like loader resolution output.
            if matches!(rule.id, "incompatible-mods" | "fabric-dependency")
                && !(line.contains("Mod '")
                    || line.contains("mod '")
                    || line.contains("Incompatible mods")
                    || line.contains("Mod resolution")
                    || line.contains("which is missing")
                    || line.contains("is incompatible with"))
            {
                continue;
            }
            let entry = match findings.iter_mut().position(|f| f.id == rule.id) {
                Some(i) => &mut findings[i],
                None => {
                    findings.push(Finding {
                        id: rule.id,
                        category: rule.category,
                        certainty: rule.certainty,
                        title: rule.title.to_owned(),
                        evidence: Vec::new(),
                        suggestions: rule.suggestions.iter().map(|s| (*s).to_owned()).collect(),
                    });
                    let i = findings.len() - 1;
                    &mut findings[i]
                }
            };
            if entry.evidence.len() < MAX_EVIDENCE {
                entry.evidence.push(Evidence {
                    line: line_no,
                    text: line.trim().chars().take(400).collect(),
                });
            }
        }
    }
    // Refinements from the evidence itself.
    for f in &mut findings {
        match f.id {
            "java-version" => {
                if let Some((needed, have)) =
                    f.evidence.iter().find_map(|e| class_versions(&e.text))
                {
                    f.title =
                        format!("Java {have} is running, but a class needs Java {needed} or newer");
                }
            }
            "out-of-memory" if f.evidence.iter().any(|e| e.text.contains("Metaspace")) => {
                f.title = "The game ran out of metaspace (class metadata memory)".into();
            }
            "mixin" => {
                if let Some(cfg) = f.evidence.iter().find_map(|e| mixin_config(&e.text)) {
                    f.title = format!(
                        "A mixin from {cfg} failed to apply (usually a mod/version mismatch or a conflict)"
                    );
                }
            }
            _ => {}
        }
    }
    if !suspected.is_empty() {
        findings.push(Finding {
            id: "suspected-mods",
            category: "conflicts",
            certainty: Certainty::Hypothesis,
            title: "The crash report lists suspected mods (the game's own heuristic)".into(),
            evidence: suspected,
            suggestions: vec!["Try the instance without the suspected mod to confirm".into()],
        });
    }
    // A specific confirmed cause makes the generic class-missing lead less
    // useful but it stays listed (it may be a second problem).
    findings.sort_by_key(|f| f.certainty);
    let summary = match findings.first() {
        Some(f) => format!("{} ({:?})", f.title, f.certainty).replace("(Confirmed)", "(confirmed)").replace("(Probable)", "(probable)").replace("(Hypothesis)", "(hypothesis)"),
        None => "Cause unknown: no known error pattern was found. Share the log (redacted) when asking for help.".into(),
    };
    Analysis {
        source: source.to_owned(),
        lines: lines.len(),
        truncated,
        description,
        findings,
        summary,
    }
}

/// "class file version 65.0 … up to 61.0" → (needed Java, running Java).
fn class_versions(text: &str) -> Option<(u32, u32)> {
    let nums: Vec<u32> = text
        .split("class file version")
        .skip(1)
        .filter_map(|s| {
            s.trim_start_matches(|c: char| !c.is_ascii_digit())
                .split('.')
                .next()?
                .parse()
                .ok()
        })
        .collect();
    match nums.as_slice() {
        [a, b, ..] if *a > 44 && *b > 44 => Some((a - 44, b - 44)),
        _ => None,
    }
}
fn mixin_config(text: &str) -> Option<String> {
    let i = text
        .find(".mixins.json")
        .or_else(|| text.find("mixins.json"))?;
    let start = text[..i]
        .rfind(|c: char| c.is_whitespace() || c == '\'' || c == '"' || c == '(' || c == ':')
        .map_or(0, |s| s + 1);
    let name = &text[start..i + text[i..].find("json")? + 4];
    (!name.is_empty()).then(|| name.to_owned())
}

/// Read a log, crash report or launcher JSONL log (tail-bounded, redacted).
pub fn analyze_file(path: &Path) -> Result<Analysis> {
    let mut file = storage::open_regular(path, false)?;
    let len = file
        .metadata()
        .map_err(|e| Error::io("inspect log", path, e))?
        .len();
    let truncated = len > MAX_INPUT;
    if truncated {
        file.seek(SeekFrom::Start(len - MAX_INPUT))
            .map_err(|e| Error::io("seek log", path, e))?;
    }
    let redactor = Redactor::new(Vec::new())?;
    let mut reader = std::io::BufReader::new(file.take(MAX_INPUT));
    let mut lines = Vec::new();
    let mut buf = Vec::new();
    let mut first = truncated; // a cut first line is dropped
    loop {
        buf.clear();
        let n = reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| Error::io("read log", path, e))?;
        if n == 0 {
            break;
        }
        if std::mem::take(&mut first) {
            continue;
        }
        buf.truncate(MAX_LINE);
        let raw = String::from_utf8_lossy(&buf);
        let raw = raw.trim_end();
        // Launcher logs are JSON lines of captured console events.
        let text = match serde_json::from_str::<crate::console::LogEvent>(raw) {
            Ok(event) => event.text,
            Err(_) => raw.to_owned(),
        };
        lines.push(redactor.redact(&text));
    }
    Ok(analyze_lines(
        &path.display().to_string(),
        &lines,
        truncated,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(text: &str) -> Analysis {
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        analyze_lines("t", &lines, false)
    }
    #[test]
    fn known_causes_are_classified_with_evidence() {
        let a = run(
            "[main/INFO]: Loading\nException in thread \"main\" java.lang.UnsupportedClassVersionError: net/x/Mod has been compiled by a more recent version of the Java Runtime (class file version 65.0), this version of the Java Runtime only recognizes class file versions up to 61.0\n",
        );
        assert_eq!(a.findings[0].id, "java-version");
        assert_eq!(a.findings[0].certainty, Certainty::Confirmed);
        assert!(
            a.findings[0].title.contains("Java 17") && a.findings[0].title.contains("Java 21"),
            "{}",
            a.findings[0].title
        );
        assert_eq!(a.findings[0].evidence[0].line, 2);

        let a = run(
            "[main/ERROR]: Incompatible mods found!\n net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible\n - Mod 'Iris' (iris) 1.8.0 requires any version of sodium, which is missing!\n",
        );
        assert_eq!(a.findings[0].id, "fabric-dependency");
        assert_eq!(a.findings[0].evidence.len(), 2);

        let a = run(
            "Caused by: org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\nCaused by: org.spongepowered.asm.mixin.injection.throwables.InvalidInjectionException: Critical injection failure: @Inject annotation on render could not find any targets matching 'x' in net.minecraft.class_1 [PREINJECT Applicator Phase -> examplemod.mixins.json:WorldRendererMixin from mod examplemod]\n",
        );
        assert_eq!(a.findings[0].id, "mixin");
        assert!(
            a.findings[0].title.contains("examplemod.mixins.json"),
            "{}",
            a.findings[0].title
        );

        let a = run("java.lang.OutOfMemoryError: Java heap space\n");
        assert_eq!(
            (a.findings[0].id, a.findings[0].certainty),
            ("out-of-memory", Certainty::Confirmed)
        );
        assert!(run("Error occurred during initialization of VM\nCould not reserve enough space for object heap\n").findings[0].id == "jvm-init");
        assert!(
            run(
                "[Render thread/ERROR]: [Iris] Failed to compile shader program gbuffers_terrain\n"
            )
            .findings[0]
                .id
                == "shader-compile"
        );
        assert!(
            run("GLFW error 65542: GLX: No GLXFBConfigs returned\n").findings[0].id
                == "graphics-driver"
        );
        assert!(
            run("java.lang.UnsatisfiedLinkError: Failed to locate library: liblwjgl.so\n").findings
                [0]
            .id == "natives"
        );
        assert!(
            run("java.util.zip.ZipException: zip END header not found\n").findings[0].id
                == "corrupt-archive"
        );
        assert!(run("Missing or unsupported mandatory dependencies:\n\tMod ID: 'architectury', Requested by: 'rei'\n").findings[0].id == "forge-dependency");
    }
    #[test]
    fn suspected_mods_are_hypotheses_and_unknown_is_stated() {
        let a = run(
            "---- Minecraft Crash Report ----\nDescription: Ticking entity\n\njava.lang.NullPointerException\n\nSuspected Mods:\n\tCreate (create)\n\t\tIssue tracker URL: x\n\nStacktrace:\n",
        );
        assert_eq!(a.description.as_deref(), Some("Ticking entity"));
        let s = a.findings.iter().find(|f| f.id == "suspected-mods");
        assert!(s.is_some_and(
            |f| f.certainty == Certainty::Hypothesis && f.evidence[0].text.contains("Create")
        ));
        let none = run("[main/INFO]: all good\njava.lang.NullPointerException: x\n");
        assert!(
            none.findings.is_empty() && none.summary.starts_with("Cause unknown"),
            "never invents a cause"
        );
        // Generic words alone do not trigger dependency rules.
        assert!(
            run("this breaks nothing\nrequires version control\n")
                .findings
                .is_empty()
        );
    }
    #[test]
    fn files_are_bounded_redacted_and_jsonl_aware()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let p = t.path().join("console.jsonl");
        let ev = crate::console::LogEvent {
            at_unix_ms: 1,
            stream: "stderr".into(),
            level: crate::console::Level::Error,
            text: "java.lang.OutOfMemoryError: Java heap space accessToken=abc.def".into(),
        };
        std::fs::write(&p, format!("{}\n", serde_json::to_string(&ev)?))?;
        let a = analyze_file(&p)?;
        assert_eq!(a.findings[0].id, "out-of-memory");
        assert!(
            !a.findings[0].evidence[0].text.contains("abc.def"),
            "redacted: {}",
            a.findings[0].evidence[0].text
        );
        // A huge log is tail-analysed.
        let big = t.path().join("latest.log");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&big)?;
            let filler = "x".repeat(1023) + "\n";
            for _ in 0..(MAX_INPUT / 1024 + 10) {
                f.write_all(filler.as_bytes())?;
            }
            f.write_all(b"java.lang.UnsatisfiedLinkError: no lwjgl in java.library.path\n")?;
        }
        let a = analyze_file(&big)?;
        assert!(a.truncated && a.findings[0].id == "natives");
        Ok(())
    }
}
