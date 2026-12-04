use std::path::PathBuf;
use uv_normalize::PackageName;
use uv_pep508::VerbatimUrl;
use uv_redacted::SafeUrl;

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    MissingLocalDistribution(MissingLocalDistribution),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Utf8(#[from] std::str::Utf8Error),

    #[error(transparent)]
    WheelFilename(#[from] uv_distribution_filename::WheelFilenameError),

    #[error("Invalid wheel filename in the local path for `{}`", .0.escape_debug())]
    InvalidWheelSource(String),

    #[error("Could not extract path segments from URL: {0}")]
    MissingPathSegments(String),

    #[error("Could not extract wheel filename from path: {}", _0.display())]
    MissingWheelFilename(PathBuf),

    #[error("Distribution not found at: {0}")]
    NotFound(SafeUrl),

    #[error("Requested package name `{0}` does not match `{1}` in the distribution filename: {2}")]
    PackageNameMismatch(PackageName, PackageName, String),

    #[error("Requested package name `{name}` does not match the wheel at the local path for `{}`", .url.escape_debug())]
    ProtectedWheelNameMismatch { name: PackageName, url: String },

    #[error(
        "Source distribution `{0}` has a non-PEP 625-compliant filename; only `.tar.gz` and `.zip` archives are accepted"
    )]
    NotPep625Filename(String),
}

impl Error {
    /// Identify a missing local distribution using its declared URL.
    pub fn missing_path(url: &VerbatimUrl) -> Self {
        match MissingLocalDistribution::from_url(url) {
            Some(error) => Self::MissingLocalDistribution(error),
            None => Self::NotFound(url.to_url()),
        }
    }
}

/// A distribution missing at a path derived from a URL with sensitive components.
#[derive(Debug, thiserror::Error)]
#[error("Distribution not found at the local path for `{}`", .0.escape_debug())]
pub struct MissingLocalDistribution(String);

impl MissingLocalDistribution {
    pub fn from_url(url: &VerbatimUrl) -> Option<Self> {
        url.redacted_source_url().map(Self)
    }
}
