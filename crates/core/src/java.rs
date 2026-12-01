//! Explicit local Java probing. No shell expansion or implicit runtime download.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::{Error, Result, downloads::Cancellation};

const MAX_PROBE_OUTPUT: u64 = 64 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct JavaRuntime {
    pub executable: PathBuf,
    pub major_version: u16,
    pub version: String,
    pub vendor: String,
    pub architecture: String,
}

#[derive(Debug, Serialize)]
pub struct JavaProbeIssue {
    pub path: PathBuf,
    pub detail: String,
}

#[derive(Debug, Default, Serialize)]
pub struct JavaInventory {
    pub runtimes: Vec<JavaRuntime>,
    pub issues: Vec<JavaProbeIssue>,
}

pub async fn probe(executable: &Path, cancel: &Cancellation) -> Result<JavaRuntime> {
    cancel.check()?;
    let executable = std::fs::canonicalize(executable)
        .map_err(|e| Error::io("resolve Java executable", executable, e))?;
    if !executable.is_file() {
        return Err(Error::Invalid(
            "Java executable is not a regular file".into(),
        ));
    }
    let mut command = tokio::process::Command::new(&executable);
    command
        .args(["-XshowSettings:properties", "-version"])
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|e| Error::io("start Java probe", &executable, e))?;
    let stdout = child
        .stdout
        .take()
        .ok_or(Error::Unsupported("Java stdout pipe unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or(Error::Unsupported("Java stderr pipe unavailable"))?;
    let result = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(bounded_output(stdout), bounded_output(stderr), child.wait())
        }) => result.map_err(|_| Error::Invalid("Java probe timed out after 3 seconds".into())),
        () = cancel.cancelled() => Err(Error::Cancelled),
    };
    match result {
        Ok((stdout, stderr, status)) => {
            let stdout = stdout?;
            let stderr = stderr?;
            let status = status.map_err(|e| Error::io("wait for Java probe", &executable, e))?;
            if !status.success() {
                return Err(Error::Invalid(
                    "Java probe exited unsuccessfully; raw output was not logged".into(),
                ));
            }
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
            parse_properties(executable, &text)
        }
        Err(error) => {
            if child
                .try_wait()
                .map_err(|e| Error::io("inspect timed-out Java probe", &executable, e))?
                .is_none()
            {
                child
                    .kill()
                    .await
                    .map_err(|e| Error::io("stop Java probe", &executable, e))?;
            }
            child
                .wait()
                .await
                .map_err(|e| Error::io("reap Java probe", &executable, e))?;
            Err(error)
        }
    }
}

async fn bounded_output(reader: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    reader
        .take(MAX_PROBE_OUTPUT + 1)
        .read_to_end(&mut output)
        .await
        .map_err(|e| Error::io("read Java probe pipe", "Java", e))?;
    if output.len() as u64 > MAX_PROBE_OUTPUT {
        return Err(Error::Unsupported(
            "Java probe output exceeds 64 KiB per stream",
        ));
    }
    Ok(output)
}

fn parse_properties(executable: PathBuf, text: &str) -> Result<JavaRuntime> {
    let properties: BTreeMap<_, _> = text
        .lines()
        .filter_map(|line| line.trim().split_once(" = "))
        .collect();
    let get = |key| -> Result<String> {
        let value = properties
            .get(key)
            .ok_or(Error::Unsupported("Java probe lacks required properties"))?;
        if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
            return Err(Error::Unsupported("invalid Java property value"));
        }
        Ok((*value).into())
    };
    let specification = get("java.specification.version")?;
    let major = specification
        .strip_prefix("1.")
        .unwrap_or(&specification)
        .parse::<u16>()
        .map_err(|_| Error::Unsupported("invalid Java major version"))?;
    if major == 0 || major > 100 {
        return Err(Error::Unsupported(
            "Java major version outside supported range",
        ));
    }
    Ok(JavaRuntime {
        executable,
        major_version: major,
        version: get("java.version")?,
        vendor: get("java.vendor")?,
        architecture: normalize_arch(&get("os.arch")?).into(),
    })
}

pub async fn discover(managed: &Path, cancel: &Cancellation) -> Result<JavaInventory> {
    discover_with(
        managed,
        std::env::var_os("JAVA_HOME"),
        std::env::var_os("PATH"),
        cancel,
    )
    .await
}

async fn discover_with(
    managed: &Path,
    java_home: Option<OsString>,
    path: Option<OsString>,
    cancel: &Cancellation,
) -> Result<JavaInventory> {
    let mut report = JavaInventory::default();
    let mut candidates = Vec::new();
    if let Some(home) = java_home {
        let home = PathBuf::from(home);
        if home.is_absolute() {
            candidates.push(home.join("bin").join(java_name()));
        } else {
            report.issues.push(JavaProbeIssue {
                path: home,
                detail: "relative JAVA_HOME ignored".into(),
            });
        }
    }
    if let Some(path) = path {
        for directory in std::env::split_paths(&path).take(128) {
            if directory.is_absolute() {
                candidates.push(directory.join(java_name()));
            }
        }
    }
    match std::fs::read_dir(managed) {
        Ok(entries) => {
            for entry in entries.take(128) {
                let entry = entry.map_err(|e| Error::io("read managed Java entry", managed, e))?;
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let record = entry.path().join(".prism-runtime.json");
                if record.is_file() {
                    let record: crate::runtimes::RuntimeRecord =
                        serde_json::from_slice(&crate::minecraft::read_json_file(&record)?)
                            .map_err(|_| Error::Unsupported("invalid managed runtime record"))?;
                    candidates.push(entry.path().join(crate::minecraft::safe_relative_path(
                        &record.executable_relative,
                    )?));
                    continue;
                }
                if entry
                    .file_type()
                    .map_err(|e| Error::io("inspect managed Java entry", entry.path(), e))?
                    .is_dir()
                {
                    candidates.push(entry.path().join("bin").join(java_name()));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => report.issues.push(JavaProbeIssue {
            path: managed.into(),
            detail: format!("cannot inspect managed runtimes: {}", e.kind()),
        }),
    }
    let mut seen = BTreeSet::new();
    let start = Instant::now();
    for candidate in candidates {
        cancel.check()?;
        let executable = match std::fs::canonicalize(&candidate) {
            Ok(path) => path,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                report.issues.push(JavaProbeIssue {
                    path: candidate,
                    detail: format!("cannot resolve executable: {}", e.kind()),
                });
                continue;
            }
        };
        if !seen.insert(executable.clone()) {
            continue;
        }
        if seen.len() > 32 || start.elapsed() > Duration::from_secs(10) {
            report.issues.push(JavaProbeIssue {
                path: executable,
                detail: "discovery budget reached; remaining candidates not probed".into(),
            });
            break;
        }
        match probe(&executable, cancel).await {
            Ok(runtime) => report.runtimes.push(runtime),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(error) => report.issues.push(JavaProbeIssue {
                path: executable,
                detail: error.to_string(),
            }),
        }
    }
    report.runtimes.sort_by(|a, b| {
        a.major_version
            .cmp(&b.major_version)
            .then(a.executable.cmp(&b.executable))
    });
    Ok(report)
}

pub fn resolve(inventory: &JavaInventory, required_major: u16) -> Result<JavaRuntime> {
    if required_major == 0 {
        return Err(Error::Invalid(
            "required Java major version must be positive".into(),
        ));
    }
    inventory.runtimes.iter().find(|runtime| runtime.major_version == required_major && runtime.architecture == std::env::consts::ARCH).cloned()
        .ok_or_else(|| Error::Invalid(format!("no detected {} Java {required_major} runtime; install the required major version or supply an explicit runtime", std::env::consts::ARCH)))
}

fn normalize_arch(architecture: &str) -> &str {
    match architecture {
        "amd64" | "x86_64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        "i386" | "i486" | "i586" | "i686" | "x86" => "x86",
        other => other,
    }
}

fn java_name() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_and_legacy_java_without_guessing() -> Result<()> {
        for (version, expected) in [("1.8", 8), ("17", 17), ("25", 25)] {
            let text = format!(
                "java.specification.version = {version}\njava.version = sample-version\njava.vendor = Test Vendor\nos.arch = amd64\n"
            );
            let runtime = parse_properties(PathBuf::from("test-java"), &text)?;
            assert_eq!(runtime.major_version, expected);
            assert_eq!(runtime.architecture, "x86_64");
        }
        assert!(parse_properties(PathBuf::new(), "malformed output").is_err());
        Ok(())
    }

    #[test]
    fn resolution_requires_exact_major_and_host_architecture() -> Result<()> {
        let runtime = JavaRuntime {
            executable: PathBuf::from("java"),
            major_version: 25,
            version: "25".into(),
            vendor: "test".into(),
            architecture: std::env::consts::ARCH.into(),
        };
        let inventory = JavaInventory {
            runtimes: vec![runtime],
            issues: Vec::new(),
        };
        assert_eq!(resolve(&inventory, 25)?.major_version, 25);
        assert!(resolve(&inventory, 17).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_is_bounded_deduplicated_and_shell_safe()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let home = root.path().join("java home 世界");
        std::fs::create_dir_all(home.join("bin"))?;
        let executable = home.join("bin/java");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf 'java.specification.version = 25\\njava.version = 25-test\\njava.vendor = Test Vendor\\nos.arch = amd64\\n' >&2\n",
        )?;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))?;
        let inventory = discover_with(
            &root.path().join("absent"),
            Some(home.clone().into_os_string()),
            Some(std::env::join_paths([home.join("bin"), home.join("bin")])?),
            &Cancellation::default(),
        )
        .await?;
        assert_eq!(inventory.runtimes.len(), 1);
        assert!(inventory.issues.is_empty());
        let token = Cancellation::default();
        token.cancel();
        assert!(matches!(
            probe(&executable, &token).await,
            Err(Error::Cancelled)
        ));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn timed_out_probe_is_killed_and_reaped()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let executable = root.path().join("java");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf '%s' $$ > \"$0.pid\"\nexec /bin/sleep 30\n",
        )?;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))?;
        let error = probe(&executable, &Cancellation::default())
            .await
            .err()
            .ok_or("hanging probe unexpectedly succeeded")?;
        assert!(error.to_string().contains("timed out"));
        let pid = std::fs::read_to_string(executable.with_extension("pid"))?.parse::<u32>()?;
        assert!(
            !Path::new("/proc").join(pid.to_string()).exists(),
            "timed-out child was not reaped"
        );
        Ok(())
    }
}
