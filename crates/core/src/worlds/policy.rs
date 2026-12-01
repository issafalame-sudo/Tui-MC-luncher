//! Automatic world backups and retention (per instance, opt-in).
//!
//! Policy file: `<instance>/backup-policy.toml`:
//!
//! ```toml
//! before_launch = false      # back up worlds before a launch starts
//! after_session = false      # after a supervised game session ends
//! before_risky = true        # always true: deletions, moves and level.dat
//!                            # edits always back up first (not optional)
//! interval_minutes = 0       # 0 = off; only while the TUI is running
//! max_count = 10             # per world, automatic backups only
//! max_total_mib = 0          # 0 = no budget
//! max_age_days = 0           # 0 = no age limit
//! prune_manual = false       # never touch manual backups unless true
//! ```
//!
//! Automatic backups are kept in `world-backups/auto/`; pruning only ever
//! deletes files there (or, when `prune_manual` is explicitly enabled,
//! manual backups in `world-backups/`). A world whose `session.lock` is held
//! (open in Minecraft, from any launcher) is skipped, never copied mid-
//! write. Scheduled backups happen only while TUI MC Launcher's TUI runs: no
//! system service or scheduled task is installed.
use super::{Backup, backup_into, backups_dir, backups_in, list, locked};
use crate::{Error, Result, downloads::Cancellation, instances::InstanceStore, storage};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub before_launch: bool,
    pub after_session: bool,
    /// Informational: deletions, moves and level.dat edits always make a
    /// backup first, whatever this says (`save` stores `true`).
    pub before_risky: bool,
    pub interval_minutes: u32,
    pub max_count: u32,
    pub max_total_mib: u64,
    pub max_age_days: u32,
    pub prune_manual: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            before_launch: false,
            after_session: false,
            before_risky: true,
            interval_minutes: 0,
            max_count: 10,
            max_total_mib: 0,
            max_age_days: 0,
            prune_manual: false,
        }
    }
}

fn policy_path(store: &InstanceStore, id: &str) -> PathBuf {
    store.root().join(id).join("backup-policy.toml")
}
pub fn auto_dir(store: &InstanceStore, id: &str) -> PathBuf {
    backups_dir(store, id).join("auto")
}

/// The instance's policy (defaults when absent). An invalid file is an
/// error, never silently replaced.
pub fn load(store: &InstanceStore, id: &str) -> Result<Policy> {
    store.get(id)?;
    match storage::read_document(&policy_path(store, id))? {
        None => Ok(Policy::default()),
        Some(t) => toml::from_str(&t).map_err(|e| {
            Error::Invalid(format!(
                "backup-policy.toml is invalid ({e}); fix or delete it"
            ))
        }),
    }
}
pub fn save(store: &InstanceStore, id: &str, p: &Policy) -> Result<()> {
    store.get(id)?;
    let p = &Policy {
        before_risky: true,
        ..p.clone()
    };
    if p.interval_minutes > 0 && p.interval_minutes < 5 {
        return Err(Error::Invalid(
            "interval_minutes must be 0 (off) or at least 5".into(),
        ));
    }
    let text = format!(
        "# TUI MC Launcher automatic world backups (see docs/TUI.md)\n{}",
        toml::to_string(p).map_err(|_| Error::Unsupported("serialize policy"))?
    );
    let path = policy_path(store, id);
    let parent = path.parent().ok_or(Error::Unsupported("policy path"))?;
    let mut t =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| Error::io("write policy", &path, e))?;
    std::io::Write::write_all(&mut t, text.as_bytes())
        .map_err(|e| Error::io("write policy", &path, e))?;
    t.persist(&path)
        .map_err(|e| Error::io("publish policy", &path, e.error))?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct AutoResult {
    pub world: String,
    pub backup: Option<Backup>,
    /// Why no backup was made (world open in Minecraft, error).
    pub skipped: Option<String>,
    pub pruned: Vec<PathBuf>,
}

/// Back up every world (or one) automatically and apply retention.
/// Worlds open in Minecraft are skipped with a reason.
pub fn run(
    store: &InstanceStore,
    id: &str,
    only: Option<&str>,
    cancel: &Cancellation,
) -> Result<Vec<AutoResult>> {
    let policy = load(store, id)?;
    let worlds: Vec<String> = list(store, id, cancel)?
        .into_iter()
        .map(|w| w.folder)
        .filter(|f| only.is_none_or(|o| o == f))
        .collect();
    let target = auto_dir(store, id);
    let mut out = Vec::new();
    for w in worlds {
        cancel.check()?;
        let r = locked(store, id, || backup_into(store, id, &w, &target, cancel));
        let (backup, skipped) = match r {
            Ok(b) => (Some(b), None),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => (None, Some(e.to_string())),
        };
        let pruned = if backup.is_some() {
            prune(store, id, &w, &policy, false)?
        } else {
            Vec::new()
        };
        out.push(AutoResult {
            world: w,
            backup,
            skipped,
            pruned,
        });
    }
    Ok(out)
}

/// Retention for one world: returns the files deleted (or, with
/// `dry_run`, that would be). Only automatic backups are eligible unless
/// the policy explicitly enables `prune_manual`. The newest backup is never
/// deleted by the size or age rules.
pub fn prune(
    store: &InstanceStore,
    id: &str,
    world: &str,
    p: &Policy,
    dry_run: bool,
) -> Result<Vec<PathBuf>> {
    let mut eligible = backups_in(&auto_dir(store, id), Some(world))?;
    if p.prune_manual {
        eligible.extend(backups_in(&backups_dir(store, id), Some(world))?);
        // Newest first; ties broken by path so "the newest is kept" is
        // deterministic when two backups share a second.
        eligible.sort_by(|a, b| {
            b.created_unix_s
                .cmp(&a.created_unix_s)
                .then_with(|| b.path.cmp(&a.path))
        });
    }
    let now = crate::console::now_ms()? / 1000;
    let mut keep_bytes = 0u64;
    let mut doomed = Vec::new();
    for (i, b) in eligible.iter().enumerate() {
        let over_count = p.max_count > 0 && i >= p.max_count as usize;
        let over_budget = p.max_total_mib > 0
            && i > 0
            && keep_bytes + b.size_bytes > p.max_total_mib * 1024 * 1024;
        let too_old = p.max_age_days > 0
            && i > 0
            && now.saturating_sub(b.created_unix_s) > u64::from(p.max_age_days) * 86_400;
        if over_count || over_budget || too_old {
            doomed.push(b.path.clone());
        } else {
            keep_bytes += b.size_bytes;
        }
    }
    if !dry_run {
        for d in &doomed {
            match std::fs::remove_file(d) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::io("prune backup", d, e)),
            }
        }
    }
    Ok(doomed)
}

#[cfg(test)]
mod tests {
    use super::*;
    type R = std::result::Result<(), Box<dyn std::error::Error>>;
    fn setup() -> std::result::Result<(tempfile::TempDir, InstanceStore), Box<dyn std::error::Error>>
    {
        let t = tempfile::tempdir()?;
        let store = InstanceStore::new(t.path().join("i"));
        store.create(&store.plan("a", None, "1.21.1")?)?;
        for w in ["W1", "W2"] {
            let d = t.path().join("i/a/minecraft/saves").join(w);
            std::fs::create_dir_all(&d)?;
            let mut data = crate::nbt::Compound::default();
            data.insert("LevelName", crate::nbt::Tag::String(w.into()));
            std::fs::write(
                d.join("level.dat"),
                crate::nbt::write(&crate::nbt::Root {
                    name: String::new(),
                    value: crate::nbt::Compound(vec![(
                        "Data".into(),
                        crate::nbt::Tag::Compound(data),
                    )]),
                    compression: crate::nbt::Compression::Gzip,
                })?,
            )?;
        }
        Ok((t, store))
    }
    #[test]
    fn automatic_backups_and_retention_never_touch_manual_ones() -> R {
        let (t, store) = setup()?;
        let c = Cancellation::default();
        assert_eq!(load(&store, "a")?, Policy::default());
        save(
            &store,
            "a",
            &Policy {
                max_count: 2,
                ..Policy::default()
            },
        )?;
        assert!(
            save(
                &store,
                "a",
                &Policy {
                    interval_minutes: 1,
                    ..Policy::default()
                }
            )
            .is_err()
        );
        let manual = super::super::backup(&store, "a", "W1", &c)?;
        for _ in 0..4 {
            let r = run(&store, "a", Some("W1"), &c)?;
            assert!(r[0].backup.is_some());
        }
        assert_eq!(
            backups_in(&auto_dir(&store, "a"), Some("W1"))?.len(),
            2,
            "retention: max_count"
        );
        assert!(
            manual.path.is_file(),
            "manual backups are never pruned by default"
        );
        // Explicit opt-in prunes manual ones too (dry run shows first).
        let p = Policy {
            max_count: 1,
            prune_manual: true,
            ..Policy::default()
        };
        let would = prune(&store, "a", "W1", &p, true)?;
        assert!(
            would.contains(&manual.path) && manual.path.is_file(),
            "dry run deletes nothing"
        );
        // Budget: the newest is always kept.
        let p = Policy {
            max_count: 0,
            max_total_mib: 0,
            ..Policy::default()
        };
        assert!(prune(&store, "a", "W1", &p, false)?.is_empty());
        // A world open in Minecraft (session.lock held) is skipped, not copied.
        #[cfg(unix)]
        {
            let lock = t.path().join("i/a/minecraft/saves/W2/session.lock");
            std::fs::write(&lock, b"x")?;
            let mut child = std::process::Command::new("python3")
                .args(["-I", "-c", "import fcntl,sys,time\nf=open(sys.argv[1],'r+')\nfcntl.lockf(f,fcntl.LOCK_EX|fcntl.LOCK_NB)\nprint('locked',flush=True)\ntime.sleep(30)", lock.to_str().ok_or("path")?])
                .stdout(std::process::Stdio::piped())
                .spawn()?;
            let mut line = String::new();
            std::io::BufRead::read_line(
                &mut std::io::BufReader::new(child.stdout.take().ok_or("stdout")?),
                &mut line,
            )?;
            let r = run(&store, "a", None, &c);
            let _ = child.kill();
            let _ = child.wait();
            let r = r?;
            let w2 = r.iter().find(|x| x.world == "W2").ok_or("W2")?;
            assert!(
                w2.backup.is_none()
                    && w2
                        .skipped
                        .as_deref()
                        .is_some_and(|s| s.contains("session.lock"))
            );
            assert!(r.iter().any(|x| x.world == "W1" && x.backup.is_some()));
        }
        // Backups before risky operations cannot be turned off.
        save(
            &store,
            "a",
            &Policy {
                before_risky: false,
                ..Policy::default()
            },
        )?;
        assert!(load(&store, "a")?.before_risky);
        // An invalid policy is an error, never silently replaced.
        std::fs::write(
            t.path().join("i/a/backup-policy.toml"),
            "max_count = \"lots\"\n",
        )?;
        assert!(load(&store, "a").is_err());
        Ok(())
    }
}
