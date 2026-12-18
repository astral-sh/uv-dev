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
        with: Vec<Requirement<VerbatimParsedUrl>>,
    },
    /// A package supplying a different command via `--from`.
    From {
        name: PackageName,
        executable: String,
        with: Vec<Requirement<VerbatimParsedUrl>>,
    },
    /// The requested version, source, or environment precludes a simple `@latest` command.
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
            (ToolRunFlag::Upgrade, target) => target.upgrade_hint(command),
            (ToolRunFlag::Reinstall, ToolRunTarget::Installed(name)) => Hints::from(format!(
                "Use `uv tool upgrade {name} --reinstall` to reinstall the tool"
            )),
            (
                ToolRunFlag::Reinstall | ToolRunFlag::ReinstallPackage(_),
                ToolRunTarget::Isolated,
            ) => Hints::from("Use `--no-cache` to run the tool in a fresh environment"),
            (
                ToolRunFlag::Reinstall | ToolRunFlag::ReinstallPackage(_),
                ToolRunTarget::Package { .. }
                | ToolRunTarget::From { .. }
                | ToolRunTarget::Constrained,
            ) => Hints::from("Use `--isolated --no-cache` to run the tool in a fresh environment"),
            (ToolRunFlag::UpgradePackage(packages), target) => {
                upgrade_package_hints(command, packages, target)
            }
            (ToolRunFlag::ReinstallPackage(packages), ToolRunTarget::Installed(name)) => {
                let packages = packages.iter().format(" --reinstall-package ");
                Hints::from(format!(
                    "To reinstall packages in `{name}`, use `uv tool upgrade {name} --reinstall-package {packages}`"
                ))
            }
            (ToolRunFlag::UpgradeGroup(groups), _) => {
                let groups = groups.iter().format(" --upgrade-group ");
                Hints::from(format!(
                    "To upgrade dependencies in a project, use `uv lock --upgrade-group {groups}`"
                ))
            }
        }
    }
}

impl ToolRunTarget {
    fn upgrade_hint(&self, command: ToolRunCommand) -> Hints<'static> {
        match self {
            Self::Installed(name) => Hints::from(format!(
                "Use `uv tool upgrade {name}` to upgrade the installed tool"
            )),
            Self::Package {
                name,
                executable,
                with,
            } => latest_hint(command, name, with, format_args!("{executable}@latest")),
            Self::From {
                name,
                executable,
                with,
            } => latest_hint(
                command,
                name,
                with,
                format_args!("--from {name}@latest {executable}"),
            ),
            Self::Constrained | Self::Isolated | Self::Python | Self::Latest => Hints::none(),
        }
    }
}

/// Suggest a one-off run of the latest tool without dropping additional dependencies.
fn latest_hint(
    command: ToolRunCommand,
    name: &PackageName,
    with: &[Requirement<VerbatimParsedUrl>],
    target: impl Display,
) -> Hints<'static> {
    let mut invocation = command.to_string();
    for requirement in with {
        let Some(argument) = requirement_argument(requirement) else {
            return Hints::none();
        };
        invocation.push_str(" --with ");
        invocation.push_str(&argument);
    }
    Hints::from(format!(
        "Use `{invocation} {target}` to run the latest version of `{name}`"
    ))
}

/// Render a parsed registry requirement as one shell argument. URLs can contain
/// credentials and markers can contain arbitrary strings, so omit those hints.
fn requirement_argument(requirement: &Requirement<VerbatimParsedUrl>) -> Option<String> {
    if !requirement.marker.is_true()
        || matches!(requirement.version_or_url, Some(VersionOrUrl::Url(_)))
    {
        return None;
    }
    if is_package_name(requirement) {
        Some(requirement.name.to_string())
    } else {
        // Double quotes protect version operators in both POSIX shells and cmd.exe.
        Some(format!(r#""{requirement}""#))
    }
}

fn is_package_name(requirement: &Requirement<VerbatimParsedUrl>) -> bool {
    requirement.extras.is_empty()
        && match &requirement.version_or_url {
            None => true,
            Some(VersionOrUrl::VersionSpecifier(specifiers)) => specifiers.is_empty(),
            Some(VersionOrUrl::Url(_)) => false,
        }
}

/// A cache refresh takes package names only. Use `--with` for a one-off run
/// when dropping a version constraint or extra would change the request.
fn upgrade_package_hints(
    command: ToolRunCommand,
    packages: &[Requirement<VerbatimParsedUrl>],
    target: &ToolRunTarget,
) -> Hints<'static> {
    let Some(requirements) = packages
        .iter()
        .map(requirement_argument)
        .collect::<Option<Vec<_>>>()
    else {
        return Hints::none();
    };

    if let ToolRunTarget::Installed(name) = target {
        let packages = requirements.iter().format(" --upgrade-package ");
        Hints::from(format!(
            "To upgrade packages in `{name}`, use `uv tool upgrade {name} --upgrade-package {packages}`"
        ))
    } else if packages.iter().all(is_package_name) {
        if let [package] = packages
            && let ToolRunTarget::Package { name, .. } | ToolRunTarget::From { name, .. } = target
            && package.name == *name
        {
            return target.upgrade_hint(command);
        }
        let packages = requirements.iter().format(" --refresh-package ");
        Hints::from(format!(
            "Use `--refresh-package {packages}` to check for newer versions when resolving dependencies"
        ))
    } else {
        let packages = requirements.iter().format(" --with ");
        Hints::from(format!(
            "Use `--with {packages}` to specify requirements for this run"
        ))
    }
}
