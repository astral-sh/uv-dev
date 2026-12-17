use std::path::PathBuf;

use serde::Deserialize;

/// A CA store used to verify TLS certificates.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum TlsCaStore {
    /// The operating system's certificate store.
    System,
    /// Mozilla roots bundled with uv.
    #[serde(alias = "webpki", alias = "mozilla")]
    #[cfg_attr(feature = "clap", value(alias = "webpki", alias = "mozilla"))]
    Bundled,
    /// A PEM file containing one or more CA certificates.
    #[cfg_attr(feature = "clap", value(skip))]
    File(PathBuf),
    /// A directory of PEM-encoded CA certificates.
    #[cfg_attr(feature = "clap", value(skip))]
    Dir(PathBuf),
}
