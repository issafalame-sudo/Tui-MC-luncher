//! Minimal, bounded NBT (Named Binary Tag) reader and writer for
//! `level.dat` (gzip) and `servers.dat` (uncompressed).
//!
//! The whole tree is kept, in file order, so unknown fields survive a
//! read-modify-write unchanged. Strings use Java's modified UTF-8; invalid
//! encodings are refused rather than rewritten lossily. Limits bound depth,
//! decompressed size, element counts and total nodes.
use crate::{Error, Result};
use std::io::Read;

/// Nesting bound. The game allows 512, but a recursive parser at that depth
/// can overflow a thread stack (measured: 2 MiB test threads overflow), and
/// `level.dat`/`servers.dat` nest about ten levels. Deeper files are refused.
pub const MAX_DEPTH: usize = 64;
/// Decompressed size bound for files this launcher reads (level.dat and
/// servers.dat are kilobytes; 32 MiB leaves ample room).
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_NODES: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    /// Element type id (kept for empty lists) and elements.
    List(u8, Vec<Tag>),
    Compound(Compound),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

/// Ordered compound (file order preserved).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compound(pub Vec<(String, Tag)>);

impl Compound {
    pub fn get(&self, key: &str) -> Option<&Tag> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Tag> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    /// Replace in place (keeping position) or append.
    pub fn insert(&mut self, key: &str, tag: Tag) {
        match self.get_mut(key) {
            Some(v) => *v = tag,
            None => self.0.push((key.to_owned(), tag)),
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Tag> {
        let i = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(i).1)
    }
    pub fn compound(&self, key: &str) -> Option<&Compound> {
        match self.get(key)? {
            Tag::Compound(c) => Some(c),
            _ => None,
        }
    }
    pub fn string(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Tag::String(s) => Some(s),
            _ => None,
        }
    }
    /// Any integer tag, widened.
    pub fn int(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Tag::Byte(v) => Some(i64::from(*v)),
            Tag::Short(v) => Some(i64::from(*v)),
            Tag::Int(v) => Some(i64::from(*v)),
            Tag::Long(v) => Some(*v),
            _ => None,
        }
    }
}

impl Tag {
    fn id(&self) -> u8 {
        match self {
            Tag::Byte(_) => 1,
            Tag::Short(_) => 2,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Float(_) => 5,
            Tag::Double(_) => 6,
            Tag::ByteArray(_) => 7,
            Tag::String(_) => 8,
            Tag::List(..) => 9,
            Tag::Compound(_) => 10,
            Tag::IntArray(_) => 11,
            Tag::LongArray(_) => 12,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    None,
    Gzip,
    Zlib,
}

/// A named root compound (the file's top-level tag).
#[derive(Debug, Clone, PartialEq)]
pub struct Root {
    pub name: String,
    pub value: Compound,
    pub compression: Compression,
}

fn invalid(what: &str) -> Error {
    Error::Invalid(format!("invalid NBT: {what}"))
}

/// Decompress (detected from the header) with a size bound.
fn inflate(bytes: &[u8]) -> Result<(Vec<u8>, Compression)> {
    let (mut reader, kind): (Box<dyn Read + '_>, Compression) = match bytes {
        [0x1f, 0x8b, ..] => (
            Box::new(flate2::read::GzDecoder::new(bytes)),
            Compression::Gzip,
        ),
        [0x78, b, ..] if (u16::from(0x78u8) << 8 | u16::from(*b)) % 31 == 0 => (
            Box::new(flate2::read::ZlibDecoder::new(bytes)),
            Compression::Zlib,
        ),
        _ => {
            if bytes.len() as u64 > MAX_BYTES {
                return Err(invalid("file exceeds the size limit"));
            }
            return Ok((bytes.to_vec(), Compression::None));
        }
    };
    let mut out = Vec::new();
    (&mut reader)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|_| invalid("corrupt compressed data"))?;
    if out.len() as u64 > MAX_BYTES {
        return Err(invalid(
            "decompressed data exceeds the size limit (possible bomb)",
        ));
    }
    Ok((out, kind))
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    nodes: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.data.len())
            .ok_or_else(|| invalid("truncated"))?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut a = [0; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }
    fn len(&mut self, elem: usize) -> Result<usize> {
        let n = i32::from_be_bytes(self.arr()?);
        let n = usize::try_from(n).map_err(|_| invalid("negative length"))?;
        // Every element needs at least `elem` bytes: refuse impossible sizes
        // before allocating.
        if n.saturating_mul(elem.max(1)) > self.data.len() - self.pos {
            return Err(invalid("length exceeds the data"));
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<String> {
        let n = usize::from(u16::from_be_bytes(self.arr()?));
        decode_mutf8(self.take(n)?)
    }
    fn payload(&mut self, id: u8, depth: usize) -> Result<Tag> {
        if depth > MAX_DEPTH {
            return Err(invalid("nesting exceeds the depth limit"));
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(invalid("too many elements"));
        }
        Ok(match id {
            1 => Tag::Byte(i8::from_be_bytes(self.arr()?)),
            2 => Tag::Short(i16::from_be_bytes(self.arr()?)),
            3 => Tag::Int(i32::from_be_bytes(self.arr()?)),
            4 => Tag::Long(i64::from_be_bytes(self.arr()?)),
            5 => Tag::Float(f32::from_be_bytes(self.arr()?)),
            6 => Tag::Double(f64::from_be_bytes(self.arr()?)),
            7 => {
                let n = self.len(1)?;
                Tag::ByteArray(
                    self.take(n)?
                        .iter()
                        .map(|b| i8::from_be_bytes([*b]))
                        .collect(),
                )
            }
            8 => Tag::String(self.string()?),
            9 => {
                let elem = self.u8()?;
                let n = self.len(1)?;
                if elem == 0 && n > 0 {
                    return Err(invalid("non-empty list of End tags"));
                }
                if elem > 12 {
                    return Err(invalid("unknown tag type"));
                }
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(self.payload(elem, depth + 1)?);
                }
                Tag::List(elem, v)
            }
            10 => Tag::Compound(self.compound(depth + 1)?),
            11 => {
                let n = self.len(4)?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(i32::from_be_bytes(self.arr()?));
                }
                Tag::IntArray(v)
            }
            12 => {
                let n = self.len(8)?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(i64::from_be_bytes(self.arr()?));
                }
                Tag::LongArray(v)
            }
            _ => return Err(invalid("unknown tag type")),
        })
    }
    fn compound(&mut self, depth: usize) -> Result<Compound> {
        if depth > MAX_DEPTH {
            return Err(invalid("nesting exceeds the depth limit"));
        }
        let mut c = Compound::default();
        loop {
            let id = self.u8()?;
            if id == 0 {
                return Ok(c);
            }
            let name = self.string()?;
            let tag = self.payload(id, depth)?;
            c.0.push((name, tag));
        }
    }
}

/// Parse a file's bytes (compression detected).
pub fn read(bytes: &[u8]) -> Result<Root> {
    let (data, compression) = inflate(bytes)?;
    let mut r = Reader {
        data: &data,
        pos: 0,
        nodes: 0,
    };
    if r.u8()? != 10 {
        return Err(invalid("the root is not a compound"));
    }
    let name = r.string()?;
    let value = r.compound(1)?;
    Ok(Root {
        name,
        value,
        compression,
    })
}

fn put_string(out: &mut Vec<u8>, s: &str) -> Result<()> {
    let b = encode_mutf8(s);
    let n = u16::try_from(b.len()).map_err(|_| invalid("string longer than 65535 bytes"))?;
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&b);
    Ok(())
}
fn put_len(out: &mut Vec<u8>, n: usize) -> Result<()> {
    out.extend_from_slice(
        &i32::try_from(n)
            .map_err(|_| invalid("too many elements"))?
            .to_be_bytes(),
    );
    Ok(())
}
fn put_payload(out: &mut Vec<u8>, tag: &Tag) -> Result<()> {
    match tag {
        Tag::Byte(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::ByteArray(v) => {
            put_len(out, v.len())?;
            out.extend(v.iter().map(|b| b.to_be_bytes()[0]));
        }
        Tag::String(s) => put_string(out, s)?,
        Tag::List(elem, v) => {
            if v.iter().any(|t| t.id() != *elem) {
                return Err(invalid("mixed list element types"));
            }
            out.push(*elem);
            put_len(out, v.len())?;
            for t in v {
                put_payload(out, t)?;
            }
        }
        Tag::Compound(c) => put_compound(out, c)?,
        Tag::IntArray(v) => {
            put_len(out, v.len())?;
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
        Tag::LongArray(v) => {
            put_len(out, v.len())?;
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
    }
    Ok(())
}
fn put_compound(out: &mut Vec<u8>, c: &Compound) -> Result<()> {
    for (k, v) in &c.0 {
        out.push(v.id());
        put_string(out, k)?;
        put_payload(out, v)?;
    }
    out.push(0);
    Ok(())
}

/// Serialize with the root's compression.
pub fn write(root: &Root) -> Result<Vec<u8>> {
    let mut raw = vec![10];
    put_string(&mut raw, &root.name)?;
    put_compound(&mut raw, &root.value)?;
    Ok(match root.compression {
        Compression::None => raw,
        Compression::Gzip => {
            use std::io::Write;
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(&raw)
                .map_err(|_| invalid("compression failed"))?;
            e.finish().map_err(|_| invalid("compression failed"))?
        }
        Compression::Zlib => {
            use std::io::Write;
            let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(&raw)
                .map_err(|_| invalid("compression failed"))?;
            e.finish().map_err(|_| invalid("compression failed"))?
        }
    })
}

/// Java modified UTF-8 → String (NUL as C0 80, supplementary characters as
/// surrogate pairs). Invalid sequences are refused.
pub fn decode_mutf8(b: &[u8]) -> Result<String> {
    if b.iter().all(|c| *c != 0 && *c < 0x80) {
        return std::str::from_utf8(b)
            .map(str::to_owned)
            .map_err(|_| invalid("string encoding"));
    }
    let mut units: Vec<u16> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let bad = || invalid("modified UTF-8 string");
        if c & 0x80 == 0 {
            if c == 0 {
                return Err(bad());
            }
            units.push(u16::from(c));
            i += 1;
        } else if c & 0xe0 == 0xc0 {
            let d = *b.get(i + 1).ok_or_else(bad)?;
            if d & 0xc0 != 0x80 {
                return Err(bad());
            }
            units.push((u16::from(c & 0x1f) << 6) | u16::from(d & 0x3f));
            i += 2;
        } else if c & 0xf0 == 0xe0 {
            let d = *b.get(i + 1).ok_or_else(bad)?;
            let e = *b.get(i + 2).ok_or_else(bad)?;
            if d & 0xc0 != 0x80 || e & 0xc0 != 0x80 {
                return Err(bad());
            }
            units.push(
                (u16::from(c & 0x0f) << 12) | (u16::from(d & 0x3f) << 6) | u16::from(e & 0x3f),
            );
            i += 3;
        } else {
            return Err(bad());
        }
    }
    String::from_utf16(&units).map_err(|_| invalid("unpaired surrogate in string"))
}
pub fn encode_mutf8(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for u in s.encode_utf16() {
        match u {
            0x0001..=0x007f => out.push(u as u8),
            0x0000 | 0x0080..=0x07ff => {
                out.push(0xc0 | ((u >> 6) as u8 & 0x1f));
                out.push(0x80 | (u as u8 & 0x3f));
            }
            _ => {
                out.push(0xe0 | ((u >> 12) as u8 & 0x0f));
                out.push(0x80 | ((u >> 6) as u8 & 0x3f));
                out.push(0x80 | (u as u8 & 0x3f));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Root {
        let mut inner = Compound::default();
        inner.insert(
            "LevelName",
            Tag::String("Wörld 世界 \u{1F600} \0end".into()),
        );
        inner.insert("GameType", Tag::Int(1));
        inner.insert("LastPlayed", Tag::Long(1_700_000_000_000));
        inner.insert("hardcore", Tag::Byte(0));
        inner.insert(
            "Unknown",
            Tag::List(
                10,
                vec![Tag::Compound(Compound(vec![(
                    "x".into(),
                    Tag::Double(1.5),
                )]))],
            ),
        );
        inner.insert("Empty", Tag::List(0, vec![]));
        inner.insert("Bytes", Tag::ByteArray(vec![-1, 0, 1]));
        inner.insert("Ints", Tag::IntArray(vec![i32::MIN, 7]));
        inner.insert("Longs", Tag::LongArray(vec![i64::MAX]));
        inner.insert("F", Tag::Float(0.25));
        inner.insert("S", Tag::Short(-3));
        Root {
            name: String::new(),
            value: Compound(vec![("Data".into(), Tag::Compound(inner))]),
            compression: Compression::Gzip,
        }
    }
    #[test]
    fn round_trips_every_tag_type_and_compression() -> Result<()> {
        for c in [Compression::None, Compression::Gzip, Compression::Zlib] {
            let mut r = sample();
            r.compression = c;
            let bytes = write(&r)?;
            let back = read(&bytes)?;
            assert_eq!(back, r);
            // Byte-exact for the uncompressed payload.
            let mut raw = r.clone();
            raw.compression = Compression::None;
            let mut back_raw = back;
            back_raw.compression = Compression::None;
            assert_eq!(write(&raw)?, write(&back_raw)?);
        }
        assert_eq!(encode_mutf8("\0"), [0xc0, 0x80]);
        assert_eq!(
            encode_mutf8("\u{1F600}").len(),
            6,
            "surrogate pairs, 3 bytes each"
        );
        Ok(())
    }
    #[test]
    fn hostile_inputs_are_refused_without_large_allocations() {
        // Huge declared array length with no data.
        let mut b = vec![10, 0, 0, 7, 0, 1, b'a'];
        b.extend_from_slice(&i32::MAX.to_be_bytes());
        assert!(read(&b).is_err());
        // Negative length, unknown type, truncated, non-compound root.
        let mut n = vec![10, 0, 0, 11, 0, 1, b'a'];
        n.extend_from_slice(&(-1i32).to_be_bytes());
        assert!(read(&n).is_err());
        assert!(read(&[10, 0, 0, 13, 0, 1, b'a', 0]).is_err());
        assert!(read(&[10, 0, 0, 8, 0]).is_err());
        assert!(read(&[8, 0, 0]).is_err());
        assert!(read(&[]).is_err());
        // Deep nesting (also the stack-overflow guard: 100k levels).
        let mut deep = vec![10, 0, 0];
        for _ in 0..100_000 {
            deep.extend_from_slice(&[10, 0, 1, b'a']);
        }
        deep.extend(std::iter::repeat_n(0, 100_002));
        assert!(read(&deep).is_err());
        let mut ok = vec![10, 0, 0];
        for _ in 0..(MAX_DEPTH - 2) {
            ok.extend_from_slice(&[10, 0, 1, b'a']);
        }
        ok.extend(std::iter::repeat_n(0, MAX_DEPTH - 1));
        assert!(read(&ok).is_ok(), "within the limit");
        // Invalid modified UTF-8 (raw NUL, 4-byte form, lone surrogate).
        assert!(decode_mutf8(&[0]).is_err());
        assert!(decode_mutf8(&[0xf0, 0x9f, 0x98, 0x80]).is_err());
        assert!(decode_mutf8(&[0xed, 0xa0, 0x80]).is_err());
        // A gzip bomb: 33 MiB of zeros (just over the limit) in a tiny file.
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let zeros = vec![0u8; 1 << 20];
        for _ in 0..33 {
            let _ = e.write_all(&zeros);
        }
        let bomb = e.finish().unwrap_or_default();
        assert!(bomb.len() < 1 << 20);
        assert!(
            read(&bomb)
                .err()
                .is_some_and(|e| e.to_string().contains("limit"))
        );
    }
}
