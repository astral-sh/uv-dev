use uv_normalize::PackageName;
pub use uv_pypi_types::BuildKind;

use crate::{PackageNameSpecifier, PackageSelector};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum BuildOutput {
    /// Send the build backend output to `stderr`.
    Stderr,
    /// Send the build backend output to `tracing`.
    Debug,
    /// Do not display the build backend output.
    Quiet,
}

/// A format restriction in a requirements file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequirementsBuildDirective {
    NoBinary(PackageNameSpecifier),
    OnlyBinary(PackageNameSpecifier),
}

/// Only scripts declare boolean build defaults among requirements inputs.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScriptBuildDirectives {
    pub no_binary: Option<bool>,
    pub no_binary_package: Vec<PackageName>,
    pub no_build: Option<bool>,
    pub no_build_package: Vec<PackageName>,
}

/// Effective restrictions from requirements inputs in reader order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RequirementsBuildDirectives {
    wheels: PackageSelector,
    builds: PackageSelector,
}

impl From<ScriptBuildDirectives> for RequirementsBuildDirectives {
    fn from(script: ScriptBuildDirectives) -> Self {
        Self {
            wheels: PackageSelector::from_args(script.no_binary, script.no_binary_package),
            builds: PackageSelector::from_args(script.no_build, script.no_build_package),
        }
    }
}

impl RequirementsBuildDirectives {
    /// Each line contributes an independent ban. A `:none:` leaves earlier
    /// bans in effect and a `:all:` absorbs package names on either side.
    pub fn apply_line_legacy(&mut self, directive: RequirementsBuildDirective) {
        match directive {
            RequirementsBuildDirective::NoBinary(rule) => self.wheels.extend(rule.into()),
            RequirementsBuildDirective::OnlyBinary(rule) => self.builds.extend(rule.into()),
        }
    }

    pub fn is_empty_legacy(&self) -> bool {
        self.wheels.is_none() && self.builds.is_none()
    }

    pub fn extend(&mut self, later: Self) {
        self.wheels.extend(later.wheels);
        self.builds.extend(later.builds);
    }

    /// Packages for which the requirements forbid wheels.
    pub fn no_binary(&self) -> &PackageSelector {
        &self.wheels
    }

    /// Packages for which the requirements forbid source builds.
    pub fn no_build(&self) -> &PackageSelector {
        &self.builds
    }

    pub fn into_bans(self) -> BuildOptions {
        BuildOptions {
            no_binary: self.wheels,
            no_build: self.builds,
        }
    }
}

/// Each source's effective restriction on one format. Keep the CLI's named
/// bans separate from broader defaults through requirements collection.
#[derive(Clone, Default)]
pub struct FormatRestrictions {
    pub cli: PackageSelector,
    pub environment: PackageSelector,
    pub pip: PackageSelector,
    pub shared: PackageSelector,
}

impl FormatRestrictions {
    /// An all-package ban absorbs named bans, including names selected on the CLI.
    /// This can grant permission at the per-package check in [`BuildOptions`].
    pub fn resolve_legacy(self, requirements: PackageSelector) -> PackageSelector {
        let Self {
            cli: mut denied,
            environment,
            pip,
            shared,
        } = self;
        denied.extend(environment);
        denied.extend(pip);
        denied.extend(shared);
        denied.extend(requirements);
        denied
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct BuildOptions {
    pub no_binary: PackageSelector,
    pub no_build: PackageSelector,
}

impl BuildOptions {
    pub fn no_binary_package(&self, package_name: &PackageName) -> bool {
        bans_package_legacy(&self.no_binary, &self.no_build, package_name)
    }

    pub fn no_build_package(&self, package_name: &PackageName) -> bool {
        bans_package_legacy(&self.no_build, &self.no_binary, package_name)
    }

    pub fn no_build_requirement(&self, package_name: Option<&PackageName>) -> bool {
        match package_name {
            Some(name) => self.no_build_package(name),
            None => self.no_build_all(),
        }
    }

    fn no_build_all(&self) -> bool {
        matches!(self.no_build, PackageSelector::All)
    }
}

/// A named ban overrides a global ban on the opposite format. For example,
/// `no_binary = [a]` with `no_build = All` permits a build of `a`. It matters
/// whether `All` absorbed a named CLI ban in [`FormatRestrictions::resolve_legacy`].
fn bans_package_legacy(
    ban: &PackageSelector,
    opposite: &PackageSelector,
    name: &PackageName,
) -> bool {
    match (ban, opposite) {
        (PackageSelector::None, _) => false,
        (PackageSelector::Packages(names), _) => names.contains(name),
        (PackageSelector::All, PackageSelector::Packages(exceptions)) => !exceptions.contains(name),
        (PackageSelector::All, _) => true,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub enum IndexStrategy {
    /// Only use results from the first index that returns a match for a given package name.
    ///
    /// While this differs from pip's behavior, it's the default index strategy as it's the most
    /// secure.
    #[default]
    #[cfg_attr(feature = "clap", clap(alias = "first-match"))]
    FirstIndex,
    /// Search for every package name across all indexes, exhausting the versions from the first
    /// index before moving on to the next.
    ///
    /// In this strategy, we look for every package across all indexes. When resolving, we attempt
    /// to use versions from the indexes in order, such that we exhaust all available versions from
    /// the first index before moving on to the next. Further, if a version is found to be
    /// incompatible in the first index, we do not reconsider that version in subsequent indexes,
    /// even if the secondary index might contain compatible versions (e.g., variants of the same
    /// versions with different ABI tags or Python version constraints).
    ///
    /// See: <https://peps.python.org/pep-0708/>
    #[cfg_attr(feature = "clap", clap(alias = "unsafe-any-match"))]
    #[serde(alias = "unsafe-any-match")]
    UnsafeFirstMatch,
    /// Search for every package name across all indexes, preferring the "best" version found. If a
    /// package version is in multiple indexes, only look at the entry for the first index.
    ///
    /// In this strategy, we look for every package across all indexes. When resolving, we consider
    /// all versions from all indexes, choosing the "best" version found (typically, the highest
    /// compatible version).
    ///
    /// This most closely matches pip's behavior, but exposes the resolver to "dependency confusion"
    /// attacks whereby malicious actors can publish packages to public indexes with the same name
    /// as internal packages, causing the resolver to install the malicious package in lieu of
    /// the intended internal package.
    ///
    /// See: <https://peps.python.org/pep-0708/>
    UnsafeBestMatch,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use anyhow::Error;

    use super::*;

    #[test]
    fn no_build_from_args() -> Result<(), Error> {
        assert_eq!(
            PackageSelector::from_pip_args(vec![PackageNameSpecifier::from_str(":all:")?], false),
            PackageSelector::All,
        );
        assert_eq!(
            PackageSelector::from_pip_args(vec![PackageNameSpecifier::from_str(":all:")?], true),
            PackageSelector::All,
        );
        assert_eq!(
            PackageSelector::from_pip_args(vec![PackageNameSpecifier::from_str(":none:")?], true),
            PackageSelector::All,
        );
        assert_eq!(
            PackageSelector::from_pip_args(vec![PackageNameSpecifier::from_str(":none:")?], false),
            PackageSelector::None,
        );
        assert_eq!(
            PackageSelector::from_pip_args(
                vec![
                    PackageNameSpecifier::from_str("foo")?,
                    PackageNameSpecifier::from_str("bar")?
                ],
                false
            ),
            PackageSelector::Packages(vec![
                PackageName::from_str("foo")?,
                PackageName::from_str("bar")?
            ]),
        );
        assert_eq!(
            PackageSelector::from_pip_args(
                vec![
                    PackageNameSpecifier::from_str("test")?,
                    PackageNameSpecifier::All
                ],
                false
            ),
            PackageSelector::All,
        );
        assert_eq!(
            PackageSelector::from_pip_args(
                vec![
                    PackageNameSpecifier::from_str("foo")?,
                    PackageNameSpecifier::from_str(":none:")?,
                    PackageNameSpecifier::from_str("bar")?
                ],
                false
            ),
            PackageSelector::Packages(vec![PackageName::from_str("bar")?]),
        );

        Ok(())
    }
}
