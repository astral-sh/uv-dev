//! Records for observing work during a command. The phase determines which
//! measurements and subjects are meaningful, including on failure.

use std::fmt;
use std::sync::Arc;

use indicatif::ProgressBar;
use serde::Serialize;
use uv_distribution_types::{
    BuildableSource, CachedDist, DistributionMetadata, InstalledMetadata, VersionOrUrlRef,
};
use uv_redacted::SafeUrl;

use super::Direction;
use crate::Printer;

/// A package being processed. A direct reference may identify a source before its version is known.
#[derive(Debug, Serialize)]
pub struct PackageIdentity {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

impl PackageIdentity {
    pub fn new(
        name: impl fmt::Display,
        version: Option<impl fmt::Display>,
        url: Option<&SafeUrl>,
    ) -> Self {
        Self {
            name: name.to_string(),
            version: version.map(|version| version.to_string()),
            url: url.map(|url| url.to_report_url().to_string()),
        }
    }

    pub(super) fn distribution(
        dist: &impl DistributionMetadata,
        version: Option<impl fmt::Display>,
    ) -> Self {
        let url = match dist.version_or_url() {
            VersionOrUrlRef::Version(_) => None,
            VersionOrUrlRef::Url(url) => Some(url.raw()),
        };
        Self::new(dist.name(), version, url)
    }
}

impl From<&CachedDist> for PackageIdentity {
    fn from(dist: &CachedDist) -> Self {
        Self::distribution(dist, Some(dist.installed_version().version()))
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TransferSubject {
    Package(PackageIdentity),
    Python {
        key: String,
        implementation: String,
        version: String,
    },
    Binary {
        name: String,
        version: String,
    },
    Artifact {
        filename: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PackageSubject {
    Package(PackageIdentity),
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum BuildSubject {
    Package(PackageIdentity),
    Source { url: String },
}

impl From<&BuildableSource<'_>> for BuildSubject {
    fn from(source: &BuildableSource<'_>) -> Self {
        match source {
            BuildableSource::Dist(dist) => {
                Self::Package(PackageIdentity::distribution(*dist, source.version()))
            }
            BuildableSource::Url(url) => Self::Source {
                url: url.url().to_report_url().to_string(),
            },
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CheckoutSubject {
    Repository { url: String, revision: String },
}

/// Resolver updates describe candidates. Backtracking can revisit a package.
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ResolutionProgress {
    Started {
        /// Number of requirements supplied to the resolver, when known.
        #[serde(skip_serializing_if = "Option::is_none")]
        input_requirements: Option<u64>,
    },
    Updated {
        subject: PackageSubject,
    },
    Completed,
    Failed,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum PackageStatus {
    Started,
    Updated { subject: PackageSubject },
    Completed,
    Failed,
}

impl PackageStatus {
    pub fn updated(package: PackageIdentity) -> Self {
        Self::Updated {
            subject: PackageSubject::Package(package),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
enum PackageUnit {
    Packages,
}

/// A phase with a fixed set of packages. Each update identifies a finished package.
#[derive(Debug, Serialize)]
pub struct PackageProgress {
    #[serde(flatten)]
    status: PackageStatus,
    unit: PackageUnit,
    /// Number of packages processed so far in this phase.
    completed: u64,
    /// Number of packages to process in this phase.
    total: u64,
}

impl PackageProgress {
    pub fn new(status: PackageStatus, progress: &ProgressBar) -> Self {
        Self {
            status,
            unit: PackageUnit::Packages,
            completed: progress.position(),
            total: progress
                .length()
                .expect("package progress has a fixed total"),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum AttemptStatus {
    Started,
    Completed,
    Failed,
}

#[derive(Debug, Serialize)]
pub struct Attempt<T> {
    status: AttemptStatus,
    /// Opaque identifier shared by all records for this attempt in the current process.
    id: String,
    subject: T,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum TransferStatus {
    Started,
    Updated,
    Completed,
    Failed,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
enum TransferUnit {
    Bytes,
}

#[derive(Debug, Serialize)]
pub struct TransferProgress {
    status: TransferStatus,
    /// Opaque identifier shared by all records for this attempt in the current process.
    id: String,
    subject: Arc<TransferSubject>,
    unit: TransferUnit,
    /// Number of bytes transferred in this attempt.
    completed: u64,
    /// Expected length of the transfer, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<u64>,
}

/// The work being performed, with the measurements available for this phase.
#[derive(Debug, Serialize)]
#[serde(tag = "phase", rename_all = "kebab-case")]
pub enum ProgressEvent {
    Resolve(ResolutionProgress),
    Prepare(PackageProgress),
    Install(PackageProgress),
    LatestVersion(PackageProgress),
    /// Count packages whose vulnerability identifiers have been queried. The phase completes
    /// when full vulnerability records and project statuses are available.
    Audit(PackageProgress),
    Build(Attempt<BuildSubject>),
    Checkout(Attempt<CheckoutSubject>),
    Download(TransferProgress),
    Extract(TransferProgress),
    Upload(TransferProgress),
    Hash(TransferProgress),
}

impl ProgressEvent {
    pub(super) fn build(status: AttemptStatus, id: usize, source: &BuildableSource<'_>) -> Self {
        Self::Build(Attempt {
            status,
            id: id.to_string(),
            subject: source.into(),
        })
    }

    pub(super) fn checkout(
        status: AttemptStatus,
        id: usize,
        url: &SafeUrl,
        revision: &str,
    ) -> Self {
        Self::Checkout(Attempt {
            status,
            id: id.to_string(),
            subject: CheckoutSubject::Repository {
                url: url.to_report_url().to_string(),
                revision: revision.to_owned(),
            },
        })
    }

    pub(super) fn transfer(
        direction: Direction,
        status: TransferStatus,
        id: usize,
        subject: &Arc<TransferSubject>,
        completed: u64,
        total: Option<u64>,
    ) -> Self {
        let transfer = TransferProgress {
            status,
            id: id.to_string(),
            subject: Arc::clone(subject),
            unit: TransferUnit::Bytes,
            completed,
            total,
        };
        match direction {
            Direction::Download => Self::Download(transfer),
            Direction::Upload => Self::Upload(transfer),
            Direction::Extract => Self::Extract(transfer),
            Direction::Hash => Self::Hash(transfer),
        }
    }
}

/// A progress record emitted before a command's final JSONL result.
#[derive(Debug, Serialize)]
struct JsonlProgressEvent {
    #[serde(rename = "type")]
    event_type: &'static str,
    /// Version of the JSONL stream protocol.
    protocol_version: u8,
    #[serde(flatten)]
    event: ProgressEvent,
}

pub fn emit_jsonl_progress(printer: Printer, event: ProgressEvent) {
    if !printer.emits_jsonl_progress() {
        return;
    }

    let record = JsonlProgressEvent {
        event_type: "progress",
        protocol_version: 1,
        event,
    };
    if let Ok(line) = serde_json::to_string(&record) {
        let _ = printer.write_json(&line);
    }
}
