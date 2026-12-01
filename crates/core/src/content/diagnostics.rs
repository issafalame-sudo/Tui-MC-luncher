//! Typed planner diagnostics.
//!
//! The resolver records every independently discoverable blocking problem
//! as a [`Diagnostic`] and keeps going, instead of stopping at the first
//! one. Problems that stop discovery itself (provider failures, the
//! resolution bound) mark the report incomplete: it then never claims that
//! every conflict was found. Interfaces render the typed fields; nothing
//! downstream classifies the planner's own failures by message wording.
use super::{ChannelPolicy, ContentKind};
use crate::Error;
use serde::Serialize;
use std::fmt;

/// What blocks one project (or a pair of projects) in a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    /// No version supports the instance's Minecraft version and loader.
    NoCompatibleVersion,
    /// Compatible builds exist, but only in channels the policy excludes.
    ChannelRestricted,
    /// Two dependents require different exact versions of one project.
    ConflictingPins,
    /// A dependent requires an exact version that does not support the
    /// instance's Minecraft version or loader.
    PinIncompatible,
    /// A dependent's exact requirement disagrees with the version the user
    /// chose for that project.
    UserPinConflict,
    /// The version the user chose is not available for this instance.
    VersionUnavailable,
    /// A planned or selected project declares another one incompatible.
    DeclaredIncompatible,
    /// Installed content declares a planned project incompatible (or the
    /// reverse); installed content is never removed implicitly.
    InstalledIncompatible,
    /// The same project selected twice with different versions.
    DuplicateSelection,
    /// Unknown project.
    NotFound,
    /// A required dependency does not exist on the provider.
    MissingDependency,
    /// Two files would share one file name.
    FileCollision,
    /// `--strict` refused an exception the default policy would explain.
    StrictRefusal,
    /// The instance has no mod loader.
    NoLoader,
    /// The dependency graph exceeded the resolution bound.
    LimitExceeded,
    /// The provider failed (network, rate limit, invalid answer):
    /// resolution stopped, so other problems may exist.
    Provider,
    /// The provider's metadata for this project is unsafe or unusable (an
    /// invalid identifier, a missing or unsafe file name). Only this project
    /// is blocked; planning continues with the others.
    InvalidMetadata,
}
impl ConflictKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::NoCompatibleVersion => "No compatible version",
            Self::ChannelRestricted => "Release-channel restriction",
            Self::ConflictingPins => "Conflicting exact requirements",
            Self::PinIncompatible => "Required exact version is incompatible",
            Self::UserPinConflict => "Conflicts with a version you chose",
            Self::VersionUnavailable => "Chosen version unavailable",
            Self::DeclaredIncompatible => "Declared incompatible",
            Self::InstalledIncompatible => "Incompatible with installed content",
            Self::DuplicateSelection => "Selected twice",
            Self::NotFound => "Project not found",
            Self::MissingDependency => "Missing required dependency",
            Self::FileCollision => "File name collision",
            Self::StrictRefusal => "Refused by --strict",
            Self::NoLoader => "No mod loader",
            Self::LimitExceeded => "Dependency graph too large",
            Self::Provider => "Provider failure",
            Self::InvalidMetadata => "Unsafe or invalid provider metadata",
        }
    }
    /// Problems that stop the planner from discovering further ones.
    pub fn stops_resolution(self) -> bool {
        matches!(self, Self::Provider | Self::LimitExceeded | Self::NoLoader)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub kind: ConflictKind,
    /// Provider id of the blocked project, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Display name ("Title (slug)" where known).
    pub project: String,
    /// Version involved (number, or the exact required version).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The dependent that brought this project in, for dependencies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_by: Option<String>,
    /// Other projects involved (the other side of a conflict).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<String>,
    /// Release types that exist for this target (channel restrictions).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub available_channels: Vec<String>,
    /// For provider failures: the category of the failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_problem: Option<Problem>,
    /// One sentence describing the problem.
    pub detail: String,
    /// Corrective actions, most likely first.
    pub actions: Vec<String>,
}
impl Diagnostic {
    pub fn new(kind: ConflictKind, project: impl Into<String>, detail: impl Into<String>) -> Self {
        let mut d = Self {
            kind,
            project_id: None,
            project: project.into(),
            version: None,
            required_by: None,
            related: Vec::new(),
            available_channels: Vec::new(),
            provider_problem: None,
            detail: detail.into(),
            actions: Vec::new(),
        };
        d.actions = default_actions(kind)
            .iter()
            .map(|a| (*a).to_owned())
            .collect();
        d
    }
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.project_id = Some(id.into());
        self
    }
    pub fn version(mut self, v: impl Into<String>) -> Self {
        self.version = Some(v.into());
        self
    }
    pub fn required_by(mut self, by: Option<String>) -> Self {
        self.required_by = by;
        if self.required_by.is_some()
            && self.kind == ConflictKind::ChannelRestricted
            && let Some(first) = self.actions.first_mut()
        {
            *first = "Approve this required dependency's pre-release as a one-time exception (the policy stays as it is)".into();
        }
        self
    }
    pub fn related(mut self, r: impl Into<String>) -> Self {
        self.related.push(r.into());
        self
    }
}

fn default_actions(kind: ConflictKind) -> &'static [&'static str] {
    use ConflictKind as K;
    match kind {
        K::NoCompatibleVersion => &[
            "Remove the project from the selection",
            "Use an instance with a Minecraft version and loader it supports",
        ],
        K::ChannelRestricted => &[
            "Approve a one-time pre-release exception for this project",
            "Use the Prefer Release policy (pre-releases are proposed and need approval)",
            "Choose an exact version, or remove the project from the selection",
        ],
        K::ConflictingPins | K::UserPinConflict => &[
            "Remove one of the projects involved",
            "Choose versions that agree (an exact version per project)",
        ],
        K::PinIncompatible => &[
            "Remove the dependent project from the selection",
            "Choose another version of the dependent project",
        ],
        K::VersionUnavailable => &["Choose another version, or newest in the policy"],
        K::DeclaredIncompatible => &["Remove one of the two projects from the selection"],
        K::InstalledIncompatible => &[
            "Remove the project from the selection",
            "Or remove the installed project yourself first (never done implicitly)",
        ],
        K::DuplicateSelection => &["Keep one version of the project in the selection"],
        K::NotFound | K::MissingDependency => {
            &["Remove the project (or the dependent) from the selection"]
        }
        K::FileCollision => {
            &["Remove one of the two projects, or rename the existing unmanaged file"]
        }
        K::StrictRefusal => {
            &["Plan without --strict to see it explained, or choose an exact version"]
        }
        K::NoLoader => &["Install Fabric, Quilt, Forge or NeoForge on the instance first"],
        K::LimitExceeded => &["Install the selection in smaller parts"],
        K::Provider => &["Retry; already verified downloads are kept in the cache"],
        K::InvalidMetadata => &[
            "Remove the project from the selection (its published file data is unsafe)",
            "Choose another version of the project, or report it to its author",
        ],
    }
}

/// Every blocking problem found for one content kind's plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictReport {
    pub instance: String,
    pub kind: ContentKind,
    pub policy: ChannelPolicy,
    pub minecraft: String,
    pub loaders: Vec<String>,
    /// Sorted: genuine conflicts first, then problems that stopped discovery.
    pub diagnostics: Vec<Diagnostic>,
    /// False when resolution stopped early (provider failure, bound): other
    /// conflicts may exist that were not discovered.
    pub complete: bool,
    /// Blocked projects whose own dependencies could not be examined (no
    /// version of them could be chosen): their subtrees may hide further
    /// problems even when `complete` is true. Filled by `finish`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unexplored: Vec<String>,
}
impl ConflictReport {
    pub(crate) fn finish(mut self) -> Self {
        // One diagnostic per blocked project and kind: further requesters of
        // the same project are listed as related, not repeated.
        let mut merged: Vec<Diagnostic> = Vec::new();
        for d in std::mem::take(&mut self.diagnostics) {
            match merged.iter_mut().find(|m| {
                m.kind == d.kind && m.project_id.is_some() && m.project_id == d.project_id
            }) {
                Some(m) => {
                    // A different version or explanation is kept, not lost.
                    if d.version.is_some() && d.version != m.version {
                        let extra = format!("also: {}", d.detail);
                        if !m.related.contains(&extra) {
                            m.related.push(extra);
                        }
                    }
                    for r in d.required_by.into_iter().chain(d.related) {
                        if m.required_by.as_ref() != Some(&r) && !m.related.contains(&r) {
                            m.related.push(r);
                        }
                    }
                }
                None => merged.push(d),
            }
        }
        merged.sort_by_key(|d| (d.kind.stops_resolution(), d.kind, d.project.clone()));
        merged.dedup();
        self.diagnostics = merged;
        if self.diagnostics.iter().any(|d| d.kind.stops_resolution()) {
            self.complete = false;
        }
        self.unexplored = self
            .diagnostics
            .iter()
            .filter(|d| !d.kind.stops_resolution() && d.project_id.is_some())
            .map(|d| d.project.clone())
            .collect();
        self.unexplored.dedup();
        self
    }
    /// The most relevant diagnostic for a one-line summary.
    pub fn primary(&self) -> Option<&Diagnostic> {
        self.diagnostics.first()
    }
}
impl fmt::Display for ConflictReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.diagnostics.len();
        write!(
            f,
            "{n} blocking problem(s) in the {} plan for {} (Minecraft {} with {}; policy {}){}; nothing changed",
            self.kind.label(),
            self.instance,
            self.minecraft,
            self.loaders.join("/"),
            self.policy.label(),
            if self.complete {
                ""
            } else {
                "; resolution stopped early, so other problems may exist"
            }
        )?;
        if !self.unexplored.is_empty() {
            write!(
                f,
                " (dependencies of {} were not examined until a version of it can be chosen)",
                self.unexplored.join(", ")
            )?;
        }
        for d in &self.diagnostics {
            write!(f, "\n  - {}: {}", d.kind.label(), d.detail)?;
            if !d.related.is_empty() {
                write!(f, " (also involves {})", d.related.join(", "))?;
            }
        }
        Ok(())
    }
}

/// What stopped a content plan or apply, for reports that must name the
/// real cause instead of a generic failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// Only builds outside the selected release channel exist.
    ChannelExcluded,
    /// No build for this Minecraft version and loader.
    Incompatible,
    /// Two requirements disagree (exact versions, declared incompatibility).
    DependencyConflict,
    /// Unknown project or missing dependency.
    NotFound,
    /// The same project with two different versions.
    DuplicateSelection,
    /// The instance changed between planning and applying.
    StalePlan,
    /// Pre-release exceptions were not approved.
    ApprovalRequired,
    /// The instance has no mod loader.
    NoLoader,
    /// Another operation or the running game holds the instance.
    Busy,
    Timeout,
    Connection,
    Network,
    RateLimited,
    /// 404/410: the project, version or file is no longer available.
    Unavailable,
    /// 5xx from the provider.
    ServiceError,
    Http,
    /// Malformed or unexpected provider metadata.
    InvalidResponse,
    /// A download did not match its declared size or hashes.
    Integrity,
    /// A local file-system error (space, permissions).
    Disk,
    Cancelled,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Explanation {
    pub problem: Problem,
    /// Short category title.
    pub summary: &'static str,
    /// Corrective actions, most likely first (interface-neutral wording).
    pub advice: Vec<String>,
}

fn problem_of(kind: ConflictKind) -> Problem {
    use ConflictKind as K;
    match kind {
        K::ChannelRestricted | K::StrictRefusal => Problem::ChannelExcluded,
        K::NoCompatibleVersion | K::PinIncompatible | K::VersionUnavailable => {
            Problem::Incompatible
        }
        K::ConflictingPins
        | K::UserPinConflict
        | K::DeclaredIncompatible
        | K::InstalledIncompatible
        | K::FileCollision => Problem::DependencyConflict,
        K::NotFound | K::MissingDependency => Problem::NotFound,
        K::DuplicateSelection => Problem::DuplicateSelection,
        K::NoLoader => Problem::NoLoader,
        K::LimitExceeded => Problem::Other,
        K::Provider => Problem::Network,
        K::InvalidMetadata => Problem::Other,
    }
}

/// Classify a content-planning or apply error. Never hides the error itself:
/// callers show `error.to_string()` alongside this.
pub fn explain(error: &Error) -> Explanation {
    use Problem as P;
    let simple = |p: P, s: &'static str, a: &[&str]| Explanation {
        problem: p,
        summary: s,
        advice: a.iter().map(|x| (*x).to_owned()).collect(),
    };
    match error {
        Error::Conflicts(r) => {
            let Some(d) = r.primary() else {
                return simple(P::Other, "Refused", &["Nothing was changed."]);
            };
            let problem = d.provider_problem.unwrap_or_else(|| problem_of(d.kind));
            let mut advice = d.actions.clone();
            if !r.complete {
                advice.push("Resolution stopped early: fix or retry this first; other problems may appear afterwards.".into());
            }
            Explanation {
                problem,
                summary: d.kind.label(),
                advice,
            }
        }
        Error::Cancelled => simple(
            P::Cancelled,
            "Cancelled",
            &["Nothing was changed; start it again when ready."],
        ),
        Error::Busy { .. } => simple(
            P::Busy,
            "The instance is busy",
            &[
                "Another operation or the running game holds this instance; retry when it has finished.",
            ],
        ),
        Error::Network {
            kind: "timeout", ..
        } => simple(
            P::Timeout,
            "Network timeout",
            &[
                "The provider did not answer in time; check the connection and retry.",
                "Downloads already verified are kept in the cache.",
            ],
        ),
        Error::Network {
            kind: "connection", ..
        } => simple(
            P::Connection,
            "Connection failed",
            &[
                "The provider could not be reached; check the network, DNS or proxy settings, then retry.",
            ],
        ),
        Error::Network {
            kind: "truncated response",
            ..
        } => simple(
            P::InvalidResponse,
            "Incomplete response",
            &["The connection ended early; retry."],
        ),
        Error::Network { .. } => simple(
            P::Network,
            "Network error",
            &["Check the connection (and proxy settings), then retry."],
        ),
        Error::Http { status: 429 } => simple(
            P::RateLimited,
            "Rate limited by the provider",
            &["Too many requests in a short time; wait a minute and retry."],
        ),
        Error::Http { status: 404 | 410 } => simple(
            P::Unavailable,
            "Not available from the provider",
            &[
                "The project, version or file is no longer published; search again or choose another version.",
            ],
        ),
        Error::Http { status: 500..=599 } => simple(
            P::ServiceError,
            "The provider reported a server error",
            &["This is on the provider's side; retry later."],
        ),
        Error::Http { .. } => simple(
            P::Http,
            "Unexpected HTTP response",
            &["Retry; if it persists, check proxy settings."],
        ),
        Error::Restricted { .. } => simple(
            P::Other,
            "Temporarily unavailable in this pre-alpha",
            &[
                "Minecraft's game files are not downloaded until sign-in and ownership verification are available; mods for an instance that is already prepared still work.",
            ],
        ),
        Error::Unsupported(_) | Error::Document { .. } => simple(
            P::InvalidResponse,
            "Invalid or unexpected metadata",
            &[
                "The provider's response or a local record could not be used; retry, or run a repair if it is local.",
            ],
        ),
        Error::Integrity { .. } => simple(
            P::Integrity,
            "Download failed verification",
            &["The file did not match its declared size or hashes and was not used; retry."],
        ),
        Error::Io { .. } | Error::Cleanup { .. } => simple(
            P::Disk,
            "File-system error",
            &["Check free disk space and permissions of the instance folder."],
        ),
        Error::Partial { failed, .. } => explain(failed),
        Error::Invalid(m) => classify_message(m),
    }
}

/// Remaining `Invalid` messages from non-planner paths (apply, removal).
fn classify_message(m: &str) -> Explanation {
    use Problem as P;
    let (problem, summary, advice): (P, &'static str, &[&str]) =
        if m.contains("content changed since this plan was made") {
            (
                P::StalePlan,
                "The instance changed after planning",
                &["Plan again; nothing was changed."],
            )
        } else if m.contains("pre-release exception") && m.contains("approv") {
            (
                P::ApprovalRequired,
                "Pre-release exceptions need approval",
                &["Review the listed pre-releases and approve them, or change the selection."],
            )
        } else if m.contains("has no mod loader installed") {
            (
                P::NoLoader,
                "No mod loader",
                &["Install Fabric, Quilt, Forge or NeoForge on the instance first."],
            )
        } else {
            (
                P::Other,
                "Refused",
                &["Read the message above; nothing was changed."],
            )
        };
    Explanation {
        problem,
        summary,
        advice: advice.iter().map(|x| (*x).to_owned()).collect(),
    }
}

/// A diagnostic for a provider failure while resolving `project`. A 404 on a
/// project or version is a genuine finding (it does not exist); everything
/// else stops resolution.
pub(crate) fn from_provider(
    error: &Error,
    project: &str,
    required_by: Option<String>,
) -> Diagnostic {
    let ex = explain(error);
    match error {
        Error::Http { status: 404 | 410 } if required_by.is_some() => Diagnostic::new(
            ConflictKind::MissingDependency,
            project,
            format!(
                "{project}, required by {}, is not published on the provider",
                required_by.as_deref().unwrap_or_default()
            ),
        )
        .required_by(required_by),
        Error::Http { status: 404 | 410 } => Diagnostic::new(
            ConflictKind::NotFound,
            project,
            format!("{project} was not found on the provider"),
        ),
        _ => {
            let mut d = Diagnostic::new(
                ConflictKind::Provider,
                project,
                format!("looking up {project} failed: {error}"),
            )
            .required_by(required_by);
            d.provider_problem = Some(ex.problem);
            d.actions = ex.advice;
            d
        }
    }
}
