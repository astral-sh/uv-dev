use std::borrow::Cow;

use serde::{Serialize, Serializer};

use uv_command_support::SchemaReport;
use uv_fs::PortablePathBuf;
use uv_python_managed::ManagedPythonInstallation;
use uv_python_types::{PythonInstallationKey, PythonRequest};
use uv_redacted::SafeUrl;

use super::PythonReport;

/// The managed Python upgrade results, including partial work when the command fails.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
pub(super) struct UpgradeReport {
    schema: SchemaReport,
    /// One outcome per requested target, ordered by selector and installation key.
    /// Reinstalling `any` can expand a selector to several targets.
    upgrades: Vec<ReportedUpgrade>,
    /// Changes to launchers outside the requested upgrades. Finalization also
    /// updates minor-version links for other installed versions of Python.
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_executables: Option<NonEmpty<ExecutableChange>>,
    /// Failures affecting the overall operation.
    errors: Vec<UpgradeError>,
}

/// Invalid selectors can include URLs, e.g., from a misconfigured `UV_PYTHON`.
pub(super) fn request_label(request: &PythonRequest) -> Cow<'_, str> {
    let label = request.to_canonical_string();
    if !SafeUrl::looks_like_url(&label) {
        return label;
    }
    let Ok(url) = SafeUrl::parse(&label) else {
        return Cow::Borrowed("<invalid URL>");
    };
    Cow::Owned(url.into_report_url().to_string())
}

/// Mutable inventory while requests are resolved, installed and finalized.
#[derive(Debug, Default)]
pub(super) struct UpgradeInventory {
    pub(super) upgrades: Vec<UpgradeEntry>,
    pub(super) additional_executables: Vec<ExecutableChange>,
    pub(super) errors: Vec<UpgradeError>,
}

impl UpgradeInventory {
    pub(super) fn start_requests(&mut self, requests: &[PythonRequest]) {
        self.upgrades = requests
            .iter()
            .map(|request| UpgradeEntry::pending(request, Vec::new()))
            .collect();
    }

    pub(super) fn fail_request(&mut self, index: usize, error: UpgradeError) {
        self.upgrades[index].errors.push(error);
    }

    pub(super) fn into_report(mut self) -> UpgradeReport {
        self.upgrades.sort_by(|a, b| {
            a.request
                .cmp(&b.request)
                .then_with(|| a.selected_key().cmp(&b.selected_key()))
        });
        UpgradeReport {
            schema: SchemaReport::default(),
            upgrades: self
                .upgrades
                .into_iter()
                .map(UpgradeEntry::into_report)
                .collect(),
            additional_executables: NonEmpty::new(self.additional_executables),
            errors: self.errors,
        }
    }

    /// Capture an installation before any later finalization or bytecode error can stop the run.
    pub(super) fn record_installation(&mut self, installation: &ManagedPythonInstallation) {
        for entry in &mut self.upgrades {
            if let Some(selected) = &mut entry.selected
                && &selected.target.key == installation.key()
            {
                selected.installed = Some(installation.into());
            }
        }
    }

    pub(super) fn fail_installation(&mut self, key: &PythonInstallationKey, error: UpgradeError) {
        for entry in &mut self.upgrades {
            if entry.selected_key() == Some(key) {
                entry.errors.push(error);
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct UpgradeEntry {
    request: String,
    pub(super) from: Vec<InstallationReport>,
    pub(super) selected: Option<SelectedInstallation>,
    pub(super) errors: Vec<UpgradeError>,
    pub(super) executables: Vec<ExecutableChange>,
}

#[derive(Debug)]
pub(super) struct SelectedInstallation {
    pub(super) target: UpgradeTarget,
    installed: Option<InstallationReport>,
    pub(super) completed: Option<InstallationAction>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum InstallationAction {
    Downloaded,
    Reused,
}

/// The installation selected for this request, even if its download or installation failed.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
pub(super) struct UpgradeTarget {
    /// Installation key as used by `uv python list`.
    #[serde(serialize_with = "serialize_key")]
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    pub(super) key: PythonInstallationKey,
    /// Build identifier from the catalog, when available.
    build: Option<&'static str>,
}

fn serialize_key<S: Serializer>(
    key: &PythonInstallationKey,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(key)
}

impl UpgradeEntry {
    pub(super) fn pending(request: &PythonRequest, from: Vec<InstallationReport>) -> Self {
        Self {
            request: request_label(request).into_owned(),
            from,
            selected: None,
            errors: Vec::new(),
            executables: Vec::new(),
        }
    }

    pub(super) fn select(&mut self, key: &PythonInstallationKey, build: Option<&'static str>) {
        self.selected = Some(SelectedInstallation {
            target: UpgradeTarget {
                key: key.clone(),
                build,
            },
            installed: None,
            completed: None,
        });
    }

    pub(super) fn selected_key(&self) -> Option<&PythonInstallationKey> {
        self.selected.as_ref().map(|selected| &selected.target.key)
    }

    fn into_report(mut self) -> ReportedUpgrade {
        self.from.sort_by(|a, b| {
            a.key
                .cmp(&b.key)
                .then_with(|| a.location.build.cmp(&b.location.build))
        });
        self.errors.sort_unstable();
        self.errors.dedup();
        let executables = self.executables;
        let outcome = match (NonEmpty::new(self.errors), self.selected) {
            (
                None,
                Some(SelectedInstallation {
                    target,
                    installed: Some(to),
                    completed: Some(action),
                }),
            ) => match (NonEmpty::new(self.from), action) {
                (None, _) => UpgradeOutcome::Installed(CompletedChange {
                    from: [],
                    target,
                    to,
                    executables,
                }),
                (Some(from), InstallationAction::Downloaded) => {
                    let reinstalled = from.0.contains(&to);
                    let change = CompletedChange {
                        from,
                        target,
                        to,
                        executables,
                    };
                    if reinstalled {
                        UpgradeOutcome::Reinstalled(change)
                    } else {
                        UpgradeOutcome::Upgraded(change)
                    }
                }
                (Some(from), InstallationAction::Reused) => match NonEmpty::new(executables) {
                    None => UpgradeOutcome::NoOp(CompletedChange {
                        from,
                        target,
                        to,
                        executables: [],
                    }),
                    Some(executables) => UpgradeOutcome::UpdatedExecutables(CompletedChange {
                        from,
                        target,
                        to,
                        executables,
                    }),
                },
            },
            (errors, selected) => {
                let destination = match selected {
                    None => PartialDestination::Unresolved { target: (), to: () },
                    Some(selected) => PartialDestination::Selected {
                        target: selected.target,
                        to: selected.installed.map(Box::new),
                    },
                };
                let change = PartialChange {
                    from: self.from,
                    destination,
                    executables,
                };
                match errors {
                    None => UpgradeOutcome::NotCompleted(change),
                    Some(errors) => UpgradeOutcome::Failed { change, errors },
                }
            }
        };
        ReportedUpgrade {
            request: self.request,
            outcome,
        }
    }
}

/// An individual upgrade and the changes already made on its behalf.
/// `target` identifies the selection and `to` describes the resulting installation, if any.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false)))]
struct ReportedUpgrade {
    /// Canonical selector, inferred from the installed versions when omitted on the command line.
    request: String,
    #[serde(flatten)]
    outcome: UpgradeOutcome,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
enum UpgradeOutcome {
    /// Work stopped before this request completed.
    NotCompleted(PartialChange),
    /// The selected installation and its executables were already available.
    NoOp(CompletedChange<NonEmpty<InstallationReport>, [ExecutableChange; 0]>),
    /// Installed a Python for a selector with no previous matching installation.
    Installed(CompletedChange<[InstallationReport; 0]>),
    /// Installed a different version or build for this selector.
    Upgraded(CompletedChange<NonEmpty<InstallationReport>>),
    /// Installed the same version and build again.
    Reinstalled(CompletedChange<NonEmpty<InstallationReport>>),
    /// Reused the selected installation and updated its executables.
    UpdatedExecutables(CompletedChange<NonEmpty<InstallationReport>, NonEmpty<ExecutableChange>>),
    /// One or more stages of this request failed.
    Failed {
        #[serde(flatten)]
        change: PartialChange,
        errors: NonEmpty<UpgradeError>,
    },
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schemars", schemars(inline))]
struct CompletedChange<Previous, Executables = Vec<ExecutableChange>> {
    /// Matching installations observed before the upgrade. Older versions can remain installed.
    from: Previous,
    target: UpgradeTarget,
    to: InstallationReport,
    /// Launcher paths changed during this operation.
    executables: Executables,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schemars", schemars(inline))]
struct PartialChange {
    /// Matching installations observed before the upgrade.
    from: Vec<InstallationReport>,
    #[serde(flatten)]
    destination: PartialDestination,
    /// Launcher paths changed before the operation stopped.
    executables: Vec<ExecutableChange>,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum PartialDestination {
    Unresolved {
        target: (),
        to: (),
    },
    Selected {
        target: UpgradeTarget,
        /// Installation present before the operation stopped, if available.
        to: Option<Box<InstallationReport>>,
    },
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schemars", schemars(inline, extend("minItems" = 1)))]
struct NonEmpty<T>(Vec<T>);

impl<T> NonEmpty<T> {
    fn new(items: Vec<T>) -> Option<Self> {
        (!items.is_empty()).then_some(Self(items))
    }
}

pub(super) type InstallationReport = PythonReport<Installation>;

/// A managed installation. The key and build together identify the distribution.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub(super) struct Installation {
    /// Root directory of the managed installation.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
    /// Build identifier read from the managed installation, when available.
    build: Option<String>,
}

impl From<&ManagedPythonInstallation> for InstallationReport {
    fn from(installation: &ManagedPythonInstallation) -> Self {
        Self::new(
            installation.key(),
            Installation {
                path: installation.path().into(),
                build: installation.build().map(str::to_owned),
            },
        )
    }
}

/// A change to a launcher for a managed Python installation.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize)]
pub(super) struct ExecutableChange {
    /// Path of the launcher.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    pub(super) path: PortablePathBuf,
    /// Managed installation reached by this path before the upgrade, if any.
    pub(super) from: Option<InstallationReport>,
    /// Managed installation reached by this path after the upgrade, if any.
    pub(super) to: Option<InstallationReport>,
}

/// Stage where the upgrade encountered a problem.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(super) enum UpgradeError {
    /// Resolving the selector against the download catalog.
    Resolve,
    /// Validating the selector for a patch upgrade.
    InvalidRequest,
    /// Downloading or extracting the selected Python.
    Download,
    /// Creating an executable in the binary directory.
    Executable,
    /// Registering an installation in the Windows registry.
    Registry,
    /// The download was prohibited by the Python download policy.
    DownloadsDisabled,
    /// Preparing the installed interpreter for use.
    Finalize,
    /// Updating the shared minor-version link.
    MinorVersionLink,
    /// Compiling standard library bytecode.
    Bytecode,
    /// The installation operation terminated with an error.
    Operation,
}

/// JSON report and JSONL record schemas for python-upgrade.
#[cfg(feature = "schemars")]
pub fn python_upgrade_schemas() -> (schemars::Schema, schemars::Schema) {
    uv_command_support::report::report_schemas::<UpgradeReport>()
}
