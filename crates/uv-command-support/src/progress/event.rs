//! Records for observing work during a command. The phase determines which
//! measurements and subjects are meaningful, including on failure.

use std::fmt;
use std::sync::Arc;

use indicatif::ProgressBar;
use serde::Serialize;
use uv_distribution_types::{
    BuildableSource, CachedDist, DistributionMetadata, InstalledMetadata, VersionOrUrlRef,
};
use uv_normalize::PackageName;
use uv_redacted::{ReportUrl, SafeUrl};

use super::Direction;
use crate::Printer;

/// A package being processed. A direct reference may identify a source before its version is known.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
pub struct PackageIdentity {
    name: PackageName,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
    url: Option<ReportUrl>,
}

impl PackageIdentity {
    pub fn new(
        name: &PackageName,
        version: Option<impl fmt::Display>,
        url: Option<ReportUrl>,
    ) -> Self {
        Self {
            name: name.clone(),
            version: version.map(|version| version.to_string()),
            url,
        }
    }

    pub(super) fn distribution(
        dist: &impl DistributionMetadata,
        version: Option<impl fmt::Display>,
    ) -> Self {
        let url = match dist.version_or_url() {
            VersionOrUrlRef::Version(_) => None,
            VersionOrUrlRef::Url(url) => Some(url.to_report_url()),
        };
        Self::new(dist.name(), version, url)
    }
}

impl From<&CachedDist> for PackageIdentity {
    fn from(dist: &CachedDist) -> Self {
        Self::distribution(dist, Some(dist.installed_version().version()))
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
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

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PackageSubject {
    Package(PackageIdentity),
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum BuildSubject {
    Package(PackageIdentity),
    Source {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        url: ReportUrl,
    },
}

impl From<&BuildableSource<'_>> for BuildSubject {
    fn from(source: &BuildableSource<'_>) -> Self {
        match source {
            BuildableSource::Dist(dist) => {
                Self::Package(PackageIdentity::distribution(*dist, source.version()))
            }
            BuildableSource::Url(url) => Self::Source {
                url: url.url().to_report_url(),
            },
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CheckoutSubject {
    Repository { url: String, revision: String },
}

/// Resolver updates describe candidates. Backtracking can revisit a package.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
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

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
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

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
enum PackageUnit {
    Packages,
}

/// A phase with a fixed set of packages. Each update identifies a finished package.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("allOf" = progress_counts())))]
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

#[cfg(feature = "schemars")]
fn progress_counts() -> serde_json::Value {
    serde_json::json!([
        {
            "if": {"properties": {"status": {"const": "started"}}},
            "then": {"properties": {"completed": {"const": 0}}}
        },
        {
            "if": {"properties": {"status": {"const": "updated"}}},
            "then": {"properties": {"completed": {"type": "integer", "minimum": 1}}}
        }
    ])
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

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum AttemptStatus {
    Started,
    Completed,
    Failed,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schemars", schemars(rename = "{T}Attempt"))]
pub struct Attempt<T> {
    status: AttemptStatus,
    /// Opaque identifier shared by all records for this attempt in the current process.
    #[cfg_attr(feature = "schemars", schemars(length(min = 1)))]
    id: String,
    subject: T,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum TransferStatus {
    Started,
    Updated,
    Completed,
    Failed,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
enum TransferUnit {
    Bytes,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("allOf" = progress_counts())))]
#[derive(Debug, Serialize)]
pub struct TransferProgress {
    status: TransferStatus,
    /// Opaque identifier shared by all records for this attempt in the current process.
    #[cfg_attr(feature = "schemars", schemars(length(min = 1)))]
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
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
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
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Debug, Serialize)]
pub struct JsonlProgressEvent {
    #[serde(rename = "type")]
    #[cfg_attr(feature = "schemars", schemars(extend("const" = "progress")))]
    event_type: &'static str,
    /// Version of the JSONL stream protocol.
    #[cfg_attr(feature = "schemars", schemars(extend("const" = 1)))]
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
