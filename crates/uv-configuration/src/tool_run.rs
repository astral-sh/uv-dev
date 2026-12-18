use std::fmt::Display;

use itertools::Itertools;

use uv_errors::{Hinted, Hints};
use uv_normalize::{GroupName, PackageName};
use uv_pep508::{Requirement, VersionOrUrl};
use uv_pypi_types::VerbatimParsedUrl;

/// The user-facing command used to invoke a tool run.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ToolRunCommand {
    /// via the `uvx` alias
    Uvx,
    /// via `uv tool run`
    ToolRun,
}

impl Display for ToolRunCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uvx => write!(f, "uvx"),
            Self::ToolRun => write!(f, "uv tool run"),
        }
    }
}

/// An upgrade or reinstall operation explicitly requested on the tool command line.
#[derive(Debug, Clone)]
pub enum ToolRunFlag {
    Upgrade,
    UpgradePackage(Vec<Requirement<VerbatimParsedUrl>>),
    UpgradeGroup(Vec<GroupName>),
    Reinstall,
    ReinstallPackage(Vec<PackageName>),
}

impl Display for ToolRunFlag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Upgrade => "--upgrade",
            Self::UpgradePackage(_) => "--upgrade-package",
            Self::UpgradeGroup(_) => "--upgrade-group",
            Self::Reinstall => "--reinstall",
            Self::ReinstallPackage(_) => "--reinstall-package",
        })
    }
}

/// The tool environment for which to suggest an alternative to a maintenance flag.
#[derive(Debug, Clone)]
pub enum ToolRunTarget {
    /// An installed tool that satisfies the run's requirements.
    Installed(PackageName),
    /// A bare package request that can use `@latest`. Keep the executable's spelling.
    Package {
        name: PackageName,
        executable: String,
    },
    /// A package supplying a different command via `--from`.
    From {
        name: PackageName,
        executable: String,
    },
    /// An explicit version, source, or extra requirement must be respected.
    Constrained,
    /// Installed tools are explicitly excluded from this run.
    Isolated,
    Python,
    Latest,
}

/// An upgrade or reinstall requested via `uv tool run` or `uvx`.
///
/// The flag identifies the requested operation. The target determines whether
/// the hint should update an installed tool or affect only this invocation.
#[derive(Debug, thiserror::Error)]
#[error("{reason} via `{command}`. Use of `{flag}` in `{command}` will become an error in a future release", reason = .flag.reason())]
pub struct ToolRunFlagError {
    pub flag: ToolRunFlag,
    pub command: ToolRunCommand,
    pub target: ToolRunTarget,
}

impl ToolRunFlag {
    fn reason(&self) -> &'static str {
        match self {
            Self::Upgrade => "Tools cannot be upgraded",
            Self::Reinstall => "Tools cannot be reinstalled",
            Self::UpgradePackage(_) => "Packages cannot be upgraded",
            Self::ReinstallPackage(_) => "Packages cannot be reinstalled",
            Self::UpgradeGroup(_) => "Dependency groups cannot be upgraded",
        }
    }
}

impl Hinted for ToolRunFlagError {
    fn hints(&self) -> Hints<'_> {
        let command = self.command;
        match (&self.flag, &self.target) {
            (_, ToolRunTarget::Python | ToolRunTarget::Latest) => Hints::none(),
            (ToolRunFlag::Upgrade, ToolRunTarget::Installed(name)) => Hints::from(format!(
                "Use `uv tool upgrade {name}` to upgrade the installed tool"
            )),
            (ToolRunFlag::Upgrade, ToolRunTarget::Package { name, executable }) => {
                Hints::from(format!(
                    "Use `{command} {executable}@latest` to run the latest version of `{name}`"
                ))
            }
            (ToolRunFlag::Upgrade, ToolRunTarget::From { name, executable }) => {
                Hints::from(format!(
                    "Use `{command} --from {name}@latest {executable}` to run the latest version of `{name}`"
                ))
            }
            (ToolRunFlag::Upgrade, ToolRunTarget::Constrained | ToolRunTarget::Isolated) => {
                Hints::from("Use `--refresh` to refresh cached data for this run")
            }
            (ToolRunFlag::Reinstall, ToolRunTarget::Installed(name)) => Hints::from(format!(
                "Use `uv tool upgrade {name} --reinstall` to reinstall the tool"
            )),
            (ToolRunFlag::Reinstall, ToolRunTarget::Isolated) => {
                Hints::from("Use `--no-cache` to run the tool in a fresh environment")
            }
            (
                ToolRunFlag::Reinstall,
                ToolRunTarget::Package { .. }
                | ToolRunTarget::From { .. }
                | ToolRunTarget::Constrained,
            ) => Hints::from("Use `--isolated --no-cache` to run the tool in a fresh environment"),
            (ToolRunFlag::UpgradePackage(packages), target) => {
                upgrade_package_hints(packages, target)
            }
            (ToolRunFlag::ReinstallPackage(packages), ToolRunTarget::Installed(name)) => {
                let packages = packages.iter().format(" --reinstall-package ");
                Hints::from(format!(
                    "To reinstall packages in `{name}`, use `uv tool upgrade {name} --reinstall-package {packages}`"
                ))
            }
            (ToolRunFlag::ReinstallPackage(packages), _) => refresh_hints(packages.iter()),
            (ToolRunFlag::UpgradeGroup(groups), _) => {
                let groups = groups.iter().format(" --upgrade-group ");
                Hints::from(format!(
                    "To upgrade dependencies in a project, use `uv lock --upgrade-group {groups}`"
                ))
            }
        }
    }
}

/// A cache refresh takes package names only. Use `--with` for a one-off run
/// when dropping a version constraint or extra would change the request.
fn upgrade_package_hints(
    packages: &[Requirement<VerbatimParsedUrl>],
    target: &ToolRunTarget,
) -> Hints<'static> {
    // Never echo URLs or arbitrary marker expressions into a shell command.
    if packages.iter().any(|package| {
        matches!(package.version_or_url, Some(VersionOrUrl::Url(_))) || !package.marker.is_true()
    }) {
        return Hints::none();
    }

    let is_plain = |package: &Requirement<VerbatimParsedUrl>| {
        package.version_or_url.is_none() && package.extras.is_empty()
    };
    let requirements = packages.iter().map(|package| {
        if is_plain(package) {
            package.name.to_string()
        } else {
            format!("'{package}'")
        }
    });

    if let ToolRunTarget::Installed(name) = target {
        let packages = requirements.format(" --upgrade-package ");
        Hints::from(format!(
            "To upgrade packages in `{name}`, use `uv tool upgrade {name} --upgrade-package {packages}`"
        ))
    } else if packages.iter().all(is_plain) {
        refresh_hints(packages.iter().map(|package| &package.name))
    } else {
        let packages = requirements.format(" --with ");
        Hints::from(format!(
            "Use `--with {packages}` to specify requirements for this run"
        ))
    }
}

fn refresh_hints<'a>(packages: impl Iterator<Item = &'a PackageName>) -> Hints<'static> {
    let packages = packages.format(" --refresh-package ");
    Hints::from(format!(
        "Use `--refresh-package {packages}` to refresh cached package data for this run"
    ))
}
