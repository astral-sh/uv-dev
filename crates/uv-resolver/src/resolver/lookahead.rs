use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use futures::FutureExt;
use pubgrub::Ranges;
use rustc_hash::FxHashMap;
use tokio::sync::oneshot;
use tracing::debug;

use uv_distribution::ArchiveMetadata;
use uv_distribution_types::{Dist, DistributionId, Identifier, Requirement, RequirementSource};
use uv_normalize::PackageName;
use uv_pep440::Version;

use super::{MetadataResponse, ResolverProvider, WheelMetadataResult};

type Predictions = FxHashMap<DistributionId, oneshot::Receiver<(Dist, ArchiveMetadata)>>;

type Observations = FxHashMap<PackageName, (Version, Ranges<Version>)>;

/// Metadata that has no registered consumer yet. A normal request can claim a receiver
/// and wait for the producer even while the download is in progress.
pub(super) struct Lookahead {
    predictions: RefCell<Option<Predictions>>,
    latest: RefCell<Observations>,
    active: Cell<bool>,
}

impl Lookahead {
    /// Bound both speculative downloads and completed responses retained for possible use.
    const MAX_UNCLAIMED: usize = 8;

    pub(super) fn new() -> Self {
        Self {
            predictions: RefCell::new(Some(FxHashMap::default())),
            latest: RefCell::default(),
            active: Cell::default(),
        }
    }

    pub(super) fn listing_timer(&self) -> Option<Instant> {
        (!self.active.get()).then(Instant::now)
    }

    /// Collect ranges only after a slow listing or metadata response. Start
    /// speculative reads only when the metadata response itself was slow.
    pub(super) fn waited(&self, start: Instant) -> bool {
        let slow = start.elapsed() >= Duration::from_millis(4);
        if slow {
            self.active.set(true);
        }
        slow
    }

    pub(super) fn observe(&self, name: &PackageName, version: &Version, range: &Ranges<Version>) {
        if !self.active.get() {
            return;
        }
        let mut latest = self.latest.borrow_mut();
        // Bound copying to one interval, even on heavily fragmented backtracks.
        if range == &Ranges::full() || range.iter().nth(1).is_some() {
            latest.remove(name);
        } else {
            latest.insert(name.clone(), (version.clone(), range.clone()));
        }
    }

    /// Another pre-visit may have narrowed the parent's range during the fetch.
    pub(super) fn still_permits(&self, name: &PackageName, version: &Version) -> bool {
        self.latest
            .borrow()
            .get(name)
            .is_none_or(|(_, range)| range.contains(version))
    }

    pub(super) fn mismatch(&self, requirements: &[Requirement]) -> bool {
        // Leave half the capacity for predictions driven by actual demand.
        if self
            .predictions
            .borrow()
            .as_ref()
            .is_none_or(|pending| pending.len() >= Self::MAX_UNCLAIMED / 2)
        {
            return false;
        }
        let latest = self.latest.borrow();
        requirements.iter().take(128).any(|requirement| {
            if requirement.marker.is_true()
                && let RequirementSource::Registry {
                    specifier,
                    index: None,
                    conflict: None,
                } = &requirement.source
                && let Some((version, range)) = latest.get(&requirement.name)
            {
                !specifier.contains(version)
                    && range.is_disjoint(&Ranges::from(specifier.clone()))
            } else {
                false
            }
        })
    }

    /// Dropping unclaimed receivers wakes their producers, including downloads blocked
    /// on a concurrency permit. Registered requests own their receivers and will finish.
    pub(super) fn close(&self) {
        *self.predictions.borrow_mut() = None;
    }

    pub(super) async fn prefetch(&self, provider: &impl ResolverProvider, dist: Dist) {
        let _ = self.predict(provider, dist, false).await;
    }

    /// Returns whether to continue the speculative search. A mismatch between
    /// pre-visits is a scheduling hint only. They may come from different forks.
    pub(super) async fn predict(
        &self,
        provider: &impl ResolverProvider,
        dist: Dist,
        check_next: bool,
    ) -> bool {
        let mut send = {
            let mut state = self.predictions.borrow_mut();
            let Some(predictions) = state.as_mut() else {
                return false;
            };
            if predictions.len() >= Self::MAX_UNCLAIMED {
                return false;
            }
            let Entry::Vacant(entry) = predictions.entry(dist.distribution_id()) else {
                return false;
            };
            let (send, recv) = oneshot::channel();
            entry.insert(recv);
            send
        };
        debug!("Predicting metadata for: {dist}");
        let result = tokio::select! {
            biased;
            () = send.closed() => return false,
            result = provider.get_or_build_wheel_metadata(&dist).boxed_local() => result,
        };
        if let Ok(MetadataResponse::Found(metadata)) = result {
            let more = check_next && self.mismatch(&metadata.metadata.requires_dist);
            return send.send((dist, metadata)).is_ok() && more;
        }
        false
    }

    pub(super) async fn get(
        &self,
        provider: &impl ResolverProvider,
        dist: &Dist,
    ) -> WheelMetadataResult {
        let prediction = self
            .predictions
            .borrow_mut()
            .as_mut()
            .filter(|predictions| !predictions.is_empty())
            .and_then(|predictions| predictions.remove(&dist.distribution_id()));
        // A distribution ID alone need not capture the requesting index, wheel selection
        // or sidecar hashes. Compare the complete inputs before reusing a success.
        if let Some(prediction) = prediction
            && let Ok((predicted, metadata)) = prediction.await
            && predicted == *dist
        {
            debug!("Using predicted metadata for: {dist}");
            return Ok(MetadataResponse::Found(metadata));
        }
        // A speculative failure closes the sender. Retry in the demand path so that
        // the ordinary error classification and reporting apply.
        provider.get_or_build_wheel_metadata(dist).await
    }
}

#[cfg(test)]
mod tests {
    use pubgrub::Ranges;
    use uv_distribution_types::Requirement;
    use uv_pep508::Requirement as ParsedRequirement;
    use uv_pypi_types::VerbatimParsedUrl;

    use super::Lookahead;

    fn requirement(value: &str) -> Requirement {
        value
            .parse::<ParsedRequirement<VerbatimParsedUrl>>()
            .unwrap()
            .into()
    }

    #[test]
    fn mismatch_requires_disjoint_observed_ranges() {
        let lookahead = Lookahead::new();
        let deps = [requirement("runtime==1")];
        let name = &deps[0].name;
        assert!(!lookahead.mismatch(&deps));

        let version = |s: &str| s.parse().unwrap();
        let observed = version("2");
        let range = Ranges::higher_than(version("2"));
        lookahead.observe(name, &observed, &range);
        assert!(!lookahead.mismatch(&deps));

        lookahead.active.set(true);
        lookahead.observe(name, &observed, &Ranges::higher_than(version("1")));
        assert!(!lookahead.mismatch(&deps));

        lookahead.observe(name, &observed, &range);
        assert!(lookahead.mismatch(&deps));
        assert!(lookahead.still_permits(name, &observed));
        assert!(!lookahead.still_permits(name, &version("1")));
        assert!(!lookahead.mismatch(&[requirement("runtime<2; extra == 'optional'")]));
        assert!(!lookahead.mismatch(&[requirement("runtime @ https://example.org/2.zip")]));

        lookahead.observe(name, &observed, &range.union(&Ranges::singleton(version("0"))));
        assert!(!lookahead.mismatch(&deps));

        let local = version("1.0+local");
        lookahead.observe(name, &local, &Ranges::singleton(local.clone()));
        assert!(!lookahead.mismatch(&deps));
    }
}
