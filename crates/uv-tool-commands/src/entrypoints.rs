use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::bail;
use itertools::Itertools;
use owo_colors::OwoColorize;

use uv_distribution_types::{CachedDist, InstalledDist, Name};
use uv_install_operations::CheckInstall;
use uv_installer::{Plan, SitePackages};
use uv_normalize::PackageName;
use uv_python_interpreter::PythonEnvironment;
use uv_tool::{InstalledTools, Tool, entrypoint_paths, installed_script_paths};

use crate::common::{NoExecutablesError, ToolEnvironmentBackup};
use crate::ownership::{owned_executables, same_destination};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolAction {
    Install,
    ForceInstall,
    Upgrade,
}

/// The executable destinations a tool can update or remove without `--force`.
pub(super) struct ToolExecutables<'a> {
    tools: &'a InstalledTools,
    pub(super) backup: Option<ToolEnvironmentBackup>,
    pub(super) action: ToolAction,
    pub(super) directory: PathBuf,
    pub(super) name: &'a PackageName,
    pub(super) packages: &'a [PackageName],
    pub(super) owned: BTreeSet<PathBuf>,
    pub(super) existing: bool,
    pub(super) providers_changed: bool,
}

impl<'a> ToolExecutables<'a> {
    pub(super) fn new(
        name: &'a PackageName,
        packages: &'a [PackageName],
        tools: &'a InstalledTools,
        receipt: Option<&Tool>,
        action: ToolAction,
    ) -> anyhow::Result<Self> {
        let owned = if let Some(receipt) = receipt {
            owned_executables(
                tools,
                name,
                receipt
                    .entrypoints()
                    .iter()
                    .map(|entry| entry.install_path.clone()),
            )?
        } else {
            BTreeSet::new()
        };
        Ok(Self {
            tools,
            backup: None,
            action,
            directory: uv_tool::tool_executable_dir()?,
            name,
            packages,
            owned,
            existing: receipt.is_some(),
            providers_changed: false,
        })
    }

    /// Whether this package contributes executables to the tool.
    fn exports(&self, name: &PackageName) -> bool {
        self.name == name || self.packages.contains(name)
    }

    pub(super) fn check_targets<'p>(
        &self,
        targets: impl IntoIterator<Item = (&'p PackageName, &'p PathBuf)>,
    ) -> anyhow::Result<()> {
        let mut owners = BTreeMap::new();
        let mut conflicts = BTreeSet::new();
        for (package, target) in targets {
            let filename = target.file_name().unwrap_or_default();
            if let Some(previous) = owners.insert(filename, package) {
                check_provider(filename, previous.as_str(), package.as_str())?;
            }
            if self.action == ToolAction::ForceInstall
                || matching_destination(&self.owned, target).is_some()
            {
                continue;
            }
            // A dangling symlink is still someone else's directory entry.
            match fs_err::symlink_metadata(target) {
                Ok(_) => {
                    conflicts.insert(filename.to_string_lossy());
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        if !owners.values().all_equal() {
            check_aliases(&self.directory, owners)?;
        }
        if !conflicts.is_empty() {
            let (plural, verb) = if conflicts.len() == 1 {
                ("", "exists")
            } else {
                ("s", "exist")
            };
            let overwrite = if self.existing {
                "uv tool install --force"
            } else {
                "--force"
            };
            bail!(
                "Executable{plural} already {verb}: {} (use `{overwrite}` to overwrite)",
                conflicts.iter().map(|name| name.bold()).join(", ")
            );
        }
        Ok(())
    }
}

pub(super) fn matching_destination<'a>(
    paths: &'a BTreeSet<PathBuf>,
    target: &Path,
) -> Option<&'a Path> {
    paths
        .get(target)
        .or_else(|| paths.iter().find(|path| same_destination(path, target)))
        .map(PathBuf::as_path)
}

fn check_provider(filename: &OsStr, previous: &str, package: &str) -> anyhow::Result<()> {
    if package != previous {
        bail!(
            "Executable `{}` is provided by both `{}` and `{}`",
            filename.to_string_lossy(),
            package.min(previous),
            package.max(previous)
        );
    }
    Ok(())
}

/// New command names can alias each other before either launcher exists. For ambiguous
/// spellings, let the filesystem decide which names refer to the same directory entry.
fn check_aliases(directory: &Path, owners: BTreeMap<&OsStr, &PackageName>) -> anyhow::Result<()> {
    let mut folded = BTreeSet::new();
    if owners
        .keys()
        .all(|name| name.as_encoded_bytes().is_ascii() && folded.insert(name.to_ascii_lowercase()))
    {
        return Ok(());
    }
    fs_err::create_dir_all(directory)?;
    let probe = tempfile::tempdir_in(directory)?;
    for (filename, package) in owners {
        let path = probe.path().join(filename);
        match fs_err::File::create_new(&path) {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(package.as_str().as_bytes())?;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                check_provider(filename, &fs_err::read_to_string(&path)?, package.as_str())?;
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

impl CheckInstall for ToolExecutables<'_> {
    /// Check the prospective exports while the old distributions are still installed.
    fn check_install(
        &mut self,
        environment: &PythonEnvironment,
        installs: &[CachedDist],
        uninstalls: &[InstalledDist],
        pending: Option<&Plan>,
    ) -> anyhow::Result<()> {
        let pending_exports = pending.is_some_and(|plan| {
            plan.remote.iter().any(|dist| self.exports(dist.name()))
                || plan.extraneous.iter().any(|dist| self.exports(dist.name()))
        });
        if self.action == ToolAction::Upgrade {
            let changed = installs
                .iter()
                .map(Name::name)
                .chain(uninstalls.iter().map(Name::name))
                .any(|name| self.exports(name));
            if !pending_exports && !changed {
                return Ok(());
            }
            // Replacing a package can change its scripts even at the same version.
            // Refresh the exported copies so they still match on Windows.
            self.providers_changed |= changed;
        }
        // Shared builds may discover new commands only after this phase changes the
        // environment. Update a copy and check all exports together in the next phase.
        if pending_exports {
            self.backup = Some(ToolEnvironmentBackup::for_shared_builds(
                self.tools, self.name,
            )?);
            return Ok(());
        }
        let mut targets = Vec::new();
        let layout = environment.interpreter().layout();
        let site_packages = SitePackages::from_environment(environment)?;
        let paths_for = |package: &PackageName| -> anyhow::Result<Vec<PathBuf>> {
            if let Some(wheel) = installs.iter().find(|dist| dist.name() == package) {
                Ok(installed_script_paths(&layout, wheel.path())?)
            } else if let Some(dist) = site_packages.get_packages(package).first()
                && !uninstalls.iter().any(|dist| dist.name() == package)
            {
                Ok(entrypoint_paths(&site_packages, package, dist.version())?
                    .into_iter()
                    .map(|(_, path)| path)
                    .collect())
            } else {
                Ok(Vec::new())
            }
        };
        for package in self.packages.iter().chain([self.name]).unique() {
            let paths = paths_for(package)?;
            // The receipt identifies providers by their commands. Reject an upgrade
            // that would erase the last one before uninstalling the old package.
            if package != self.name && paths.is_empty() && self.action == ToolAction::Upgrade {
                return Err(NoExecutablesError::Dependency {
                    package: package.clone(),
                }
                .into());
            }
            if package == self.name && paths.is_empty() {
                let executable = format!("{package}{}", std::env::consts::EXE_SUFFIX);
                let matching_dependency_packages = installs
                    .iter()
                    .map(Name::name)
                    .chain(site_packages.iter().map(Name::name))
                    .unique()
                    .filter(|name| {
                        paths_for(name).is_ok_and(|paths| {
                            paths.iter().any(|path| {
                                path.file_name()
                                    .is_some_and(|name| name == executable.as_str())
                            })
                        })
                    })
                    .cloned()
                    .collect();
                return Err(NoExecutablesError::Replacement {
                    package: package.clone(),
                    matching_dependency_packages,
                }
                .into());
            }
            for source in paths {
                if let Some(filename) = source.file_name() {
                    targets.push((package, self.directory.join(filename)));
                }
            }
        }
        self.check_targets(targets.iter().map(|(package, path)| (*package, path)))?;
        // A launcher or the receipt can still fail to install after the old scripts are gone.
        if self.existing
            && self.backup.is_none()
            && (!installs.is_empty() || !uninstalls.is_empty())
        {
            self.backup = Some(ToolEnvironmentBackup::snapshot(self.tools, self.name)?);
        }
        Ok(())
    }
}

/// Recover launcher ownership when the receipt is unreadable.
pub(super) fn recover_executables(
    tools: &InstalledTools,
    name: &PackageName,
) -> Result<BTreeSet<PathBuf>, uv_tool::Error> {
    let directory = uv_tool::tool_executable_dir()?;
    #[cfg(unix)]
    let mut directories = vec![tools.tool_dir(name).join("bin")];
    #[cfg(windows)]
    let mut directories = crate::ownership::scripts_directories(&tools.tool_dir(name));
    directories.retain(|path| path.is_dir());
    // A wheel's data files may be nested below the scripts directory. uv exports
    // each one under its basename. Do not follow directory symlinks.
    let mut targets = BTreeSet::new();
    while let Some(parent) = directories.pop() {
        for entry in fs_err::read_dir(parent)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                directories.push(entry.path());
            } else {
                targets.insert(directory.join(entry.file_name()));
            }
        }
    }
    owned_executables(tools, name, targets)
}
