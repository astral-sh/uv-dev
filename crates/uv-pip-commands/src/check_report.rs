use std::fmt::Write;

use anyhow::Result;
use itertools::Itertools;
use owo_colors::OwoColorize;
use serde::{Serialize, Serializer};

use uv_configuration::ReportOutputFormat;
use uv_configuration::TargetTriple;
use uv_distribution_types::{Diagnostic, RequirementReport};
use uv_fs::PortablePathBuf;
use uv_installer::SitePackagesDiagnostic;
use uv_normalize::PackageName;
use uv_platform_tags::IncompatibleTag;
use uv_pypi_types::ResolverMarkerEnvironment;
use uv_python_interpreter::PythonEnvironment;

use uv_command_support::ExitStatus;
use uv_command_support::{Printer, ReportWriter};
use uv_install_operations::report::SchemaReport;
use uv_lock::EnvironmentReport;

/// The target used to check the installed distributions.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
struct CheckTargetReport {
    /// Normalized, release-only full Python version used for compatibility and marker checks.
    python_version: String,
    /// Explicit platform override, or null when using the installed interpreter's platform.
    python_platform: Option<TargetTriple>,
}

/// The preview `uv pip check` JSON report.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
pub(super) struct Report {
    /// Format information.
    schema: SchemaReport,
    /// The installed environment being inspected.
    environment: EnvironmentReport,
    /// The target against which the environment was checked.
    target: CheckTargetReport,
    /// Number of installed distributions examined, including duplicate distributions.
    packages_checked: usize,
    /// Compatibility diagnostics, sorted by package, kind, and normalized details.
    #[serde(serialize_with = "serialize_diagnostics")]
    #[cfg_attr(feature = "schemars", schemars(with = "Vec<DiagnosticReport>"))]
    diagnostics: Vec<SitePackagesDiagnostic>,
}

impl Report {
    pub(super) fn new(
        environment: &PythonEnvironment,
        markers: &ResolverMarkerEnvironment,
        python_platform: Option<&TargetTriple>,
        packages_checked: usize,
        diagnostics: Vec<SitePackagesDiagnostic>,
    ) -> Self {
        Self {
            schema: SchemaReport::default(),
            environment: EnvironmentReport::from(environment),
            target: CheckTargetReport {
                python_version: markers.python_full_version().version.to_string(),
                python_platform: python_platform.copied(),
            },
            packages_checked,
            diagnostics,
        }
    }

    pub(super) fn exit_status(&self) -> ExitStatus {
        if self.diagnostics.is_empty() {
            ExitStatus::Success
        } else {
            ExitStatus::Failure
        }
    }

    pub(super) fn render(
        &self,
        format: ReportOutputFormat,
        writer: ReportWriter<'_>,
    ) -> Result<()> {
        let printer = writer.printer();
        match format {
            ReportOutputFormat::Text => self.render_text(printer),
            ReportOutputFormat::Json | ReportOutputFormat::Jsonl => writer.write(self),
        }
    }

    fn render_text(&self, printer: Printer) -> Result<()> {
        if self.diagnostics.is_empty() {
            writeln!(
                printer.stderr(),
                "{}",
                "All installed packages are compatible".to_string().dimmed()
            )?;
        } else {
            let incompats = if self.diagnostics.len() == 1 {
                "incompatibility"
            } else {
                "incompatibilities"
            };
            writeln!(
                printer.stderr_important(),
                "{}",
                format!(
                    "Found {}",
                    format!("{} {}", self.diagnostics.len(), incompats).bold()
                )
                .dimmed()
            )?;

            for diagnostic in &self.diagnostics {
                writeln!(
                    printer.stderr_important(),
                    "{}",
                    diagnostic.message().bold()
                )?;
            }
        }
        Ok(())
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct DiagnosticReport {
    /// Normalized name of the package with the incompatibility.
    package: PackageName,
    #[serde(flatten)]
    detail: DiagnosticKindReport,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum DiagnosticKindReport {
    DuplicatePackage {
        /// Portable paths to the installed metadata locations, sorted lexicographically.
        paths: Vec<String>,
    },
    IncompatibleDependency {
        /// Declared dependency with a structured source.
        requirement: RequirementReport,
        /// Version of the dependency installed in the inspected environment.
        installed_version: String,
    },
    IncompatibleWheel {
        /// The mismatch identified by the wheel tag matcher.
        reason: IncompatibleTag,
        /// The highest-priority supported tag of the checked target.
        target_tag: Option<String>,
        /// Sorted, deduplicated rows of recognized Python, ABI, and platform tags.
        wheel_tags: Vec<String>,
    },
    IncompatiblePythonVersion {
        /// Python versions required by the package.
        requires_python: String,
        /// Python version used to evaluate the requirement.
        target_version: String,
    },
    MetadataUnavailable {
        /// Portable path to the installed distribution's metadata location.
        path: String,
    },
    MissingDependency {
        /// Declared dependency with a structured source.
        requirement: RequirementReport,
    },
    TagsUnavailable {
        /// Portable path to the installed distribution's metadata location.
        path: String,
    },
}

impl From<&SitePackagesDiagnostic> for DiagnosticReport {
    fn from(diagnostic: &SitePackagesDiagnostic) -> Self {
        let (package, detail) = match diagnostic {
            SitePackagesDiagnostic::MetadataUnavailable { package, path } => (
                package,
                DiagnosticKindReport::MetadataUnavailable {
                    path: PortablePathBuf::from(path.as_path()).to_string(),
                },
            ),
            SitePackagesDiagnostic::TagsUnavailable { package, path } => (
                package,
                DiagnosticKindReport::TagsUnavailable {
                    path: PortablePathBuf::from(path.as_path()).to_string(),
                },
            ),
            SitePackagesDiagnostic::IncompatiblePythonVersion {
                package,
                target_version,
                requires_python,
            } => (
                package,
                DiagnosticKindReport::IncompatiblePythonVersion {
                    target_version: target_version.to_string(),
                    requires_python: requires_python.to_string(),
                },
            ),
            SitePackagesDiagnostic::IncompatiblePlatform {
                package,
                wheel_tags,
                target_tag,
                reason,
            } => {
                let mut wheel_tags = wheel_tags
                    .complete_rows()
                    .map(|row| {
                        format!(
                            "{}-{}-{}",
                            row.python_tags.iter().format("."),
                            row.abi_tags.iter().format("."),
                            row.platform_tags.iter().format("."),
                        )
                    })
                    .collect::<Vec<_>>();
                wheel_tags.sort_unstable();
                wheel_tags.dedup();
                (
                    package,
                    DiagnosticKindReport::IncompatibleWheel {
                        reason: *reason,
                        target_tag: target_tag
                            .as_ref()
                            .map(|(python, abi, platform)| format!("{python}-{abi}-{platform}")),
                        wheel_tags,
                    },
                )
            }
            SitePackagesDiagnostic::MissingDependency {
                package,
                requirement,
            } => (
                package,
                DiagnosticKindReport::MissingDependency {
                    requirement: RequirementReport::from(requirement),
                },
            ),
            SitePackagesDiagnostic::IncompatibleDependency {
                package,
                version,
                requirement,
            } => (
                package,
                DiagnosticKindReport::IncompatibleDependency {
                    installed_version: version.to_string(),
                    requirement: RequirementReport::from(requirement),
                },
            ),
            SitePackagesDiagnostic::DuplicatePackage { package, paths } => {
                let mut paths = paths
                    .iter()
                    .map(|path| PortablePathBuf::from(path.as_path()).to_string())
                    .collect::<Vec<_>>();
                paths.sort_unstable();
                (package, DiagnosticKindReport::DuplicatePackage { paths })
            }
        };
        Self {
            package: package.clone(),
            detail,
        }
    }
}

fn serialize_diagnostics<S>(
    diagnostics: &[SitePackagesDiagnostic],
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    // Sort the serialized values, not interpreter discovery or marker construction order.
    let mut diagnostics = diagnostics
        .iter()
        .map(DiagnosticReport::from)
        .collect::<Vec<_>>();
    diagnostics.sort_unstable();
    diagnostics.serialize(serializer)
}

/// JSON report and JSONL record schemas for pip-check.
#[cfg(feature = "schemars")]
pub fn pip_check_schemas() -> (schemars::Schema, schemars::Schema) {
    uv_command_support::report::report_schemas::<Report>()
}
