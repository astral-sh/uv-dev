use std::str::FromStr;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use tracing::trace;

use uv_distribution_types::{IndexUrl, InstalledDist, InstalledDistKind};
use uv_normalize::PackageName;
use uv_pep440::{Operator, Version};
use uv_pep508::{MarkerTree, MarkerTreeKind, VersionOrUrl};
use uv_pypi_types::{HashDigest, HashDigests, HashError};
use uv_requirements_txt::{RequirementEntry, RequirementsTxtRequirement};

use crate::ResolverEnvironment;
use crate::universal_marker::UniversalMarker;

#[derive(thiserror::Error, Debug)]
pub enum PreferenceError {
    #[error(transparent)]
    Hash(#[from] HashError),
}

/// A pinned requirement, as extracted from a `requirements.txt` file.
#[derive(Clone, Debug)]
pub struct Preference {
    name: PackageName,
    version: Version,
    /// The markers on the requirement itself (those after the semicolon).
    marker: MarkerTree,
    /// The index URL of the package, if any.
    index: PreferenceIndex,
    /// If coming from a package with diverging versions, the markers of the forks this preference
    /// is part of, otherwise `None`.
    fork_markers: Vec<UniversalMarker>,
    hashes: HashDigests,
    /// The source of the preference.
    source: PreferenceSource,
}

impl Preference {
    /// Create a [`Preference`] from a [`RequirementEntry`].
    pub fn from_entry(entry: RequirementEntry) -> Result<Option<Self>, PreferenceError> {
        let RequirementsTxtRequirement::Named(requirement) = entry.requirement else {
            return Ok(None);
        };

        let Some(VersionOrUrl::VersionSpecifier(specifier)) = requirement.version_or_url.as_ref()
        else {
            trace!("Excluding {requirement} from preferences due to non-version specifier");
            return Ok(None);
        };

        let [specifier] = specifier.as_ref() else {
            trace!("Excluding {requirement} from preferences due to multiple version specifiers");
            return Ok(None);
        };

        if *specifier.operator() != Operator::Equal {
            trace!("Excluding {requirement} from preferences due to inexact version specifier");
            return Ok(None);
        }

        // A false marker cannot select this pin, even during universal resolution.
        // Resolving a variant alternative can also leave only an unrequested extra.
        // TODO(konsti): Check extras on all output pins. If parsing already simplified
        // a variant expression to an extra-only marker, universal resolution reuses the pin.
        let marker = requirement.marker.resolve_variants_off();
        if marker.is_false()
            || (marker != requirement.marker && !marker.evaluate_optional_environment(None, &[]))
        {
            return Ok(None);
        }

        Ok(Some(Self {
            name: requirement.name,
            version: specifier.version().clone(),
            marker,
            // `requirements.txt` doesn't have fork annotations.
            fork_markers: vec![],
            // `requirements.txt` doesn't allow a requirement to specify an explicit index.
            index: PreferenceIndex::Any,
            hashes: entry
                .hashes
                .iter()
                .map(String::as_str)
                .map(HashDigest::from_str)
                .collect::<Result<_, _>>()?,
            source: PreferenceSource::RequirementsTxt,
        }))
    }

    /// Create a preference for a version recorded in a lockfile.
    pub fn from_locked(
        name: PackageName,
        version: Version,
        index: Option<IndexUrl>,
        fork_markers: Vec<UniversalMarker>,
    ) -> Self {
        Self {
            name,
            version,
            marker: MarkerTree::TRUE,
            index: PreferenceIndex::from(index),
            fork_markers,
            hashes: HashDigests::empty(),
            source: PreferenceSource::Lock,
        }
    }

    /// Create a [`Preference`] from an installed distribution.
    pub fn from_installed(dist: &InstalledDist) -> Option<Self> {
        let InstalledDistKind::Registry(dist) = &dist.kind else {
            return None;
        };
        Some(Self {
            name: dist.name.clone(),
            version: dist.version.clone(),
            marker: MarkerTree::TRUE,
            index: PreferenceIndex::Any,
            fork_markers: vec![],
            hashes: HashDigests::empty(),
            source: PreferenceSource::Environment,
        })
    }

    /// Return the [`PackageName`] of the package for this [`Preference`].
    pub fn name(&self) -> &PackageName {
        &self.name
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreferenceIndex {
    /// The preference should match to any index.
    Any,
    /// The preference should match to an implicit index.
    Implicit,
    /// The preference should match to a specific index.
    Explicit(IndexUrl),
}

impl PreferenceIndex {
    /// Returns `true` if the preference matches the given explicit [`IndexUrl`].
    pub(crate) fn matches(&self, index: &IndexUrl) -> bool {
        match self {
            Self::Any => true,
            Self::Implicit => false,
            Self::Explicit(preference) => {
                // Preferences are stored in the lockfile without credentials, while the index URL
                // in locations such as `pyproject.toml` may contain credentials.
                *preference.url() == *index.without_credentials()
            }
        }
    }
}

impl From<Option<IndexUrl>> for PreferenceIndex {
    fn from(index: Option<IndexUrl>) -> Self {
        match index {
            Some(index) => Self::Explicit(index),
            None => Self::Implicit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreferenceSource {
    /// The preference is from an installed package in the environment.
    Environment,
    /// The preference is from a `uv.ock` file.
    Lock,
    /// The preference is from a `requirements.txt` file.
    RequirementsTxt,
    /// The preference is from the current solve.
    Resolver,
}

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    marker: UniversalMarker,
    index: PreferenceIndex,
    pin: Pin,
    source: PreferenceSource,
}

impl Entry {
    /// Return the [`UniversalMarker`] associated with the entry.
    pub(crate) fn marker(&self) -> &UniversalMarker {
        &self.marker
    }

    /// Return the [`IndexUrl`] associated with the entry, if any.
    pub(crate) fn index(&self) -> &PreferenceIndex {
        &self.index
    }

    /// Return the pinned data associated with the entry.
    pub(crate) fn pin(&self) -> &Pin {
        &self.pin
    }

    /// Return the source of the entry.
    pub(crate) fn source(&self) -> PreferenceSource {
        self.source
    }
}

#[derive(Debug, Clone, Default)]
struct PreferenceList {
    entries: Vec<Entry>,
    choices: Option<Box<Choices>>,
}

impl PreferenceList {
    fn push(&mut self, entry: Entry) {
        // Most names have few preferences. Only build an index if preferences
        // start accumulating across forks.
        if self.entries.len() == 8 {
            let mut choices = Box::<Choices>::default();
            if self.entries.iter().all(|entry| choices.record(entry)) {
                self.choices = Some(choices);
            }
        }
        if let Some(choices) = &mut self.choices
            && !choices.record(&entry)
        {
            self.choices = None;
        }
        self.entries.push(entry);
    }

    fn choices(&self) -> &[Entry] {
        self.choices
            .as_deref()
            .map_or(&self.entries, |choices| choices.0.as_slice())
    }
}

/// A subsequence of the preferences, in insertion order, for candidate selection.
#[derive(Debug, Clone, Default)]
struct Choices(SmallVec<[Entry; 1]>);

impl Choices {
    /// Returns false if selection should continue with the original list.
    fn record(&mut self, entry: &Entry) -> bool {
        // Drop this row if an earlier row would return the same candidate and
        // matches at least the same environments. Even if neither marker matches,
        // the earlier row will sort first. Keeping it in place preserves ties
        // with other, equally ranked pins.
        let version = entry.pin.version();
        let marker = entry.marker.pep508();
        // Comparing a platform marker can cache part of a later intersection.
        // Leave those comparisons in place, since skipping one can make a later
        // comparison recurse through a much deeper diagram.
        if !marker.has_read_only_disjointness() {
            return false;
        }
        if self.0.iter().any(|first| {
            first.pin.version() == version
                && first.pin.version().release().len() == version.release().len()
                && (first.source == entry.source || !version.any_prerelease())
                && first.index == entry.index
                && Self::covers(first.marker.pep508(), marker)
        }) {
            return true;
        }

        // Bound both the scan above and the extra storage per name. If the
        // selector will still need to sort, optimize simple version forks and
        // leave recursive comparisons of compound markers on their usual path.
        if self.0.len() == 32 || (!self.0.is_empty() && !Self::simple(marker)) {
            return false;
        }
        if let [first] = self.0.as_slice()
            && !Self::simple(first.marker.pep508())
        {
            return false;
        }

        // Selection doesn't read hashes. Keep them only in the original list.
        self.0.push(Entry {
            marker: entry.marker,
            index: entry.index.clone(),
            pin: version.clone().into(),
            source: entry.source,
        });
        true
    }

    fn simple(marker: MarkerTree) -> bool {
        if let MarkerTreeKind::Version(node) = marker.kind() {
            return node.edges().len() <= 8
                && node
                    .edges()
                    .all(|(_, child)| child.is_true() || child.is_false());
        }
        marker.is_true() || marker.is_false()
    }

    fn covers(first: MarkerTree, later: MarkerTree) -> bool {
        if first == later || first.is_true() || later.is_false() {
            return true;
        }
        let (MarkerTreeKind::Version(a), MarkerTreeKind::Version(b)) = (first.kind(), later.kind())
        else {
            return false;
        };
        if a.key() != b.key() || a.edges().len() > 4 || b.edges().len() > 4 {
            return false;
        }
        // Wherever the earlier row might be false, the later one must be false.
        // This is sufficient to prove coverage without traversing either diagram.
        a.edges().all(|(x, earlier)| {
            earlier.is_true()
                || b.edges()
                    .all(|(y, later)| later.is_false() || x.is_disjoint(y))
        })
    }
}

/// A set of pinned packages that should be preserved during resolution, if possible.
///
/// The marker is the marker of the fork that resolved to the pin, if any.
///
/// Preferences should be prioritized first by whether their marker matches and then by the order
/// they are stored, so that a lockfile has higher precedence than sibling forks.
#[derive(Debug, Clone, Default)]
pub struct Preferences(FxHashMap<PackageName, PreferenceList>);

impl Preferences {
    /// Create a map of pinned packages from an iterator of [`Preference`] entries.
    ///
    /// The provided [`ResolverEnvironment`] will be used to filter the preferences
    /// to an applicable subset.
    pub fn from_iter(
        preferences: impl IntoIterator<Item = Preference>,
        env: &ResolverEnvironment,
    ) -> Self {
        let mut map = FxHashMap::<PackageName, PreferenceList>::default();
        for preference in preferences {
            // Filter non-matching preferences when resolving for an environment.
            if let Some(markers) = env.marker_environment() {
                if !preference.marker.evaluate(markers, &[]) {
                    trace!("Excluding {preference} from preferences due to unmatched markers");
                    continue;
                }

                if !preference.fork_markers.is_empty() {
                    if !preference
                        .fork_markers
                        .iter()
                        .any(|marker| marker.evaluate_no_extras(markers))
                    {
                        trace!(
                            "Excluding {preference} from preferences due to unmatched fork markers"
                        );
                        continue;
                    }
                }
            }

            // Flatten the list of markers into individual entries.
            if preference.fork_markers.is_empty() {
                map.entry(preference.name).or_default().push(Entry {
                    marker: UniversalMarker::TRUE,
                    index: preference.index,
                    pin: Pin {
                        version: preference.version,
                        hashes: preference.hashes,
                    },
                    source: preference.source,
                });
            } else {
                for fork_marker in preference.fork_markers {
                    map.entry(preference.name.clone()).or_default().push(Entry {
                        marker: fork_marker,
                        index: preference.index.clone(),
                        pin: Pin {
                            version: preference.version.clone(),
                            hashes: preference.hashes.clone(),
                        },
                        source: preference.source,
                    });
                }
            }
        }

        Self(map)
    }

    /// Insert a preference at the back.
    pub(crate) fn insert(
        &mut self,
        package_name: PackageName,
        index: Option<IndexUrl>,
        markers: UniversalMarker,
        pin: impl Into<Pin>,
        source: PreferenceSource,
    ) {
        self.0.entry(package_name).or_default().push(Entry {
            marker: markers,
            index: PreferenceIndex::from(index),
            pin: pin.into(),
            source,
        });
    }

    /// Returns an iterator over the preferences.
    pub(crate) fn iter(
        &self,
    ) -> impl Iterator<
        Item = (
            &PackageName,
            impl Iterator<Item = (&UniversalMarker, &PreferenceIndex, &Version)>,
        ),
    > {
        self.0.iter().map(|(name, preferences)| {
            (
                name,
                preferences
                    .entries
                    .iter()
                    .map(|entry| (&entry.marker, &entry.index, entry.pin.version())),
            )
        })
    }

    pub(crate) fn all(&self, package_name: &PackageName) -> &[Entry] {
        self.0
            .get(package_name)
            .map(|list| list.entries.as_slice())
            .unwrap_or_default()
    }

    /// Return the preferences to consider when selecting a candidate.
    pub(crate) fn get(&self, package_name: &PackageName) -> &[Entry] {
        self.0
            .get(package_name)
            .map(PreferenceList::choices)
            .unwrap_or_default()
    }

    /// Return the hashes for a package, if the version matches that of the pin.
    pub(crate) fn match_hashes(
        &self,
        package_name: &PackageName,
        version: &Version,
    ) -> Option<&[HashDigest]> {
        self.0
            .get(package_name)
            .into_iter()
            .flat_map(|list| &list.entries)
            .find(|entry| entry.pin.version() == version)
            .map(|entry| entry.pin.hashes())
    }
}

impl std::fmt::Display for Preference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}=={}", self.name, self.version)
    }
}

/// The pinned data associated with a package in a locked `requirements.txt` file (e.g., `flask==1.2.3`).
#[derive(Debug, Clone)]
pub(crate) struct Pin {
    version: Version,
    hashes: HashDigests,
}

impl Pin {
    /// Return the version of the pinned package.
    pub(crate) fn version(&self) -> &Version {
        &self.version
    }

    /// Return the hashes of the pinned package.
    fn hashes(&self) -> &[HashDigest] {
        self.hashes.as_slice()
    }
}

impl From<Version> for Pin {
    fn from(version: Version) -> Self {
        Self {
            version,
            hashes: HashDigests::empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn skip_covered_preferences() {
        let row = |marker: &str| Entry {
            marker: UniversalMarker::from_combined(marker.parse().unwrap()),
            index: PreferenceIndex::Any,
            pin: Version::new([1]).into(),
            source: PreferenceSource::Lock,
        };
        let mut list = PreferenceList::default();
        list.push(row("python_version != '3.13'"));
        for _ in 0..8 {
            list.push(row("python_version >= '3.14' and extra == 'optional'"));
        }
        assert_eq!(list.choices().len(), 1);
        list.push(row("python_version == '3.13'"));
        assert_eq!(list.choices().len(), 2);

        // Restore every comparison when a platform intersection may be cached.
        list.push(row("python_version >= '3.14' and sys_platform == 'linux'"));
        assert_eq!(list.choices().len(), 11);
    }

    /// Test that [`PreferenceIndex::matches`] correctly ignores credentials when comparing URLs.
    ///
    /// This is relevant for matching lockfile preferences (stored without credentials)
    /// against index URLs from pyproject.toml (which may include usernames for auth).
    #[test]
    fn test_preference_index_matches_ignores_credentials() {
        // URL without credentials (as stored in lockfile)
        let index_without_creds = IndexUrl::from_str("https:/pypi_index.com/simple").unwrap();

        // URL with username (as specified in pyproject.toml)
        let index_with_username =
            IndexUrl::from_str("https://username@pypi_index.com/simple").unwrap();

        let preference = PreferenceIndex::Explicit(index_without_creds.clone());

        assert!(
            preference.matches(&index_with_username),
            "PreferenceIndex should match URLs that differ only in username"
        );
    }
}
