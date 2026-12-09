use std::path::PathBuf;
use uv_normalize::PackageName;
use uv_redacted::SafeUrl;

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Utf8(#[from] std::str::Utf8Error),

    #[error(transparent)]
    WheelFilename(#[from] uv_distribution_filename::WheelFilenameError),

    #[error("Could not extract path segments from URL: {0}")]
    MissingPathSegments(String),

    #[error("Could not extract wheel filename from path: {}", _0.display())]
    MissingWheelFilename(PathBuf),

    #[error("Failed to inspect local distribution")]
    SourceRead(#[source] std::io::Error),

    #[error("Distribution not found at: {0}")]
    NotFound(SafeUrl),

    #[error("Requested package name `{0}` does not match `{1}` in the distribution filename: {2}")]
    PackageNameMismatch(PackageName, PackageName, String),

    #[error(
        "Source distribution `{0}` has a non-PEP 625-compliant filename; only `.tar.gz` and `.zip` archives are accepted"
    )]
    NotPep625Filename(String),
}

impl Error {
    /// Whether the input identifies a missing or invalid distribution.
    pub fn is_user_failure(&self) -> bool {
        match self {
            Self::NotFound(_)
            | Self::Utf8(_)
            | Self::WheelFilename(_)
            | Self::MissingPathSegments(_)
            | Self::MissingWheelFilename(_)
            | Self::PackageNameMismatch(..)
            | Self::NotPep625Filename(_) => true,
            Self::Io(error) => error.kind() == std::io::ErrorKind::InvalidInput,
            Self::SourceRead(_) => false,
        }
    }
}
