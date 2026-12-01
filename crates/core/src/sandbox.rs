//! Confined execution of untrusted installer processors (Linux, bubblewrap).
//!
//! Isolation model, enforced for every run:
//! - all namespaces unshared (`--unshare-all`): no network, private PID/IPC/UTS;
//! - empty environment (`--clearenv`) with a fixed minimal `PATH`/`HOME`/`LANG`;
//! - read-only system (`/usr`, the `/bin`/`/lib*` layout, a few JDK `/etc` paths);
//! - no access to the user's home, keyring, launcher config or credentials:
//!   only explicitly listed binds exist inside the sandbox;
//! - writes only to explicitly writable binds (a private staging directory);
//! - `prlimit` caps file size, open files, CPU time and disables core dumps;
//! - wall-clock timeout, cooperative cancellation and kill-on-drop;
//! - bounded log capture; arguments are passed as argv, never via a shell.
//!
//! This is a namespace sandbox, not a VM: kernel vulnerabilities remain out
//! of scope. It is never claimed to make installer code trustworthy.
use crate::{Error, Result, downloads::Cancellation};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

/// Trusted absolute tool locations; `PATH` is never consulted.
const BWRAP: [&str; 2] = ["/usr/bin/bwrap", "/bin/bwrap"];
const PRLIMIT: [&str; 2] = ["/usr/bin/prlimit", "/bin/prlimit"];

#[derive(Debug, Clone)]
pub struct Bind {
    pub host: PathBuf,
    pub sandbox: PathBuf,
    pub writable: bool,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub timeout: Duration,
    pub max_file_bytes: u64,
    pub max_open_files: u32,
    pub max_cpu_seconds: u64,
    pub max_log_bytes: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15 * 60),
            max_file_bytes: 2 * 1024 * 1024 * 1024,
            max_open_files: 4096,
            max_cpu_seconds: 30 * 60,
            max_log_bytes: 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    /// Program path as seen inside the sandbox.
    pub program: PathBuf,
    pub args: Vec<String>,
    pub binds: Vec<Bind>,
    pub workdir: PathBuf,
    /// Host log file receiving bounded stdout+stderr.
    pub log: PathBuf,
    pub limits: Limits,
}

#[derive(Debug, Clone)]
pub struct Sandbox {
    bwrap: PathBuf,
    prlimit: PathBuf,
}

fn sandbox_path(path: &Path) -> Result<&str> {
    let text = path
        .to_str()
        .ok_or(Error::Unsupported("sandbox path is not Unicode"))?;
    if !path.is_absolute()
        || text.contains('\0')
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Error::Unsupported("unsafe sandbox path"));
    }
    Ok(text)
}

impl Sandbox {
    /// Locate bubblewrap and prlimit at fixed system paths.
    pub fn detect() -> Result<Self> {
        if !cfg!(target_os = "linux") {
            return Err(Error::Unsupported(
                "sandboxed installer processors currently require Linux bubblewrap",
            ));
        }
        let find = |candidates: [&str; 2]| {
            candidates
                .into_iter()
                .map(PathBuf::from)
                .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file()))
        };
        let bwrap = find(BWRAP).ok_or(Error::Unsupported(
            "bubblewrap (bwrap) is required to run installer processors in a sandbox; install it (Fedora: dnf install bubblewrap)",
        ))?;
        let prlimit = find(PRLIMIT).ok_or(Error::Unsupported(
            "prlimit (util-linux) is required to bound installer processor resources",
        ))?;
        Ok(Self { bwrap, prlimit })
    }

    fn base_args(&self) -> Result<Vec<String>> {
        let mut args: Vec<String> = [
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--setenv",
            "HOME",
            "/tmp/home",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "LANG",
            "C.UTF-8",
            "--ro-bind",
            "/usr",
            "/usr",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        // Mirror merged-/usr symlinks or bind real legacy directories read-only.
        for dir in ["/bin", "/sbin", "/lib", "/lib64"] {
            match std::fs::symlink_metadata(dir) {
                Ok(m) if m.file_type().is_symlink() => {
                    let target = std::fs::read_link(dir)
                        .map_err(|e| Error::io("read system symlink", dir, e))?;
                    let target = target
                        .to_str()
                        .ok_or(Error::Unsupported("system symlink is not Unicode"))?;
                    args.extend(["--symlink".into(), target.into(), dir.into()]);
                }
                Ok(m) if m.is_dir() => args.extend(["--ro-bind".into(), dir.into(), dir.into()]),
                _ => {}
            }
        }
        // JDK configuration (Fedora links $JAVA_HOME/conf here) and loader basics.
        for file in [
            "/etc/java",
            "/etc/alternatives",
            "/etc/ld.so.cache",
            "/etc/localtime",
            // Public crypto policy / CA trust data required by distribution
            // JDKs (Fedora's java.security includes crypto-policies).
            "/etc/crypto-policies",
            "/etc/pki/java",
            "/etc/pki/ca-trust/extracted/java",
        ] {
            args.extend(["--ro-bind-try".into(), file.into(), file.into()]);
        }
        args.extend(
            [
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--dir",
                "/tmp/home",
            ]
            .map(str::to_owned),
        );
        Ok(args)
    }

    fn command(&self, job: &Job) -> Result<tokio::process::Command> {
        let mut command = tokio::process::Command::new(&self.prlimit);
        command
            .arg(format!("--fsize={}", job.limits.max_file_bytes))
            .arg(format!("--nofile={}", job.limits.max_open_files))
            .arg(format!("--cpu={}", job.limits.max_cpu_seconds))
            .arg("--core=0")
            .arg("--")
            .arg(&self.bwrap)
            .args(self.base_args()?);
        for bind in &job.binds {
            let host = bind
                .host
                .to_str()
                .ok_or(Error::Unsupported("bind path is not Unicode"))?;
            if !bind.host.is_absolute() {
                return Err(Error::Unsupported("bind host path must be absolute"));
            }
            command
                .arg(if bind.writable { "--bind" } else { "--ro-bind" })
                .arg(host)
                .arg(sandbox_path(&bind.sandbox)?);
        }
        command
            .arg("--chdir")
            .arg(sandbox_path(&job.workdir)?)
            .arg("--")
            .arg(sandbox_path(&job.program)?)
            .args(&job.args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        Ok(command)
    }

    /// Verify that unprivileged user namespaces work on this host.
    pub async fn probe(&self, cancel: &Cancellation) -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create probe dir", "tmp", e))?;
        let job = Job {
            program: "/usr/bin/true".into(),
            args: vec![],
            binds: vec![],
            workdir: "/".into(),
            log: dir.path().join("probe.log"),
            limits: Limits {
                timeout: Duration::from_secs(20),
                ..Limits::default()
            },
        };
        self.run(&job, cancel).await.map_err(|_| {
            Error::Unsupported(
                "bubblewrap sandbox could not start (unprivileged user namespaces unavailable?)",
            )
        })
    }

    /// Run a job to completion. Nonzero exit, timeout and cancellation are errors.
    pub async fn run(&self, job: &Job, cancel: &Cancellation) -> Result<()> {
        cancel.check()?;
        let mut child = self
            .command(job)?
            .spawn()
            .map_err(|e| Error::io("start sandboxed processor", &self.bwrap, e))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(Error::Unsupported("processor stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or(Error::Unsupported("processor stderr unavailable"))?;
        let log = tokio::fs::File::create(&job.log)
            .await
            .map_err(|e| Error::io("create processor log", &job.log, e))?;
        let log = std::sync::Arc::new(tokio::sync::Mutex::new((log, 0u64)));
        let max = job.limits.max_log_bytes;
        let out = tokio::spawn(drain(stdout, log.clone(), max));
        let err = tokio::spawn(drain(stderr, log.clone(), max));
        let status = tokio::select! {
            status = child.wait() => status.map_err(|e| Error::io("wait for processor", &self.bwrap, e))?,
            () = tokio::time::sleep(job.limits.timeout) => {
                let _ = child.kill().await;
                return Err(Error::Invalid(format!(
                    "installer processor exceeded {} s timeout and was killed; log: {}",
                    job.limits.timeout.as_secs(),
                    job.log.display()
                )));
            }
            () = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(Error::Cancelled);
            }
        };
        // Pipes close when the sandbox's PID namespace ends.
        let _ = out.await;
        let _ = err.await;
        log.lock()
            .await
            .0
            .flush()
            .await
            .map_err(|e| Error::io("flush processor log", &job.log, e))?;
        if !status.success() {
            return Err(Error::Invalid(format!(
                "installer processor failed ({status}); no files were published; log: {}",
                job.log.display()
            )));
        }
        Ok(())
    }
}

async fn drain(
    mut reader: impl AsyncRead + Unpin,
    log: std::sync::Arc<tokio::sync::Mutex<(tokio::fs::File, u64)>>,
    max: u64,
) {
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let n = match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut guard = log.lock().await;
        let room = max.saturating_sub(guard.1);
        let take = usize::try_from(room).unwrap_or(usize::MAX).min(n);
        if take > 0 && guard.0.write_all(&buffer[..take]).await.is_ok() {
            guard.1 += take as u64;
        }
        if take < n && !truncated {
            truncated = true;
            let _ = guard
                .0
                .write_all(b"\n[log truncated by TUI MC Launcher]\n")
                .await;
        }
    }
}

/// `Main-Class` from a JAR manifest, restricted to Java identifier characters.
pub fn main_class(jar: &Path, cancel: &Cancellation) -> Result<String> {
    let file = crate::storage::open_regular(jar, false)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| Error::Unsupported("invalid processor JAR"))?;
    crate::archives::validate_archive(&mut archive, crate::archives::INSTALLER_LIMITS, cancel)?;
    let manifest = crate::archives::read_entry(&mut archive, "META-INF/MANIFEST.MF", 256 * 1024)?;
    let text = String::from_utf8(manifest)
        .map_err(|_| Error::Unsupported("processor manifest is not UTF-8"))?;
    // Manifest continuation lines start with a single space.
    let mut logical: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(' ') {
            if let Some(last) = logical.last_mut() {
                last.push_str(rest);
            }
        } else {
            logical.push(line.to_owned());
        }
    }
    let class = logical
        .iter()
        .find_map(|l| l.strip_prefix("Main-Class:"))
        .map(str::trim)
        .ok_or(Error::Unsupported("processor JAR declares no Main-Class"))?;
    if class.is_empty()
        || class.len() > 512
        || !class
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$'))
        || class.starts_with('.')
    {
        return Err(Error::Unsupported("invalid processor Main-Class"));
    }
    Ok(class.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsafe_sandbox_paths() {
        assert!(sandbox_path(Path::new("relative")).is_err());
        assert!(sandbox_path(Path::new("/prism/../etc")).is_err());
        assert!(sandbox_path(Path::new("/prism/libraries")).is_ok());
    }
    #[test]
    fn manifest_main_class_is_validated() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let write = |name: &str,
                     manifest: &str|
         -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
            let path = dir.path().join(name);
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path)?);
            zip.start_file(
                "META-INF/MANIFEST.MF",
                zip::write::SimpleFileOptions::default(),
            )?;
            std::io::Write::write_all(&mut zip, manifest.as_bytes())?;
            zip.finish()?;
            Ok(path)
        };
        let c = Cancellation::default();
        let good = write(
            "good.jar",
            "Manifest-Version: 1.0\r\nMain-Class: net.neoforged.Long\r\n Name\r\n",
        )?;
        assert_eq!(main_class(&good, &c)?, "net.neoforged.LongName");
        let bad = write("bad.jar", "Main-Class: a;rm -rf /\r\n")?;
        assert!(main_class(&bad, &c).is_err());
        let none = write("none.jar", "Manifest-Version: 1.0\r\n")?;
        assert!(main_class(&none, &c).is_err());
        Ok(())
    }
    /// Real bubblewrap confinement checks; skipped where bwrap is absent.
    #[tokio::test]
    async fn sandbox_denies_network_home_and_unlisted_writes()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let Ok(sandbox) = Sandbox::detect() else {
            eprintln!("bubblewrap unavailable; confinement test not run");
            return Ok(());
        };
        let c = Cancellation::default();
        if sandbox.probe(&c).await.is_err() {
            eprintln!("user namespaces unavailable; confinement test not run");
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let work = dir.path().join("work");
        std::fs::create_dir(&work)?;
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside)?;
        let job = |script: &str| Job {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            binds: vec![
                Bind {
                    host: work.clone(),
                    sandbox: "/prism/work".into(),
                    writable: true,
                },
                Bind {
                    host: outside.clone(),
                    sandbox: "/prism/ro".into(),
                    writable: false,
                },
            ],
            workdir: "/prism/work".into(),
            log: dir.path().join("log.txt"),
            limits: Limits {
                timeout: Duration::from_secs(20),
                ..Limits::default()
            },
        };
        sandbox.run(&job("echo ok > /prism/work/out"), &c).await?;
        assert_eq!(std::fs::read_to_string(work.join("out"))?, "ok\n");
        // Read-only bind, home directory and environment secrets are unavailable.
        assert!(sandbox.run(&job("touch /prism/ro/x"), &c).await.is_err());
        assert!(!outside.join("x").exists());
        if let Some(home) = std::env::var_os("HOME") {
            let home = home.to_string_lossy().into_owned();
            assert!(
                sandbox
                    .run(&job(&format!("ls '{home}'")), &c)
                    .await
                    .is_err()
            );
        }
        sandbox
            .run(
                &job("test -z \"$DBUS_SESSION_BUS_ADDRESS$XDG_RUNTIME_DIR\""),
                &c,
            )
            .await?;
        // No network namespace connectivity (only loopback, which is down).
        assert!(
            sandbox
                .run(&job("exec 3<>/dev/tcp/1.1.1.1/443"), &c)
                .await
                .is_err()
        );
        // Timeout kills the sandbox.
        let mut slow = job("sleep 30");
        slow.limits.timeout = Duration::from_millis(300);
        assert!(sandbox.run(&slow, &c).await.is_err());
        // Bounded log.
        let mut noisy = job("yes | head -c 100000");
        noisy.limits.max_log_bytes = 1000;
        sandbox.run(&noisy, &c).await?;
        assert!(std::fs::metadata(dir.path().join("log.txt"))?.len() < 1100);
        Ok(())
    }
}
