//! Installation policies, pre-release exceptions and plan approval.
//!
//! * **Strict Release** (`release`): only release builds are chosen
//!   automatically. A project with only pre-release builds is a blocking
//!   [`ConflictKind::ChannelRestricted`](super::ConflictKind) unless a narrow
//!   exception allows it.
//! * **Prefer Release** (`prefer-release`, the default when nothing is
//!   configured): release builds are preferred; when a project has none, the
//!   least experimental compatible build (beta, then alpha) is *proposed* as
//!   an exception that must be approved before anything is installed.
//! * **Beta** / **Allow All** (`beta` / `alpha`): the newest build up to that
//!   channel is chosen automatically, as before.
//!
//! Exceptions are narrow: an [`Allowance`] (one plan) or a persistent
//! [`Rule`] (one project of one instance's content kind, only when requested)
//! lets one project use a pre-release without changing the policy. Any
//! pre-release the user did not choose or allow is [`Approval::Required`];
//! applying such a plan needs an [`Approved`] token bound to the plan's
//! fingerprint (instance, kind, policy, resolved versions and files), so a
//! plan that changes after approval must be approved again.
use super::{ChannelPolicy, Plan, PlanItem};
use crate::{Error, Result, storage};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, future::Future, path::Path, pin::Pin, task::Poll};

/// Default when neither the command, the instance nor the launcher-wide
/// setting names a policy. It never installs a pre-release without explicit
/// approval, so it is never broader than Strict Release without consent.
pub const DEFAULT_POLICY: ChannelPolicy = ChannelPolicy::PreferRelease;

/// A one-time, plan-scoped exception: `project` (id or slug) may use builds
/// up to `channel`, or exactly `version` when given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowance {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub channel: ChannelPolicy,
}
impl Allowance {
    /// `project`, `project@beta`, `project@alpha` or `project@<version>`.
    pub fn parse(text: &str) -> Result<Self> {
        let (project, rest) = match text.split_once('@') {
            Some((p, r)) => (p, Some(r)),
            None => (text, None),
        };
        if project.is_empty() {
            return Err(Error::Invalid(
                "exception needs a project id or slug".into(),
            ));
        }
        let (channel, version) = match rest {
            None | Some("beta") => (ChannelPolicy::Beta, None),
            Some("alpha") => (ChannelPolicy::Alpha, None),
            Some(v) if !v.is_empty() => (ChannelPolicy::Alpha, Some(v.to_owned())),
            Some(_) => return Err(Error::Invalid("empty version after @".into())),
        };
        Ok(Self {
            project: project.to_owned(),
            version,
            channel,
        })
    }
    pub(crate) fn matches(&self, id: &str, slug: Option<&str>) -> bool {
        self.project == id || slug.is_some_and(|s| s.eq_ignore_ascii_case(&self.project))
    }
}

/// A persistent per-project rule in an instance's content record. Created
/// only on an explicit request; never derived from a one-time approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// Highest channel automatic selection may use for this project.
    pub channel: ChannelPolicy,
    /// Exact version id this rule allows (optional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Why a planned version may be installed with respect to the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    /// Inside the policy's automatic channel.
    #[default]
    NotNeeded,
    /// An exact version the user selected.
    UserChosen,
    /// Allowed by a persistent per-project rule.
    Rule,
    /// Allowed by a one-time exception given for this plan.
    Allowance,
    /// A pre-release nobody approved yet: the plan cannot be applied until
    /// it is approved.
    Required,
}

/// An approval bound to one exact plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approved {
    pub fingerprint: String,
    /// Approved version ids.
    pub versions: BTreeSet<String>,
}

impl Plan {
    /// Items that need explicit approval before this plan may be applied.
    pub fn pending_exceptions(&self) -> Vec<&PlanItem> {
        self.items
            .iter()
            .filter(|i| i.approval == Approval::Required)
            .collect()
    }
    /// Every pre-release in the plan, approved or not (for previews).
    pub fn prereleases(&self) -> Vec<&PlanItem> {
        self.items
            .iter()
            .filter(|i| i.version_type != "release")
            .collect()
    }
    /// SHA-256 over what the approval is about: instance, kind, policy and
    /// every resolved item (project, version, file hash, approval state).
    pub fn fingerprint(&self) -> String {
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let mut field = |s: &str| {
            ctx.update(&(s.len() as u64).to_le_bytes());
            ctx.update(s.as_bytes());
        };
        field(&self.instance);
        field(self.kind.label());
        field(self.channel.id());
        // The target the versions were chosen for: a plan made for another
        // Minecraft version or loader is a different plan.
        field(&self.target.minecraft);
        field(&self.target.loaders.join(","));
        let mut items: Vec<&PlanItem> = self.items.iter().collect();
        items.sort_by(|a, b| a.project_id.cmp(&b.project_id));
        for i in items {
            field(&i.project_id);
            field(&i.version_id);
            field(&i.file.sha512);
            field(&format!("{:?}{:?}", i.action, i.approval));
        }
        let digest = ctx.finish();
        digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
    /// Approve the listed pending exceptions (version ids) for this exact plan.
    pub fn approve<I: IntoIterator<Item = String>>(&mut self, versions: I) {
        let mut set: BTreeSet<String> = self
            .approved
            .take()
            .filter(|a| a.fingerprint == self.fingerprint())
            .map(|a| a.versions)
            .unwrap_or_default();
        set.extend(versions);
        self.approved = Some(Approved {
            fingerprint: self.fingerprint(),
            versions: set,
        });
    }
    /// Approve every pending exception shown in the preview.
    pub fn approve_all(&mut self) {
        let all: Vec<String> = self
            .pending_exceptions()
            .iter()
            .map(|i| i.version_id.clone())
            .collect();
        self.approve(all);
    }
    /// Pending exceptions not covered by a valid approval of this plan.
    pub fn unapproved(&self) -> Vec<&PlanItem> {
        let valid = self
            .approved
            .as_ref()
            .filter(|a| a.fingerprint == self.fingerprint());
        self.pending_exceptions()
            .into_iter()
            .filter(|i| valid.is_none_or(|a| !a.versions.contains(&i.version_id)))
            .collect()
    }
    /// Refuse to apply while any exception lacks approval.
    pub fn check_approved(&self) -> Result<()> {
        let missing = self.unapproved();
        if missing.is_empty() {
            return Ok(());
        }
        Err(Error::Invalid(format!(
            "{} pre-release exception(s) not approved: {}; review and approve them, or change the selection; nothing changed",
            missing.len(),
            missing
                .iter()
                .map(|i| format!(
                    "{} {} ({}{})",
                    if i.title.is_empty() {
                        &i.project_id
                    } else {
                        &i.title
                    },
                    i.version_number,
                    i.version_type,
                    if i.required_by.is_empty() {
                        String::new()
                    } else {
                        format!(", required by {}", i.required_by.join(", "))
                    }
                ))
                .collect::<Vec<_>>()
                .join("; ")
        )))
    }
}

const POLICY_FILE: &str = "content-policy.toml";

#[derive(Debug, Default, Serialize, Deserialize)]
struct PolicyFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    policy: Option<ChannelPolicy>,
}

/// The launcher-wide default policy (`<config>/content-policy.toml`), used
/// for instances whose content record names none. `None` when unset. An
/// invalid file is an error, never silently replaced.
pub fn load_default(config_dir: &Path) -> Result<Option<ChannelPolicy>> {
    let path = config_dir.join(POLICY_FILE);
    match storage::read_document(&path)? {
        None => Ok(None),
        Some(t) => toml::from_str::<PolicyFile>(&t)
            .map(|f| f.policy)
            .map_err(|_| Error::Document {
                path,
                reason: "invalid content-policy.toml (expected policy = \"release\", \"prefer-release\", \"beta\" or \"alpha\")",
            }),
    }
}
/// Save (or, with `None`, clear) the launcher-wide default policy atomically.
pub fn save_default(config_dir: &Path, policy: Option<ChannelPolicy>) -> Result<()> {
    storage::ensure_directory(config_dir)?;
    let path = config_dir.join(POLICY_FILE);
    let body = toml::to_string(&PolicyFile { policy })
        .map_err(|_| Error::Unsupported("serialize content policy"))?;
    let text = format!(
        "# TUI MC Launcher default installation policy for instances that set none.\n# release (Strict Release) | prefer-release | beta | alpha (Allow All)\n{body}"
    );
    let mut t = tempfile::NamedTempFile::new_in(config_dir)
        .map_err(|e| Error::io("create temporary file", config_dir, e))?;
    std::io::Write::write_all(&mut t, text.as_bytes())
        .map_err(|e| Error::io("write content policy", &path, e))?;
    t.as_file()
        .sync_all()
        .map_err(|e| Error::io("sync content policy", &path, e))?;
    t.persist(&path)
        .map_err(|e| Error::io("publish content policy", &path, e.error))?;
    Ok(())
}

/// Poll `futures` with at most `limit` in flight; results keep input order.
/// (No extra dependency: the futures borrow the provider, so they cannot be
/// spawned as `'static` tasks.)
pub(crate) async fn join_bounded<F: Future>(futures: Vec<F>, limit: usize) -> Vec<F::Output> {
    let limit = limit.max(1);
    let mut pending: Vec<Option<Pin<Box<F>>>> =
        futures.into_iter().map(|f| Some(Box::pin(f))).collect();
    let mut out: Vec<Option<F::Output>> = std::iter::repeat_with(|| None)
        .take(pending.len())
        .collect();
    std::future::poll_fn(|cx| {
        loop {
            let mut progressed = false;
            let mut active = 0;
            for (i, slot) in pending.iter_mut().enumerate() {
                if active >= limit {
                    break;
                }
                if let Some(f) = slot {
                    active += 1;
                    if let Poll::Ready(v) = f.as_mut().poll(cx) {
                        out[i] = Some(v);
                        *slot = None;
                        progressed = true;
                    }
                }
            }
            if pending.iter().all(Option::is_none) {
                return Poll::Ready(());
            }
            // A finished future frees a slot: poll the next ones now, since
            // nothing else will wake this task for futures not yet polled.
            if !progressed {
                return Poll::Pending;
            }
        }
    })
    .await;
    out.into_iter().flatten().collect()
}
