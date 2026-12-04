use std::borrow::Cow;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use uv_normalize::{ExtraName, PackageName};
use uv_pep440::{Version, VersionSpecifiers};
use uv_pep508::Requirement;
use uv_pypi_types::{ResolutionMetadata, VerbatimParsedUrl};

/// Pre-defined [`StaticMetadata`] entries, indexed by [`PackageName`] and [`Version`].
#[derive(Debug, Clone, Default)]
pub struct DependencyMetadata(FxHashMap<PackageName, Vec<StaticMetadata>>);

impl DependencyMetadata {
    /// Index a set of [`StaticMetadata`] entries by [`PackageName`] and [`Version`].
    pub fn from_entries(entries: impl IntoIterator<Item = StaticMetadata>) -> Self {
        let mut map = Self::default();
        for entry in entries {
            map.0.entry(entry.name.clone()).or_default().push(entry);
        }
        map
    }

    /// Retrieve a [`StaticMetadata`] entry by [`PackageName`] and [`Version`].
    pub fn get(
        &self,
        package: &PackageName,
        version: Option<&Version>,
    ) -> Option<ResolutionMetadata> {
        let entries = self.0.get(package)?;
        let selected = Self::select(entries, version);
        match (version, selected) {
            (Some(version), Some((entry, _))) if entry.version.is_some() => {
                debug!("Found dependency metadata entry for `{package}=={version}`");
            }
            (Some(_), Some(_)) => debug!("Found global metadata entry for `{package}`"),
            (None, Some((_, version))) => {
                debug!("Found dependency metadata entry for `{package}` (assuming: `{version}`)");
            }
            (Some(version), None) => {
                warn!("No dependency metadata entry found for `{package}=={version}`");
            }
            (None, None) if entries.len() == 1 => {
                warn!("No version found in dependency metadata entry for `{package}`");
            }
            (None, None) => warn!("Multiple dependency metadata entries found for `{package}`"),
        }
        selected.map(|(entry, version)| entry.resolve(version))
    }

    /// Return the local URL declarations from the metadata selected for this package.
    pub fn local_requirements<'a>(
        &'a self,
        package: &PackageName,
        version: Option<&'a Version>,
    ) -> impl Iterator<Item = crate::Requirement> + 'a {
        let requirements = self
            .0
            .get(package)
            .and_then(|entries| Self::select(entries, version))
            .map(|(entry, _)| entry.requires_dist.as_ref())
            .unwrap_or_default();
        crate::Requirement::file_requirements(requirements.iter().map(Cow::Borrowed))
    }

    fn select<'a>(
        entries: &'a [StaticMetadata],
        version: Option<&'a Version>,
    ) -> Option<(&'a StaticMetadata, &'a Version)> {
        if let Some(version) = version {
            let entry = entries
                .iter()
                .find(|entry| entry.version.as_ref() == Some(version))
                .or_else(|| entries.iter().find(|entry| entry.version.is_none()))?;
            Some((entry, version))
        } else {
            // If no version was requested (i.e., it's a direct URL dependency), allow a single
            // versioned match.
            let [entry] = entries else { return None };
            Some((entry, entry.version.as_ref()?))
        }
    }

    /// Retrieve all [`StaticMetadata`] entries.
    pub fn values(&self) -> impl Iterator<Item = &StaticMetadata> {
        self.0.values().flatten()
    }
}

/// A subset of the Python Package Metadata 2.3 standard as specified in
/// <https://packaging.python.org/specifications/core-metadata/>.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct StaticMetadata {
    // Mandatory fields
    pub name: PackageName,
    #[cfg_attr(
        feature = "schemars",
        schemars(
            with = "Option<String>",
            description = "PEP 440-style package version, e.g., `1.2.3`"
        )
    )]
    pub version: Option<Version>,
    // Optional fields
    #[serde(default)]
    pub requires_dist: Box<[Requirement<VerbatimParsedUrl>]>,
    #[cfg_attr(
        feature = "schemars",
        schemars(
            with = "Option<String>",
            description = "PEP 508-style Python requirement, e.g., `>=3.10`"
        )
    )]
    pub requires_python: Option<VersionSpecifiers>,
    #[serde(default, alias = "provides-extras")]
    pub provides_extra: Box<[ExtraName]>,
}

impl StaticMetadata {
    fn resolve(&self, version: &Version) -> ResolutionMetadata {
        ResolutionMetadata {
            name: self.name.clone(),
            version: version.clone(),
            requires_dist: self.requires_dist.clone(),
            requires_python: self.requires_python.clone(),
            provides_extra: self.provides_extra.clone(),
            dynamic: false,
        }
    }
}
