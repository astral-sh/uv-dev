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
    /// Index of a preference to include in the candidate ranking.
    ///
    /// The first candidate is always included, so its field holds the
    /// number of indices instead. Zero means rank the original list.
    rank: u32,
    marker: UniversalMarker,
    index: PreferenceIndex,
    pin: Pin,
    source: PreferenceSource,
}

impl Entry {
    #[inline(never)]
    pub(crate) fn for_ranking(rows: &[Self]) -> SmallVec<[&Self; 3]> {
        let count = rows.first().map_or(0, |first| first.rank as usize);
        if count == 0 || count == rows.len() {
            return rows.iter().collect();
        }
        Self::retained(rows, count).collect()
    }

    fn retained(rows: &[Self], count: usize) -> impl Iterator<Item = &Self> {
        std::iter::once(&rows[0]).chain(rows[1..count].iter().map(|slot| &rows[slot.rank as usize]))
    }

    /// Append in insertion order for hash and yank lookups. For ranking,
    /// index the first occurrence of each preference. Conflict groups often
    /// differ even when the PEP 508 marker, pin, index and source all agree.
    ///
    /// Keep two rows per index so sorting still compares each marker.
    /// These comparisons populate the marker interner. Preserve comparison
    /// order as well if any marker might need deep recursion.
    #[inline(never)]
    fn push(rows: &mut Vec<Self>, mut entry: Self) {
        let len = rows.len();
        if len == 7 && rows.iter().all(|row| simple_ranges(row.marker.pep508())) {
            // Start with the identity mapping for the short original list.
            rows[0].rank = 7;
            for (i, row) in (1u32..).zip(&mut rows[1..]) {
                row.rank = i;
            }
        }
        let count = rows.first().map_or(0, |first| first.rank as usize);
        if count > 0 {
            let mut index_count = 0;
            let mut known_marker = false;
            let mut duplicate = false;
            for row in Self::retained(rows, count) {
                let same_marker = row.marker.pep508() == entry.marker.pep508();
                known_marker |= same_marker;
                if row.index == entry.index {
                    index_count += 1;
                    duplicate |= same_marker
                        && row.source == entry.source
                        && row.pin.version == entry.pin.version
                        && row.pin.version.release().len() == entry.pin.version.release().len();
                    if duplicate && index_count >= 2 {
                        break;
                    }
                }
            }
            if !duplicate || index_count < 2 {
                // Stop indexing if we encounter a complex marker or too many
                // distinct candidates. All original preferences are still available.
                if let Ok(ordinal) = u32::try_from(len)
                    && count < 256
                    && (known_marker || simple_ranges(entry.marker.pep508()))
                {
                    let slot = rows.get_mut(count).unwrap_or(&mut entry);
                    slot.rank = ordinal;
                    rows[0].rank += 1;
                } else {
                    rows[0].rank = 0;
                }
            }
        }
        rows.push(entry);
    }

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

/// In decision order, the finite set of range variables comes before the
/// unbounded Boolean variables (`in`, extras, etc.). When one operand is
/// range-only, comparing it with any other marker has bounded depth.
#[inline(never)]
fn simple_ranges(root: MarkerTree) -> bool {
    let mut pending = SmallVec::<[MarkerTree; 8]>::new();
    pending.push(root);
    for _ in 0..128 {
        let Some(node) = pending.pop() else {
            return true;
        };
        match node.kind() {
            MarkerTreeKind::True | MarkerTreeKind::False => {}
            MarkerTreeKind::Version(marker) if marker.edges().len() <= 8 => {
                pending.extend(marker.edges().map(|(_, child)| child));
            }
            MarkerTreeKind::VersionString(marker) if marker.edges().len() <= 8 => {
                pending.extend(marker.edges().map(|(_, child)| child));
            }
            MarkerTreeKind::String(marker) if marker.children().len() <= 8 => {
                pending.extend(marker.children().map(|(_, child)| child));
            }
            _ => return false,
        }
    }
    false
}

/// A set of pinned packages that should be preserved during resolution, if possible.
///
/// The marker is the marker of the fork that resolved to the pin, if any.
///
/// Preferences should be prioritized first by whether their marker matches and then by the order
/// they are stored, so that a lockfile has higher precedence than sibling forks.
#[derive(Debug, Clone, Default)]
pub struct Preferences(FxHashMap<PackageName, Vec<Entry>>);

impl Preferences {
    /// Create a map of pinned packages from an iterator of [`Preference`] entries.
    ///
    /// The provided [`ResolverEnvironment`] will be used to filter the preferences
    /// to an applicable subset.
    pub fn from_iter(
        preferences: impl IntoIterator<Item = Preference>,
        env: &ResolverEnvironment,
    ) -> Self {
        let mut map = FxHashMap::<PackageName, Vec<_>>::default();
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
                Entry::push(
                    map.entry(preference.name).or_default(),
                    Entry {
                        rank: 0,
                        marker: UniversalMarker::TRUE,
                        index: preference.index,
                        pin: Pin {
                            version: preference.version,
                            hashes: preference.hashes,
                        },
                        source: preference.source,
                    },
                );
            } else {
                for fork_marker in preference.fork_markers {
                    Entry::push(
                        map.entry(preference.name.clone()).or_default(),
                        Entry {
                            rank: 0,
                            marker: fork_marker,
                            index: preference.index.clone(),
                            pin: Pin {
                                version: preference.version.clone(),
                                hashes: preference.hashes.clone(),
                            },
                            source: preference.source,
                        },
                    );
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
        Entry::push(
            self.0.entry(package_name).or_default(),
            Entry {
                rank: 0,
                marker: markers,
                index: PreferenceIndex::from(index),
                pin: pin.into(),
                source,
            },
        );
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
                    .iter()
                    .map(|entry| (&entry.marker, &entry.index, entry.pin.version())),
            )
        })
    }

    /// Return the pinned version for a package, if any.
    pub(crate) fn get(&self, package_name: &PackageName) -> &[Entry] {
        self.0
            .get(package_name)
            .map(Vec::as_slice)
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
            .flatten()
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
