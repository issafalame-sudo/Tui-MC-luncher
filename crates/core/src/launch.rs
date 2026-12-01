//! Provider-independent argument construction. Secrets are never serialized/debugged.
use crate::{Error, Result, auth::VerifiedSession, rules::RuleContext, vanilla::Prepared};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LaunchSettings {
    pub java_executable: Option<PathBuf>,
    pub min_ram_mib: u32,
    pub max_ram_mib: u32,
    pub width: u16,
    pub height: u16,
    pub fullscreen: bool,
    pub jvm_args: Vec<String>,
    pub game_args: Vec<String>,
    pub environment: BTreeMap<String, String>,
}
impl Default for LaunchSettings {
    fn default() -> Self {
        Self {
            java_executable: None,
            min_ram_mib: 512,
            max_ram_mib: 2048,
            width: 854,
            height: 480,
            fullscreen: false,
            jvm_args: Vec::new(),
            game_args: Vec::new(),
            environment: BTreeMap::new(),
        }
    }
}
impl LaunchSettings {
    pub fn validate(&self) -> Result<()> {
        if self
            .java_executable
            .as_ref()
            .is_some_and(|p| !p.is_absolute())
        {
            return Err(Error::Invalid(
                "configured Java executable must be absolute".into(),
            ));
        }
        if self.min_ram_mib < 128
            || self.max_ram_mib < self.min_ram_mib
            || self.max_ram_mib > 1024 * 1024
            || self.width < 320
            || self.height < 200
        {
            return Err(Error::Invalid("invalid RAM or resolution settings".into()));
        }
        if self.jvm_args.len() + self.game_args.len() > 256 || self.environment.len() > 128 {
            return Err(Error::Invalid("too many custom launch settings".into()));
        }
        for value in self
            .jvm_args
            .iter()
            .chain(&self.game_args)
            .chain(self.environment.values())
        {
            if value.len() > 16384 || value.contains('\0') {
                return Err(Error::Invalid(
                    "invalid custom launch argument/environment value".into(),
                ));
            }
        }
        for key in self.environment.keys() {
            if ["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"].contains(&key.as_str()) {
                return Err(Error::Invalid("Java argument-injection environment variables are not accepted; use explicit JVM arguments".into()));
            }
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(Error::Invalid("invalid environment name".into()));
            }
        }
        if self.jvm_args.iter().any(|a| {
            !a.starts_with('-')
                || a == "--"
                || a.starts_with("-Xmx")
                || a.starts_with("-Xms")
                || a == "-m"
                || a == "--module"
                || a.starts_with("--module=")
                || a.starts_with("--class-path=")
                || a.starts_with("-classpath=")
                || a.starts_with("-cp=")
                || a == "-cp"
                || a == "-classpath"
                || a == "--class-path"
                || a == "-jar"
                || a.starts_with('@')
        }) {
            return Err(Error::Invalid(
                "custom JVM arguments must not override classpath/main class or use argument files"
                    .into(),
            ));
        }
        // Flags that run commands, load agents or option files, or override
        // the heap (dev.13 review F3: an imported instance must not be able
        // to run a shell command at launch).
        const DENIED: [&str; 14] = [
            "-XX:OnOutOfMemoryError",
            "-XX:OnError",
            "-XX:VMOptionsFile",
            "-XX:Flags",
            "-javaagent:",
            "-agentpath:",
            "-agentlib:",
            "-Xrun",
            "-Xbootclasspath",
            "-XX:MaxHeapSize",
            "-XX:InitialHeapSize",
            "-XX:MinHeapSize",
            "-XX:MaxRAM",
            "--patch-module",
        ];
        if let Some(bad) = self
            .jvm_args
            .iter()
            .find(|a| DENIED.iter().any(|d| a.starts_with(d)))
        {
            let name = bad.split(['=', ':']).take(2).collect::<Vec<_>>().join(":");
            return Err(Error::Invalid(format!(
                "the JVM argument {name}… is not accepted: it can run commands, load agents or option files, or override the memory settings"
            )));
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchOverrides {
    java_executable: Option<PathBuf>,
    min_ram_mib: Option<u32>,
    max_ram_mib: Option<u32>,
    width: Option<u16>,
    height: Option<u16>,
    fullscreen: Option<bool>,
    jvm_args: Option<Vec<String>>,
    game_args: Option<Vec<String>>,
    environment: Option<BTreeMap<String, String>>,
}
impl LaunchSettings {
    pub fn overlay(mut self, text: &str) -> Result<Self> {
        let patch: LaunchOverrides = toml::from_str(text)
            .map_err(|_| Error::Unsupported("invalid launch settings; contents not logged"))?;
        if let Some(java) = patch.java_executable {
            self.java_executable = Some(java);
        }
        if let Some(value) = patch.min_ram_mib {
            self.min_ram_mib = value;
        }
        if let Some(value) = patch.max_ram_mib {
            self.max_ram_mib = value;
        }
        if let Some(value) = patch.width {
            self.width = value;
        }
        if let Some(value) = patch.height {
            self.height = value;
        }
        if let Some(value) = patch.fullscreen {
            self.fullscreen = value;
        }
        if let Some(value) = patch.jvm_args {
            self.jvm_args = value;
        }
        if let Some(value) = patch.game_args {
            self.game_args = value;
        }
        if let Some(value) = patch.environment {
            self.environment.extend(value);
        }
        self.validate()?;
        Ok(self)
    }
}

pub struct LaunchCommand {
    pub executable: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) environment: BTreeMap<String, String>,
    pub game_directory: PathBuf,
    pub(crate) secrets: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct LaunchPreview {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub game_directory: PathBuf,
    pub environment_keys: Vec<String>,
}
impl LaunchCommand {
    pub fn preview(&self) -> LaunchPreview {
        LaunchPreview {
            executable: self.executable.clone(),
            args: self
                .args
                .iter()
                .map(|a| {
                    let mut a = a.clone();
                    for s in &self.secrets {
                        a = a.replace(s, "[REDACTED]");
                    }
                    a
                })
                .collect(),
            game_directory: self.game_directory.clone(),
            environment_keys: self.environment.keys().cloned().collect(),
        }
    }
}

pub fn build(
    prepared: &Prepared,
    java: PathBuf,
    settings: &LaunchSettings,
    session: &VerifiedSession,
) -> Result<LaunchCommand> {
    build_joining(prepared, java, settings, session, None)
}

/// [`build`] with an optional direct join ([`crate::quickplay::plan`]).
/// Quick Play enables the metadata's own feature rule and placeholder;
/// legacy joins append `--server <host> --port <n>` as separate arguments.
pub fn build_joining(
    prepared: &Prepared,
    java: PathBuf,
    settings: &LaunchSettings,
    session: &VerifiedSession,
    join: Option<&crate::quickplay::Join>,
) -> Result<LaunchCommand> {
    settings.validate()?;
    session.check()?;
    let mut context = RuleContext::host();
    context
        .features
        .insert("has_custom_resolution".into(), true);
    if let Some(f) = join.and_then(|j| j.feature) {
        context.features.insert(f.into(), true);
    }
    let classpath = std::env::join_paths(&prepared.classpath)
        .map_err(|_| Error::Invalid("classpath contains platform separator".into()))?
        .into_string()
        .map_err(|_| Error::Unsupported("Java classpath is not valid Unicode"))?;
    let mut values = BTreeMap::from([
        ("auth_player_name", session.profile().name.clone()),
        ("auth_uuid", session.profile().uuid.clone()),
        ("auth_access_token", session.token().into()),
        (
            "auth_session",
            format!("token:{}:{}", session.token(), session.profile().uuid),
        ),
        ("auth_xuid", session.profile().xuid.clone()),
        ("clientid", session.client_id().into()),
        ("user_type", "msa".into()),
        ("user_properties", "{}".into()),
        ("version_name", prepared.metadata.id.clone()),
        ("version_type", prepared.metadata.kind.clone()),
        ("game_directory", text(&prepared.game_directory)?),
        ("assets_root", text(&prepared.assets_root)?),
        ("game_assets", text(&prepared.legacy_assets)?),
        (
            "assets_index_name",
            prepared
                .metadata
                .asset_index
                .as_ref()
                .map(|a| a.id.clone())
                .unwrap_or_default(),
        ),
        ("natives_directory", text(&prepared.natives_directory)?),
        ("classpath", classpath.clone()),
        (
            "classpath_separator",
            if cfg!(windows) { ";" } else { ":" }.into(),
        ),
        (
            "library_directory",
            text(
                &prepared
                    .assets_root
                    .parent()
                    .ok_or(Error::Unsupported("assets lack parent"))?
                    .join("libraries"),
            )?,
        ),
        ("launcher_name", "tui-mc-launcher".into()),
        ("launcher_version", env!("CARGO_PKG_VERSION").into()),
        ("resolution_width", settings.width.to_string()),
        ("resolution_height", settings.height.to_string()),
    ]);
    if let Some((name, value)) = join.and_then(|j| j.value.as_ref()) {
        if value.is_empty() || value.contains('\0') || value.len() > 4096 {
            return Err(Error::Invalid("invalid join target".into()));
        }
        values.insert(name, value.clone());
    }
    let mut args = Vec::new();
    let modern = prepared.metadata.arguments.as_ref();
    if let Some(jvm) = modern.and_then(|a| a.get("jvm")) {
        args.extend(arguments(jvm, &context, &values)?);
    } else {
        args.extend([
            format!("-Djava.library.path={}", text(&prepared.natives_directory)?),
            "-cp".into(),
            classpath,
        ]);
    }
    if let (Some(config), Some(path)) = (
        prepared
            .metadata
            .logging
            .as_ref()
            .and_then(|l| l.get("client")),
        &prepared.logging_file,
    ) {
        values.insert("path", text(path)?);
        let argument = config
            .get("argument")
            .and_then(|a| a.as_str())
            .ok_or(Error::Unsupported("logging argument missing"))?;
        if !argument.starts_with("-Dlog4j.configurationFile=") {
            return Err(Error::Unsupported(
                "unsupported logging configuration argument",
            ));
        }
        args.push(substitute(argument, &values)?);
    }
    args.extend([
        format!("-Xms{}M", settings.min_ram_mib),
        format!("-Xmx{}M", settings.max_ram_mib),
    ]);
    args.extend(settings.jvm_args.clone());
    args.push(
        prepared
            .metadata
            .main_class
            .clone()
            .ok_or(Error::Unsupported("main class missing"))?,
    );
    if let Some(game) = modern.and_then(|a| a.get("game")) {
        args.extend(arguments(game, &context, &values)?);
    } else if let Some(legacy) = &prepared.metadata.minecraft_arguments {
        for arg in tokenize(legacy)? {
            args.push(substitute(&arg, &values)?);
        }
        args.extend([
            "--width".into(),
            settings.width.to_string(),
            "--height".into(),
            settings.height.to_string(),
        ]);
    } else {
        return Err(Error::Unsupported("Minecraft arguments missing"));
    }
    // The Quick Play argument must come from the version metadata itself:
    // checked before the user's own game arguments are added, so a custom
    // argument cannot stand in for it (dev.9 review).
    if let Some(j) = join
        && j.feature.is_some()
        && !j
            .value
            .as_ref()
            .is_some_and(|(n, _)| args.iter().any(|a| a == &format!("--{n}")))
    {
        return Err(Error::Unsupported(
            "the version metadata did not produce the Quick Play argument; launch refused",
        ));
    }
    if join.is_some()
        && settings.game_args.iter().any(|a| {
            a.starts_with("--quickPlay")
                || a == "--server"
                || a == "--port"
                || a.starts_with("--server=")
                || a.starts_with("--port=")
        })
    {
        return Err(Error::Invalid(
            "the instance's custom game arguments already name a join target (--quickPlay…, --server or --port); remove them to join directly".into(),
        ));
    }
    if settings.fullscreen {
        args.push("--fullscreen".into());
    }
    args.extend(settings.game_args.clone());
    if let Some(j) = join {
        args.extend(j.extra_args.iter().cloned());
    }
    let mut secrets = vec![
        session.token().into(),
        session.profile().uuid.clone(),
        session.profile().xuid.clone(),
    ];
    secrets.extend(
        settings
            .environment
            .values()
            .filter(|s| !s.is_empty())
            .cloned(),
    );
    Ok(LaunchCommand {
        executable: java,
        args,
        environment: settings.environment.clone(),
        game_directory: prepared.game_directory.clone(),
        secrets,
    })
}
fn text(path: &std::path::Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(Error::Unsupported("launch path is not Unicode"))
}
fn substitute(text: &str, values: &BTreeMap<&str, String>) -> Result<String> {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        result.push_str(&rest[..start]);
        let (name, after) = rest[start + 2..]
            .split_once('}')
            .ok_or(Error::Unsupported("unterminated launch placeholder"))?;
        result.push_str(values.get(name).ok_or(Error::Unsupported(
            "unknown launch placeholder; launch refused",
        ))?);
        rest = after;
    }
    result.push_str(rest);
    if result.len() > 131072 || result.contains('\0') {
        return Err(Error::Unsupported("resolved launch argument exceeds limit"));
    }
    Ok(result)
}
fn arguments(
    value: &serde_json::Value,
    context: &RuleContext,
    values: &BTreeMap<&str, String>,
) -> Result<Vec<String>> {
    let array = value
        .as_array()
        .ok_or(Error::Unsupported("invalid argument array"))?;
    if array.len() > 2048 {
        return Err(Error::Unsupported("too many metadata arguments"));
    }
    let mut result = Vec::new();
    for arg in array {
        if let Some(text) = arg.as_str() {
            result.push(substitute(text, values)?);
            continue;
        }
        let object = arg
            .as_object()
            .ok_or(Error::Unsupported("invalid conditional argument"))?;
        let rules = object
            .get("rules")
            .and_then(|r| r.as_array())
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !context.allows(rules)? {
            continue;
        }
        match object
            .get("value")
            .ok_or(Error::Unsupported("conditional argument lacks value"))?
        {
            serde_json::Value::String(text) => result.push(substitute(text, values)?),
            serde_json::Value::Array(items) => {
                for item in items {
                    result.push(substitute(
                        item.as_str()
                            .ok_or(Error::Unsupported("invalid argument value"))?,
                        values,
                    )?);
                }
            }
            _ => return Err(Error::Unsupported("invalid argument value")),
        }
    }
    Ok(result)
}
fn tokenize(input: &str) -> Result<Vec<String>> {
    let mut result = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    for c in input.chars() {
        if escaped {
            word.push(c);
            escaped = false;
            started = true;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
            started = true;
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            started = true;
        } else if c.is_whitespace() {
            if started {
                result.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(c);
            started = true;
        }
    }
    if quote.is_some() || escaped {
        return Err(Error::Unsupported("malformed legacy argument quoting"));
    }
    if started {
        result.push(word);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_custom_main_class_classpath_and_heap_overrides() {
        for arg in [
            "OtherMain",
            "--class-path=evil",
            "-classpath=evil",
            "-Xmx99G",
            "-Xms1M",
            "--module=evil",
            "@args",
            "-XX:OnOutOfMemoryError=sh -c evil",
            "-XX:OnError=evil",
            "-XX:VMOptionsFile=/tmp/x",
            "-XX:Flags=/tmp/x",
            "-javaagent:/tmp/a.jar",
            "-agentpath:/tmp/a.so",
            "-agentlib:jdwp=transport=dt_socket",
            "-Xrunjdwp:transport=dt_socket",
            "-Xbootclasspath/a:/tmp",
            "-XX:MaxHeapSize=1m",
            "--patch-module=java.base=/tmp",
        ] {
            let s = LaunchSettings {
                jvm_args: vec![arg.into()],
                ..LaunchSettings::default()
            };
            assert!(s.validate().is_err(), "accepted {arg}");
        }
        assert!(
            LaunchSettings {
                jvm_args: vec!["-Dexample=spaces 世界".into()],
                ..LaunchSettings::default()
            }
            .validate()
            .is_ok()
        );
    }
    #[test]
    fn placeholders_are_single_arguments_and_unknowns_fail() -> Result<()> {
        let values = BTreeMap::from([("game_directory", "/path with spaces/世界".into())]);
        assert_eq!(
            substitute("${game_directory}", &values)?,
            "/path with spaces/世界"
        );
        assert!(substitute("${unknown}", &values).is_err());
        assert_eq!(tokenize("--name 'hello world'")?, ["--name", "hello world"]);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires explicit PRISM_TEST_JAVA and PRISM_TEST_JAVAC from a verified JDK; no Minecraft/auth request"]
    async fn real_java_fixture_through_launch_builder_and_supervisor()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::io::Write;
        let java =
            PathBuf::from(std::env::var_os("PRISM_TEST_JAVA").ok_or("PRISM_TEST_JAVA required")?);
        let javac =
            PathBuf::from(std::env::var_os("PRISM_TEST_JAVAC").ok_or("PRISM_TEST_JAVAC required")?);
        let root = tempfile::tempdir()?;
        let classes = root.path().join("classes with spaces 世界");
        std::fs::create_dir(&classes)?;
        let source = classes.join("EngineFixture.java");
        std::fs::write(
            &source,
            r#"public class EngineFixture { public static void main(String[] args) {
            if (!"environment spaces".equals(System.getenv("PRISM_FIXTURE"))) System.exit(91);
            if (!"property spaces 世界".equals(System.getProperty("fixture.property"))) System.exit(92);
            for (String arg : args) System.out.println("INFO argument="+arg);
            System.err.println("WARN controlled Java stderr");
        }}"#,
        )?;
        let compiled = tokio::process::Command::new(javac)
            .arg("-encoding")
            .arg("UTF-8")
            .arg(&source)
            .status()
            .await?;
        assert!(compiled.success());
        let jar = classes.join("fixture.jar");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&jar)?);
        writer.start_file(
            "EngineFixture.class",
            zip::write::SimpleFileOptions::default(),
        )?;
        writer.write_all(&std::fs::read(classes.join("EngineFixture.class"))?)?;
        writer.finish()?;
        let metadata=crate::minecraft::VersionMetadata::parse(br#"{"id":"fixture","type":"release","mainClass":"EngineFixture","arguments":{"jvm":["-cp","${classpath}"],"game":["--accessToken","${auth_access_token}","--gameDir","${game_directory}"]}}"#,"fixture")?;
        let prepared = Prepared {
            schema: 1,
            instance_id: "fixture".into(),
            game_directory: classes.clone(),
            metadata,
            classpath: vec![jar],
            natives_directory: classes.join("natives"),
            assets_root: classes.join("assets"),
            legacy_assets: classes.join("assets"),
            logging_file: None,
            files: vec![],
            native_files: vec![],
        };
        let session = crate::auth::VerifiedSession::acquire(
            &crate::auth::SyntheticProvider { owns: true },
            &crate::downloads::Cancellation::default(),
        )
        .await?;
        let settings = LaunchSettings {
            min_ram_mib: 128,
            max_ram_mib: 256,
            jvm_args: vec!["-Dfixture.property=property spaces 世界".into()],
            environment: BTreeMap::from([("PRISM_FIXTURE".into(), "environment spaces".into())]),
            ..LaunchSettings::default()
        };
        let command = build(&prepared, java, &settings, &session)?;
        let mut events = Vec::new();
        let record = crate::process::run(
            command,
            root.path(),
            &root.path().join("runtimes"),
            crate::process::RunOptions::default(),
            &crate::downloads::Cancellation::default(),
            |event| {
                events.push(event.clone());
                Ok(())
            },
        )
        .await?;
        assert_eq!(record.exit_code, Some(0));
        assert_eq!(record.state, "exited");
        assert!(
            events
                .iter()
                .any(|e| e.text.contains("classes with spaces 世界"))
        );
        let logs = std::fs::read_to_string(record.log_path)?;
        assert!(!logs.contains("synthetic-test-only-credential"));
        assert!(logs.contains("[REDACTED]"));
        assert!(logs.contains("controlled Java stderr"));
        Ok(())
    }
}
