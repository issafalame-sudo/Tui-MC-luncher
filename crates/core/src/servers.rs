//! Multiplayer server list (`<game>/servers.dat`, uncompressed NBT) and an
//! optional status check (Server List Ping, Java Edition 1.7+).
//!
//! - The list is read and written with the bounded NBT module; unknown
//!   fields of every entry (and of the root) are preserved, and the order
//!   is the game's display order.
//! - Writes are atomic, keep the previous file under
//!   `<instance>/launcher-backups/`, and are refused while the game runs
//!   (it rewrites the file itself).
//! - The status check contacts only the one server the user selected, with
//!   a connect/read timeout and bounded response; it never scans. It speaks
//!   the status protocol only: a reply says the server answers status
//!   requests, not that this account can join or play. DNS SRV records are
//!   not resolved (no resolver dependency); use `host:port` when the server
//!   relies on SRV.
use crate::{Error, Result, downloads::Cancellation, instances::InstanceStore, nbt, storage};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const MAX_SERVERS: usize = 1000;
const MAX_STATUS_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    pub address: String,
    /// The game's "server resource packs" choice: Some(true) enabled,
    /// Some(false) disabled, None prompt.
    #[serde(default)]
    pub accept_textures: Option<bool>,
    #[serde(default)]
    pub has_icon: bool,
}

fn path(store: &InstanceStore, id: &str) -> Result<PathBuf> {
    store.get(id)?;
    Ok(store.root().join(id).join("minecraft/servers.dat"))
}

fn load(path: &Path) -> Result<nbt::Root> {
    match storage::open_regular(path, false) {
        Ok(mut f) => {
            let mut b = Vec::new();
            (&mut f)
                .take(nbt::MAX_BYTES + 1)
                .read_to_end(&mut b)
                .map_err(|e| Error::io("read servers.dat", path, e))?;
            nbt::read(&b)
        }
        Err(_) if !path.exists() => Ok(nbt::Root {
            name: String::new(),
            value: nbt::Compound(vec![("servers".into(), nbt::Tag::List(10, Vec::new()))]),
            compression: nbt::Compression::None,
        }),
        Err(e) => Err(e),
    }
}
fn entries(root: &nbt::Root) -> Result<&Vec<nbt::Tag>> {
    match root.value.get("servers") {
        Some(nbt::Tag::List(_, v)) => Ok(v),
        None => Err(Error::Invalid("servers.dat has no servers list".into())),
        _ => Err(Error::Invalid("servers.dat: servers is not a list".into())),
    }
}
fn entries_mut(root: &mut nbt::Root) -> Result<&mut Vec<nbt::Tag>> {
    match root.value.get_mut("servers") {
        Some(nbt::Tag::List(t, v)) => {
            if v.is_empty() {
                *t = 10;
            }
            Ok(v)
        }
        _ => Err(Error::Invalid("servers.dat has no servers list".into())),
    }
}
fn to_server(t: &nbt::Tag) -> Option<Server> {
    let nbt::Tag::Compound(c) = t else {
        return None;
    };
    Some(Server {
        name: crate::shader_settings::sanitize(c.string("name").unwrap_or("")),
        address: crate::shader_settings::sanitize(c.string("ip").unwrap_or("")),
        accept_textures: c.int("acceptTextures").map(|v| v != 0),
        has_icon: c.string("icon").is_some_and(|s| !s.is_empty()),
    })
}

pub fn list(store: &InstanceStore, id: &str) -> Result<Vec<Server>> {
    let root = load(&path(store, id)?)?;
    Ok(entries(&root)?.iter().filter_map(to_server).collect())
}

/// Validate a user-supplied server address (`host`, `host:port`, `[v6]`,
/// `[v6]:port`; internationalized names are accepted and converted to
/// their ASCII form only for connections — the list keeps what was typed).
pub fn validate_address(a: &str) -> Result<()> {
    crate::dns::parse_address(a).map(|_| ())
}
fn validate_name(n: &str) -> Result<()> {
    if n.trim().is_empty() || n.chars().count() > 128 || n.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "the server name must be 1–128 printable characters".into(),
        ));
    }
    Ok(())
}

/// Read-modify-write under the operation lock, refused while the game runs.
fn edit<T>(
    store: &InstanceStore,
    id: &str,
    f: impl FnOnce(&mut Vec<nbt::Tag>) -> Result<T>,
) -> Result<T> {
    let file = path(store, id)?;
    let root_dir = store.root().join(id);
    let op = storage::FileLock::acquire(&root_dir.join(".prism-operation.lock"))?;
    let result = (|| {
        let process =
            storage::FileLock::acquire(&root_dir.join(".prism-process.lock")).map_err(|_| {
                Error::Invalid(format!(
                    "{id} is running: the game rewrites servers.dat itself; stop it first"
                ))
            })?;
        let r = (|| {
            let previous = fs::read(&file).ok();
            let mut root = load(&file)?;
            let value = f(entries_mut(&mut root)?)?;
            if entries(&root)?.len() > MAX_SERVERS {
                return Err(Error::Invalid(format!("at most {MAX_SERVERS} servers")));
            }
            let bytes = nbt::write(&root)?;
            if let Some(old) = previous {
                let (p, mut out) =
                    storage::create_unique(&root_dir.join("launcher-backups"), "servers.dat", "")?;
                out.write_all(&old)
                    .map_err(|e| Error::io("back up servers.dat", &p, e))?;
                out.sync_all()
                    .map_err(|e| Error::io("back up servers.dat", &p, e))?;
            }
            let parent = file
                .parent()
                .ok_or(Error::Unsupported("servers.dat without parent"))?;
            storage::ensure_directory(parent)?;
            let mut t = tempfile::NamedTempFile::new_in(parent)
                .map_err(|e| Error::io("write servers.dat", &file, e))?;
            t.write_all(&bytes)
                .map_err(|e| Error::io("write servers.dat", &file, e))?;
            t.as_file()
                .sync_all()
                .map_err(|e| Error::io("sync servers.dat", &file, e))?;
            t.persist(&file)
                .map_err(|e| Error::io("replace servers.dat", &file, e.error))?;
            storage::sync_directory(parent)?;
            Ok(value)
        })();
        process.finish(r)
    })();
    op.finish(result)
}

fn index_of(list: &[nbt::Tag], key: &str) -> Result<usize> {
    if let Ok(n) = key.parse::<usize>()
        && (1..=list.len()).contains(&n)
    {
        return Ok(n - 1);
    }
    let found: Vec<usize> = list
        .iter()
        .enumerate()
        .filter(|(_, t)| to_server(t).is_some_and(|s| s.name == key || s.address == key))
        .map(|(i, _)| i)
        .collect();
    match found.as_slice() {
        [i] => Ok(*i),
        [] => Err(Error::Invalid(format!(
            "no server named {key:?} (use the list number or name)"
        ))),
        _ => Err(Error::Invalid(format!(
            "{key:?} matches several servers; use the list number"
        ))),
    }
}

/// One server by 1-based list number, exact name or exact address.
pub fn find(store: &InstanceStore, id: &str, key: &str) -> Result<Server> {
    let l = list(store, id)?;
    if let Ok(n) = key.parse::<usize>()
        && (1..=l.len()).contains(&n)
    {
        return Ok(l[n - 1].clone());
    }
    let m: Vec<&Server> = l
        .iter()
        .filter(|s| s.name == key || s.address == key)
        .collect();
    match m.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(Error::Invalid(format!(
            "no server {key:?} in {id} (use the list number or name)"
        ))),
        _ => Err(Error::Invalid(format!(
            "{key:?} matches several servers; use the list number"
        ))),
    }
}
pub fn add(store: &InstanceStore, id: &str, name: &str, address: &str) -> Result<Vec<Server>> {
    validate_name(name)?;
    validate_address(address)?;
    edit(store, id, |l| {
        let mut c = nbt::Compound::default();
        c.insert("name", nbt::Tag::String(name.to_owned()));
        c.insert("ip", nbt::Tag::String(address.to_owned()));
        l.push(nbt::Tag::Compound(c));
        Ok(())
    })?;
    list(store, id)
}
pub fn update(
    store: &InstanceStore,
    id: &str,
    key: &str,
    name: Option<&str>,
    address: Option<&str>,
) -> Result<Vec<Server>> {
    if let Some(n) = name {
        validate_name(n)?;
    }
    if let Some(a) = address {
        validate_address(a)?;
    }
    edit(store, id, |l| {
        let i = index_of(l, key)?;
        let nbt::Tag::Compound(c) = &mut l[i] else {
            return Err(Error::Invalid("malformed server entry".into()));
        };
        if let Some(n) = name {
            c.insert("name", nbt::Tag::String(n.to_owned()));
        }
        if let Some(a) = address {
            c.insert("ip", nbt::Tag::String(a.to_owned()));
        }
        Ok(())
    })?;
    list(store, id)
}
pub fn remove(store: &InstanceStore, id: &str, key: &str) -> Result<Vec<Server>> {
    edit(store, id, |l| {
        let i = index_of(l, key)?;
        l.remove(i);
        Ok(())
    })?;
    list(store, id)
}
/// Move an entry to a 1-based position.
pub fn move_to(store: &InstanceStore, id: &str, key: &str, position: usize) -> Result<Vec<Server>> {
    edit(store, id, |l| {
        let i = index_of(l, key)?;
        let t = l.remove(i);
        let p = position.clamp(1, l.len() + 1) - 1;
        l.insert(p, t);
        Ok(())
    })?;
    list(store, id)
}

/// Export as JSON (names and addresses only: no icons or other data).
pub fn export(store: &InstanceStore, id: &str) -> Result<String> {
    serde_json::to_string_pretty(&list(store, id)?)
        .map_err(|_| Error::Unsupported("serialize servers"))
}
/// Import entries from a JSON export or another `servers.dat`; entries
/// whose address is already listed are skipped. Returns how many were added.
pub fn import(store: &InstanceStore, id: &str, source: &Path) -> Result<usize> {
    let mut f = storage::open_regular(source, false)?;
    let mut bytes = Vec::new();
    (&mut f)
        .take(nbt::MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io("read import", source, e))?;
    let incoming: Vec<Server> = match serde_json::from_slice::<Vec<Server>>(&bytes) {
        Ok(v) => v,
        Err(_) => entries(&nbt::read(&bytes)?)?
            .iter()
            .filter_map(to_server)
            .collect(),
    };
    for s in &incoming {
        validate_name(&s.name)?;
        validate_address(&s.address)?;
    }
    edit(store, id, |l| {
        let mut added = 0;
        for s in incoming {
            if l.iter()
                .filter_map(to_server)
                .any(|x| x.address == s.address)
            {
                continue;
            }
            let mut c = nbt::Compound::default();
            c.insert("name", nbt::Tag::String(s.name));
            c.insert("ip", nbt::Tag::String(s.address));
            l.push(nbt::Tag::Compound(c));
            added += 1;
        }
        Ok(added)
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub address: String,
    /// How the address was resolved (SRV target and port, or direct).
    pub endpoint: crate::dns::Endpoint,
    pub version: Option<String>,
    pub protocol: Option<i64>,
    pub players_online: Option<i64>,
    pub players_max: Option<i64>,
    /// Message of the day, formatting codes and control characters removed.
    pub motd: Option<String>,
    pub latency_ms: Option<u64>,
}

fn varint(out: &mut Vec<u8>, mut v: u32) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}
fn packet(id: u8, body: &[u8]) -> Vec<u8> {
    let mut p = vec![id];
    p.extend_from_slice(body);
    let mut out = Vec::new();
    varint(&mut out, p.len() as u32);
    out.extend(p);
    out
}
async fn read_varint(s: &mut (impl AsyncReadExt + Unpin)) -> Result<u32> {
    let mut v = 0u32;
    for i in 0..5 {
        let b = s
            .read_u8()
            .await
            .map_err(|_| Error::Invalid("the server closed the connection".into()))?;
        v |= u32::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(Error::Invalid("malformed status response".into()))
}
fn chat_text(v: &serde_json::Value, out: &mut String, depth: usize) {
    if depth > 16 || out.len() > 4096 {
        return;
    }
    match v {
        serde_json::Value::String(s) => out.push_str(s),
        serde_json::Value::Object(o) => {
            if let Some(serde_json::Value::String(s)) = o.get("text") {
                out.push_str(s);
            }
            if let Some(serde_json::Value::Array(a)) = o.get("extra") {
                for x in a {
                    chat_text(x, out, depth + 1);
                }
            }
        }
        serde_json::Value::Array(a) => {
            for x in a {
                chat_text(x, out, depth + 1);
            }
        }
        _ => {}
    }
}
/// Parse a status JSON document (bounded, sanitized).
pub fn parse_status(address: &str, json: &[u8], latency_ms: Option<u64>) -> Result<Status> {
    let v: serde_json::Value = serde_json::from_slice(json)
        .map_err(|_| Error::Invalid("the status response is not JSON".into()))?;
    let mut motd = String::new();
    if let Some(d) = v.get("description") {
        chat_text(d, &mut motd, 0);
    }
    let motd = crate::shader_settings::sanitize(&motd.replace('\n', " / "));
    Ok(Status {
        address: address.to_owned(),
        endpoint: crate::dns::Endpoint {
            original: address.to_owned(),
            host: String::new(),
            connect_host: String::new(),
            connect_port: 0,
            via_srv: false,
            explicit_port: false,
            note: None,
        },
        version: v
            .pointer("/version/name")
            .and_then(|x| x.as_str())
            .map(crate::shader_settings::sanitize),
        protocol: v
            .pointer("/version/protocol")
            .and_then(serde_json::Value::as_i64),
        players_online: v
            .pointer("/players/online")
            .and_then(serde_json::Value::as_i64),
        players_max: v
            .pointer("/players/max")
            .and_then(serde_json::Value::as_i64),
        motd: (!motd.is_empty()).then(|| motd.chars().take(512).collect()),
        latency_ms,
    })
}

/// Query one server's status (contacts only `address`, plus the system's
/// DNS resolver for its `_minecraft._tcp` SRV record when no port is given).
pub async fn status(address: &str, timeout: Duration, cancel: &Cancellation) -> Result<Status> {
    status_with(address, &crate::dns::system_nameservers(), timeout, cancel).await
}
pub async fn status_with(
    address: &str,
    nameservers: &[std::net::SocketAddr],
    timeout: Duration,
    cancel: &Cancellation,
) -> Result<Status> {
    // The SRV lookup is inside the timed work: the configured timeout bounds
    // the whole check, resolution included (dev.9 review).
    let work = async {
        let endpoint = crate::dns::endpoint_with(address, nameservers, cancel).await?;
        // The handshake carries the host the user configured (ASCII form), as
        // Minecraft's own status ping does; the TCP connection goes to the
        // resolved endpoint.
        let (host, port) = (endpoint.host.clone(), endpoint.connect_port);
        let target = (endpoint.connect_host.clone(), endpoint.connect_port);
        let mut s = tokio::net::TcpStream::connect((target.0.as_str(), target.1))
            .await
            .map_err(|e| Error::Invalid(format!("cannot connect to {address}: {e}")))?;
        let mut hs = Vec::new();
        varint(&mut hs, u32::MAX); // protocol -1: "status query"
        let hb = host.as_bytes();
        varint(&mut hs, hb.len() as u32);
        hs.extend_from_slice(hb);
        hs.extend_from_slice(&port.to_be_bytes());
        varint(&mut hs, 1);
        let mut req = packet(0x00, &hs);
        req.extend(packet(0x00, &[]));
        s.write_all(&req)
            .await
            .map_err(|e| Error::Invalid(format!("{address}: {e}")))?;
        let len = read_varint(&mut s).await? as usize;
        if len == 0 || len > MAX_STATUS_BYTES {
            return Err(Error::Invalid(
                "the status response exceeds the size limit".into(),
            ));
        }
        let mut body = vec![0; len];
        s.read_exact(&mut body)
            .await
            .map_err(|_| Error::Invalid("truncated status response".into()))?;
        let mut cur = std::io::Cursor::new(body);
        let id = read_varint(&mut cur).await?;
        let n = read_varint(&mut cur).await? as usize;
        let start = cur.position() as usize;
        let body = cur.into_inner();
        if id != 0 || start + n > body.len() {
            return Err(Error::Invalid("malformed status response".into()));
        }
        let json = body[start..start + n].to_vec();
        // Latency: ping/pong round trip (optional; some servers close).
        let t = Instant::now();
        let payload = 0x7072_6973_6d00_0001_i64;
        let latency = if s
            .write_all(&packet(0x01, &payload.to_be_bytes()))
            .await
            .is_ok()
        {
            match (
                read_varint(&mut s).await,
                s.read_u8().await,
                s.read_i64().await,
            ) {
                (Ok(9), Ok(1), Ok(p)) if p == payload => Some(t.elapsed().as_millis() as u64),
                _ => None,
            }
        } else {
            None
        };
        let mut st = parse_status(address, &json, latency)?;
        st.endpoint = endpoint.clone();
        Ok(st)
    };
    tokio::select! {
        r = tokio::time::timeout(timeout, work) => r.map_err(|_| Error::Invalid(format!("{address} did not answer within {} s", timeout.as_secs())))?,
        () = cancel.cancelled() => Err(Error::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;
    #[test]
    fn edits_preserve_unknown_fields_and_order() -> R {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("a", None, "1.21.1")?)?;
        let game = t.path().join("i/a/minecraft");
        fs::create_dir_all(&game)?;
        let mut entry = nbt::Compound::default();
        entry.insert("name", nbt::Tag::String("§aHome".into()));
        entry.insert("ip", nbt::Tag::String("home.example:25570".into()));
        entry.insert("icon", nbt::Tag::String("iVBORw0KGgo=".into()));
        entry.insert("acceptTextures", nbt::Tag::Byte(1));
        entry.insert("futureField", nbt::Tag::Long(42));
        let root = nbt::Root {
            name: String::new(),
            value: nbt::Compound(vec![
                (
                    "servers".into(),
                    nbt::Tag::List(10, vec![nbt::Tag::Compound(entry)]),
                ),
                ("rootExtra".into(), nbt::Tag::Int(7)),
            ]),
            compression: nbt::Compression::None,
        };
        fs::write(game.join("servers.dat"), nbt::write(&root)?)?;
        let l = list(&store, "a")?;
        assert_eq!(
            (
                l[0].name.as_str(),
                l[0].address.as_str(),
                l[0].accept_textures,
                l[0].has_icon
            ),
            ("Home", "home.example:25570", Some(true), true),
            "§ codes stripped"
        );
        add(&store, "a", "Local 世界", "192.168.1.20")?;
        add(&store, "a", "V6", "[::1]:25566")?;
        move_to(&store, "a", "V6", 1)?;
        update(&store, "a", "Local 世界", Some("LAN"), None)?;
        let l = list(&store, "a")?;
        assert_eq!(
            l.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["V6", "Home", "LAN"]
        );
        let back = nbt::read(&fs::read(game.join("servers.dat"))?)?;
        assert_eq!(back.value.int("rootExtra"), Some(7));
        let nbt::Tag::List(_, v) = back.value.get("servers").ok_or("servers")? else {
            return Err("list".into());
        };
        let nbt::Tag::Compound(home) = &v[1] else {
            return Err("compound".into());
        };
        assert_eq!(
            (home.int("futureField"), home.string("icon")),
            (Some(42), Some("iVBORw0KGgo=")),
            "unknown fields kept"
        );
        assert!(
            fs::read_dir(t.path().join("i/a/launcher-backups"))?.count() >= 4,
            "previous file kept per write"
        );
        remove(&store, "a", "2")?;
        assert_eq!(list(&store, "a")?.len(), 2);
        for bad in ["", "a b", "x:99999", "h/x", "user@h"] {
            assert!(add(&store, "a", "n", bad).is_err(), "{bad}");
        }
        // Export / import round trip skips existing addresses.
        let json = export(&store, "a")?;
        fs::write(t.path().join("s.json"), &json)?;
        assert_eq!(import(&store, "a", &t.path().join("s.json"))?, 0);
        let running = storage::FileLock::acquire(&t.path().join("i/a/.prism-process.lock"))?;
        assert!(
            add(&store, "a", "x", "x.example").is_err(),
            "refused while running"
        );
        running.finish(Ok(()))?;
        Ok(())
    }
    #[test]
    fn status_against_a_local_stand_in_server() -> R {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let port = listener.local_addr()?.port();
            tokio::spawn(async move {
                if let Ok((mut s, _)) = listener.accept().await {
                    // handshake + status request
                    for _ in 0..2 {
                        let Ok(n) = read_varint(&mut s).await else { return };
                        let mut b = vec![0; n as usize];
                        if s.read_exact(&mut b).await.is_err() {
                            return;
                        }
                    }
                    let json = br#"{"version":{"name":"1.21.1","protocol":767},"players":{"max":20,"online":3},"description":{"text":"\u00a7aHello","extra":[{"text":" \u001b[31mworld"}]}}"#;
                    let mut body = Vec::new();
                    varint(&mut body, json.len() as u32);
                    body.extend_from_slice(json);
                    let _ = s.write_all(&packet(0, &body)).await;
                    let mut ping = [0u8; 10];
                    if s.read_exact(&mut ping).await.is_ok() {
                        let _ = s.write_all(&ping).await;
                    }
                }
            });
            let st = status(&format!("127.0.0.1:{port}"), Duration::from_secs(3), &Cancellation::default()).await?;
            assert_eq!((st.version.as_deref(), st.players_online, st.players_max), (Some("1.21.1"), Some(3), Some(20)));
            assert_eq!(st.motd.as_deref(), Some("Hello [31mworld"), "formatting and ESC removed");
            assert!(st.latency_ms.is_some());
            // A silent server times out; a closed port fails cleanly.
            let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let sp = silent.local_addr()?.port();
            let e = status(&format!("127.0.0.1:{sp}"), Duration::from_millis(300), &Cancellation::default()).await.err().ok_or("timeout")?;
            assert!(e.to_string().contains("did not answer"), "{e}");
            drop(silent);
            Ok::<_, Box<dyn std::error::Error>>(())
        })?;
        // Oversized or hostile JSON is bounded.
        assert!(parse_status("x", b"not json", None).is_err());
        let deep = format!(
            "{{\"description\":{}\"x\"{}}}",
            "[".repeat(100),
            "]".repeat(100)
        );
        assert!(parse_status("x", deep.as_bytes(), None).is_ok());
        Ok(())
    }
}

#[cfg(test)]
mod srv_tests {
    use super::*;
    /// An address without a port follows its `_minecraft._tcp` SRV record to
    /// the target host and port; the handshake keeps the configured host.
    #[test]
    fn status_follows_srv_and_keeps_the_original_host()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async {
            let game = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let port = game.local_addr()?.port();
            let dns = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
            let ns = dns.local_addr()?;
            tokio::spawn(async move {
                let mut buf = [0u8; 512];
                if let Ok((_, from)) = dns.recv_from(&mut buf).await {
                    let id = u16::from_be_bytes([buf[0], buf[1]]);
                    let r = crate::dns::tests::response(id, "_minecraft._tcp.play.example.org", 0, false, &[(0, 1, port, "127.0.0.1")]);
                    let _ = dns.send_to(&r, from).await;
                }
            });
            let seen = tokio::spawn(async move {
                let (mut s, _) = game.accept().await.ok()?;
                let n = read_varint(&mut s).await.ok()? as usize;
                let mut hs = vec![0; n];
                s.read_exact(&mut hs).await.ok()?;
                let n2 = read_varint(&mut s).await.ok()? as usize;
                let mut req = vec![0; n2];
                s.read_exact(&mut req).await.ok()?;
                let json = br#"{"version":{"name":"x","protocol":1},"players":{"max":1,"online":0},"description":"srv"}"#;
                let mut body = Vec::new();
                varint(&mut body, json.len() as u32);
                body.extend_from_slice(json);
                s.write_all(&packet(0, &body)).await.ok()?;
                Some(String::from_utf8_lossy(&hs).into_owned())
            });
            let st = status_with("play.example.org", &[ns], Duration::from_secs(3), &Cancellation::default()).await?;
            assert!(st.endpoint.via_srv && st.endpoint.connect_port == port && st.endpoint.original == "play.example.org");
            assert_eq!(st.motd.as_deref(), Some("srv"));
            let hs = seen.await?.ok_or("handshake")?;
            assert!(hs.contains("play.example.org"), "handshake keeps the configured host: {hs:?}");
            Ok::<_, Box<dyn std::error::Error>>(())
        })
    }
}
