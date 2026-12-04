//! Structured reasons, context, and display messages for failed commands.

use serde::Serialize;

/// A stable category for a failed command. Detailed diagnostics are written to stderr.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FailureKind {
    NoSolution,
    HttpError { http_status: u16 },
    NetworkError,
    GitError,
    BuildFailed,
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
    fn message(&self) -> String {
        match self {
            Self::NoSolution => "No solution found when resolving dependencies",
            Self::HttpError { http_status } => {
                return format!("The server returned HTTP {http_status}");
            }
            Self::GitError => "Git operation failed",
            Self::BuildFailed => "Package build failed",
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
        .to_owned()
    }
}

/// The failure category and context recovered from typed errors.
#[derive(Serialize)]
pub struct CommandFailure {
    #[serde(flatten)]
    kind: FailureKind,
    /// The normalized name of the affected package, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    package: Option<String>,
    /// HTTP(S) scheme, host, and non-default port of the failed request.
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
    /// A summary suitable for display. Match on `kind` for programmatic decisions.
    message: String,
}

impl CommandFailure {
    pub fn new(kind: FailureKind, package: Option<String>, origin: Option<String>) -> Self {
        let mut message = kind.message();
        if let Some(origin) = &origin {
            message.push_str(" at ");
            message.push_str(origin);
        }
        if let Some(package) = &package {
            message.push_str(" for package `");
            message.push_str(package);
            message.push('`');
        }
        Self {
            kind,
            package,
            origin,
            message,
        }
    }

    pub fn is_out_of_date(&self) -> bool {
        matches!(
            self.kind,
            FailureKind::LockfileOutOfDate | FailureKind::EnvironmentOutOfDate
        )
    }

    pub fn unclassified() -> Self {
        Self::new(FailureKind::CommandFailed, None, None)
    }
}
