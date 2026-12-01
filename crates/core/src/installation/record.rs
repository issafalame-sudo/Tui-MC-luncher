//! On-disk installation record encoding.
//!
//! Schema 1 (dev.4/dev.5) stored every file as an absolute path plus a full
//! URL: ~3.7 MB for Minecraft 26.3 with its rollback generation. Schema 2
//! keeps the in-memory model unchanged and compacts only the file lists:
//! * asset objects become `[sha1, size]` — their path
//!   (`<assets>/objects/xx/<sha1>`) and URL
//!   (`https://resources.download.minecraft.net/xx/<sha1>`) are derived;
//! * other files are `[root, relative path, url, sha1, size]` with root 0 =
//!   absolute, 1 = the shared data directory, 2 = the instance directory.
//!
//! Readers accept both schemas; writers always emit schema 2. Integrity data
//! (SHA-1 and size of every file) is unchanged. A dev.5 binary refuses a
//! schema-2 record ("unsupported installation record schema") instead of
//! misreading it; see KNOWN_ISSUES for the downgrade procedure.
use super::Installation;
use crate::{
    Error, Result,
    downloads::Artifact,
    files,
    loaders::ResolvedLoader,
    minecraft::{VersionMetadata, safe_relative_path},
    vanilla::{LocalFile, Prepared},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 2;
const ASSET_HOST: &str = "https://resources.download.minecraft.net/";

#[derive(Deserialize, Default)]
struct Compact {
    roots: Vec<PathBuf>,
    assets: Vec<(String, u64)>,
    files: Vec<(u8, String, String, String, u64)>,
}

fn roots(p: &Prepared) -> Vec<PathBuf> {
    let shared = p
        .assets_root
        .parent()
        .map(Path::to_owned)
        .unwrap_or_default();
    let instance = p
        .game_directory
        .parent()
        .map(Path::to_owned)
        .unwrap_or_default();
    vec![shared, instance]
}
fn asset(f: &LocalFile, assets_root: &Path) -> bool {
    let h = &f.artifact.sha1;
    let Some(prefix) = h.get(..2).filter(|_| h.len() == 40 && h.is_ascii()) else {
        return false;
    };
    f.artifact.url == format!("{ASSET_HOST}{prefix}/{h}")
        && f.path == assets_root.join("objects").join(prefix).join(h)
}
/// Borrowing view serialized as a [`Compact`] document: no copy of the file
/// list is built (commit holds two generations already).
struct CompactView<'a> {
    list: &'a [LocalFile],
    prepared: &'a Prepared,
}
impl Serialize for CompactView<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::{Error as _, SerializeSeq, SerializeStruct};
        struct Assets<'a>(&'a CompactView<'a>);
        impl Serialize for Assets<'_> {
            fn serialize<S: serde::Serializer>(
                &self,
                s: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                let mut seq = s.serialize_seq(None)?;
                for f in self
                    .0
                    .list
                    .iter()
                    .filter(|f| asset(f, &self.0.prepared.assets_root))
                {
                    seq.serialize_element(&(&f.artifact.sha1, f.artifact.size))?;
                }
                seq.end()
            }
        }
        struct Others<'a>(&'a CompactView<'a>, &'a [PathBuf]);
        impl Serialize for Others<'_> {
            fn serialize<S: serde::Serializer>(
                &self,
                s: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                let mut seq = s.serialize_seq(None)?;
                for f in self
                    .0
                    .list
                    .iter()
                    .filter(|f| !asset(f, &self.0.prepared.assets_root))
                {
                    let (root, rel) = self
                        .1
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| !r.as_os_str().is_empty())
                        .find_map(|(i, r)| {
                            f.path.strip_prefix(r).ok().map(|rel| (i as u8 + 1, rel))
                        })
                        .unwrap_or((0, f.path.as_path()));
                    let rel = rel
                        .to_str()
                        .ok_or_else(|| S::Error::custom("non-UTF-8 path"))?;
                    seq.serialize_element(&(
                        root,
                        rel,
                        &f.artifact.url,
                        &f.artifact.sha1,
                        f.artifact.size,
                    ))?;
                }
                seq.end()
            }
        }
        let roots = roots(self.prepared);
        let mut st = serializer.serialize_struct("Compact", 3)?;
        st.serialize_field("roots", &roots)?;
        st.serialize_field("assets", &Assets(self))?;
        st.serialize_field("files", &Others(self, &roots))?;
        st.end()
    }
}
fn decode(c: Compact, assets_root: &Path) -> Result<Vec<LocalFile>> {
    let mut out = Vec::with_capacity(c.files.len() + c.assets.len());
    for (root, rel, url, sha1, size) in c.files {
        let path = match root {
            0 => PathBuf::from(rel),
            r => c
                .roots
                .get(usize::from(r) - 1)
                .ok_or(Error::Unsupported(
                    "installation record root index out of range",
                ))?
                .join(safe_relative_path(&rel)?),
        };
        out.push(LocalFile {
            path,
            artifact: Artifact { url, sha1, size },
        });
    }
    for (sha1, size) in c.assets {
        crate::downloads::validate_sha1(&sha1)?;
        out.push(LocalFile {
            path: assets_root.join("objects").join(&sha1[..2]).join(&sha1),
            artifact: Artifact {
                url: format!("{ASSET_HOST}{}/{sha1}", &sha1[..2]),
                sha1,
                size,
            },
        });
    }
    Ok(out)
}

#[derive(Serialize)]
struct PreparedRef<'a> {
    schema: u32,
    instance_id: &'a str,
    game_directory: &'a Path,
    metadata: &'a VersionMetadata,
    classpath: &'a [PathBuf],
    natives_directory: &'a Path,
    assets_root: &'a Path,
    legacy_assets: &'a Path,
    logging_file: &'a Option<PathBuf>,
    files: CompactView<'a>,
    native_files: CompactView<'a>,
}
#[derive(Serialize)]
struct StoredRef<'a> {
    schema: u32,
    loader: &'a Option<ResolvedLoader>,
    prepared: PreparedRef<'a>,
    previous: Option<PreviousRef<'a>>,
}
/// The rollback generation: re-encoded from memory, or carried forward
/// verbatim from the existing schema-2 record (no decoding at commit).
enum PreviousRef<'a> {
    Typed(Box<StoredRef<'a>>),
    Raw(&'a RawGeneration),
}
impl Serialize for PreviousRef<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        match self {
            Self::Typed(t) => t.serialize(s),
            Self::Raw(r) => {
                let mut st = s.serialize_struct("StoredRef", 4)?;
                st.serialize_field("schema", &SCHEMA)?;
                st.serialize_field("loader", &r.loader)?;
                st.serialize_field("prepared", &r.prepared)?;
                st.serialize_field("previous", &Option::<()>::None)?;
                st.end()
            }
        }
    }
}

/// The current generation of a schema-2 record, kept as raw JSON.
pub struct RawGeneration {
    loader: Box<serde_json::value::RawValue>,
    prepared: Box<serde_json::value::RawValue>,
    /// Needed by native-generation pruning.
    pub natives_directory: PathBuf,
}
pub enum RawRead {
    Missing,
    /// A schema-1 record: decode it (one-time migration).
    Legacy,
    Raw(RawGeneration),
}
pub fn read_raw_current(path: &Path) -> Result<RawRead> {
    #[derive(Deserialize)]
    struct Raw {
        schema: u32,
        loader: Box<serde_json::value::RawValue>,
        prepared: Box<serde_json::value::RawValue>,
    }
    #[derive(Deserialize)]
    struct Natives {
        natives_directory: PathBuf,
    }
    match schema(path)? {
        None => Ok(RawRead::Missing),
        Some(1) => Ok(RawRead::Legacy),
        Some(SCHEMA) => {
            let r: Raw = files::read_json(path)?;
            debug_assert_eq!(r.schema, SCHEMA);
            let n: Natives = serde_json::from_str(r.prepared.get())
                .map_err(|_| Error::Unsupported("installation record lacks natives directory"))?;
            Ok(RawRead::Raw(RawGeneration {
                loader: r.loader,
                prepared: r.prepared,
                natives_directory: n.natives_directory,
            }))
        }
        Some(_) => Err(unsupported()),
    }
}
/// Write `current` (its own `previous` ignored) with `previous` carried raw.
pub fn write_with_raw_previous(
    path: &Path,
    current: &Installation,
    previous: &RawGeneration,
) -> Result<()> {
    let mut s = stored(current);
    s.previous = Some(PreviousRef::Raw(previous));
    files::json(path, &s)
}
fn stored(i: &Installation) -> StoredRef<'_> {
    let p = &i.prepared;
    StoredRef {
        schema: SCHEMA,
        loader: &i.loader,
        prepared: PreparedRef {
            schema: p.schema,
            instance_id: &p.instance_id,
            game_directory: &p.game_directory,
            metadata: &p.metadata,
            classpath: &p.classpath,
            natives_directory: &p.natives_directory,
            assets_root: &p.assets_root,
            legacy_assets: &p.legacy_assets,
            logging_file: &p.logging_file,
            files: CompactView {
                list: &p.files,
                prepared: p,
            },
            native_files: CompactView {
                list: &p.native_files,
                prepared: p,
            },
        },
        previous: i
            .previous
            .as_deref()
            .map(|p| PreviousRef::Typed(Box::new(stored(p)))),
    }
}
pub fn write(path: &Path, i: &Installation) -> Result<()> {
    files::json(path, &stored(i))
}

#[derive(Deserialize)]
struct PreparedOwned {
    schema: u32,
    instance_id: String,
    game_directory: PathBuf,
    metadata: VersionMetadata,
    classpath: Vec<PathBuf>,
    natives_directory: PathBuf,
    assets_root: PathBuf,
    legacy_assets: PathBuf,
    logging_file: Option<PathBuf>,
    files: Compact,
    #[serde(default)]
    native_files: Compact,
}
impl PreparedOwned {
    fn into_prepared(self) -> Result<Prepared> {
        Ok(Prepared {
            files: decode(self.files, &self.assets_root)?,
            native_files: decode(self.native_files, &self.assets_root)?,
            schema: self.schema,
            instance_id: self.instance_id,
            game_directory: self.game_directory,
            metadata: self.metadata,
            classpath: self.classpath,
            natives_directory: self.natives_directory,
            assets_root: self.assets_root,
            legacy_assets: self.legacy_assets,
            logging_file: self.logging_file,
        })
    }
}
#[derive(Deserialize)]
struct Full {
    loader: Option<ResolvedLoader>,
    prepared: PreparedOwned,
    previous: Option<Box<Full>>,
}
#[derive(Deserialize)]
struct Current {
    loader: Option<ResolvedLoader>,
    prepared: PreparedOwned,
}
impl Full {
    fn into_installation(self) -> Result<Installation> {
        Ok(Installation {
            schema: SCHEMA,
            loader: self.loader,
            prepared: self.prepared.into_prepared()?,
            previous: self
                .previous
                .map(|p| p.into_installation())
                .transpose()?
                .map(Box::new),
        })
    }
}

fn schema(path: &Path) -> Result<Option<u32>> {
    #[derive(Deserialize)]
    struct Header {
        schema: u32,
    }
    match files::read_json::<Header>(path) {
        Ok(h) => Ok(Some(h.schema)),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn unsupported() -> Error {
    Error::Unsupported("unsupported installation record schema")
}

pub fn read_full(path: &Path) -> Result<Option<Installation>> {
    match schema(path)? {
        None => Ok(None),
        Some(1) => files::read_json::<Installation>(path).map(Some),
        Some(SCHEMA) => files::read_json::<Full>(path)?
            .into_installation()
            .map(Some),
        Some(_) => Err(unsupported()),
    }
}
/// Current generation only; the rollback generation is skipped while parsing.
pub fn read_current(path: &Path) -> Result<Option<Installation>> {
    #[derive(Deserialize)]
    struct V1 {
        loader: Option<ResolvedLoader>,
        prepared: Prepared,
    }
    let (loader, prepared) = match schema(path)? {
        None => return Ok(None),
        Some(1) => {
            let v: V1 = files::read_json(path)?;
            (v.loader, v.prepared)
        }
        Some(SCHEMA) => {
            let v: Current = files::read_json(path)?;
            (v.loader, v.prepared.into_prepared()?)
        }
        Some(_) => return Err(unsupported()),
    };
    Ok(Some(Installation {
        schema: SCHEMA,
        loader,
        prepared,
        previous: None,
    }))
}
pub fn read_loader(path: &Path) -> Result<Option<ResolvedLoader>> {
    #[derive(Deserialize)]
    struct Header {
        schema: u32,
        loader: Option<ResolvedLoader>,
    }
    match files::read_json::<Header>(path) {
        Ok(h) if h.schema == 1 || h.schema == SCHEMA => Ok(h.loader),
        Ok(_) => Err(unsupported()),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
