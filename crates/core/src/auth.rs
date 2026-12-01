//! Authentication-provider boundary. No unverified service endpoints or borrowed IDs.
use crate::{Error, Result, downloads::Cancellation};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    future::Future,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct Secret(zeroize::Zeroizing<String>);
impl Secret {
    pub fn new(value: String) -> Result<Self> {
        if value.is_empty() || value.len() > 16384 || value.chars().any(char::is_control) {
            return Err(Error::Invalid("invalid credential value".into()));
        }
        Ok(Self(zeroize::Zeroizing::new(value)))
    }
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub uuid: String,
    pub xuid: String,
}

/// Only a trusted provider may assert ownership. This is an internal integration
/// contract, not a public CLI accepting arbitrary tokens or boolean claims.
pub struct SessionGrant {
    pub profile: Profile,
    pub access_token: Secret,
    pub expires_at_unix: u64,
    pub client_id: String,
    pub owns_java: bool,
}
pub trait AuthProvider {
    fn authenticate(
        &self,
        cancel: &Cancellation,
    ) -> impl Future<Output = Result<SessionGrant>> + Send;
}

pub struct VerifiedSession {
    grant: SessionGrant,
    valid_until: Instant,
}
impl VerifiedSession {
    pub async fn acquire(provider: &impl AuthProvider, cancel: &Cancellation) -> Result<Self> {
        cancel.check()?;
        let grant = provider.authenticate(cancel).await?;
        cancel.check()?;
        if !grant.owns_java {
            return Err(Error::Invalid(
                "provider did not confirm Minecraft Java ownership; launch refused".into(),
            ));
        }
        if grant.profile.uuid.len() != 32
            || !grant.profile.uuid.bytes().all(|b| b.is_ascii_hexdigit())
            || grant.profile.name.is_empty()
            || grant.profile.name.len() > 16
            || !grant
                .profile
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !grant.profile.xuid.bytes().all(|b| b.is_ascii_digit())
            || grant.client_id.len() > 128
            || grant.client_id.is_empty()
            || grant.profile.xuid.is_empty()
            || grant.client_id.chars().any(char::is_control)
        {
            return Err(Error::Invalid(
                "invalid authenticated Minecraft profile".into(),
            ));
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Invalid("system clock before Unix epoch".into()))?
            .as_secs();
        let seconds = grant
            .expires_at_unix
            .checked_sub(now)
            .filter(|s| *s > 30 && *s <= 86400)
            .ok_or_else(|| {
                Error::Invalid("session expired or has invalid lifetime; refresh required".into())
            })?;
        Ok(Self {
            grant,
            valid_until: Instant::now() + Duration::from_secs(seconds - 30),
        })
    }
    pub fn check(&self) -> Result<()> {
        if Instant::now() >= self.valid_until {
            Err(Error::Invalid("session expired; refresh required".into()))
        } else {
            Ok(())
        }
    }
    pub fn profile(&self) -> &Profile {
        &self.grant.profile
    }
    pub(crate) fn token(&self) -> &str {
        self.grant.access_token.expose()
    }
    pub(crate) fn client_id(&self) -> &str {
        &self.grant.client_id
    }
}

pub struct MicrosoftProvider;
impl AuthProvider for MicrosoftProvider {
    async fn authenticate(&self, _: &Cancellation) -> Result<SessionGrant> {
        Err(Error::Invalid("Microsoft/Minecraft authorization is not configured; see docs/AUTH_SETUP.md. No guest/token bypass is available".into()))
    }
}

/// No silent plaintext fallback when an OS credential backend is unavailable.
pub trait TokenStore {
    fn load(&self, key: &str) -> Result<Option<Secret>>;
    fn save(&self, key: &str, secret: &Secret) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}
pub struct UnavailableTokenStore;
impl TokenStore for UnavailableTokenStore {
    fn load(&self, _: &str) -> Result<Option<Secret>> {
        Err(Error::Unsupported(
            "secure credential store unavailable; login disabled",
        ))
    }
    fn save(&self, _: &str, _: &Secret) -> Result<()> {
        Err(Error::Unsupported(
            "secure credential store unavailable; no plaintext fallback",
        ))
    }
    fn delete(&self, _: &str) -> Result<()> {
        Err(Error::Unsupported("secure credential store unavailable"))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PollAction {
    Wait(Duration),
    Poll,
    Declined,
    Expired,
    InvalidCode,
}
pub struct DevicePolling {
    interval: Duration,
    deadline: Instant,
    next: Instant,
}
impl DevicePolling {
    pub fn new(expires: Duration, interval: Duration, now: Instant) -> Result<Self> {
        if expires.is_zero()
            || expires > Duration::from_secs(3600)
            || interval.is_zero()
            || interval > Duration::from_secs(300)
        {
            return Err(Error::Unsupported("invalid device-flow timing"));
        }
        Ok(Self {
            interval,
            deadline: now + expires,
            next: now + interval,
        })
    }
    pub fn action(&self, now: Instant) -> PollAction {
        if now >= self.deadline {
            PollAction::Expired
        } else if now < self.next {
            PollAction::Wait(self.next - now)
        } else {
            PollAction::Poll
        }
    }
    pub fn response(&mut self, error: &str, now: Instant) -> Result<PollAction> {
        if now >= self.deadline {
            return Ok(PollAction::Expired);
        }
        match error {
            "authorization_pending" => {}
            "slow_down" => self.interval += Duration::from_secs(5),
            "authorization_declined" | "access_denied" => return Ok(PollAction::Declined),
            "expired_token" => return Ok(PollAction::Expired),
            "bad_verification_code" => return Ok(PollAction::InvalidCode),
            _ => {
                return Err(Error::Unsupported(
                    "unrecognized device authorization error; polling stopped",
                ));
            }
        }
        self.next = now + self.interval;
        Ok(self.action(now))
    }
}
#[cfg(test)]
pub(crate) struct SyntheticProvider {
    pub owns: bool,
}
#[cfg(test)]
impl AuthProvider for SyntheticProvider {
    async fn authenticate(&self, _: &Cancellation) -> Result<SessionGrant> {
        Ok(SessionGrant {
            profile: Profile {
                name: "TestFixture".into(),
                uuid: "1".repeat(32),
                xuid: "123".into(),
            },
            access_token: Secret::new("synthetic-test-only-credential".into())?,
            expires_at_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Unsupported("test clock"))?
                .as_secs()
                + 3600,
            client_id: "test-only-provider".into(),
            owns_java: self.owns,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn ownership_gate_and_blocked_provider() -> Result<()> {
        assert!(
            VerifiedSession::acquire(&SyntheticProvider { owns: false }, &Cancellation::default())
                .await
                .is_err()
        );
        assert!(
            VerifiedSession::acquire(&MicrosoftProvider, &Cancellation::default())
                .await
                .is_err()
        );
        let s = Secret::new("synthetic-secret".into())?;
        assert_eq!(format!("{s:?}"), "[REDACTED]");
        assert!(UnavailableTokenStore.save("key", &s).is_err());
        Ok(())
    }
    #[test]
    fn polling_is_bounded_and_respects_slow_down() -> Result<()> {
        let now = Instant::now();
        let mut p = DevicePolling::new(Duration::from_secs(60), Duration::from_secs(5), now)?;
        assert_eq!(p.action(now), PollAction::Wait(Duration::from_secs(5)));
        assert_eq!(
            p.response("slow_down", now + Duration::from_secs(5))?,
            PollAction::Wait(Duration::from_secs(10))
        );
        assert_eq!(p.action(now + Duration::from_secs(60)), PollAction::Expired);
        Ok(())
    }
}
