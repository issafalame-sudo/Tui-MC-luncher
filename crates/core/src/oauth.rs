//! Resource-independent OAuth plumbing. Not connected to real Minecraft login.
//! Contracts: RFC 7636, RFC 8252, RFC 8628; Microsoft v2 token grant documentation.
use crate::{
    Error, Result,
    auth::{DevicePolling, PollAction, Secret},
    downloads::Cancellation,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

pub struct Pkce {
    verifier: Secret,
    state_key: hmac::Key,
}
impl Pkce {
    pub fn new() -> Result<Self> {
        let mut a = [0; 32];
        let mut b = [0; 32];
        let rng = SystemRandom::new();
        rng.fill(&mut a)
            .map_err(|_| Error::Unsupported("secure randomness unavailable"))?;
        rng.fill(&mut b)
            .map_err(|_| Error::Unsupported("secure randomness unavailable"))?;
        Ok(Self {
            verifier: Secret::new(URL_SAFE_NO_PAD.encode(a))?,
            state_key: hmac::Key::new(hmac::HMAC_SHA256, &b),
        })
    }
    pub fn challenge(&self) -> String {
        challenge(self.verifier.expose())
    }
    pub fn state(&self) -> String {
        URL_SAFE_NO_PAD.encode(hmac::sign(&self.state_key, b"prism-oauth-state").as_ref())
    }
    pub fn validate_state(&self, state: &str) -> Result<()> {
        let bytes = URL_SAFE_NO_PAD
            .decode(state)
            .map_err(|_| Error::Unsupported("OAuth state mismatch"))?;
        hmac::verify(&self.state_key, b"prism-oauth-state", &bytes)
            .map_err(|_| Error::Unsupported("OAuth state mismatch"))
    }
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()).as_ref())
}
pub struct PendingCode {
    listener: TcpListener,
    pub redirect_uri: String,
    pkce: Pkce,
    deadline: Instant,
}
impl PendingCode {
    pub async fn bind(lifetime: Duration) -> Result<Self> {
        if lifetime.is_zero() || lifetime > Duration::from_secs(600) {
            return Err(Error::Invalid(
                "OAuth callback lifetime must be 1..600 seconds".into(),
            ));
        }
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| Error::io("bind OAuth loopback", "loopback", e))?;
        let port = listener
            .local_addr()
            .map_err(|e| Error::io("inspect OAuth loopback", "loopback", e))?
            .port();
        Ok(Self {
            listener,
            redirect_uri: format!("http://localhost:{port}/callback"),
            pkce: Pkce::new()?,
            deadline: Instant::now() + lifetime,
        })
    }
    pub fn authorization_url(&self, endpoint: &str, client_id: &str, scopes: &str) -> Result<Url> {
        let mut url = approved_url(endpoint, false)?;
        validate_client(client_id)?;
        if scopes.len() > 2048 || scopes.chars().any(char::is_control) {
            return Err(Error::Invalid("invalid OAuth scopes".into()));
        }
        url.query_pairs_mut().extend_pairs([
            ("client_id", client_id),
            ("response_type", "code"),
            ("redirect_uri", &self.redirect_uri),
            ("scope", scopes),
            ("state", &self.pkce.state()),
            ("code_challenge", &self.pkce.challenge()),
            ("code_challenge_method", "S256"),
        ]);
        Ok(url)
    }
    pub async fn receive(self, cancel: &Cancellation) -> Result<AuthorizationCode> {
        loop {
            let (mut stream, peer) = tokio::select! {r=self.listener.accept()=>r.map_err(|e|Error::io("accept OAuth callback","loopback",e))?,() = cancel.cancelled()=>return Err(Error::Cancelled),() = tokio::time::sleep_until(self.deadline.into())=>return Err(Error::Unsupported("OAuth callback expired"))};
            if !peer.ip().is_loopback() {
                continue;
            }
            let read = async {
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    let b = stream
                        .read_u8()
                        .await
                        .map_err(|_| Error::Unsupported("invalid callback HTTP request"))?;
                    bytes.push(b);
                    if bytes.len() > 8192 {
                        return Err(Error::Unsupported("callback request too large"));
                    }
                }
                Ok(bytes)
            };
            let request = tokio::select! {r=tokio::time::timeout_at((Instant::now()+Duration::from_secs(2)).min(self.deadline).into(),read)=>r.map_err(|_|Error::Unsupported("callback read timed out")).and_then(|r|r),() = cancel.cancelled()=>return Err(Error::Cancelled)};
            let parsed = request.and_then(|r| self.parse_request(&r));
            let response = if parsed.is_ok() {
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK".as_slice()
            } else {
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .as_slice()
            };
            // Browser disconnects do not expose codes or invalidate a valid grant.
            let _delivery =
                tokio::time::timeout(Duration::from_secs(1), stream.write_all(response)).await;
            match parsed {
                Ok(code) => {
                    return Ok(AuthorizationCode {
                        code,
                        verifier: self.pkce.verifier,
                        redirect_uri: self.redirect_uri,
                    });
                }
                Err(Error::Unsupported("OAuth authorization denied")) => {
                    return Err(Error::Unsupported("OAuth authorization denied"));
                }
                Err(_) => {
                    if Instant::now() >= self.deadline {
                        return Err(Error::Unsupported("OAuth callback expired"));
                    }
                }
            }
        }
    }
    fn parse_request(&self, bytes: &[u8]) -> Result<Secret> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| Error::Unsupported("invalid callback encoding"))?;
        let mut lines = text.split("\r\n");
        let line = lines
            .next()
            .ok_or(Error::Unsupported("callback request missing"))?;
        let parts: Vec<_> = line.split(' ').collect();
        if parts.len() != 3
            || parts[0] != "GET"
            || parts[2] != "HTTP/1.1"
            || !parts[1].starts_with("/callback?")
        {
            return Err(Error::Unsupported("callback path/method invalid"));
        }
        let redirect = Url::parse(&self.redirect_uri)
            .map_err(|_| Error::Unsupported("invalid callback redirect"))?;
        let host = format!(
            "localhost:{}",
            redirect
                .port()
                .ok_or(Error::Unsupported("callback port missing"))?
        );
        let hosts: Vec<_> = lines
            .filter_map(|l| l.split_once(':'))
            .filter(|(n, _)| n.eq_ignore_ascii_case("host"))
            .collect();
        if hosts.len() != 1 || hosts[0].1.trim() != host {
            return Err(Error::Unsupported("callback Host mismatch"));
        }
        let url = Url::parse(&format!("http://localhost{}", parts[1]))
            .map_err(|_| Error::Unsupported("invalid callback URL"))?;
        if url.path() != "/callback" || url.fragment().is_some() {
            return Err(Error::Unsupported("invalid callback path"));
        }
        let mut params = std::collections::BTreeMap::new();
        for (k, v) in url.query_pairs() {
            if params.insert(k.into_owned(), v.into_owned()).is_some() {
                return Err(Error::Unsupported("duplicate OAuth callback parameter"));
            }
        }
        self.pkce.validate_state(
            params
                .get("state")
                .ok_or(Error::Unsupported("callback state absent"))?,
        )?;
        if params.contains_key("error") {
            return Err(Error::Unsupported("OAuth authorization denied"));
        }
        Secret::new(
            params
                .remove("code")
                .ok_or(Error::Unsupported("authorization code missing"))?,
        )
    }
}
pub struct AuthorizationCode {
    code: Secret,
    verifier: Secret,
    redirect_uri: String,
}
pub struct Tokens {
    pub access: Secret,
    pub refresh: Option<Secret>,
    pub expires_at: Instant,
}
pub struct DeviceCode {
    pub device: Secret,
    pub user_code: Secret,
    pub verification_uri: Url,
    poll: DevicePolling,
}
pub struct OAuthClient {
    client: reqwest::Client,
    token: Url,
    device: Option<Url>,
    client_id: String,
    scopes: String,
}
fn validate_client(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
        return Err(Error::Invalid("invalid OAuth client identifier".into()));
    }
    Ok(())
}
fn approved_url(text: &str, test: bool) -> Result<Url> {
    let u = Url::parse(text).map_err(|_| Error::Unsupported("invalid OAuth endpoint"))?;
    if !(u.scheme() == "https"
        || (test && u.scheme() == "http" && u.host_str() == Some("127.0.0.1")))
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(Error::Unsupported(
            "OAuth endpoint must be credential-free HTTPS",
        ));
    }
    Ok(u)
}
impl OAuthClient {
    pub fn new(token: &str, device: Option<&str>, client_id: &str, scopes: &str) -> Result<Self> {
        Self::build(token, device, client_id, scopes, false)
    }
    fn build(
        token: &str,
        device: Option<&str>,
        client_id: &str,
        scopes: &str,
        test: bool,
    ) -> Result<Self> {
        validate_client(client_id)?;
        if scopes.is_empty() || scopes.len() > 2048 || scopes.chars().any(char::is_control) {
            return Err(Error::Invalid("invalid OAuth scopes".into()));
        }
        // Reuse the already initialized TLS provider, including standalone callers.
        let _tls = crate::downloads::DownloadManager::new(std::path::PathBuf::new(), 1)?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .no_proxy()
            .build()
            .map_err(|_| Error::Unsupported("OAuth HTTP client unavailable"))?;
        Ok(Self {
            client,
            token: approved_url(token, test)?,
            device: device.map(|u| approved_url(u, test)).transpose()?,
            client_id: client_id.into(),
            scopes: scopes.into(),
        })
    }
    async fn post(
        &self,
        url: &Url,
        fields: &[(&str, &str)],
        cancel: &Cancellation,
    ) -> Result<(u16, serde_json::Value)> {
        cancel.check()?;
        let mut form = Url::parse("https://localhost/")
            .map_err(|_| Error::Unsupported("form encoder failed"))?;
        form.query_pairs_mut().extend_pairs(fields.iter().copied());
        let body = zeroize::Zeroizing::new(form.query().unwrap_or("").to_owned());
        let mut response = tokio::select! {r=self.client.post(url.clone()).header(reqwest::header::CONTENT_TYPE,"application/x-www-form-urlencoded").body(body.to_string()).send()=>r.map_err(|_|Error::Unsupported("OAuth transport failed; credentials/body omitted"))?,() = cancel.cancelled()=>return Err(Error::Cancelled)};
        let status = response.status().as_u16();
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        loop {
            let chunk = tokio::select! {r=response.chunk()=>r.map_err(|_|Error::Unsupported("OAuth response read failed"))?,() = cancel.cancelled()=>return Err(Error::Cancelled)};
            let Some(chunk) = chunk else {
                break;
            };
            if bytes.len() + chunk.len() > 65536 {
                return Err(Error::Unsupported("OAuth response exceeds limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::Unsupported("invalid OAuth response; contents omitted"))?;
        Ok((status, value))
    }
    pub async fn exchange(&self, code: AuthorizationCode, cancel: &Cancellation) -> Result<Tokens> {
        let (status, value) = self
            .post(
                &self.token,
                &[
                    ("client_id", &self.client_id),
                    ("grant_type", "authorization_code"),
                    ("code", code.code.expose()),
                    ("code_verifier", code.verifier.expose()),
                    ("redirect_uri", &code.redirect_uri),
                    ("scope", &self.scopes),
                ],
                cancel,
            )
            .await?;
        tokens(status, value, None)
    }
    pub async fn refresh(&self, previous: &Tokens, cancel: &Cancellation) -> Result<Tokens> {
        let refresh = previous.refresh.as_ref().ok_or(Error::Unsupported(
            "no refresh token; interactive consent required",
        ))?;
        let (status, value) = self
            .post(
                &self.token,
                &[
                    ("client_id", &self.client_id),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh.expose()),
                    ("scope", &self.scopes),
                ],
                cancel,
            )
            .await?;
        tokens(status, value, Some(Secret::new(refresh.expose().into())?))
    }
    pub async fn device(&self, cancel: &Cancellation) -> Result<DeviceCode> {
        let url = self
            .device
            .as_ref()
            .ok_or(Error::Unsupported("device authorization not configured"))?;
        let (status, mut v) = self
            .post(
                url,
                &[("client_id", &self.client_id), ("scope", &self.scopes)],
                cancel,
            )
            .await?;
        if status != 200 {
            return Err(Error::Unsupported(
                "device authorization rejected; contents omitted",
            ));
        }
        let expires = v["expires_in"]
            .as_u64()
            .ok_or(Error::Unsupported("device expiry missing"))?;
        let interval = v["interval"].as_u64().unwrap_or(5);
        let verification_uri = approved_url(
            v["verification_uri"]
                .as_str()
                .ok_or(Error::Unsupported("verification URI missing"))?,
            false,
        )?;
        Ok(DeviceCode {
            device: take_secret(&mut v, "device_code")?,
            user_code: take_secret(&mut v, "user_code")?,
            verification_uri,
            poll: DevicePolling::new(
                Duration::from_secs(expires),
                Duration::from_secs(interval),
                Instant::now(),
            )?,
        })
    }
    pub async fn poll(&self, mut device: DeviceCode, cancel: &Cancellation) -> Result<Tokens> {
        loop {
            match device.poll.action(Instant::now()) {
                PollAction::Wait(wait) => {
                    tokio::select! {() = tokio::time::sleep(wait)=>{},() = cancel.cancelled()=>return Err(Error::Cancelled)}
                }
                PollAction::Poll => {
                    let (status, value) = self
                        .post(
                            &self.token,
                            &[
                                ("client_id", &self.client_id),
                                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                                ("device_code", device.device.expose()),
                            ],
                            cancel,
                        )
                        .await?;
                    if status == 200 {
                        if device.poll.action(Instant::now()) == PollAction::Expired {
                            return Err(Error::Unsupported(
                                "device authorization expired during request",
                            ));
                        }
                        return tokens(status, value, None);
                    }
                    let action = device
                        .poll
                        .response(value["error"].as_str().unwrap_or("unknown"), Instant::now())?;
                    if !matches!(action, PollAction::Wait(_) | PollAction::Poll) {
                        return Err(Error::Unsupported(
                            "device authorization declined/expired/invalid",
                        ));
                    }
                }
                _ => return Err(Error::Unsupported("device authorization expired")),
            }
        }
    }
}
fn take_secret(value: &mut serde_json::Value, key: &str) -> Result<Secret> {
    match value.get_mut(key).map(serde_json::Value::take) {
        Some(serde_json::Value::String(s)) => Secret::new(s),
        _ => Err(Error::Unsupported("required OAuth credential missing")),
    }
}
fn tokens(status: u16, mut value: serde_json::Value, previous: Option<Secret>) -> Result<Tokens> {
    if status != 200 {
        return Err(Error::Unsupported(
            "OAuth grant rejected; reauthentication may be required; response redacted",
        ));
    }
    if !value["token_type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("Bearer"))
    {
        return Err(Error::Unsupported("unsupported OAuth token type"));
    }
    let expires = value["expires_in"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= 86400)
        .ok_or(Error::Unsupported("invalid OAuth token expiry"))?;
    let refresh = if value.get("refresh_token").is_some() {
        Some(take_secret(&mut value, "refresh_token")?)
    } else {
        previous
    };
    Ok(Tokens {
        access: take_secret(&mut value, "access_token")?,
        refresh,
        expires_at: Instant::now() + Duration::from_secs(expires),
    })
}
#[cfg(test)]
mod tests;
