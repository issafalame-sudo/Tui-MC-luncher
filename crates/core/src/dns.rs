//! Minimal, bounded DNS SRV lookup for Minecraft server addresses
//! (`_minecraft._tcp.<host>`), used by server status checks and legacy
//! direct joins. Quick Play joins pass the original address to Minecraft,
//! which resolves it itself.
//!
//! - Queries the system's configured nameservers (`/etc/resolv.conf` on
//!   Unix); no other servers are contacted. Without a configuration (e.g.
//!   Windows) SRV is reported as unavailable and the default port is used.
//! - UDP with a random query id, response validated against the id, the
//!   question and the sender; truncated answers are retried over TCP.
//! - Bounded: 2 s per attempt, at most 3 nameservers, 64 KiB answers,
//!   name-compression loop guard; cancellable.
//! - Selection follows RFC 2782 (lowest priority, weighted random). Vanilla
//!   Minecraft takes the first record returned; with a single record (the
//!   common case) both agree.
use crate::{Error, Result, downloads::Cancellation};
use serde::Serialize;
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

pub const DEFAULT_PORT: u16 = 25565;
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_ANSWER: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SrvRecord {
    pub priority: u16,
    pub weight: u16,
    pub port: u16,
    pub target: String,
}

/// How a configured address maps to a connection endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Endpoint {
    /// The address exactly as configured by the user.
    pub original: String,
    /// The ASCII (IDNA) host name or IP literal from the address.
    pub host: String,
    /// The host and port to connect to.
    pub connect_host: String,
    pub connect_port: u16,
    /// Whether the endpoint came from an SRV record.
    pub via_srv: bool,
    pub explicit_port: bool,
    pub note: Option<String>,
}

/// Split `host`, `host:port`, `[v6]` or `[v6]:port`; IDNA-normalize names.
pub fn parse_address(address: &str) -> Result<(String, Option<u16>)> {
    let bad = || Error::Invalid(format!("{address:?} is not a valid server address"));
    if address.is_empty()
        || address.len() > 255
        || address.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '?' | '#')
        })
    {
        return Err(bad());
    }
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (h, tail) = rest.split_once(']').ok_or_else(bad)?;
        let port = match tail.strip_prefix(':') {
            Some(p) => Some(p.parse::<u16>().map_err(|_| bad())?),
            None if tail.is_empty() => None,
            None => return Err(bad()),
        };
        h.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
        return Ok((h.to_owned(), port));
    } else {
        match address.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h, Some(p.parse::<u16>().map_err(|_| bad())?)),
            Some(_) => {
                address.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
                return Ok((address.to_owned(), None));
            }
            None => (address, None),
        }
    };
    if port == Some(0) || host.is_empty() {
        return Err(bad());
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok((host.to_owned(), port));
    }
    // IDNA to ASCII through the URL parser (the same rules browsers use).
    let url = reqwest::Url::parse(&format!("http://{host}/")).map_err(|_| bad())?;
    let ascii = url
        .host_str()
        .ok_or_else(bad)?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if ascii.is_empty()
        || ascii.len() > 253
        || ascii.split('.').any(|l| l.is_empty() || l.len() > 63)
    {
        return Err(bad());
    }
    Ok((ascii, port))
}

/// Resolve the connection endpoint like Minecraft: an explicit port or an
/// IP literal is used directly; otherwise `_minecraft._tcp.<host>` SRV is
/// tried, falling back to the host on the default port.
pub async fn endpoint(address: &str, cancel: &Cancellation) -> Result<Endpoint> {
    endpoint_with(address, &system_nameservers(), cancel).await
}
pub async fn endpoint_with(
    address: &str,
    nameservers: &[SocketAddr],
    cancel: &Cancellation,
) -> Result<Endpoint> {
    let (host, port) = parse_address(address)?;
    let mut e = Endpoint {
        original: address.to_owned(),
        host: host.clone(),
        connect_host: host.clone(),
        connect_port: port.unwrap_or(DEFAULT_PORT),
        via_srv: false,
        explicit_port: port.is_some(),
        note: None,
    };
    if port.is_some() || host.parse::<IpAddr>().is_ok() {
        return Ok(e);
    }
    if nameservers.is_empty() {
        e.note = Some("no DNS configuration readable: SRV not checked, default port used".into());
        return Ok(e);
    }
    match lookup_srv(&format!("_minecraft._tcp.{host}"), nameservers, cancel).await {
        Ok(records) => match choose(&records) {
            Some(r) => {
                e.connect_host = r.target.clone();
                e.connect_port = r.port;
                e.via_srv = true;
            }
            None => e.note = Some("no SRV record: default port".into()),
        },
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(err) => e.note = Some(format!("SRV lookup failed ({err}); default port used")),
    }
    Ok(e)
}

/// RFC 2782 selection: lowest priority, then weighted random (weight-0
/// records only when no positive weight exists at that priority).
pub fn choose(records: &[SrvRecord]) -> Option<&SrvRecord> {
    let best = records.iter().map(|r| r.priority).min()?;
    let group: Vec<&SrvRecord> = records.iter().filter(|r| r.priority == best).collect();
    let total: u32 = group.iter().map(|r| u32::from(r.weight)).sum();
    if total == 0 {
        return group.first().copied();
    }
    let mut pick = random_u32() % total;
    for r in &group {
        let w = u32::from(r.weight);
        if pick < w {
            return Some(r);
        }
        pick -= w;
    }
    group.last().copied()
}
fn random_u32() -> u32 {
    let mut b = [0u8; 4];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b);
    u32::from_le_bytes(b)
}

/// Nameservers from `/etc/resolv.conf` (at most 3), port 53.
pub fn system_nameservers() -> Vec<SocketAddr> {
    #[cfg(unix)]
    {
        // A system file, usually a link into the resolver's runtime
        // directory (systemd-resolved): followed, but read bounded.
        use std::io::Read;
        let Ok(file) = std::fs::File::open("/etc/resolv.conf") else {
            return Vec::new();
        };
        let mut text = String::new();
        if file.take(64 * 1024).read_to_string(&mut text).is_err() {
            return Vec::new();
        }
        parse_resolv_conf(&text)
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}
pub fn parse_resolv_conf(text: &str) -> Vec<SocketAddr> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            (it.next()? == "nameserver").then(|| it.next())?
        })
        .filter_map(|ip| ip.split('%').next()?.parse::<IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 53))
        .take(3)
        .collect()
}

/// Encode a query for `name` type SRV (33), class IN, recursion desired.
fn query(id: u16, name: &str) -> Result<Vec<u8>> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        let l = u8::try_from(label.len())
            .ok()
            .filter(|l| (1..=63).contains(l))
            .ok_or_else(|| Error::Invalid("invalid DNS name".into()))?;
        q.push(l);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 33, 0, 1]);
    Ok(q)
}

fn bad(why: &'static str) -> Error {
    Error::Invalid(format!("invalid DNS response: {why}"))
}
fn read_name(msg: &[u8], mut pos: usize) -> Result<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *msg.get(pos).ok_or(bad("truncated name"))? as usize;
        if len & 0xc0 == 0xc0 {
            let b = *msg.get(pos + 1).ok_or(bad("truncated pointer"))? as usize;
            end.get_or_insert(pos + 2);
            pos = ((len & 0x3f) << 8) | b;
            jumps += 1;
            if jumps > 64 {
                return Err(bad("compression loop"));
            }
            continue;
        }
        if len & 0xc0 != 0 {
            return Err(bad("unsupported label type"));
        }
        if len == 0 {
            let name = labels.join(".");
            if name.len() > 253 {
                return Err(bad("name too long"));
            }
            return Ok((name, end.unwrap_or(pos + 1)));
        }
        let label = msg
            .get(pos + 1..pos + 1 + len)
            .ok_or(bad("truncated label"))?;
        labels.push(String::from_utf8_lossy(label).to_ascii_lowercase());
        pos += 1 + len;
    }
}
fn u16_at(msg: &[u8], pos: usize) -> Result<u16> {
    Ok(u16::from_be_bytes([
        *msg.get(pos).ok_or(bad("truncated"))?,
        *msg.get(pos + 1).ok_or(bad("truncated"))?,
    ]))
}

/// Parse a response; `Ok(None)` when truncated (retry over TCP).
pub fn parse_response(msg: &[u8], id: u16, name: &str) -> Result<Option<Vec<SrvRecord>>> {
    if msg.len() < 12 || u16_at(msg, 0)? != id {
        return Err(bad("id mismatch"));
    }
    let flags = u16_at(msg, 2)?;
    if flags & 0x8000 == 0 || (flags >> 11) & 0xf != 0 {
        return Err(bad("not a standard response"));
    }
    if flags & 0x0200 != 0 {
        return Ok(None);
    }
    match flags & 0xf {
        0 => {}
        3 => return Ok(Some(Vec::new())), // NXDOMAIN: no record
        _ => return Err(bad("server failure")),
    }
    let (qd, an) = (u16_at(msg, 4)?, u16_at(msg, 6)?);
    if qd != 1 {
        return Err(bad("unexpected question count"));
    }
    let (qname, mut pos) = read_name(msg, 12)?;
    if qname != name.trim_end_matches('.').to_ascii_lowercase()
        || u16_at(msg, pos)? != 33
        || u16_at(msg, pos + 2)? != 1
    {
        return Err(bad("question mismatch"));
    }
    pos += 4;
    let mut out = Vec::new();
    for _ in 0..an.min(64) {
        let (_, p) = read_name(msg, pos)?;
        let (rtype, class, rdlen) = (
            u16_at(msg, p)?,
            u16_at(msg, p + 2)?,
            u16_at(msg, p + 8)? as usize,
        );
        let rdata = p + 10;
        if rdata + rdlen > msg.len() {
            return Err(bad("truncated record"));
        }
        if rtype == 33 && class == 1 && rdlen >= 7 {
            let (target, _) = read_name(msg, rdata + 6)?;
            if target.is_empty() {
                // "." = service decidedly not available.
                return Err(Error::Invalid(
                    "the server's SRV record says the service is not available".into(),
                ));
            }
            if target.split('.').any(|l| {
                l.is_empty()
                    || !l
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            }) {
                return Err(bad("invalid target name"));
            }
            out.push(SrvRecord {
                priority: u16_at(msg, rdata)?,
                weight: u16_at(msg, rdata + 2)?,
                port: u16_at(msg, rdata + 4)?,
                target,
            });
        }
        pos = rdata + rdlen;
    }
    out.retain(|r| r.port != 0);
    Ok(Some(out))
}

/// Query nameservers in order until one answers validly.
pub async fn lookup_srv(
    name: &str,
    nameservers: &[SocketAddr],
    cancel: &Cancellation,
) -> Result<Vec<SrvRecord>> {
    let mut last = Error::Invalid("no nameserver answered".into());
    for ns in nameservers.iter().take(3) {
        let id = (random_u32() & 0xffff) as u16;
        let q = query(id, name)?;
        let attempt = async {
            let bind: SocketAddr = if ns.is_ipv4() {
                "0.0.0.0:0".parse()
            } else {
                "[::]:0".parse()
            }
            .map_err(|_| bad("bind"))?;
            let sock = tokio::net::UdpSocket::bind(bind)
                .await
                .map_err(|e| Error::io("open DNS socket", "udp", e))?;
            sock.connect(ns)
                .await
                .map_err(|e| Error::io("connect DNS", "udp", e))?;
            sock.send(&q)
                .await
                .map_err(|e| Error::io("send DNS query", "udp", e))?;
            let mut buf = vec![0u8; 4096];
            loop {
                let n = sock
                    .recv(&mut buf)
                    .await
                    .map_err(|e| Error::io("receive DNS answer", "udp", e))?;
                // Connected sockets only deliver datagrams from `ns`.
                match parse_response(&buf[..n], id, name) {
                    Ok(Some(r)) => return Ok(r),
                    Ok(None) => return tcp_query(ns, &q, id, name).await,
                    Err(e) if u16_at(&buf[..n], 0).ok() != Some(id) => {
                        let _ = e; // stray datagram: keep waiting
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        let r = tokio::select! {
            r = tokio::time::timeout(ATTEMPT_TIMEOUT, attempt) => r.unwrap_or_else(|_| Err(Error::Invalid("DNS timeout".into()))),
            () = cancel.cancelled() => return Err(Error::Cancelled),
        };
        match r {
            Ok(records) => return Ok(records),
            Err(e) => last = e,
        }
    }
    Err(last)
}
async fn tcp_query(ns: &SocketAddr, q: &[u8], id: u16, name: &str) -> Result<Vec<SrvRecord>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(ns)
        .await
        .map_err(|e| Error::io("connect DNS", "tcp", e))?;
    let mut framed = (q.len() as u16).to_be_bytes().to_vec();
    framed.extend_from_slice(q);
    s.write_all(&framed)
        .await
        .map_err(|e| Error::io("send DNS query", "tcp", e))?;
    let len = s
        .read_u16()
        .await
        .map_err(|e| Error::io("read DNS answer", "tcp", e))? as usize;
    if len > MAX_ANSWER {
        return Err(bad("answer too large"));
    }
    let mut buf = vec![0u8; len];
    s.read_exact(&mut buf)
        .await
        .map_err(|e| Error::io("read DNS answer", "tcp", e))?;
    parse_response(&buf, id, name)?.ok_or(bad("truncated over TCP"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    /// Build a response for `name` with SRV answers (target names uncompressed).
    pub(crate) fn response(
        id: u16,
        name: &str,
        rcode: u8,
        tc: bool,
        records: &[(u16, u16, u16, &str)],
    ) -> Vec<u8> {
        let mut m = query(id, name).unwrap_or_default();
        m[2] = 0x81 | if tc { 0x02 } else { 0 };
        m[3] = 0x80 | rcode;
        m[7] = records.len() as u8;
        for (p, w, port, target) in records {
            m.extend_from_slice(&[0xc0, 12, 0, 33, 0, 1, 0, 0, 0, 60]);
            let mut rd = Vec::new();
            rd.extend_from_slice(&p.to_be_bytes());
            rd.extend_from_slice(&w.to_be_bytes());
            rd.extend_from_slice(&port.to_be_bytes());
            for l in target.split('.').filter(|l| !l.is_empty()) {
                rd.push(l.len() as u8);
                rd.extend_from_slice(l.as_bytes());
            }
            rd.push(0);
            m.extend_from_slice(&(rd.len() as u16).to_be_bytes());
            m.extend(rd);
        }
        m
    }
    #[test]
    fn addresses_parse_with_ports_ipv6_and_idna() -> Result<()> {
        assert_eq!(
            parse_address("play.example.org")?,
            ("play.example.org".into(), None)
        );
        assert_eq!(
            parse_address("Play.Example.org:25570")?,
            ("play.example.org".into(), Some(25570))
        );
        assert_eq!(
            parse_address("[2001:db8::1]:25566")?,
            ("2001:db8::1".into(), Some(25566))
        );
        assert_eq!(parse_address("2001:db8::1")?, ("2001:db8::1".into(), None));
        assert_eq!(parse_address("192.0.2.7")?, ("192.0.2.7".into(), None));
        assert_eq!(
            parse_address("mïnecraft.example")?.0,
            "xn--mnecraft-u2a.example"
        );
        for bad in [
            "", "a b", "h:0", "h:99999", "h/x", "u@h", "[::1", "[zz]:1", "a..b", "-:",
        ] {
            assert!(parse_address(bad).is_err(), "{bad}");
        }
        Ok(())
    }
    #[test]
    fn responses_are_validated_and_records_selected() -> Result<()> {
        let n = "_minecraft._tcp.example.org";
        let r = response(
            7,
            n,
            0,
            false,
            &[
                (10, 0, 25570, "mc1.example.org"),
                (5, 1, 25571, "mc2.example.org"),
            ],
        );
        let recs = parse_response(&r, 7, n)?
            .ok_or("records")
            .map_err(|e| Error::Invalid(e.into()))?;
        assert_eq!(recs.len(), 2);
        assert_eq!(
            choose(&recs).map(|r| r.port),
            Some(25571),
            "lowest priority wins"
        );
        assert!(parse_response(&r, 8, n).is_err(), "id mismatch");
        assert!(
            parse_response(&r, 7, "_minecraft._tcp.other.org").is_err(),
            "question mismatch"
        );
        assert_eq!(
            parse_response(&response(7, n, 3, false, &[]), 7, n)?,
            Some(Vec::new()),
            "NXDOMAIN"
        );
        assert!(
            parse_response(&response(7, n, 2, false, &[]), 7, n).is_err(),
            "SERVFAIL"
        );
        assert_eq!(
            parse_response(&response(7, n, 0, true, &[]), 7, n)?,
            None,
            "truncated → TCP"
        );
        assert!(
            parse_response(&response(7, n, 0, false, &[(1, 1, 25565, "")]), 7, n).is_err(),
            "\".\" target"
        );
        assert!(
            parse_response(&r[..r.len() - 3], 7, n).is_err(),
            "truncated record"
        );
        // Compression loop: the answer's name is a pointer to itself.
        let mut lp = query(1, n)?;
        lp[2] = 0x81;
        lp[3] = 0x80;
        lp[7] = 1;
        let start = lp.len();
        lp.extend_from_slice(&[0xc0, start as u8, 0, 33, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert!(parse_response(&lp, 1, n).is_err());
        // Weighted choice at equal priority never picks weight-0 when others exist.
        let w = [
            SrvRecord {
                priority: 1,
                weight: 0,
                port: 1,
                target: "a".into(),
            },
            SrvRecord {
                priority: 1,
                weight: 5,
                port: 2,
                target: "b".into(),
            },
        ];
        for _ in 0..50 {
            assert_eq!(choose(&w).map(|r| r.port), Some(2));
        }
        assert_eq!(
            parse_resolv_conf("# c\nnameserver 127.0.0.53\nnameserver fe80::1%eth0\nsearch x\n")
                .len(),
            2
        );
        Ok(())
    }
    #[test]
    fn endpoints_use_srv_only_without_explicit_ports()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async {
            let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
            let ns = sock.local_addr()?;
            tokio::spawn(async move {
                let mut buf = [0u8; 512];
                for _ in 0..2 {
                    let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                        return;
                    };
                    let id = u16::from_be_bytes([buf[0], buf[1]]);
                    let (name, _) = read_name(&buf[..n], 12).unwrap_or_default();
                    // A stray reply with a wrong id first, then the real one.
                    let _ = sock
                        .send_to(&response(id.wrapping_add(1), &name, 0, false, &[]), from)
                        .await;
                    let recs: &[(u16, u16, u16, &str)] = if name.contains("srv") {
                        &[(0, 5, 25599, "backend.example.org")]
                    } else {
                        &[]
                    };
                    let _ = sock
                        .send_to(
                            &response(id, &name, if recs.is_empty() { 3 } else { 0 }, false, recs),
                            from,
                        )
                        .await;
                }
            });
            let c = Cancellation::default();
            let e = endpoint_with("srv.example.org", &[ns], &c).await?;
            assert_eq!(
                (
                    e.connect_host.as_str(),
                    e.connect_port,
                    e.via_srv,
                    e.host.as_str()
                ),
                ("backend.example.org", 25599, true, "srv.example.org")
            );
            let e = endpoint_with("plain.example.org", &[ns], &c).await?;
            assert_eq!((e.connect_port, e.via_srv), (25565, false));
            let e = endpoint_with("srv.example.org:25570", &[ns], &c).await?;
            assert_eq!(
                (e.connect_port, e.via_srv),
                (25570, false),
                "explicit port: no SRV"
            );
            // A silent nameserver times out into the default port.
            let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
            let e = endpoint_with("x.example.org", &[silent.local_addr()?], &c).await?;
            assert!(e.note.is_some_and(|n| n.contains("timeout")) && e.connect_port == 25565);
            let cancelled = Cancellation::default();
            cancelled.cancel();
            assert!(matches!(
                endpoint_with("y.example.org", &[silent.local_addr()?], &cancelled).await,
                Err(Error::Cancelled)
            ));
            Ok::<_, Box<dyn std::error::Error>>(())
        })
    }
}
