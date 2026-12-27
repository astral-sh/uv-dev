use std::collections::btree_map::Entry;

use uv_configuration::{ExcludeNewerPackage, PrereleasePackage};
use uv_distribution_types::ExtraBuildVariables;
use uv_workspace::pyproject::ExtraBuildDependencies;

use crate::{FilesystemOptions, TlsOptions};

/// Combine higher-priority settings (`self`) with a lower-priority source.
///
/// Each derived field declares how to handle an explicit value in both sources.
/// Defaults for absent settings are applied after combining.
pub trait Combine {
    #[must_use]
    fn combine(self, lower: Self) -> Self;
}

/// Retain file-local markers used to reject project-only keys in a `uv.toml`.
pub(crate) fn keep_local(
    higher: Option<serde::de::IgnoredAny>,
    _lower: Option<serde::de::IgnoredAny>,
) -> Option<serde::de::IgnoredAny> {
    higher
}

/// Merge two explicit values, treating absence as an identity.
pub(crate) fn if_both<T>(
    merge: impl FnOnce(T, T) -> T,
) -> impl FnOnce(Option<T>, Option<T>) -> Option<T> {
    move |higher, lower| match (higher, lower) {
        (Some(higher), Some(lower)) => Some(merge(higher, lower)),
        (higher, lower) => higher.or(lower),
    }
}

/// Append lower-priority entries. An explicit empty list still inherits entries.
pub(crate) fn append<T>(higher: Option<Vec<T>>, lower: Option<Vec<T>>) -> Option<Vec<T>> {
    if_both(|mut higher: Vec<T>, lower| {
        higher.extend(lower);
        higher
    })(higher, lower)
}

impl Combine for Option<FilesystemOptions> {
    fn combine(self, lower: Self) -> Self {
        if_both(|FilesystemOptions(higher), FilesystemOptions(lower)| {
            FilesystemOptions(higher.combine(lower))
        })(self, lower)
    }
}

impl Combine for TlsOptions {
    fn combine(self, lower: Self) -> Self {
        // The highest-priority file that sets either key selects all CA stores.
        if self.tls_ca_store.is_some() || self.system_certs.is_some() {
            self
        } else {
            lower
        }
    }
}

impl Combine for ExcludeNewerPackage {
    fn combine(mut self, lower: Self) -> Self {
        for (package, setting) in lower {
            self.entry(package).or_insert(setting);
        }
        self
    }
}

impl Combine for PrereleasePackage {
    fn combine(mut self, lower: Self) -> Self {
        for (package, mode) in lower {
            self.entry(package).or_insert(mode);
        }
        self
    }
}

impl Combine for ExtraBuildDependencies {
    fn combine(mut self, lower: Self) -> Self {
        for (package, dependencies) in lower {
            match self.entry(package) {
                Entry::Vacant(entry) => {
                    entry.insert(dependencies);
                }
                Entry::Occupied(mut entry) => entry.get_mut().extend(dependencies),
            }
        }
        self
    }
}

impl Combine for ExtraBuildVariables {
    fn combine(mut self, lower: Self) -> Self {
        for (package, variables) in lower {
            match self.entry(package) {
                Entry::Vacant(entry) => {
                    entry.insert(variables);
                }
                Entry::Occupied(mut entry) => {
                    for (key, value) in variables {
                        entry.get_mut().entry(key).or_insert(value);
                    }
                }
            }
        }
        self
    }
}
