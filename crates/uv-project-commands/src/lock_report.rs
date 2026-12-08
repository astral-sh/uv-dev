//! Shared lockfile actions and machine-readable results for `uv lock`.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Serialize;

use uv_configuration::DryRun;
use uv_distribution_types::{
    ExcludeNewerOverride, NameRequirementSpecification, RequirementReport,
};
use uv_fs::PortablePathBuf;
use uv_install_operations::report::SchemaReport;
use uv_lock::LockSatisfactionError;
use uv_lock_operations::{LockError, LockMismatchReason, LockMode, LockReporter, LockResult};
use uv_normalize::{ExtraName, PackageName};
use uv_settings::{FrozenSource, LockCheck};

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Status {
    /// The lockfile on disk is up-to-date.
    Fresh,
    /// The lockfile on disk is missing or needs changes.
    Stale { reason: LockReason },
    /// Freshness was deliberately not checked.
    NotChecked,
    /// The operation could not establish freshness.
    Indeterminate,
}

/// Represents the action taken during a lock.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Serialize, Debug, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum LockAction {
    /// The lockfile was used without checking.
    Use,
    /// The lockfile was checked.
    Check,
    /// The lockfile was updated.
    Update,
    /// A new lockfile was created.
    Create,
}

impl LockAction {
    pub(crate) fn from_result(mode: &LockMode<'_>, result: &LockResult) -> Self {
        match mode {
            LockMode::Frozen(_) => Self::Use,
            LockMode::Locked(..) => Self::Check,
            LockMode::Write(_) | LockMode::DryRun(_) => match result {
                LockResult::Unchanged(_) => Self::Check,
                LockResult::Created(_) => Self::Create,
                LockResult::Replaced(_) | LockResult::Updated(..) => Self::Update,
            },
        }
    }

    pub(crate) fn message(self, dry_run: bool) -> Option<&'static str> {
        let message = if dry_run {
            match self {
                Self::Use => return None,
                Self::Check => "Found up-to-date",
                Self::Update => "Would update",
                Self::Create => "Would create",
            }
        } else {
            return None;
        };
        Some(message)
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
pub(crate) struct LockReport {
    schema: SchemaReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
    path: Option<PortablePathBuf>,
    /// Freshness of the lockfile on disk when the operation ended.
    status: Status,
    /// Freshness before an operation that wrote a new lockfile.
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_status: Option<Status>,
    /// The lockfile action. A dry run reports the proposed action.
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<LockAction>,
    dry_run: bool,
}

impl LockReport {
    pub(super) fn new(
        lock_check: LockCheck,
        frozen: Option<FrozenSource>,
        dry_run: DryRun,
    ) -> Self {
        let (action, dry_run) = if frozen.is_some() {
            (Some(LockAction::Use), false)
        } else {
            match lock_check {
                LockCheck::Enabled(_) => (Some(LockAction::Check), false),
                LockCheck::Disabled => (None, dry_run.enabled()),
            }
        };
        Self {
            schema: SchemaReport::default(),
            path: None,
            status: Status::Indeterminate,
            previous_status: None,
            action,
            dry_run,
        }
    }

    pub(super) fn set_path(&mut self, path: &Path) {
        self.path = Some(path.into());
    }

    pub(super) fn operation_success(&mut self, mode: &LockMode<'_>, result: &LockResult) {
        let action = LockAction::from_result(mode, result);
        self.action = Some(action);
        match action {
            LockAction::Use => self.status = Status::NotChecked,
            LockAction::Check => self.status = Status::Fresh,
            LockAction::Create | LockAction::Update => {
                if !self.dry_run {
                    self.previous_status = Some(std::mem::replace(&mut self.status, Status::Fresh));
                }
            }
        }
    }

    pub(super) fn operation_error(&mut self, error: &LockError) {
        if let Status::Stale { .. } = self.status {
            return;
        }
        let reason = match error {
            LockError::MissingLockfile(..) => LockReason::MissingLockfile,
            LockError::LockFormat(..) => LockReason::NonCanonicalFormatting,
            LockError::LockMismatch { .. } => LockReason::LockChanged,
            LockError::LockWorkspaceMismatch(reason, _) => LockReason::from_satisfaction(reason),
            _ => return,
        };
        self.status = Status::Stale { reason };
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum LockReason {
    MissingLockfile,
    UnusableLockfile,
    NonCanonicalFormatting,
    LockChanged,
    ResolutionModeChanged(Difference<String>),
    ForkStrategyChanged(Difference<String>),
    ExcludeNewerChanged {
        #[serde(skip_serializing_if = "Option::is_none")]
        package: Option<PackageName>,
        expected: Option<String>,
        actual: Option<String>,
    },
    MarkerCoverageChanged,
    PythonCoverageChanged,
    EnvironmentsChanged,
    RequiredEnvironmentsChanged,
    MinimumLibcVersionChanged,
    ConflictsChanged,
    RequiresPythonChanged(Difference<String>),
    PrereleaseChanged,
    HashAlgorithmsChanged,
    MembersChanged(Difference<BTreeSet<PackageName>>),
    MemberDefaultGroupsChanged,
    WorkspaceGroupMetadataChanged,
    WorkspaceDefaultGroupsChanged,
    MemberGroupMetadataChanged,
    EditableChanged(PackageDifference<bool>),
    VirtualChanged(PackageDifference<bool>),
    DynamicChanged(PackageDifference<bool>),
    VersionChanged(PackageDifference<String>),
    RequirementsChanged(Difference<Vec<RequirementReport>>),
    ConstraintsChanged(Difference<Vec<RequirementReport>>),
    OverridesChanged,
    ExcludesChanged,
    BuildConstraintsChanged(Difference<Vec<BuildConstraintReport>>),
    DependencyGroupsChanged,
    StaticMetadataChanged,
    MissingRoot {
        package: PackageName,
    },
    AmbiguousRoot {
        package: PackageName,
    },
    MissingRemoteIndex {
        package: PackageName,
    },
    MissingLocalIndex {
        package: PackageName,
    },
    PackageRequirementsChanged(PackageDifference<Vec<RequirementReport>>),
    PackageDependenciesChanged {
        package: PackageName,
    },
    DependencyVersionMismatch(PackageDifference<String>),
    ConflictingDependencySelections,
    PackageDependencyGroupsChanged {
        package: PackageName,
    },
    PackageExtrasChanged(PackageDifference<BTreeSet<ExtraName>>),
    MissingVersion {
        package: PackageName,
    },
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
struct Difference<T> {
    /// The value required by the current inputs.
    expected: T,
    /// The value recorded in the lockfile.
    actual: T,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
struct PackageDifference<T> {
    package: PackageName,
    /// The value required by the current inputs.
    expected: T,
    /// The value recorded in the lockfile.
    actual: T,
}

impl LockReason {
    fn mismatch(reason: &LockMismatchReason) -> Option<Self> {
        Some(match reason {
            // Only edits supply new directory declarations when reusing a lock.
            LockMismatchReason::DirectoryLocations => return None,
            // These options request resolution even for a fresh lockfile.
            LockMismatchReason::Upgrade | LockMismatchReason::Refresh => return None,
            LockMismatchReason::ResolutionMode { locked, requested } => {
                Self::ResolutionModeChanged(Difference {
                    expected: requested.to_string(),
                    actual: locked.to_string(),
                })
            }
            LockMismatchReason::ForkStrategy { locked, requested } => {
                Self::ForkStrategyChanged(Difference {
                    expected: requested.to_string(),
                    actual: locked.to_string(),
                })
            }
            LockMismatchReason::ExcludeNewer {
                change,
                locked,
                requested,
            } => Self::ExcludeNewerChanged {
                package: change.package().cloned(),
                expected: requested.as_ref().map(render_cutoff),
                actual: locked.as_ref().map(render_cutoff),
            },
            LockMismatchReason::ForkEnvironmentCoverage => Self::MarkerCoverageChanged,
            LockMismatchReason::ForkPythonCoverage => Self::PythonCoverageChanged,
            LockMismatchReason::SupportedEnvironments => Self::EnvironmentsChanged,
            LockMismatchReason::RequiredEnvironments => Self::RequiredEnvironmentsChanged,
            LockMismatchReason::MinimumLibcVersion => Self::MinimumLibcVersionChanged,
            LockMismatchReason::Conflicts => Self::ConflictsChanged,
            LockMismatchReason::RequiresPython { locked, requested } => {
                Self::RequiresPythonChanged(Difference {
                    expected: requested.to_string(),
                    actual: locked.to_string(),
                })
            }
            LockMismatchReason::Prerelease => Self::PrereleaseChanged,
            LockMismatchReason::HashAlgorithms => Self::HashAlgorithmsChanged,
            LockMismatchReason::Satisfaction(error) => Self::from_satisfaction(error),
        })
    }

    fn from_satisfaction(error: &LockSatisfactionError) -> Self {
        match error {
            LockSatisfactionError::MismatchedDependencyVersion(package, locked, expected) => {
                Self::DependencyVersionMismatch(PackageDifference {
                    package: package.clone(),
                    expected: expected.to_string(),
                    actual: locked.to_string(),
                })
            }
            LockSatisfactionError::ConflictingDependencySelections(..) => {
                Self::ConflictingDependencySelections
            }
            LockSatisfactionError::MismatchedMembers(expected, actual) => {
                Self::MembersChanged(Difference {
                    expected: expected.clone(),
                    actual: actual.clone(),
                })
            }
            LockSatisfactionError::MismatchedMemberDefaultGroups(..) => {
                Self::MemberDefaultGroupsChanged
            }
            LockSatisfactionError::MismatchedWorkspaceGroupMetadata(..) => {
                Self::WorkspaceGroupMetadataChanged
            }
            LockSatisfactionError::MismatchedWorkspaceDefaultGroups(..) => {
                Self::WorkspaceDefaultGroupsChanged
            }
            LockSatisfactionError::MismatchedMemberGroupMetadata(..) => {
                Self::MemberGroupMetadataChanged
            }
            LockSatisfactionError::ExpectedVirtual(package)
            | LockSatisfactionError::UnexpectedVirtual(package) => {
                let expected = matches!(error, LockSatisfactionError::ExpectedVirtual(_));
                Self::VirtualChanged(PackageDifference {
                    package: package.clone(),
                    expected,
                    actual: !expected,
                })
            }
            LockSatisfactionError::ExpectedEditable(package)
            | LockSatisfactionError::UnexpectedEditable(package) => {
                let expected = matches!(error, LockSatisfactionError::ExpectedEditable(_));
                Self::EditableChanged(PackageDifference {
                    package: package.clone(),
                    expected,
                    actual: !expected,
                })
            }
            LockSatisfactionError::ExpectedDynamicVersion(package)
            | LockSatisfactionError::ExpectedStaticVersion(package) => {
                let expected = matches!(error, LockSatisfactionError::ExpectedDynamicVersion(_));
                Self::DynamicChanged(PackageDifference {
                    package: package.clone(),
                    expected,
                    actual: !expected,
                })
            }
            LockSatisfactionError::MismatchedVersion(package, locked, current) => {
                Self::VersionChanged(PackageDifference {
                    package: package.clone(),
                    expected: current.to_string(),
                    actual: locked.to_string(),
                })
            }
            LockSatisfactionError::MismatchedRequirements(expected, actual) => {
                Self::RequirementsChanged(Difference {
                    expected: expected.iter().map(RequirementReport::from).collect(),
                    actual: actual.iter().map(RequirementReport::from).collect(),
                })
            }
            LockSatisfactionError::MismatchedConstraints(expected, actual) => {
                Self::ConstraintsChanged(Difference {
                    expected: expected.iter().map(RequirementReport::from).collect(),
                    actual: actual.iter().map(RequirementReport::from).collect(),
                })
            }
            LockSatisfactionError::MismatchedOverrides(..) => Self::OverridesChanged,
            LockSatisfactionError::MismatchedExcludes(..) => Self::ExcludesChanged,
            LockSatisfactionError::MismatchedBuildConstraints(expected, actual) => {
                Self::BuildConstraintsChanged(Difference {
                    expected: expected.iter().map(BuildConstraintReport::from).collect(),
                    actual: actual.iter().map(BuildConstraintReport::from).collect(),
                })
            }
            LockSatisfactionError::MismatchedDependencyGroups(..) => Self::DependencyGroupsChanged,
            LockSatisfactionError::MismatchedStaticMetadata(..) => Self::StaticMetadataChanged,
            LockSatisfactionError::MissingRoot(package) => Self::MissingRoot {
                package: package.clone(),
            },
            LockSatisfactionError::AmbiguousRoot(package) => Self::AmbiguousRoot {
                package: package.clone(),
            },
            LockSatisfactionError::MissingRemoteIndex(package, ..) => Self::MissingRemoteIndex {
                package: package.clone(),
            },
            LockSatisfactionError::MissingLocalIndex(package, ..) => Self::MissingLocalIndex {
                package: package.clone(),
            },
            LockSatisfactionError::MismatchedPackageRequirements(package, _, expected, actual) => {
                Self::PackageRequirementsChanged(PackageDifference {
                    package: package.clone(),
                    expected: expected.iter().map(RequirementReport::from).collect(),
                    actual: actual.iter().map(RequirementReport::from).collect(),
                })
            }
            LockSatisfactionError::MismatchedPackageDependencies(package, ..) => {
                Self::PackageDependenciesChanged {
                    package: package.clone(),
                }
            }
            LockSatisfactionError::MismatchedPackageDependencyGroups(package, ..) => {
                Self::PackageDependencyGroupsChanged {
                    package: package.clone(),
                }
            }
            LockSatisfactionError::MismatchedPackageProvidesExtra(package, _, expected, actual) => {
                Self::PackageExtrasChanged(PackageDifference {
                    package: package.clone(),
                    expected: expected.clone(),
                    actual: actual.clone(),
                })
            }
            LockSatisfactionError::MissingVersion(package) => Self::MissingVersion {
                package: package.clone(),
            },
        }
    }
}

fn render_cutoff(setting: &ExcludeNewerOverride) -> String {
    match setting {
        ExcludeNewerOverride::Disabled => "false".to_string(),
        ExcludeNewerOverride::Enabled(cutoff) => match cutoff.span() {
            Some(span) => span.to_string(),
            None => cutoff.timestamp().to_string(),
        },
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
struct BuildConstraintReport {
    #[serde(flatten)]
    requirement: RequirementReport,
    hashes: Vec<String>,
}

impl From<&NameRequirementSpecification> for BuildConstraintReport {
    fn from(constraint: &NameRequirementSpecification) -> Self {
        Self {
            requirement: RequirementReport::from(&constraint.requirement),
            hashes: constraint.hashes.clone(),
        }
    }
}

impl LockReporter for LockReport {
    fn missing(&mut self) {
        self.status = Status::Stale {
            reason: LockReason::MissingLockfile,
        };
    }

    fn mismatch(&mut self, reason: &LockMismatchReason) {
        if let Some(reason) = LockReason::mismatch(reason) {
            self.status = Status::Stale { reason };
        }
    }

    fn resolved(&mut self, result: &LockResult) {
        // A validator may have a more specific explanation than the final comparison.
        if let Status::Stale { .. } = self.status {
            return;
        }
        let reason = match result {
            LockResult::Unchanged(_) => return,
            LockResult::Created(_) => LockReason::MissingLockfile,
            LockResult::Replaced(_) => LockReason::UnusableLockfile,
            LockResult::Updated(..) => LockReason::LockChanged,
        };
        self.status = Status::Stale { reason };
    }
}

/// JSON report and JSONL record schemas for lock.
#[cfg(feature = "schemars")]
pub fn lock_schemas() -> (schemars::Schema, schemars::Schema) {
    uv_command_support::report::report_schemas::<LockReport>()
}
