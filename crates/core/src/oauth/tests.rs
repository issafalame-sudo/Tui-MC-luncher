use super::*;
#[tokio::test]
async fn device_initiation_refresh_retention_and_callback_denial()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let(endpoint,server)=mock(vec![(200,r#"{"device_code":"mock-device","user_code":"MOCK-CODE","verification_uri":"https://example.com/verify","expires_in":600,"interval":5}"#),(200,r#"{"token_type":"Bearer","access_token":"mock-access","expires_in":3600}"#)]).await?;
    let client = OAuthClient::build(&endpoint, Some(&endpoint), "local-client", "scope", true)?;
    let c = Cancellation::default();
    let device = client.device(&c).await?;
    assert_eq!(device.user_code.expose(), "MOCK-CODE");
    let previous = Tokens {
        access: Secret::new("old-access".into())?,
        refresh: Some(Secret::new("old-refresh".into())?),
        expires_at: Instant::now() + Duration::from_secs(60),
    };
    let next = client.refresh(&previous, &c).await?;
    assert_eq!(
        next.refresh.as_ref().map(Secret::expose),
        Some("old-refresh")
    );
    assert_eq!(
        previous.refresh.as_ref().map(Secret::expose),
        Some("old-refresh")
    );
    assert_eq!(server.await??.len(), 2);
    let pending = PendingCode::bind(Duration::from_secs(2)).await?;
    let port = Url::parse(&pending.redirect_uri)?.port().ok_or("port")?;
    let state = pending.pkce.state();
    let callback = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        stream.write_all(format!("GET /callback?state={state}&error=access_denied HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes()).await?;
        Ok::<_, std::io::Error>(())
    };
    let (result, sent) = tokio::join!(pending.receive(&c), callback);
    sent?;
    assert!(matches!(
        result,
        Err(Error::Unsupported("OAuth authorization denied"))
    ));
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(matches!(
        client.poll(device, &cancelled).await,
        Err(Error::Cancelled)
    ));
    Ok(())
}
#[test]
fn pkce_rfc_vector_state_and_redaction() -> Result<()> {
    assert_eq!(
        challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    let a = Pkce::new()?;
    let b = Pkce::new()?;
    assert_ne!(a.state(), b.state());
    a.validate_state(&a.state())?;
    assert!(a.validate_state(&b.state()).is_err());
    assert!(approved_url("http://example.com/token", false).is_err());
    Ok(())
}

async fn mock(
    replies: Vec<(u16, &'static str)>,
) -> std::result::Result<
    (
        String,
        tokio::task::JoinHandle<std::io::Result<Vec<String>>>,
    ),
    Box<dyn std::error::Error>,
> {
    let server = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}/token", server.local_addr()?);
    let job = tokio::spawn(async move {
        let mut requests = Vec::new();
        for (status, body) in replies {
            let (mut stream, _) = server.accept().await?;
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await?);
                if request.len() > 8192 {
                    return Err(std::io::Error::other("oversized mock request"));
                }
            }
            let header = String::from_utf8_lossy(&request).to_string();
            let len = header
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|n| n.parse::<usize>().ok())
                })
                .unwrap_or(0);
            let mut bytes = vec![0; len];
            stream.read_exact(&mut bytes).await?;
            requests.push(String::from_utf8_lossy(&bytes).into_owned());
            let response = format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await?;
        }
        Ok(requests)
    });
    Ok((endpoint, job))
}
#[tokio::test]
async fn loopback_code_exchange_refresh_rotation_and_errors()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let pending = PendingCode::bind(Duration::from_secs(5)).await?;
    let state = pending.pkce.state();
    let redirect = pending.redirect_uri.clone();
    let url = Url::parse(&redirect)?;
    let port = url.port().ok_or("port absent")?;
    let callback = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        stream.write_all(format!("GET /callback?state={state}&code=local-fixture-code HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes()).await?;
        Ok::<_, std::io::Error>(())
    };
    let cancel = Cancellation::default();
    let (code, sent) = tokio::join!(pending.receive(&cancel), callback);
    sent?;
    let code = code?;
    let(endpoint,server)=mock(vec![(200,r#"{"token_type":"Bearer","access_token":"local-access-one","refresh_token":"local-refresh-one","expires_in":3600}"#),(200,r#"{"token_type":"Bearer","access_token":"local-access-two","refresh_token":"local-refresh-two","expires_in":3600}"#),(400,r#"{"error":"invalid_grant","error_description":"never-log-this-credential"}"#)]).await?;
    let client = OAuthClient::build(&endpoint, None, "local-test-client", "fixture-scope", true)?;
    let first = client.exchange(code, &cancel).await?;
    let second = client.refresh(&first, &cancel).await?;
    assert_eq!(
        second.refresh.as_ref().map(Secret::expose),
        Some("local-refresh-two")
    );
    let error = client
        .refresh(&second, &cancel)
        .await
        .err()
        .ok_or("accepted revoked grant")?;
    assert!(!error.to_string().contains("never-log"));
    let requests = server.await??;
    assert!(requests[0].contains("code_verifier="));
    assert!(requests[1].contains("local-refresh-one"));
    assert!(requests[2].contains("local-refresh-two"));
    Ok(())
}
#[tokio::test]
async fn callback_rejects_wrong_state_duplicates_and_cancels()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let p = PendingCode::bind(Duration::from_secs(1)).await?;
    let url = Url::parse(&p.redirect_uri)?;
    let port = url.port().ok_or("port")?;
    for query in [
        "state=bad&code=x".to_owned(),
        format!("state={}&code=x&code=y", p.pkce.state()),
    ] {
        let request = format!("GET /callback?{query} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
        assert!(p.parse_request(request.as_bytes()).is_err());
    }
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(matches!(p.receive(&cancel).await, Err(Error::Cancelled)));
    let p = PendingCode::bind(Duration::from_millis(10)).await?;
    assert!(p.receive(&Cancellation::default()).await.is_err());
    Ok(())
}
#[tokio::test]
async fn device_polling_local_pending_success_and_cancellation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (endpoint, server) = mock(vec![
        (400, r#"{"error":"authorization_pending"}"#),
        (
            200,
            r#"{"token_type":"Bearer","access_token":"fixture-device-token","expires_in":3600}"#,
        ),
    ])
    .await?;
    let client = OAuthClient::build(&endpoint, None, "local-test-client", "fixture-scope", true)?;
    let device = DeviceCode {
        device: Secret::new("local-device-code".into())?,
        user_code: Secret::new("fixture-code".into())?,
        verification_uri: Url::parse("https://example.com/verify")?,
        poll: DevicePolling::new(
            Duration::from_secs(5),
            Duration::from_millis(5),
            Instant::now(),
        )?,
    };
    let result = client.poll(device, &Cancellation::default()).await?;
    assert_eq!(result.access.expose(), "fixture-device-token");
    assert_eq!(server.await??.len(), 2);
    let c = Cancellation::default();
    c.cancel();
    assert!(matches!(
        client.device(&c).await,
        Err(Error::Unsupported(_))
    ));
    Ok(())
}
