//! How `uv pip` decides which wheels and source builds are forbidden.

use std::fmt;

use uv_configuration::{
    BuildOptions, FormatRestrictions, PackageNameSpecifier, PackageSelector,
    RequirementsBuildDirectives,
};
use uv_normalize::PackageName;
use uv_static::InvalidEnvironmentVariable;

use crate::{BuildEnvironment, PipOptions, ResolverInstallerSchema};

/// Commands with pip build flags consult the corresponding environment defaults.
/// Explicit invocation and file restrictions apply in either case.
#[derive(Clone, Copy, Debug)]
pub enum PipBuildEnvironment {
    Apply,
    Ignore,
}

/// Both namespaces contribute bans. The command must select which of these
/// defaults apply before it can resolve against requirements.
pub(super) struct ConfiguredBans(PipBuildInputs);

impl ConfiguredBans {
    /// For example, `pip.no-build = false` leaves a shared `no-build = true` in effect.
    pub(super) fn take(pip: &mut PipOptions, shared: &mut ResolverInstallerSchema) -> Self {
        let pip = PipBuildDirectives::take(pip);
        Self(PipBuildInputs {
            wheels: FormatRestrictions {
                pip: pip.wheels.into_selector(),
                shared: PackageSelector::from_args(
                    shared.no_binary.take(),
                    shared.no_binary_package.take().unwrap_or_default(),
                ),
                ..FormatRestrictions::default()
            },
            builds: FormatRestrictions {
                pip: pip.builds.into_selector(),
                shared: PackageSelector::from_args(
                    shared.no_build.take(),
                    shared.no_build_package.take().unwrap_or_default(),
                ),
                ..FormatRestrictions::default()
            },
        })
    }

    /// Only commands with build arguments apply the corresponding environment defaults.
    pub(super) fn select(
        self,
        cli: PipBuildDirectives,
        build_environment: PipBuildEnvironment,
        env: BuildEnvironment,
    ) -> Result<PipBuildInputs, InvalidEnvironmentVariable> {
        let files = self.0;
        let env = match build_environment {
            PipBuildEnvironment::Apply => env,
            PipBuildEnvironment::Ignore => BuildEnvironment {
                no_binary: Ok(None),
                no_build: Ok(None),
                no_binary_package: None,
                no_build_package: None,
            },
        };
        Ok(PipBuildInputs {
            wheels: cli
                .wheels
                .select(env.no_binary, env.no_binary_package, files.wheels)?,
            builds: cli
                .builds
                .select(env.no_build, env.no_build_package, files.builds)?,
        })
    }
}

pub(super) struct PipBuildDirectives {
    wheels: PipFormatBan,
    builds: PipFormatBan,
}

impl PipBuildDirectives {
    pub(super) fn take(options: &mut PipOptions) -> Self {
        Self {
            wheels: PipFormatBan {
                all: None,
                packages: options.no_binary.take().unwrap_or_default(),
            },
            builds: PipFormatBan {
                all: options.no_build.take(),
                packages: options.only_binary.take().unwrap_or_default(),
            },
        }
    }
}

struct PipFormatBan {
    all: Option<bool>,
    packages: Vec<PackageNameSpecifier>,
}

impl PipFormatBan {
    fn into_selector(self) -> PackageSelector {
        PackageSelector::from_pip_args(self.packages, self.all.unwrap_or_default())
    }

    /// A CLI boolean or sentinel skips both environment and file defaults.
    /// An environment boolean skips file defaults. Listed names extend them.
    fn select(
        self,
        env: Result<Option<bool>, InvalidEnvironmentVariable>,
        env_names: Option<Vec<PackageName>>,
        files: FormatRestrictions,
    ) -> Result<FormatRestrictions, InvalidEnvironmentVariable> {
        let replaces_defaults = self.all.is_some()
            || self.packages.iter().any(|rule| match rule {
                PackageNameSpecifier::All | PackageNameSpecifier::None => true,
                PackageNameSpecifier::Package(_) => false,
            });
        let cli = self.into_selector();
        if replaces_defaults {
            return Ok(FormatRestrictions {
                cli,
                ..FormatRestrictions::default()
            });
        }
        // An invalid environment default errors only if selected, before opening requirements.
        let all = env?;
        let environment = PackageSelector::from_args(all, env_names.unwrap_or_default());
        let defaults = if all.is_some() {
            FormatRestrictions::default()
        } else {
            files
        };
        Ok(FormatRestrictions {
            cli,
            environment,
            ..defaults
        })
    }
}

/// Keep command-line and environment defaults alongside file declarations
/// until the command has collected its requirements.
#[derive(Clone)]
pub struct PipBuildInputs {
    wheels: FormatRestrictions,
    builds: FormatRestrictions,
}

pub struct PipBuildResolution {
    pub options: BuildOptions,
    /// Only restrictions in requirements inputs suppress the Python version
    /// mismatch warning during compilation.
    pub requirements_restrict_builds: bool,
}

impl PipBuildInputs {
    pub fn resolve(self, requirements: RequirementsBuildDirectives) -> PipBuildResolution {
        let requirements = requirements.into_bans();
        PipBuildResolution {
            requirements_restrict_builds: !requirements.no_build.is_none(),
            options: BuildOptions {
                no_binary: self.wheels.resolve_legacy(requirements.no_binary),
                no_build: self.builds.resolve_legacy(requirements.no_build),
            },
        }
    }
}

impl fmt::Debug for PipBuildInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // --show-settings displays invocation defaults without opening requirements.
        self.clone()
            .resolve(RequirementsBuildDirectives::default())
            .options
            .fmt(f)
    }
}

#[cfg(test)]
mod tests;
