use std::{io, path::PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot {operation} {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid input: {0}")]
    Invalid(String),
    // Do not include parser excerpts: an invalid file might contain secrets.
    #[error("invalid configuration or metadata in {path}: {reason}; file was not modified")]
    Document { path: PathBuf, reason: &'static str },
    #[error("another operation holds the lock on {path}; retry after it finishes")]
    Busy { path: PathBuf },
    #[error(
        "operation failed: {operation}; cleanup also failed: {cleanup}; staging data was preserved for recovery"
    )]
    Cleanup { operation: String, cleanup: String },
    #[error(
        "network operation {operation} failed ({kind}); no response body or credentials were logged"
    )]
    Network {
        operation: &'static str,
        kind: &'static str,
    },
    #[error("HTTP request failed with status {status}")]
    Http { status: u16 },
    #[error("integrity check failed for {path}: {reason}")]
    Integrity { path: PathBuf, reason: &'static str },
    #[error(
        "operation cancelled; verified files are unchanged and partial downloads can be resumed"
    )]
    Cancelled,
    #[error("unsupported metadata: {0}")]
    Unsupported(&'static str),
    /// Owner decision D9: Minecraft's game files are not downloaded until
    /// sign-in and ownership verification exist (`game_files`).
    #[error("{operation} is {}", crate::game_files::EXPLANATION)]
    Restricted { operation: &'static str },
    /// Every blocking problem a content plan found (typed, see
    /// `content::diagnostics`).
    #[error("{0}")]
    Conflicts(Box<crate::content::ConflictReport>),
    /// Some content kinds of a batch were applied, then one failed (and was
    /// rolled back). The failed kind's own error keeps its category.
    #[error("{} already applied; {failed}", applied.join(", "))]
    Partial {
        applied: Vec<String>,
        failed: Box<Error>,
    },
}

impl Error {
    pub fn io(operation: &'static str, path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            operation,
            path: path.into(),
            source,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "io_error",
            Self::Invalid(_) => "invalid_input",
            Self::Document { .. } => "invalid_document",
            Self::Busy { .. } => "busy",
            Self::Cleanup { .. } => "cleanup_failed",
            Self::Network { .. } => "network_error",
            Self::Http { .. } => "http_error",
            Self::Integrity { .. } => "integrity_error",
            Self::Cancelled => "cancelled",
            Self::Unsupported(_) => "unsupported_metadata",
            Self::Restricted { .. } => "game_files_restricted",
            Self::Conflicts(_) => "plan_conflicts",
            Self::Partial { .. } => "partially_applied",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
