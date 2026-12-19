use std::hash::BuildHasherDefault;
use std::sync::Arc;

use rustc_hash::FxHasher;
use tokio::sync::Semaphore;
use uv_distribution_types::{IndexUrl, VariantsJsonContent};
use uv_normalize::PackageName;
use uv_once_map::{RegisteredEntry, RegisteredOnceMap};
use uv_resolver_types::DistributionMetadataIndex;
use uv_static::EnvVars;

use super::idle::Plan;
use crate::prioritized_distribution::RegistryVariantsJson;
use crate::resolver::provider::{MetadataUnavailable, VersionsResponse};

/// In-memory index of package metadata.
#[derive(Default, Clone)]
pub struct InMemoryIndex {
    shared: Arc<SharedInMemoryIndex>,
    plan: Option<Arc<Plan>>,
}

#[derive(Default)]
struct SharedInMemoryIndex {
    /// A map from package name to the metadata for that package and the index where the metadata
    /// came from.
    implicit: FxOnceMap<PackageName, Arc<VersionsResponse>>,

    explicit: FxOnceMap<(PackageName, IndexUrl), Arc<VersionsResponse>>,

    /// A map from a concrete distribution to its metadata.
    distributions: DistributionMetadataIndex,

    /// A map from an index variant metadata file to its parsed contents.
    variants_json: FxOnceMap<RegistryVariantsJson, Arc<ParsedVariantsJsonResponse>>,
}

pub(crate) type ParsedVariantsJsonResponse = Result<VariantsJsonContent, MetadataUnavailable>;
pub(crate) type FxOnceMap<K, V> = RegisteredOnceMap<K, V, BuildHasherDefault<FxHasher>>;
pub(crate) type FxRegisteredEntry<'a, K, V> =
    RegisteredEntry<'a, K, V, BuildHasherDefault<FxHasher>>;

impl InMemoryIndex {
    /// Attach a prefetch plan to a new handle that shares the metadata maps.
    ///
    /// Other handles, such as the one used to resolve build requirements, retain
    /// their own plans. Compute the hints only when the experiment is enabled.
    pub fn with_upgrade_hints(
        &self,
        downloads: &Arc<Semaphore>,
        names: impl FnOnce() -> Vec<PackageName>,
    ) -> Option<Self> {
        if !std::env::var(EnvVars::UV_INTERNAL__PREFETCH_LOCKED_PYPI)
            .is_ok_and(|value| value == "1")
        {
            return None;
        }
        let names = names();
        if names.is_empty() {
            return None;
        }
        Some(Self {
            shared: Arc::clone(&self.shared),
            plan: Some(Arc::new(Plan {
                names,
                downloads: Arc::clone(downloads),
                conflict: false.into(),
            })),
        })
    }

    pub(super) fn plan(&self) -> Option<&Plan> {
        self.plan.as_deref()
    }

    /// Returns a reference to the package metadata map.
    pub(crate) fn implicit(&self) -> &FxOnceMap<PackageName, Arc<VersionsResponse>> {
        &self.shared.implicit
    }

    /// Returns a reference to the package metadata map.
    pub(crate) fn explicit(&self) -> &FxOnceMap<(PackageName, IndexUrl), Arc<VersionsResponse>> {
        &self.shared.explicit
    }

    /// Returns a reference to the distribution metadata map.
    pub fn distributions(&self) -> &DistributionMetadataIndex {
        &self.shared.distributions
    }

    pub(crate) fn variants_json(
        &self,
    ) -> &FxOnceMap<RegistryVariantsJson, Arc<ParsedVariantsJsonResponse>> {
        &self.shared.variants_json
    }

    /// Return exclusive access to distribution metadata when no cloned index can use it.
    pub fn distributions_mut(&mut self) -> Option<&mut DistributionMetadataIndex> {
        Arc::get_mut(&mut self.shared).map(|index| &mut index.distributions)
    }
}
