//! Structured reasons, context, and display messages for failed commands.

use serde::Serialize;
use uv_normalize::{ExtraName, GroupName, PackageName};

/// A stable category for a failed command. Detailed diagnostics are written to stderr.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FailureKind {
    NoSolution,
    HttpError {
        #[cfg_attr(feature = "schemars", schemars(range(min = 100, max = 999)))]
        http_status: u16,
    },
    NetworkError,
    GitError,
    BuildFailed,
    InvalidResponse,
    ProjectNotFound,
    OfflineCacheMiss,
    LockfileOutOfDate,
    EnvironmentOutOfDate,
    InstallationFailed {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<InstallationFailureReason>,
    },
    InvalidRequest {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<InvalidRequestReason>,
    },
    CommandFailed,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum InstallationFailureReason {
    BuildDisabled,
    BinaryDisabled,
    BuildAndBinaryDisabled,
    CyclicBuildDependency,
    SymlinkWithoutCache,
}

/// The source of a configuration or metadata error.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputDocument {
    Project,
    Settings,
    Script,
}

/// A recognized input error. Names identify settings or normalized dependencies.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum InvalidRequestReason {
    InvalidEnvironmentVariable {
        name: String,
    },
    InvalidConfiguration {
        document: InputDocument,
        /// Half-open byte offsets in the TOML document, when the parser identifies a span.
        #[serde(skip_serializing_if = "Option::is_none")]
        span: Option<std::ops::Range<usize>>,
    },
    MissingScript,
    MissingScriptMetadata,
    InvalidProjectPath,
    WorkingDirectoryUnavailable,
    InterpreterNotFound,
    IncompatibleInterpreter,
    IncompatibleUvVersion,
    ConflictingSettings {
        first: String,
        second: String,
    },
    MissingDependencyGroup {
        name: GroupName,
    },
    MissingExtra {
        name: ExtraName,
    },
    MissingWorkspacePackage {
        name: PackageName,
    },
}

impl InvalidRequestReason {
    fn message(&self) -> String {
        match self {
            Self::InvalidEnvironmentVariable { name } => format!("Invalid value for `{name}`"),
            Self::InvalidConfiguration { document, .. } => match document {
                InputDocument::Project => "Invalid project metadata",
                InputDocument::Settings => "Invalid uv settings",
                InputDocument::Script => "Invalid inline script metadata",
            }
            .to_string(),
            Self::MissingScript => "The requested script was not found".to_owned(),
            Self::MissingScriptMetadata => "The script has no metadata block".to_owned(),
            Self::WorkingDirectoryUnavailable => {
                "Failed to determine the current working directory".to_owned()
            }
            Self::InvalidProjectPath => "The project path is not a directory".to_owned(),
            Self::InterpreterNotFound => "No Python interpreter matched the request".to_owned(),
            Self::IncompatibleInterpreter => {
                "The selected Python interpreter does not satisfy the Python requirement".to_owned()
            }
            Self::IncompatibleUvVersion => {
                "The running uv version does not satisfy the required version".to_owned()
            }
            Self::ConflictingSettings { first, second } => {
                format!("`{first}` cannot be used with `{second}`")
            }
            Self::MissingDependencyGroup { name } => {
                format!("Dependency group `{name}` was not found")
            }
            Self::MissingExtra { name } => format!("Extra `{name}` was not found"),
            Self::MissingWorkspacePackage { name } => {
                format!("Package `{name}` was not found in the workspace")
            }
        }
    }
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
            Self::InstallationFailed { reason } => match reason {
                None => "Package installation failed",
                Some(InstallationFailureReason::BuildDisabled) => {
                    "Building source distributions is disabled"
                }
                Some(InstallationFailureReason::BinaryDisabled) => {
                    "Using pre-built wheels is disabled"
                }
                Some(InstallationFailureReason::BuildAndBinaryDisabled) => {
                    "Building source distributions and using pre-built wheels are both disabled"
                }
                Some(InstallationFailureReason::CyclicBuildDependency) => {
                    "Cyclic build dependency detected"
                }
                Some(InstallationFailureReason::SymlinkWithoutCache) => {
                    "Symlink installation requires a persistent cache"
                }
            },
            Self::InvalidRequest {
                reason: Some(reason),
            } => return reason.message(),
            Self::InvalidRequest { reason: None } => "The request could not be satisfied",
            Self::CommandFailed => "The command could not complete",
        }
        .to_owned()
    }
}

/// The failure category and context recovered from typed errors.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Serialize)]
pub struct CommandFailure {
    #[serde(flatten)]
    kind: FailureKind,
    /// The normalized name of the affected package, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    package: Option<PackageName>,
    /// HTTP(S) scheme, host, and non-default port of the failed request.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "schemars",
        schemars(regex(pattern = r"^https?://[^/?#@\s]+$"))
    )]
    origin: Option<String>,
    /// A summary suitable for display. Match on `kind` for programmatic decisions.
    message: String,
}

impl CommandFailure {
    pub fn new(kind: FailureKind, package: Option<PackageName>, origin: Option<String>) -> Self {
        let mut message = kind.message();
        if let Some(origin) = &origin {
            message.push_str(" at ");
            message.push_str(origin);
        }
        if let Some(package) = &package {
            message.push_str(" for package `");
            message.push_str(package.as_str());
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
