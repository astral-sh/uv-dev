use std::path::PathBuf;
use std::{collections::BTreeMap, num::NonZeroUsize};

use uv_configuration::{
    AddBoundsKind, AnnotationStyle, Attestations, BreakSystemPackagesRequest, BuildIsolation,
    CompileBytecodeRequest, ExcludeNewer, ExcludeNewerPackage, ExportFormat, ForkStrategy,
    IndexStrategy, KeyringProviderType, NoSources, PrereleaseMode, PrereleasePackage, ProxyUrl,
    Reinstall, RequiredVersion, ResolutionMode, TargetTriple, TrustedPublishing, Upgrade,
};
use uv_distribution_types::{
    ConfigSettings, ExcludeNewerOverride, ExcludeNewerValue, ExtraBuildVariables, Index, IndexUrl,
    MinimumLibcVersion, PackageConfigSettings, PipExtraIndex, PipFindLinks, PipIndex,
    SupportedVariantProperties,
};
use uv_install_wheel::LinkMode;
use uv_pypi_types::{SchemaConflicts, SupportedEnvironments};
use uv_python_types::{PythonDownloads, PythonPreference, PythonVersion, SystemPythonRequest};
use uv_redacted::SafeUrl;
use uv_torch::TorchMode;
use uv_workspace::pyproject::ExtraBuildDependencies;

use crate::{AuditOptions, FilesystemOptions, Options, PipOptions, PreviewOption, TlsOptions};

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

impl Combine for Option<Options> {
    /// Combine the options used in two [`Options`]s. Retains the root of `self`.
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for TlsOptions {
    fn combine(self, other: Self) -> Self {
        // The highest-priority file that sets either key selects all CA stores.
        if self.tls_ca_store.is_some() || self.system_certs.is_some() {
            self
        } else {
            other
        }
    }
}

impl Combine for Option<PipOptions> {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<AuditOptions> {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

macro_rules! impl_combine_or {
    ($name:ident) => {
        impl Combine for Option<$name> {
            fn combine(self, other: Option<$name>) -> Option<$name> {
                self.or(other)
            }
        }
    };
}

impl_combine_or!(AddBoundsKind);
impl_combine_or!(AnnotationStyle);
impl_combine_or!(Attestations);
impl_combine_or!(BreakSystemPackagesRequest);
impl_combine_or!(CompileBytecodeRequest);
impl_combine_or!(ExcludeNewer);
impl_combine_or!(ExcludeNewerOverride);
impl_combine_or!(ExcludeNewerValue);
impl_combine_or!(ExportFormat);
impl_combine_or!(ForkStrategy);
impl_combine_or!(MinimumLibcVersion);
impl_combine_or!(Index);
impl_combine_or!(IndexStrategy);
impl_combine_or!(IndexUrl);
impl_combine_or!(KeyringProviderType);
impl_combine_or!(LinkMode);
impl_combine_or!(SafeUrl);
impl_combine_or!(NonZeroUsize);
impl_combine_or!(PathBuf);
impl_combine_or!(PipExtraIndex);
impl_combine_or!(PipFindLinks);
impl_combine_or!(PipIndex);
impl_combine_or!(PrereleaseMode);
impl_combine_or!(PreviewOption);
impl_combine_or!(ProxyUrl);
impl_combine_or!(PythonDownloads);
impl_combine_or!(PythonPreference);
impl_combine_or!(PythonVersion);
impl_combine_or!(RequiredVersion);
impl_combine_or!(ResolutionMode);
impl_combine_or!(SchemaConflicts);
impl_combine_or!(String);
impl_combine_or!(SupportedEnvironments);
impl_combine_or!(SupportedVariantProperties);
impl_combine_or!(SystemPythonRequest);
impl_combine_or!(TargetTriple);
impl_combine_or!(TorchMode);
impl_combine_or!(TrustedPublishing);
impl_combine_or!(bool);

impl<T> Combine for Option<Vec<T>> {
    /// Combine two vectors by extending the vector in `self` with the vector in `other`, if they're
    /// both `Some`.
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(mut a), Some(b)) => {
                a.extend(b);
                Some(a)
            }
            (a, b) => a.or(b),
        }
    }
}

impl<K: Ord, T> Combine for Option<BTreeMap<K, Vec<T>>> {
    /// Combine two maps of vecs by combining their vecs
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(mut a), Some(b)) => {
                for (key, value) in b {
                    a.entry(key).or_default().extend(value);
                }
                Some(a)
            }
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<ExcludeNewerPackage> {
    /// Combine two [`ExcludeNewerPackage`] instances by merging them, with the values in `self` taking precedence.
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(mut a), Some(b)) => {
                // Extend with values from b, but a takes precedence (we don't overwrite existing keys)
                for (key, value) in b {
                    a.entry(key).or_insert(value);
                }
                Some(a)
            }
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<PrereleasePackage> {
    /// Merge package-specific policies, retaining the higher-precedence value for duplicates.
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(mut current), Some(fallback)) => {
                for (package, mode) in fallback {
                    current.entry(package).or_insert(mode);
                }
                Some(current)
            }
            (current, fallback) => current.or(fallback),
        }
    }
}

impl Combine for Option<ConfigSettings> {
    /// Combine two maps by merging the map in `self` with the map in `other`, if they're both
    /// `Some`.
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.merge(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<PackageConfigSettings> {
    /// Combine two maps by merging the map in `self` with the map in `other`, if they're both
    /// `Some`.
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.merge(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<NoSources> {
    /// Combine two source strategies by using the `combine` method if they're both `Some`.
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<Upgrade> {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<Reinstall> {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for Option<BuildIsolation> {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for serde::de::IgnoredAny {
    fn combine(self, _other: Self) -> Self {
        self
    }
}

impl Combine for Option<serde::de::IgnoredAny> {
    fn combine(self, _other: Self) -> Self {
        self
    }
}

impl Combine for ExcludeNewer {
    fn combine(mut self, other: Self) -> Self {
        self.global = self.global.combine(other.global);

        if !other.package.is_empty() {
            if self.package.is_empty() {
                self.package = other.package;
            } else {
                // Merge package-specific settings, with self taking precedence
                for (pkg, setting) in &other.package {
                    self.package
                        .entry(pkg.clone())
                        .or_insert_with(|| setting.clone());
                }
            }
        }

        self
    }
}

impl Combine for ExtraBuildDependencies {
    fn combine(mut self, other: Self) -> Self {
        for (key, value) in other {
            match self.entry(key) {
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    // Combine the vecs, with self taking precedence
                    let existing = entry.get_mut();
                    existing.extend(value);
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(value);
                }
            }
        }
        self
    }
}

impl Combine for Option<ExtraBuildDependencies> {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Combine for ExtraBuildVariables {
    fn combine(mut self, other: Self) -> Self {
        for (key, value) in other {
            match self.entry(key) {
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    // Combine the maps, with self taking precedence
                    let existing = entry.get_mut();
                    for (k, v) in value {
                        existing.entry(k).or_insert(v);
                    }
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(value);
                }
            }
        }
        self
    }
}

impl Combine for Option<ExtraBuildVariables> {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Some(a), Some(b)) => Some(a.combine(b)),
            (a, b) => a.or(b),
        }
    }
}
