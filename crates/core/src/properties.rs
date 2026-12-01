//! `java.util.Properties` text format: parsing with Java's exact rules
//! (logical lines, continuations, `=`/`:`/whitespace separators, escapes) and
//! line-preserving edits, so unknown entries and comments survive rewrites.
//! Output is ASCII with `\uXXXX` escapes, which `Properties.load` reads in
//! both its ISO-8859-1 (stream) and UTF-8 (reader) modes.

/// Decode bytes the way `Properties.load(InputStream)` does.
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Encode for `Properties.load(InputStream)`: chars ≤ U+00FF become one
/// byte (so Latin-1 input round-trips byte-for-byte), others `\uXXXX`.
pub fn to_latin1(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match u8::try_from(u32::from(c)) {
            Ok(b) => out.push(b),
            Err(_) => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.extend_from_slice(format!("\\u{unit:04X}").as_bytes());
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: String,
    /// 1-based physical line where the entry starts.
    pub line: usize,
}

/// Split into logical lines: `(first physical line number, text)`.
fn logical_lines(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for (i, raw) in text.split('\n').enumerate() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let line = if current.is_some() {
            raw.trim_start_matches([' ', '\t', '\x0c'])
        } else {
            raw
        };
        if current.is_none() {
            let t = line.trim_start_matches([' ', '\t', '\x0c']);
            if t.is_empty() || t.starts_with('#') || t.starts_with('!') {
                continue;
            }
        }
        let trailing = line.chars().rev().take_while(|&c| c == '\\').count();
        let (body, continues) = if trailing % 2 == 1 {
            (&line[..line.len() - 1], true)
        } else {
            (line, false)
        };
        let entry = current.get_or_insert_with(|| (i + 1, String::new()));
        entry.1.push_str(body);
        if !continues && let Some(done) = current.take() {
            out.push(done);
        }
    }
    if let Some(done) = current.take() {
        out.push(done);
    }
    out
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\x0c'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(ch) if hex.len() == 4 => out.push(ch),
                    // Java throws; we keep the raw text rather than guess.
                    _ => {
                        out.push_str("\\u");
                        out.push_str(&hex);
                    }
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn split_entry(line: &str) -> (String, String) {
    let line = line.trim_start_matches([' ', '\t', '\x0c']);
    let bytes: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut escaped = false;
    while i < bytes.len() {
        let c = bytes[i];
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '=' || c == ':' || c == ' ' || c == '\t' || c == '\x0c' {
            break;
        }
        i += 1;
    }
    let key: String = bytes[..i].iter().collect();
    let mut j = i;
    while j < bytes.len() && matches!(bytes[j], ' ' | '\t' | '\x0c') {
        j += 1;
    }
    if j < bytes.len() && (bytes[j] == '=' || bytes[j] == ':') {
        j += 1;
        while j < bytes.len() && matches!(bytes[j], ' ' | '\t' | '\x0c') {
            j += 1;
        }
    }
    let value: String = bytes[j..].iter().collect();
    (unescape(&key), unescape(&value))
}

/// All entries in file order (duplicates kept; Java's last one wins).
pub fn parse(text: &str) -> Vec<Entry> {
    logical_lines(text)
        .into_iter()
        .map(|(line, l)| {
            let (key, value) = split_entry(&l);
            Entry { key, value, line }
        })
        .collect()
}

/// Effective map (last definition wins), preserving first-seen key order.
pub fn effective(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for e in parse(text) {
        match out.iter_mut().find(|(k, _)| *k == e.key) {
            Some(slot) => slot.1 = e.value,
            None => out.push((e.key, e.value)),
        }
    }
    out
}

fn escape(text: &str, key: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.chars().enumerate() {
        match c {
            ' ' if key || i == 0 => out.push_str("\\ "),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            '=' | ':' | '#' | '!' => {
                out.push('\\');
                out.push(c);
            }
            c if (' '..='~').contains(&c) => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04X}"));
                }
            }
        }
    }
    out
}
pub fn format_entry(key: &str, value: &str) -> String {
    format!("{}={}", escape(key, true), escape(value, false))
}

/// Line-preserving editor. Replaces every physical line of an edited entry
/// with one `key=value` line; untouched lines are kept byte-for-byte.
#[derive(Debug, Clone)]
pub struct Document {
    lines: Vec<String>,
}
impl Document {
    pub fn new(text: &str) -> Self {
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        Self { lines }
    }
    fn spans(&self) -> Vec<(String, usize, usize)> {
        // (key, first index, last index) for each logical entry.
        let text = self.lines.join("\n");
        let entries = parse(&text);
        let mut spans = Vec::new();
        for (n, e) in entries.iter().enumerate() {
            let start = e.line - 1;
            let mut end = start;
            // Extend over continuation lines.
            while end < self.lines.len() {
                let l = self.lines[end]
                    .strip_suffix('\r')
                    .unwrap_or(&self.lines[end]);
                let trailing = l.chars().rev().take_while(|&c| c == '\\').count();
                if trailing % 2 == 1 && end + 1 < self.lines.len() {
                    end += 1;
                } else {
                    break;
                }
            }
            let _ = n;
            spans.push((e.key.clone(), start, end));
        }
        spans
    }
    pub fn get(&self, key: &str) -> Option<String> {
        parse(&self.lines.join("\n"))
            .into_iter()
            .rev()
            .find(|e| e.key == key)
            .map(|e| e.value)
    }
    /// Set `key`; the last definition is rewritten and earlier duplicates are
    /// removed so the effective value is unambiguous. New keys are appended.
    pub fn set(&mut self, key: &str, value: &str) {
        let spans: Vec<_> = self.spans().into_iter().filter(|s| s.0 == key).collect();
        let line = format_entry(key, value);
        match spans.split_last() {
            None => self.lines.push(line),
            Some((last, earlier)) => {
                self.lines.splice(last.1..=last.2, [line]);
                for s in earlier.iter().rev() {
                    self.lines.drain(s.1..=s.2);
                }
            }
        }
    }
    pub fn remove(&mut self, key: &str) -> bool {
        let spans: Vec<_> = self.spans().into_iter().filter(|s| s.0 == key).collect();
        for s in spans.iter().rev() {
            self.lines.drain(s.1..=s.2);
        }
        !spans.is_empty()
    }
    pub fn render(&self) -> String {
        let mut out = self.lines.join("\n");
        out.push('\n');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latin1_files_round_trip_byte_for_byte() {
        let original = b"# caf\xe9 r\xe9glage\nkeep=\xe9\n".to_vec();
        let mut d = Document::new(&latin1(&original));
        d.set("NEW", "1");
        let out = to_latin1(&d.render());
        assert!(
            out.starts_with(&original),
            "untouched lines keep their bytes"
        );
        assert_eq!(to_latin1("\u{4e16}"), b"\\u4E16");
    }
    #[test]
    fn java_parsing_rules() {
        let text = "# c\n! c\n  a = 1\nb:2\nc 3\nd\\=e=f\nlong=one \\\n    two\\\n three\nu=\\u00e9\\t\nempty=\nkey\\ space=v\nlast=x\nlast=y\n";
        let m = effective(text);
        let get = |k: &str| m.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str());
        assert_eq!(get("a"), Some("1"));
        assert_eq!(get("b"), Some("2"));
        assert_eq!(get("c"), Some("3"));
        assert_eq!(get("d=e"), Some("f"));
        assert_eq!(get("long"), Some("one twothree"));
        assert_eq!(get("u"), Some("é\t"));
        assert_eq!(get("empty"), Some(""));
        assert_eq!(get("key space"), Some("v"));
        assert_eq!(get("last"), Some("y"));
    }
    #[test]
    fn edits_preserve_unknown_lines_and_round_trip() {
        let text =
            "#header\nkeep=me\nshaderPack=Old.zip\n# note\nmulti=a \\\n  b\nshaderPack=Dup.zip\n";
        let mut d = Document::new(text);
        d.set("shaderPack", "Néw pack: v2.zip");
        d.set("enableShaders", "true");
        assert!(d.remove("multi"));
        let out = d.render();
        assert!(out.starts_with("#header\nkeep=me\n# note\n"), "{out}");
        assert_eq!(
            effective(&out),
            vec![
                ("keep".into(), "me".into()),
                ("shaderPack".into(), "Néw pack: v2.zip".into()),
                ("enableShaders".into(), "true".into())
            ]
        );
        assert!(out.is_ascii());
    }
}
