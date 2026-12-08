//! Structured reasons, context, and display messages for failed commands.

use serde::Serialize;

/// A stable category for a failed command. Detailed diagnostics are written to stderr.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FailureKind {
    NoSolution,
    HttpError { http_status: u16 },
    NetworkError,
    InvalidResponse,
    ProjectNotFound,
    OfflineCacheMiss,
    LockfileOutOfDate,
    EnvironmentOutOfDate,
    InstallationFailed,
    InvalidRequest,
    CommandFailed,
}

impl FailureKind {
    const fn message(self) -> &'static str {
        match self {
            Self::NoSolution => "No solution found when resolving dependencies",
            Self::HttpError { .. } => "The server returned an HTTP error",
            Self::NetworkError => "A network request failed",
            Self::InvalidResponse => "The server returned an invalid response",
            Self::ProjectNotFound => "No project was found",
            Self::OfflineCacheMiss => "Required data is unavailable in the offline cache",
            Self::LockfileOutOfDate => "The lockfile is missing or needs changes",
            Self::EnvironmentOutOfDate => "The environment needs changes",
            Self::InstallationFailed => "Package installation failed",
            Self::InvalidRequest => "The request could not be satisfied",
            Self::CommandFailed => "The command could not complete",
        }
    }
}

#[derive(Serialize)]
pub struct CommandFailure {
    #[serde(flatten)]
    kind: FailureKind,
    message: &'static str,
}

impl CommandFailure {
    pub(super) fn new(kind: FailureKind) -> Self {
        Self {
            kind,
            message: kind.message(),
        }
    }
}
