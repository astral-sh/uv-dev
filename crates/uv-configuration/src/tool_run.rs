use std::fmt::Display;

use uv_normalize::{GroupName, PackageName};
use uv_pep508::Requirement;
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

/// An explicit upgrade or reinstall request on the tool command line.
#[derive(Debug, Clone, Copy)]
pub enum ToolRunFlag<'a> {
    Upgrade,
    UpgradePackage(&'a [Requirement<VerbatimParsedUrl>]),
    UpgradeGroup(&'a [GroupName]),
    Reinstall,
    ReinstallPackage(&'a [PackageName]),
}

impl ToolRunFlag<'_> {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upgrade => "--upgrade",
            Self::UpgradePackage(_) => "--upgrade-package",
            Self::UpgradeGroup(_) => "--upgrade-group",
            Self::Reinstall => "--reinstall",
            Self::ReinstallPackage(_) => "--reinstall-package",
        }
    }
}
