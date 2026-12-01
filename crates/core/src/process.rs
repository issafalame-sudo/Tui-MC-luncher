//! Event-driven child supervisor. No PID-only remote killing (PID reuse unsafe).
use crate::{
    Error, Result,
    console::{self, LogEvent, Redactor},
    downloads::Cancellation,
    files,
    launch::LaunchCommand,
    storage,
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchRecord {
    #[serde(default)]
    pub logs_truncated: bool,
    pub launch_id: String,
    pub supervisor_pid: u32,
    pub child_pid: u32,
    pub started_at_unix_ms: u64,
    pub finished_at_unix_ms: Option<u64>,
    pub state: String,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub playtime_ms: u64,
    pub log_path: PathBuf,
    pub crash_reports: Vec<PathBuf>,
}
pub struct RunOptions {
    /// Reverify after taking the operation lock; preparation may have raced with
    /// another preparer before the supervisor acquired it. Refuse stale layouts.
    pub prepared: Option<crate::vanilla::Prepared>,
    pub max_log_bytes: u64,
    pub force_after_grace: bool,
    pub minimum: console::Level,
}
impl Default for RunOptions {
    fn default() -> Self {
        Self {
            prepared: None,
            max_log_bytes: 64 * 1024 * 1024,
            force_after_grace: false,
            minimum: console::Level::Info,
        }
    }
}

pub async fn run(
    command: LaunchCommand,
    instance_root: &Path,
    runtime_root: &Path,
    options: RunOptions,
    cancel: &Cancellation,
    mut emit: impl FnMut(&LogEvent) -> Result<()>,
) -> Result<LaunchRecord> {
    storage::ensure_directory(&instance_root.join(".prism/logs"))?;
    let operation = storage::FileLock::acquire(&instance_root.join(".prism-operation.lock"))?;
    // A game never starts on top of a half-applied content transaction.
    crate::content::recover_instance(instance_root)?;
    let process_lock = storage::FileLock::acquire(&instance_root.join(".prism-process.lock"))?;
    let lease = crate::runtimes::lease(runtime_root, &command.executable)?;
    if let Some(prepared) = &options.prepared {
        prepared.verify(cancel).await?;
    }
    let result = run_locked(command, instance_root, options, cancel, &mut emit).await;
    let result = if let Some(lease) = lease {
        lease.finish(result)
    } else {
        result
    };
    operation.finish(process_lock.finish(result))
}

async fn run_locked(
    command: LaunchCommand,
    root: &Path,
    options: RunOptions,
    cancel: &Cancellation,
    emit: &mut impl FnMut(&LogEvent) -> Result<()>,
) -> Result<LaunchRecord> {
    cancel.check()?;
    let mut child_command = tokio::process::Command::new(&command.executable);
    child_command
        .args(&command.args)
        .envs(&command.environment)
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .current_dir(&command.game_directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let started = console::now_ms()?;
    let launch_id = format!("{started}-{}", std::process::id());
    let log_path = root.join(".prism/logs").join(format!("{launch_id}.jsonl"));
    let log = storage::open_regular(&log_path, true)?;
    if log
        .metadata()
        .map_err(|e| Error::io("inspect new log", &log_path, e))?
        .len()
        != 0
    {
        return Err(Error::Invalid("launch log already exists".into()));
    }
    let mut log = tokio::fs::File::from_std(log);
    #[cfg(unix)]
    let listener = {
        let path = root.join(".prism/control.sock");
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                use std::os::unix::fs::FileTypeExt;
                if !meta.file_type().is_socket() {
                    return Err(Error::Invalid(
                        "control path is not a socket; preserved".into(),
                    ));
                }
                std::fs::remove_file(&path)
                    .map_err(|e| Error::io("remove stale control socket", &path, e))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("inspect control socket", &path, e)),
        }
        tokio::net::UnixListener::bind(&path)
            .map_err(|e| Error::io("bind process control", &path, e))?
    };
    let existing_crashes: std::collections::BTreeSet<_> =
        console::crash_reports(&command.game_directory)?
            .into_iter()
            .collect();
    let redactor = Arc::new(Redactor::new(command.secrets)?);
    let mut child = child_command
        .spawn()
        .map_err(|e| Error::io("start Minecraft process", &command.executable, e))?;
    let pid = child
        .id()
        .ok_or(Error::Unsupported("child PID unavailable"))?;
    let start = Instant::now();
    let mut record = LaunchRecord {
        logs_truncated: false,
        launch_id,
        supervisor_pid: std::process::id(),
        child_pid: pid,
        started_at_unix_ms: started,
        finished_at_unix_ms: None,
        state: "running".into(),
        exit_code: None,
        signal: None,
        playtime_ms: 0,
        log_path: log_path.clone(),
        crash_reports: Vec::new(),
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(128);
    let stdout = child
        .stdout
        .take()
        .ok_or(Error::Unsupported("stdout pipe unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or(Error::Unsupported("stderr pipe unavailable"))?;
    let stream_cancel = Cancellation::default();
    let out_token = stream_cancel.clone();
    let out_redactor = redactor.clone();
    let out_tx = tx.clone();
    let out = tokio::spawn(async move {
        console::read_cancellable(stdout, "stdout", out_redactor, out_tx, &out_token).await
    });
    let err_token = stream_cancel.clone();
    let err = tokio::spawn(async move {
        console::read_cancellable(stderr, "stderr", redactor, tx, &err_token).await
    });
    let (control_sender, mut control_receiver) = tokio::sync::mpsc::channel(4);
    let control_cancel = Cancellation::default();
    let control_token = control_cancel.clone();
    let controls = tokio::spawn(async move {
        loop {
            let request = tokio::select! {r=control_request(#[cfg(unix)] &listener)=>r?,() = control_token.cancelled()=>return Ok::<(),Error>(())};
            if let Some(request) = request {
                tokio::select! {r=control_sender.send(request)=>r.map_err(|_|Error::Unsupported("control consumer closed"))?,() = control_token.cancelled()=>return Ok(())};
            }
        }
    });
    let result=async {
        files::json(&root.join(".prism/process.json"),&record)?;
        let mut stopped=false;let mut deadline:Option<Instant>=None;let mut drain_deadline=None;let mut status=None;let mut log_bytes=0u64;let mut channel_open=true;
        loop {
            tokio::select! {
                exit=child.wait(),if status.is_none()=>{status=Some(exit.map_err(|e|Error::io("wait for game",root,e))?);record.playtime_ms=u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);drain_deadline=Some(Instant::now()+Duration::from_secs(3));},
                event=rx.recv(),if channel_open=>match event {
                    Some(event)=>{
                        let mut bytes=serde_json::to_vec(&event).map_err(|_|Error::Unsupported("cannot serialize console record"))?;bytes.push(b'\n');
                        if log_bytes+bytes.len() as u64<=options.max_log_bytes {log.write_all(&bytes).await.map_err(|e|Error::io("persist game log",&log_path,e))?;log_bytes+=bytes.len() as u64;}else {record.logs_truncated=true;}
                        if event.level>=options.minimum {emit(&event)?;}
                    },None=>channel_open=false,
                },
                ()=cancel.cancelled(),if !stopped&&status.is_none()=>{terminate(&mut child,pid).await?;stopped=true;deadline=Some(Instant::now()+Duration::from_secs(5));record.state="stopping".into();files::json(&root.join(".prism/process.json"),&record)?;},
                request=control_receiver.recv(),if status.is_none()=>{
                    let force=request.ok_or(Error::Unsupported("process control worker stopped"))?;stopped=true;record.state="stopping".into();files::json(&root.join(".prism/process.json"),&record)?;
                    if force {child.kill().await.map_err(|e|Error::io("force-stop game",root,e))?;}
                    else {terminate(&mut child,pid).await?;stopped=true;deadline=Some(Instant::now()+Duration::from_secs(5));}
                },
                ()=grace_deadline(deadline),if deadline.is_some()&&status.is_none()=>{
                    deadline=None;
                    if options.force_after_grace {child.kill().await.map_err(|e|Error::io("confirmed cancellation force-stop",root,e))?;}
                    // Without prior confirmation continue supervising; the control
                    // socket remains responsive to `process stop --force --yes`.
                },
                ()=grace_deadline(drain_deadline),if drain_deadline.is_some()=>{drain_deadline=None;record.logs_truncated=true;stream_cancel.cancel();}
            }
            if status.is_some()&&!channel_open {break;}
        }
        let status=status.ok_or(Error::Unsupported("process status unavailable"))?;
        log.flush().await.map_err(|e|Error::io("flush launch log",&log_path,e))?;log.sync_all().await.map_err(|e|Error::io("sync launch log",&log_path,e))?;
        record.exit_code=status.code();
        #[cfg(unix)] {use std::os::unix::process::ExitStatusExt;record.signal=status.signal();}
        record.state=if stopped {"stopped"}else if status.success(){"exited"}else{"crashed"}.into();
        record.finished_at_unix_ms=Some(console::now_ms()?);
        record.crash_reports=console::crash_reports(&command.game_directory)?.into_iter().filter(|p|!existing_crashes.contains(p)).collect();
        files::json(&root.join(".prism/process.json"),&record)?;files::json(&root.join(".prism/logs").join(format!("{}.json",record.launch_id)),&record)?;
        Ok(record)
    }.await;
    control_cancel.cancel();
    if result.is_err() {
        // I/O/supervisor failure must not silently abandon its directly owned child.
        if child
            .try_wait()
            .map_err(|e| Error::io("inspect failed child", root, e))?
            .is_none()
        {
            child
                .kill()
                .await
                .map_err(|e| Error::io("clean failed child", root, e))?;
        }
        child
            .wait()
            .await
            .map_err(|e| Error::io("reap failed child", root, e))?;
        rx.close();
        stream_cancel.cancel();
    }
    let out_result = out
        .await
        .map_err(|_| Error::Unsupported("stdout reader failed"))?;
    let err_result = err
        .await
        .map_err(|_| Error::Unsupported("stderr reader failed"))?;
    let control_result = controls
        .await
        .map_err(|_| Error::Unsupported("process control worker failed"))?;
    #[cfg(unix)]
    std::fs::remove_file(root.join(".prism/control.sock"))
        .map_err(|e| Error::io("clean control socket", root, e))?;
    if result.is_ok() {
        out_result?;
        err_result?;
        control_result?;
    }
    result
}

async fn grace_deadline(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline.into()).await;
    } else {
        std::future::pending::<()>().await;
    }
}

/// Only an immediately owned supervisor child, never a PID read from a record.
pub fn signal_supervisor(child: &mut std::process::Child) -> Result<()> {
    if child
        .try_wait()
        .map_err(|e| Error::io("inspect supervisor", "owned child", e))?
        .is_some()
    {
        return Ok(());
    }
    #[cfg(unix)]
    {
        let pid = rustix::process::Pid::from_raw(
            i32::try_from(child.id()).map_err(|_| Error::Unsupported("invalid supervisor PID"))?,
        )
        .ok_or(Error::Unsupported("invalid supervisor PID"))?;
        match rustix::process::kill_process(pid, rustix::process::Signal::TERM) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(e) => Err(Error::io("cancel supervisor", "owned child", e.into())),
        }
    }
    #[cfg(not(unix))]
    {
        Err(Error::Unsupported(
            "graceful detached startup cancellation unavailable on this platform; supervisor preserved",
        ))
    }
}
async fn terminate(child: &mut tokio::process::Child, pid: u32) -> Result<()> {
    #[cfg(unix)]
    {
        // A cancel-safe wait may already have cached/reaped the exit while a
        // concurrent control branch won select. Do not signal its former PID.
        if child
            .try_wait()
            .map_err(|e| Error::io("inspect owned child before signal", "owned child", e))?
            .is_some()
        {
            return Ok(());
        }
        let pid = rustix::process::Pid::from_raw(
            i32::try_from(pid).map_err(|_| Error::Unsupported("invalid child PID"))?,
        )
        .ok_or(Error::Unsupported("invalid child PID"))?;
        match rustix::process::kill_process(pid, rustix::process::Signal::TERM) {
            Ok(()) => Ok(()),
            Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(e) => Err(Error::io("send graceful SIGTERM", "owned child", e.into())),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (child, pid);
        Err(Error::Unsupported(
            "graceful child termination is unavailable on this platform; force requires confirmation",
        ))
    }
}
async fn control_request(#[cfg(unix)] listener: &tokio::net::UnixListener) -> Result<Option<bool>> {
    #[cfg(unix)]
    {
        use tokio::io::AsyncReadExt;
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|e| Error::io("accept process control", "socket", e))?;
        let mut command = [0; 1];
        // An incomplete or malformed local request must not enter supervisor
        // failure cleanup and kill the game. Only T/K are stop requests.
        if !matches!(
            tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut command)).await,
            Ok(Ok(_))
        ) {
            return Ok(None);
        }
        match command[0] {
            b'T' => Ok(Some(false)),
            b'K' => Ok(Some(true)),
            _ => Ok(None),
        }
    }
    #[cfg(not(unix))]
    std::future::pending::<Result<Option<bool>>>().await
}

pub async fn stop(root: &Path, force: bool, confirmed: bool) -> Result<()> {
    if force && !confirmed {
        return Err(Error::Invalid("forced termination requires --yes".into()));
    }
    #[cfg(unix)]
    {
        let path = root.join(".prism/control.sock");
        let mut stream = tokio::net::UnixStream::connect(&path)
            .await
            .map_err(|e| Error::io("connect to live supervisor", &path, e))?;
        stream
            .write_all(if force { b"K" } else { b"T" })
            .await
            .map_err(|e| Error::io("request process stop", &path, e))
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        Err(Error::Unsupported(
            "remote process control is not supported on this platform",
        ))
    }
}

pub fn state(root: &Path) -> Result<LaunchRecord> {
    let mut record: LaunchRecord = serde_json::from_slice(&crate::minecraft::read_json_file(
        &root.join(".prism/process.json"),
    )?)
    .map_err(|_| Error::Unsupported("invalid process record"))?;
    if record.finished_at_unix_ms.is_none() {
        match storage::FileLock::acquire(&root.join(".prism-process.lock")) {
            Ok(lock) => {
                record.state = "interrupted-supervisor-state-unknown".into();
                lock.finish(Ok(()))?;
            }
            Err(Error::Busy { .. }) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(record)
}
pub fn history(root: &Path) -> Result<Vec<LaunchRecord>> {
    let path = root.join(".prism/logs");
    let mut result = Vec::new();
    let entries = match std::fs::read_dir(&path) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(Error::io("read launch history", &path, e)),
    };
    for entry in entries.take(10000) {
        let path = entry
            .map_err(|e| Error::io("read history entry", &path, e))?
            .path();
        if path.extension().is_some_and(|e| e == "json") {
            result.push(
                serde_json::from_slice::<LaunchRecord>(&crate::minecraft::read_json_file(&path)?)
                    .map_err(|_| Error::Unsupported("invalid launch history record"))?,
            );
        }
    }
    result.sort_by_key(|a| a.started_at_unix_ms);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    fn shell(root: &Path, script: &str) -> LaunchCommand {
        LaunchCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            environment: Default::default(),
            game_directory: root.into(),
            secrets: vec![],
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_and_malformed_control_preserve_confirmation_boundary()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let token = Cancellation::default();
        let runtimes = root.path().join("runtimes");
        let supervisor = run(
            shell(
                root.path(),
                "trap '' TERM; printf 'INFO ready\\n'; exec /bin/sleep 30",
            ),
            root.path(),
            &runtimes,
            RunOptions::default(),
            &token,
            |e| {
                if e.text.contains("ready") {
                    token.cancel();
                }
                Ok(())
            },
        );
        let controller = async {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if state(root.path()).is_ok_and(|s| s.state == "stopping") {
                    break;
                }
                if Instant::now() > deadline {
                    return Err(Error::Unsupported("test cancellation timed out"));
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let mut connection =
                tokio::net::UnixStream::connect(root.path().join(".prism/control.sock"))
                    .await
                    .map_err(|e| Error::io("test control", root.path(), e))?;
            connection
                .write_all(b"?")
                .await
                .map_err(|e| Error::io("test invalid request", root.path(), e))?;
            drop(connection);
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(state(root.path())?.state, "stopping");
            assert!(stop(root.path(), true, false).await.is_err());
            stop(root.path(), true, true).await
        };
        let (record, controlled) = tokio::join!(supervisor, controller);
        controlled?;
        let record = record?;
        assert_eq!(record.signal, Some(9));
        assert_eq!(record.state, "stopped");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn confirmed_cancellation_escalates_after_grace()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let token = Cancellation::default();
        let start = Instant::now();
        let record = run(
            shell(
                root.path(),
                "trap '' TERM; printf 'INFO ready\\n'; exec /bin/sleep 30",
            ),
            root.path(),
            &root.path().join("runtimes"),
            RunOptions {
                force_after_grace: true,
                ..RunOptions::default()
            },
            &token,
            |_| {
                token.cancel();
                Ok(())
            },
        )
        .await?;
        assert!(start.elapsed() >= Duration::from_secs(5));
        assert_eq!(record.signal, Some(9));
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inherited_pipe_handles_have_bounded_drain()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let start = Instant::now();
        let record = run(
            shell(
                root.path(),
                "/bin/sleep 6 & printf '%s' $! > descendant.pid; exit 0",
            ),
            root.path(),
            &root.path().join("runtimes"),
            RunOptions::default(),
            &Cancellation::default(),
            |_| Ok(()),
        )
        .await?;
        let pid: i32 = std::fs::read_to_string(root.path().join("descendant.pid"))?.parse()?;
        if let Some(pid) = rustix::process::Pid::from_raw(pid) {
            match rustix::process::kill_process(pid, rustix::process::Signal::TERM) {
                Ok(()) | Err(rustix::io::Errno::SRCH) => {}
                Err(e) => return Err(e.into()),
            }
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(record.logs_truncated);
        assert_eq!(record.exit_code, Some(0));
        assert!(
            record.playtime_ms < 2000,
            "pipe drain must not count as playtime"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn detached_supervisor_worker() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let Some(root) = std::env::var_os("PRISM_PROCESS_TEST_ROOT") else {
            return Ok(());
        };
        let root = PathBuf::from(root);
        run(
            shell(&root, "exec /bin/sleep 30"),
            &root,
            &root.join("runtimes"),
            RunOptions::default(),
            &Cancellation::default(),
            |_| Ok(()),
        )
        .await?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn separate_supervisor_retains_state_logs_and_stop_control()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let mut worker = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "process::tests::detached_supervisor_worker"])
            .env("PRISM_PROCESS_TEST_ROOT", root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !state(root.path()).is_ok_and(|s| s.state == "running") {
            if worker.try_wait()?.is_some() {
                return Err("supervisor exited before readiness".into());
            }
            if Instant::now() > deadline {
                worker.kill()?;
                worker.wait()?;
                return Err("supervisor startup timed out".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(stop(root.path(), false, false))?;
        while worker.try_wait()?.is_none() {
            if Instant::now() > deadline {
                worker.kill()?;
                worker.wait()?;
                return Err("supervisor stop timed out".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(state(root.path())?.state, "stopped");
        assert_eq!(history(root.path())?.len(), 1);
        Ok(())
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn controlled_child_logs_exit_crash_playtime_and_redaction()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let command = LaunchCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                "printf 'INFO synthetic-secret\\n'; printf 'ERROR failure\\n' >&2; exit 7".into(),
            ],
            environment: Default::default(),
            game_directory: root.path().into(),
            secrets: vec!["synthetic-secret".into()],
        };
        let mut seen = Vec::new();
        let record = run(
            command,
            root.path(),
            &root.path().join("runtimes"),
            RunOptions::default(),
            &Cancellation::default(),
            |e| {
                seen.push(e.clone());
                Ok(())
            },
        )
        .await?;
        assert_eq!(record.exit_code, Some(7));
        assert_eq!(record.state, "crashed");
        assert_eq!(seen.len(), 2);
        let text = std::fs::read_to_string(&record.log_path)?;
        assert!(!text.contains("synthetic-secret"));
        assert!(text.contains("[REDACTED]"));
        assert_eq!(history(root.path())?.len(), 1);
        assert_eq!(state(root.path())?.state, "crashed");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn concurrent_instance_exclusion_graceful_stop_and_force_confirmation()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let instance = root.path().to_owned();
        let runtimes = root.path().join("runtimes");
        let command = LaunchCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                "printf 'INFO ready\\n'; exec /bin/sleep 30".into(),
            ],
            environment: Default::default(),
            game_directory: instance.clone(),
            secrets: vec![],
        };
        let token = Cancellation::default();
        let supervisor = run(
            command,
            &instance,
            &runtimes,
            RunOptions::default(),
            &token,
            |_| Ok(()),
        );
        let controller = async {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if state(&instance).is_ok() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(Error::Unsupported("test supervisor startup timed out"));
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let second = LaunchCommand {
                executable: PathBuf::from("/bin/true"),
                args: vec![],
                environment: Default::default(),
                game_directory: instance.clone(),
                secrets: vec![],
            };
            assert!(matches!(
                run(
                    second,
                    &instance,
                    &runtimes,
                    RunOptions::default(),
                    &token,
                    |_| Ok(())
                )
                .await,
                Err(Error::Busy { .. })
            ));
            assert!(stop(&instance, true, false).await.is_err());
            stop(&instance, false, false).await?;
            Ok(())
        };
        let (result, controlled) = tokio::join!(supervisor, controller);
        controlled?;
        let record = result?;
        assert_eq!(record.state, "stopped");
        assert!(record.finished_at_unix_ms.is_some());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bounded_log_limit_reports_truncation_without_deadlocking()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let command=LaunchCommand{executable:PathBuf::from("/bin/sh"),args:vec!["-c".into(),"i=0; while [ $i -lt 100 ]; do printf 'INFO this is a log record that fills the test limit\\n'; i=$((i+1)); done".into()],environment:Default::default(),game_directory:root.path().into(),secrets:vec![]};
        let result = run(
            command,
            root.path(),
            &root.path().join("runtimes"),
            RunOptions {
                max_log_bytes: 1024,
                ..RunOptions::default()
            },
            &Cancellation::default(),
            |_| Ok(()),
        )
        .await?;
        assert!(result.logs_truncated);
        assert!(std::fs::metadata(&result.log_path)?.len() <= 1024);
        assert_eq!(result.exit_code, Some(0));
        Ok(())
    }
}
