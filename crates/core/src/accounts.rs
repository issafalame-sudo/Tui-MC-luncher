//! Metadata is not entitlement. Credentials only cross the OS backend interface.
use crate::{
    Error, Result,
    auth::{Profile, Secret},
    downloads::Cancellation,
    files, storage,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub trait CredentialBackend {
    fn load(
        &self,
        key: &str,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<Option<Secret>>> + Send;
    fn save(
        &self,
        key: &str,
        secret: &Secret,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<()>> + Send;
    fn delete(
        &self,
        key: &str,
        cancel: &Cancellation,
    ) -> impl std::future::Future<Output = Result<()>> + Send;
}
/// Linux Secret Service through libsecret's maintained secret-tool helper.
/// No D-Bus/crypto stack duplication and no persistent helper process.
pub struct SystemCredentials {
    helper: PathBuf,
    namespace: String,
}
impl SystemCredentials {
    pub fn new(namespace: String) -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            // Fixed system locations only: a PATH entry must never be able to
            // substitute the helper that receives credentials on stdin.
            let helper = ["/usr/bin/secret-tool", "/bin/secret-tool"]
                .into_iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
                .ok_or(Error::Unsupported(
                    "Linux Secret Service requires libsecret secret-tool (/usr/bin/secret-tool); no plaintext fallback",
                ))?;
            Ok(Self { helper, namespace })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = namespace;
            Err(Error::Unsupported(
                "native Windows/macOS credential adapter unavailable; no plaintext fallback",
            ))
        }
    }
    async fn invoke(
        &self,
        op: &str,
        key: &str,
        secret: Option<&Secret>,
        cancel: &Cancellation,
    ) -> Result<(Outcome, zeroize::Zeroizing<Vec<u8>>)> {
        valid_key(key)?;
        cancel.check()?;
        let mut cmd = tokio::process::Command::new(&self.helper);
        cmd.arg(op);
        if op == "store" {
            cmd.args(["--label", "TUI MC Launcher account credentials"]);
        }
        cmd.args([
            "application",
            crate::APP_ID,
            "namespace",
            &self.namespace,
            "account",
            key,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|_| Error::Unsupported("secure credential helper unavailable"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or(Error::Unsupported("credential helper stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(Error::Unsupported("credential helper stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or(Error::Unsupported("credential helper stderr unavailable"))?;
        let result = tokio::select! {
            result=tokio::time::timeout(Duration::from_secs(5),async{
                if let Some(secret)=secret{stdin.write_all(secret.expose().as_bytes()).await.map_err(|_|Error::Unsupported("secure credential write failed"))?;}drop(stdin);
                let mut bytes=zeroize::Zeroizing::new(Vec::new());let mut diagnostics=Vec::new();
                let mut stdout=stdout.take(65537);let mut stderr=stderr.take(4096);
                let (out,err)=tokio::join!(stdout.read_to_end(&mut bytes),stderr.read_to_end(&mut diagnostics));
                out.map_err(|_|Error::Unsupported("secure credential read failed"))?;err.map_err(|_|Error::Unsupported("secure credential diagnostics read failed"))?;
                if bytes.len()>65536{return Err(Error::Unsupported("secure credential response exceeds limit"));}
                let status=child.wait().await.map_err(|_|Error::Unsupported("secure credential helper wait failed"))?;
                // secret-tool reports backend failures on stderr; a lookup that
                // finds nothing exits 1 silently. Diagnostics are never logged.
                Ok((if status.success(){Outcome::Ok}else if diagnostics.iter().all(u8::is_ascii_whitespace){Outcome::NotFound}else{Outcome::BackendError},bytes))
            })=>result.map_err(|_|Error::Unsupported("secure credential backend timed out or is locked; no fallback")).and_then(|r|r),
            ()=cancel.cancelled()=>Err(Error::Cancelled),
        };
        if result.is_err() {
            child
                .kill()
                .await
                .map_err(|_| Error::Unsupported("credential helper cleanup failed"))?;
            child
                .wait()
                .await
                .map_err(|_| Error::Unsupported("credential helper reap failed"))?;
        }
        result
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ok,
    NotFound,
    BackendError,
}
impl CredentialBackend for SystemCredentials {
    async fn load(&self, key: &str, cancel: &Cancellation) -> Result<Option<Secret>> {
        match self.invoke("lookup", key, None, cancel).await? {
            (Outcome::NotFound, _) => Ok(None),
            (Outcome::BackendError, _) => Err(Error::Unsupported(
                "Secret Service unavailable or locked; no plaintext fallback",
            )),
            (Outcome::Ok, bytes) => {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| Error::Unsupported("secure credential encoding invalid"))?;
                Ok(Some(Secret::new(text.trim_end_matches('\n').into())?))
            }
        }
    }
    async fn save(&self, key: &str, secret: &Secret, cancel: &Cancellation) -> Result<()> {
        if self.invoke("store", key, Some(secret), cancel).await?.0 != Outcome::Ok {
            return Err(Error::Unsupported(
                "secure credential store failed, unavailable or locked; nothing stored in plaintext",
            ));
        }
        Ok(())
    }
    async fn delete(&self, key: &str, cancel: &Cancellation) -> Result<()> {
        // Clearing an absent item is idempotent success; backend failure is not.
        if self.invoke("clear", key, None, cancel).await?.0 == Outcome::BackendError {
            return Err(Error::Unsupported(
                "secure credential deletion failed or backend unavailable",
            ));
        }
        Ok(())
    }
}
fn valid_key(key: &str) -> Result<()> {
    if key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Invalid(
            "account id must be a 32-character UUID".into(),
        ));
    }
    Ok(())
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub profile: Profile,
    pub added_at_unix_ms: u64,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub schema: u32,
    pub selected: Option<String>,
    pub accounts: Vec<Account>,
}
pub struct AccountStore {
    pub path: PathBuf,
}
impl AccountStore {
    pub fn namespace(&self) -> String {
        crate::downloads::sha1_hex(self.path.to_string_lossy().as_bytes())
    }
    pub fn list(&self) -> Result<Registry> {
        let r: Registry = match crate::minecraft::read_json_file(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| Error::Unsupported("invalid account metadata; contents not logged"))?,
            Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                Registry {
                    schema: 1,
                    ..Registry::default()
                }
            }
            Err(e) => return Err(e),
        };
        if r.schema != 1 || r.accounts.len() > 128 {
            return Err(Error::Unsupported("unsupported/oversized account registry"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for a in &r.accounts {
            valid_key(&a.profile.uuid)?;
            if !seen.insert(&a.profile.uuid)
                || a.profile.name.is_empty()
                || a.profile.name.len() > 16
                || !a
                    .profile
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(Error::Unsupported("invalid account metadata"));
            }
        }
        if r.selected.as_ref().is_some_and(|id| !seen.contains(id)) {
            return Err(Error::Unsupported("selected account missing from registry"));
        }
        Ok(r)
    }
    fn lock(&self) -> Result<storage::FileLock> {
        storage::ensure_directory(
            self.path
                .parent()
                .ok_or(Error::Unsupported("account path needs parent"))?,
        )?;
        storage::FileLock::acquire(&self.path.with_extension("lock"))
    }
    /// Called only by a future verified provider, never exposed as arbitrary CLI grants.
    pub async fn remember(
        &self,
        account: Account,
        credentials: &Secret,
        backend: &impl CredentialBackend,
        cancel: &Cancellation,
    ) -> Result<()> {
        valid_key(&account.profile.uuid)?;
        if account.profile.name.is_empty()
            || account.profile.name.len() > 16
            || !account
                .profile
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Error::Invalid("invalid account profile name".into()));
        }
        let lock = self.lock()?;
        let result = async {
            let mut r = self.list()?;
            if r.accounts
                .iter()
                .any(|a| a.profile.uuid == account.profile.uuid)
            {
                return Err(Error::Invalid("account already registered".into()));
            }
            // Persist credential before metadata; failure cannot advertise login.
            backend
                .save(&account.profile.uuid, credentials, cancel)
                .await?;
            r.accounts.push(account.clone());
            if r.selected.is_none() {
                r.selected = Some(account.profile.uuid.clone());
            }
            match files::json(&self.path, &r) {
                Ok(()) => Ok(()),
                Err(e) => {
                    backend
                        .delete(&account.profile.uuid, cancel)
                        .await
                        .map_err(|cleanup| Error::Cleanup {
                            operation: e.to_string(),
                            cleanup: cleanup.to_string(),
                        })?;
                    Err(e)
                }
            }
        }
        .await;
        lock.finish(result)
    }
    pub fn select(&self, id: &str) -> Result<()> {
        let lock = self.lock()?;
        lock.finish((|| {
            let mut r = self.list()?;
            if !r.accounts.iter().any(|a| a.profile.uuid == id) {
                return Err(Error::Invalid("account is not registered".into()));
            }
            r.selected = Some(id.into());
            files::json(&self.path, &r)
        })())
    }
    pub async fn remove(
        &self,
        id: &str,
        confirmed: bool,
        backend: &impl CredentialBackend,
        cancel: &Cancellation,
    ) -> Result<()> {
        if !confirmed {
            return Err(Error::Invalid("account removal requires --yes".into()));
        }
        valid_key(id)?;
        let lock = self.lock()?;
        let result = async {
            let mut r = self.list()?;
            if !r.accounts.iter().any(|a| a.profile.uuid == id) {
                return Err(Error::Invalid("account is not registered".into()));
            }
            backend.delete(id, cancel).await?;
            r.accounts.retain(|a| a.profile.uuid != id);
            if r.selected.as_deref() == Some(id) {
                r.selected = r.accounts.first().map(|a| a.profile.uuid.clone());
            }
            files::json(&self.path, &r)
        }
        .await;
        lock.finish(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[tokio::test]
    async fn helper_timeout_is_reaped_without_fallback()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir()?;
        let helper = t.path().join("helper");
        let pidfile = t.path().join("pid");
        std::fs::write(
            &helper,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
                pidfile.display()
            ),
        )?;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
        let backend = SystemCredentials {
            helper,
            namespace: "isolated-timeout-test".into(),
        };
        assert!(
            backend
                .load(&"b".repeat(32), &Cancellation::default())
                .await
                .is_err()
        );
        #[cfg(target_os = "linux")]
        {
            // Under heavy load (coverage builds) the timeout can kill the
            // helper before its shell records a pid; then there is nothing
            // left to check (the error above already proved no fallback).
            let Ok(pid) = std::fs::read_to_string(pidfile) else {
                return Ok(());
            };
            assert!(
                !std::path::Path::new("/proc").join(pid.trim()).exists(),
                "credential helper was not reaped"
            );
        }
        Ok(())
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn helper_transports_credentials_on_stdin_not_arguments()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir()?;
        let helper = t.path().join("secret-tool fixture");
        std::fs::write(
            &helper,
            "#!/bin/sh\ncase \"$*\" in *helper-test-secret*) exit 77;; esac\ncase \"$1\" in store) value=$(cat); [ \"$value\" = 'helper-test-secret' ];; lookup) printf 'helper-test-secret\\n';; clear) exit 0;; *) exit 78;; esac\n",
        )?;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
        let backend = SystemCredentials {
            helper,
            namespace: "isolated-unit-test".into(),
        };
        let key = "a".repeat(32);
        let cancel = Cancellation::default();
        backend
            .save(&key, &Secret::new("helper-test-secret".into())?, &cancel)
            .await?;
        assert_eq!(
            backend
                .load(&key, &cancel)
                .await?
                .as_ref()
                .map(Secret::expose),
            Some("helper-test-secret")
        );
        backend.delete(&key, &cancel).await?;
        let c = Cancellation::default();
        c.cancel();
        assert!(matches!(
            backend.load(&key, &c).await,
            Err(Error::Cancelled)
        ));
        Ok(())
    }
    use std::sync::Mutex;
    struct Memory(Mutex<Option<String>>);
    impl CredentialBackend for Memory {
        async fn load(&self, _: &str, _: &Cancellation) -> Result<Option<Secret>> {
            self.0
                .lock()
                .map_err(|_| Error::Unsupported("mock lock"))?
                .clone()
                .map(Secret::new)
                .transpose()
        }
        async fn save(&self, _: &str, s: &Secret, _: &Cancellation) -> Result<()> {
            *self.0.lock().map_err(|_| Error::Unsupported("mock lock"))? = Some(s.expose().into());
            Ok(())
        }
        async fn delete(&self, _: &str, _: &Cancellation) -> Result<()> {
            *self.0.lock().map_err(|_| Error::Unsupported("mock lock"))? = None;
            Ok(())
        }
    }
    #[tokio::test]
    async fn registry_metadata_never_contains_credentials()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t = tempfile::tempdir()?;
        let s = AccountStore {
            path: t.path().join("accounts.json"),
        };
        assert!(s.list()?.accounts.is_empty());
        assert!(!s.path.exists());
        let b = Memory(Mutex::new(None));
        let token = Cancellation::default();
        let id = "1".repeat(32);
        s.remember(
            Account {
                profile: Profile {
                    name: "Fixture".into(),
                    uuid: id.clone(),
                    xuid: "12".into(),
                },
                added_at_unix_ms: 1,
            },
            &Secret::new("mock-credential-never-on-disk".into())?,
            &b,
            &token,
        )
        .await?;
        assert!(!std::fs::read_to_string(&s.path)?.contains("mock-credential"));
        s.select(&id)?;
        assert!(s.remove(&id, false, &b, &token).await.is_err());
        s.remove(&id, true, &b, &token).await?;
        assert!(s.list()?.accounts.is_empty());
        Ok(())
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn missing_item_backend_error_and_idempotent_clear_are_distinguished()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir()?;
        let helper = t.path().join("helper");
        // lookup: absent item exits 1 silently; "store" simulates a locked
        // backend (stderr diagnostic); clear of an absent item exits 1 silently.
        std::fs::write(
            &helper,
            "#!/bin/sh\ncat >/dev/null\ncase \"$1\" in lookup) exit 1;; store) echo 'Cannot create an item in a locked collection' >&2; exit 1;; clear) exit 1;; esac\n",
        )?;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
        let backend = SystemCredentials {
            helper,
            namespace: "test".into(),
        };
        let key_text = "b".repeat(32);
        let key = key_text.as_str();
        let c = Cancellation::default();
        assert!(backend.load(key, &c).await?.is_none());
        assert!(
            backend
                .save(key, &Secret::new("x".into())?, &c)
                .await
                .is_err()
        );
        backend.delete(key, &c).await?;
        Ok(())
    }
    fn token(n: usize) -> std::result::Result<String, Box<dyn std::error::Error>> {
        use ring::rand::SecureRandom;
        let mut bytes = vec![0u8; n];
        ring::rand::SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| "random generation failed")?;
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
    /// Real Secret Service round trip with a synthetic, uniquely namespaced
    /// credential. Opt-in: PRISM_REAL_SECRET_SERVICE=available (unlocked
    /// session keyring) or =unavailable (run with an unreachable D-Bus).
    #[tokio::test]
    async fn real_secret_service_synthetic_roundtrip()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let Ok(mode) = std::env::var("PRISM_REAL_SECRET_SERVICE") else {
            return Ok(());
        };
        let namespace = format!("selftest-{}", token(8)?);
        let backend = SystemCredentials::new(namespace)?;
        // Random synthetic account id (32 hex), never a real account.
        let key_text = token(16)?;
        let key = key_text.as_str();
        let c = Cancellation::default();
        if mode == "unavailable" {
            assert!(backend.load(key, &c).await.is_err());
            assert!(
                backend
                    .save(key, &Secret::new("synthetic".into())?, &c)
                    .await
                    .is_err()
            );
            return Ok(());
        }
        assert!(
            backend.load(key, &c).await?.is_none(),
            "fresh namespace must be empty"
        );
        let first = format!("synthetic-{}", token(16)?);
        backend.save(key, &Secret::new(first.clone())?, &c).await?;
        let result = async {
            let loaded = backend.load(key, &c).await?;
            assert_eq!(loaded.as_ref().map(Secret::expose), Some(first.as_str()));
            let second = format!("synthetic-{}", token(16)?);
            backend.save(key, &Secret::new(second.clone())?, &c).await?;
            let loaded = backend.load(key, &c).await?;
            assert_eq!(loaded.as_ref().map(Secret::expose), Some(second.as_str()));
            let cancelled = Cancellation::default();
            cancelled.cancel();
            assert!(matches!(
                backend.load(key, &cancelled).await,
                Err(Error::Cancelled)
            ));
            Ok::<_, Box<dyn std::error::Error>>(())
        }
        .await;
        // Cleanup always runs, even when an assertion above failed.
        backend.delete(key, &c).await?;
        result?;
        assert!(
            backend.load(key, &c).await?.is_none(),
            "deleted item must be gone"
        );
        backend.delete(key, &c).await?;
        Ok(())
    }
    #[tokio::test]
    async fn unavailable_helper_fails_closed() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        let b = SystemCredentials {
            helper: std::path::Path::new("/nonexistent/prism-secret-helper").into(),
            namespace: "test".into(),
        };
        assert!(
            b.save(
                &"a".repeat(32),
                &Secret::new("synthetic".into())?,
                &Cancellation::default()
            )
            .await
            .is_err()
        );
        Ok(())
    }
}
