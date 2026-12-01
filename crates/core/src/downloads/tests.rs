use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::TcpListener;

struct Reply {
    status: u16,
    length: usize,
    headers: String,
    body: Vec<u8>,
    range: Option<String>,
}

impl Reply {
    fn full(body: &[u8]) -> Self {
        Self {
            status: 200,
            length: body.len(),
            headers: String::new(),
            body: body.into(),
            range: None,
        }
    }
}

async fn server(
    replies: Vec<Reply>,
) -> std::result::Result<
    (
        String,
        Arc<AtomicUsize>,
        tokio::task::JoinHandle<Result<()>>,
    ),
    Box<dyn std::error::Error>,
> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/artifact", listener.local_addr()?);
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let task = tokio::spawn(async move {
        for reply in replies {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .map_err(|_| Error::Invalid("fixture accept timed out".into()))?
                .map_err(|e| Error::io("accept fixture", "loopback", e))?;
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket
                    .read_exact(&mut byte)
                    .await
                    .map_err(|e| Error::io("read fixture request", "loopback", e))?;
                request.push(byte[0]);
                if request.len() > 8192 {
                    return Err(Error::Invalid("fixture request too large".into()));
                }
            }
            let request = String::from_utf8(request)
                .map_err(|_| Error::Invalid("fixture request encoding".into()))?
                .to_ascii_lowercase();
            if let Some(range) = reply.range
                && !request.contains(&format!("range: {range}\r\n"))
            {
                return Err(Error::Invalid(
                    "expected byte Range request was not sent".into(),
                ));
            }
            observed.fetch_add(1, Ordering::SeqCst);
            let head = format!(
                "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
                reply.status, reply.length, reply.headers
            );
            socket
                .write_all(head.as_bytes())
                .await
                .map_err(|e| Error::io("write fixture headers", "loopback", e))?;
            socket
                .write_all(&reply.body)
                .await
                .map_err(|e| Error::io("write fixture body", "loopback", e))?;
            socket
                .shutdown()
                .await
                .map_err(|e| Error::io("close fixture", "loopback", e))?;
        }
        Ok(())
    });
    Ok((url, count, task))
}

fn artifact(url: String, bytes: &[u8]) -> Artifact {
    Artifact {
        url,
        sha1: sha1_hex(bytes),
        size: bytes.len() as u64,
    }
}

#[tokio::test]
async fn interrupted_transfer_resumes_and_verified_cache_is_reused()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes = b"verified resumable content";
    let split = 7;
    let replies = vec![
        Reply {
            length: bytes.len(),
            body: bytes[..split].into(),
            ..Reply::full(bytes)
        },
        Reply {
            status: 206,
            length: bytes.len() - split,
            headers: format!(
                "Content-Range: bytes {split}-{}/{}\r\n",
                bytes.len() - 1,
                bytes.len()
            ),
            body: bytes[split..].into(),
            range: Some(format!("bytes={split}-")),
        },
    ];
    let (url, count, task) = server(replies).await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().join("cache with spaces 世界"), 2)?;
    let artifact = artifact(url, bytes);
    let path = manager.fetch(&artifact, &Cancellation::default()).await?;
    assert_eq!(tokio::fs::read(&path).await?, bytes);
    task.await??;
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(
        manager.fetch(&artifact, &Cancellation::default()).await?,
        path
    );
    assert!(!path.with_extension("part").exists());
    Ok(())
}

#[tokio::test]
async fn ignored_range_restarts_without_mixing_content()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes = b"complete fresh content";
    let (url, _, task) = server(vec![Reply {
        range: Some("bytes=5-".into()),
        ..Reply::full(bytes)
    }])
    .await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 1)?;
    let artifact = artifact(url, bytes);
    let path = manager.object_path(&artifact.sha1)?;
    storage::ensure_directory(path.parent().ok_or("missing parent")?)?;
    tokio::fs::write(path.with_extension("part"), b"WRONG").await?;
    manager.fetch(&artifact, &Cancellation::default()).await?;
    task.await??;
    assert_eq!(tokio::fs::read(&path).await?, bytes);
    Ok(())
}

#[tokio::test]
async fn invalid_range_does_not_append_or_publish()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes = b"complete content";
    let (url, _, task) = server(vec![Reply {
        status: 206,
        headers: "Content-Range: bytes 0-2/999\r\n".into(),
        ..Reply::full(bytes)
    }])
    .await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 1)?;
    let artifact = artifact(url, bytes);
    let path = manager.object_path(&artifact.sha1)?;
    storage::ensure_directory(path.parent().ok_or("missing parent")?)?;
    tokio::fs::write(path.with_extension("part"), b"com").await?;
    assert!(
        manager
            .fetch(&artifact, &Cancellation::default())
            .await
            .is_err()
    );
    task.await??;
    assert_eq!(tokio::fs::read(path.with_extension("part")).await?, b"com");
    assert!(!path.exists());
    Ok(())
}

#[tokio::test]
async fn corrupt_download_never_replaces_an_existing_cache_object()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (url, _, task) = server(vec![Reply::full(b"wrong")]).await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 1)?;
    let artifact = artifact(url, b"right");
    let path = manager.object_path(&artifact.sha1)?;
    storage::ensure_directory(path.parent().ok_or("missing parent")?)?;
    tokio::fs::write(&path, b"old damaged cache").await?;
    assert!(matches!(
        manager.fetch(&artifact, &Cancellation::default()).await,
        Err(Error::Integrity { .. })
    ));
    task.await??;
    assert_eq!(tokio::fs::read(path).await?, b"old damaged cache");
    Ok(())
}

#[tokio::test]
async fn duplicate_batch_entries_download_once_and_repair_corrupt_cache()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes = b"repair data";
    let (url, count, task) = server(vec![Reply::full(bytes)]).await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 2)?;
    let artifact = artifact(url, bytes);
    let path = manager.object_path(&artifact.sha1)?;
    storage::ensure_directory(path.parent().ok_or("missing parent")?)?;
    tokio::fs::write(&path, b"corrupt").await?;
    let paths = manager
        .fetch_many(vec![artifact.clone(), artifact], &Cancellation::default())
        .await?;
    task.await??;
    assert_eq!(paths.as_slice(), std::slice::from_ref(&path));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(tokio::fs::read(path).await?, bytes);
    Ok(())
}

#[tokio::test]
async fn permanent_http_errors_are_not_retried()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (url, count, task) = server(vec![Reply {
        status: 404,
        ..Reply::full(b"not found")
    }])
    .await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 1)?;
    assert!(matches!(
        manager
            .fetch(&artifact(url, b"expected"), &Cancellation::default())
            .await,
        Err(Error::Http { status: 404 })
    ));
    task.await??;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn cancellation_and_https_policy_do_not_create_files()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("absent-cache");
    let manager = DownloadManager::new(path.clone(), 1)?;
    assert!(
        manager
            .fetch(
                &artifact("http://127.0.0.1/file".into(), b"data"),
                &Cancellation::default()
            )
            .await
            .is_err()
    );
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(matches!(
        manager
            .fetch(
                &artifact("https://example.com/file".into(), b"data"),
                &cancel
            )
            .await,
        Err(Error::Cancelled)
    ));
    assert!(!path.exists());
    assert!(manager.object_path("../../escape").is_err());
    Ok(())
}

#[tokio::test]
async fn oversized_json_is_rejected_before_buffering()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (url, _, task) = server(vec![Reply {
        length: MAX_JSON_BYTES as usize + 1,
        body: Vec::new(),
        ..Reply::full(b"")
    }])
    .await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 1)?;
    assert!(matches!(
        manager.json_bytes(&url, &Cancellation::default()).await,
        Err(Error::Unsupported(_))
    ));
    task.await??;
    Ok(())
}

#[test]
fn sha1_encoding_matches_known_answer() {
    assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
}

#[tokio::test]
async fn aggregate_progress_counts_unique_verified_files_and_cache_hits()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let data = b"fixture progress";
    let (url, _, task) = server(vec![Reply::full(data)]).await?;
    let t = tempfile::tempdir()?;
    let (p, r) = crate::progress::Progress::channel();
    let m = DownloadManager::test_client(t.path().into(), 2)?.reporting(p);
    let a = artifact(url, data);
    m.fetch_many(vec![a.clone(), a.clone()], &Cancellation::default())
        .await?;
    task.await??;
    assert_eq!(r.borrow().total_files, 1);
    assert_eq!(r.borrow().completed_files, 1);
    assert_eq!(r.borrow().downloaded_bytes, data.len() as u64);
    assert_eq!(r.borrow().cache_hits, 0);
    m.fetch_many(vec![a], &Cancellation::default()).await?;
    assert_eq!(r.borrow().cache_hits, 1);
    assert_eq!(r.borrow().downloaded_bytes, 0);
    Ok(())
}

#[tokio::test]
async fn cancelled_empty_batch_and_invalid_url_batch_fail_before_writes()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("absent");
    let manager = DownloadManager::new(path.clone(), 2)?;
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(matches!(
        manager.fetch_many(Vec::new(), &cancel).await,
        Err(Error::Cancelled)
    ));
    assert!(
        manager
            .fetch_many(
                vec![artifact("http://example.com/data".into(), b"test")],
                &Cancellation::default()
            )
            .await
            .is_err()
    );
    assert!(!path.exists());
    Ok(())
}

#[tokio::test]
async fn cancelled_transfer_flushes_prefix_and_can_resume()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes = b"cooperative cancellation data";
    let split = 8;
    let (url, _, server) = server(vec![
        Reply {
            length: bytes.len(),
            body: bytes[..split].into(),
            ..Reply::full(bytes)
        },
        Reply {
            status: 206,
            length: bytes.len() - split,
            headers: format!(
                "Content-Range: bytes {split}-{}/{}\r\n",
                bytes.len() - 1,
                bytes.len()
            ),
            body: bytes[split..].into(),
            range: Some(format!("bytes={split}-")),
        },
    ])
    .await?;
    let root = tempfile::tempdir()?;
    let (progress, mut observer) = watch::channel(None);
    let manager = DownloadManager::test_client(root.path().into(), 1)?.with_progress(progress);
    let artifact = artifact(url, bytes);
    let cancel = Cancellation::default();
    let worker_manager = manager.clone();
    let worker_artifact = artifact.clone();
    let worker_cancel = cancel.clone();
    let worker =
        tokio::spawn(async move { worker_manager.fetch(&worker_artifact, &worker_cancel).await });
    tokio::time::timeout(Duration::from_secs(5), observer.changed()).await??;
    assert_eq!(
        observer
            .borrow()
            .as_ref()
            .ok_or("progress absent")?
            .downloaded,
        split as u64
    );
    cancel.cancel();
    assert!(matches!(worker.await?, Err(Error::Cancelled)));
    let path = manager.object_path(&artifact.sha1)?;
    assert_eq!(
        tokio::fs::read(path.with_extension("part")).await?,
        bytes[..split]
    );
    assert!(!path.exists());
    manager.fetch(&artifact, &Cancellation::default()).await?;
    server.await??;
    assert_eq!(tokio::fs::read(path).await?, bytes);
    Ok(())
}

#[tokio::test]
async fn redirects_to_unlisted_hosts_are_never_contacted()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    // dev.8 policy: redirects are followed only to allow-listed download
    // hosts; anything else is refused before any request is sent to it.
    let (url, count, task) = server(vec![Reply {
        status: 302,
        headers: "Location: https://example.org/not-followed\r\n".into(),
        ..Reply::full(b"")
    }])
    .await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 1)?;
    assert!(matches!(
        manager
            .fetch(&artifact(url, b"expected"), &Cancellation::default())
            .await,
        Err(Error::Invalid(_))
    ));
    task.await??;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    Ok(())
}

/// dev.8: redirects are followed only within policy; hashes still verified.
#[tokio::test]
async fn redirects_are_followed_safely_and_verified()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let body = b"redirected artifact".to_vec();
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().join("cache"), 2)?;
    // Legitimate: one relative redirect, then the verified body.
    let (url, count, task) = server(vec![
        Reply {
            status: 302,
            length: 0,
            headers: "Location: /final\r\n".into(),
            body: vec![],
            range: None,
        },
        Reply::full(&body),
    ])
    .await?;
    let path = manager
        .obtain(&artifact(url, &body), false, &Cancellation::default())
        .await?;
    assert_eq!(std::fs::read(path)?, body);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    task.await??;
    // Loop, too many hops, disallowed host, credentials, downgrade.
    for (location, why) in [
        ("/artifact", "loop"),
        ("https://evil.example/x", "allowed download host"),
        (
            "https://user:pw@objects.githubusercontent.com/x",
            "credentials",
        ),
        ("http://cdn.modrinth.com/x", "HTTPS"),
        ("https://10.0.0.5/x", "private"),
        ("https://localhost/x", "private"),
    ] {
        let root = tempfile::tempdir()?;
        let m = DownloadManager::test_client(root.path().join("cache"), 2)?;
        let (url, _, task) = server(vec![Reply {
            status: 301,
            length: 0,
            headers: format!("Location: {location}\r\n"),
            body: vec![],
            range: None,
        }])
        .await?;
        let e = m
            .obtain(&artifact(url, b"never"), false, &Cancellation::default())
            .await
            .err()
            .ok_or("refused")?;
        assert!(
            e.to_string().contains(why) || matches!(e, Error::Invalid(_)),
            "{location}: {e}"
        );
        assert!(
            !m.object_path(&sha1_hex(b"never"))?.exists(),
            "nothing published"
        );
        let _ = task.await;
    }
    let root = tempfile::tempdir()?;
    let m = DownloadManager::test_client(root.path().join("cache"), 2)?;
    let hops: Vec<Reply> = (0..=MAX_REDIRECTS)
        .map(|i| Reply {
            status: 307,
            length: 0,
            headers: format!("Location: /hop{i}\r\n"),
            body: vec![],
            range: None,
        })
        .collect();
    let (url, _, task) = server(hops).await?;
    let e = m
        .obtain(&artifact(url, b"never"), false, &Cancellation::default())
        .await
        .err()
        .ok_or("refused")?;
    assert!(e.to_string().contains("redirects"), "{e}");
    let _ = task.await;
    Ok(())
}

#[test]
fn address_policy_blocks_local_and_private_networks() {
    use std::net::IpAddr;
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "224.0.0.1",
        "::1",
        "fe80::1",
        "fd00::1",
        "::ffff:127.0.0.1",
        "::ffff:192.168.0.1",
        "2001:db8::1",
        "64:ff9b::a00:1",
        "::127.0.0.1",
    ] {
        let ip: IpAddr = ip
            .parse()
            .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
        assert!(!is_public(ip), "{ip} must be blocked");
    }
    for ip in [
        "64:ff9b:1::a00:1",
        "fec0::1",
        "2001:0:4136:e378::1",
        "2002:c0a8:0101::1",
        "2002:7f00:0001::1",
    ] {
        let ip: IpAddr = ip
            .parse()
            .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
        assert!(!is_public(ip), "{ip} must be blocked (dev.9)");
    }
    for ip in [
        "104.16.0.1",
        "140.82.112.3",
        "2606:4700::6812:1623",
        "2002:0868:0101::1",
    ] {
        let ip: IpAddr = ip
            .parse()
            .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
        assert!(is_public(ip), "{ip} is public");
    }
    for (u, ok) in [
        ("https://cdn.modrinth.com/a", true),
        ("https://localhost/a", false),
        ("https://printer.local/a", false),
        ("https://intranet/a", false),
        ("https://[::1]/a", false),
        ("https://192.168.0.2/a", false),
    ] {
        assert_eq!(
            public_host(&Url::parse(u).unwrap_or_else(|_| unreachable!())),
            ok,
            "{u}"
        );
    }
}

/// dev.9 pause/resume: a paused (interrupted) transfer keeps its verified
/// prefix and validator; the resume sends Range + If-Range, appends only the
/// rest and publishes after the hash check. A changed remote file (server
/// answers 200 to If-Range) restarts from zero and is refused on hash
/// mismatch: stale bytes are never spliced or published.
#[tokio::test]
async fn resume_uses_if_range_and_changed_files_never_mix()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes = b"0123456789abcdefghij resumable payload";
    let split = 11;
    let replies = vec![
        Reply {
            length: bytes.len(),
            headers: "ETag: \"v1\"\r\n".into(),
            body: bytes[..split].into(),
            ..Reply::full(bytes)
        },
        Reply {
            status: 206,
            length: bytes.len() - split,
            headers: format!(
                "Content-Range: bytes {split}-{}/{}\r\n",
                bytes.len() - 1,
                bytes.len()
            ),
            body: bytes[split..].into(),
            range: Some(format!("bytes={split}-\r\nif-range: \"v1\"")),
        },
    ];
    let (url, _, task) = server(replies).await?;
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().join("cache"), 1)?;
    let a = artifact(url, bytes);
    let path = manager.fetch(&a, &Cancellation::default()).await?;
    task.await??;
    assert_eq!(tokio::fs::read(&path).await?, bytes);
    assert!(
        !path.with_extension("part").exists() && !path.with_extension("part.validator").exists(),
        "nothing partial left"
    );

    // Changed remote content: the server ignores the stale range (200, new
    // body, new ETag). The prefix is discarded; the new bytes fail the hash.
    let changed = b"0123456789ABCDEFGHIJ other payload!!!!!";
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().join("cache"), 1)?;
    let (url, _, task) = server(vec![
        Reply {
            length: bytes.len(),
            headers: "ETag: \"v1\"\r\n".into(),
            body: bytes[..split].into(),
            ..Reply::full(bytes)
        },
        Reply {
            headers: "ETag: \"v2\"\r\n".into(),
            range: Some(format!("bytes={split}-\r\nif-range: \"v1\"")),
            ..Reply::full(changed)
        },
    ])
    .await?;
    let a = artifact(url, bytes);
    let e = manager
        .fetch(&a, &Cancellation::default())
        .await
        .err()
        .ok_or("refused")?;
    let _ = task.await;
    assert!(matches!(e, Error::Integrity { .. }), "{e}");
    assert!(!manager.object_path(&a.sha1)?.exists(), "never published");
    Ok(())
}

/// Pausing mid-transfer (cancellation while bytes are flowing) keeps the
/// received prefix; resuming requests only the rest and verifies the whole.
#[tokio::test]
async fn pause_during_a_large_transfer_then_resume()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let bytes: Vec<u8> = (0..2_000_000u32).map(|i| (i % 251) as u8).collect();
    let half = bytes.len() / 2;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/big", listener.local_addr()?);
    let body = bytes.clone();
    let server_task = tokio::spawn(async move {
        // 1st connection: full response headers, half the body, then stall.
        let (mut s, _) = listener.accept().await.ok()?;
        let mut req = vec![0u8; 4096];
        let _ = s.read(&mut req).await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"big1\"\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).await.ok()?;
        s.write_all(&body[..half]).await.ok()?;
        s.flush().await.ok()?;
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(s);
        Some(())
    });
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().join("cache"), 1)?;
    let a = artifact(url.clone(), &bytes);
    let pause = Cancellation::default();
    let p2 = pause.clone();
    let part = manager.object_path(&a.sha1)?.with_extension("part");
    let watcher = {
        let part = part.clone();
        tokio::spawn(async move {
            // "Pause" once at least half has arrived on disk.
            for _ in 0..500 {
                if std::fs::metadata(&part).is_ok_and(|m| m.len() as usize >= half) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            p2.cancel();
        })
    };
    let r = manager.fetch(&a, &pause).await;
    watcher.await?;
    server_task.abort();
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert_eq!(
        std::fs::metadata(&part)?.len() as usize,
        half,
        "the received prefix is kept"
    );
    assert!(
        part.with_extension("part.validator").exists(),
        "validator kept for If-Range"
    );
    assert!(
        !manager.object_path(&a.sha1)?.exists(),
        "nothing published while paused"
    );
    // Resume against a server that serves the rest.
    let rest = bytes[half..].to_vec();
    let (url2, count, task) = server(vec![Reply {
        status: 206,
        length: rest.len(),
        headers: format!(
            "Content-Range: bytes {half}-{}/{}\r\n",
            bytes.len() - 1,
            bytes.len()
        ),
        body: rest,
        range: Some(format!("bytes={half}-\r\nif-range: \"big1\"")),
    }])
    .await?;
    let a2 = Artifact { url: url2, ..a };
    let path = manager.fetch(&a2, &Cancellation::default()).await?;
    task.await??;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read(path)?, bytes, "verified whole after resume");
    Ok(())
}

/// dev.12 review S1: metadata requests have their own connection limit and
/// never wait behind file transfers (a Browse search during a large
/// preparation). One file slot is held by a stalled transfer; a JSON request
/// on the same manager still completes at once.
#[tokio::test]
async fn metadata_requests_never_wait_behind_file_transfers()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    if socket.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    request.push(byte[0]);
                }
                if String::from_utf8_lossy(&request).contains("/slow") {
                    // Hold the transfer (and its slot) open.
                    tokio::time::sleep(Duration::from_secs(4)).await;
                    return;
                }
                let body = b"{\"ok\":true}";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(body).await;
            });
        }
    });
    let root = tempfile::tempdir()?;
    let manager = DownloadManager::test_client(root.path().into(), 1)?;
    let slow = artifact(format!("{base}/slow"), b"never arrives");
    let cancel = Cancellation::default();
    let (m, c) = (manager.clone(), cancel.clone());
    let transfer = tokio::spawn(async move { m.fetch(&slow, &c).await });
    tokio::time::sleep(Duration::from_millis(200)).await; // the slot is taken
    let started = std::time::Instant::now();
    let json = tokio::time::timeout(
        Duration::from_secs(2),
        manager.json_bytes(&format!("{base}/meta"), &Cancellation::default()),
    )
    .await??;
    assert_eq!(json, b"{\"ok\":true}");
    assert!(started.elapsed() < Duration::from_secs(2));
    cancel.cancel();
    let _ = transfer.await;
    server.abort();
    Ok(())
}
