use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;

use futures::FutureExt;
use rustc_hash::FxHashMap;
use tokio::sync::oneshot;
use tracing::{Instrument, debug, debug_span};

use uv_distribution::ArchiveMetadata;
use uv_distribution_types::{Dist, DistributionId, Identifier};

use super::{MetadataResponse, ResolverProvider, WheelMetadataResult};

type Prediction = oneshot::Receiver<(Dist, ArchiveMetadata)>;
type Predictions = FxHashMap<DistributionId, Prediction>;

/// Evidence for starting an optional metadata request.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Trigger {
    Startup,
    Refill,
    Further,
}

/// Count producers separately from the unclaimed results. Claiming a result
/// does not release the producer's permit while its download is still running.
struct DownloadPermit<'a>(&'a Cell<usize>);

impl Drop for DownloadPermit<'_> {
    fn drop(&mut self) {
        self.0.update(|count| count - 1);
    }
}

/// Metadata that has no registered consumer yet. A normal request can claim a receiver
/// and wait for the producer even while the download is in progress.
pub(super) struct Lookahead {
    pending: RefCell<Option<Predictions>>,
    producers: Cell<usize>,
}

impl Lookahead {
    const MAX_DOWNLOADS: usize = 8;
    const MAX_UNCLAIMED: usize = 24;

    pub(super) fn new() -> Self {
        Self {
            pending: RefCell::new(Some(FxHashMap::default())),
            producers: Cell::new(0),
        }
    }

    fn try_acquire(&self, trigger: Trigger) -> Option<DownloadPermit<'_>> {
        let limit = match trigger {
            Trigger::Startup => Self::MAX_DOWNLOADS - 2,
            Trigger::Further => Self::MAX_DOWNLOADS - 4,
            Trigger::Refill => Self::MAX_DOWNLOADS,
        };
        let active = self.producers.get();
        if active >= limit {
            return None;
        }
        self.producers.set(active + 1);
        Some(DownloadPermit(&self.producers))
    }

    /// Dropping unclaimed receivers wakes their producers, including downloads blocked
    /// on a concurrency permit. Registered requests own their receivers and will finish.
    pub(super) fn close(&self) {
        *self.pending.borrow_mut() = None;
    }

    pub(super) async fn prefetch(
        &self,
        provider: &impl ResolverProvider,
        dist: Dist,
        trigger: Trigger,
    ) {
        let Some(_permit) = self.try_acquire(trigger) else {
            return;
        };
        let mut send = {
            let mut state = self.pending.borrow_mut();
            let Some(predictions) = state.as_mut() else {
                return;
            };
            if predictions.len() >= Self::MAX_UNCLAIMED {
                return;
            }
            let Entry::Vacant(entry) = predictions.entry(dist.distribution_id()) else {
                return;
            };
            let (send, recv) = oneshot::channel();
            entry.insert(recv);
            send
        };
        debug!("Predicting metadata for: {dist}");
        let result = tokio::select! {
            biased;
            () = send.closed() => return,
            result = provider
                .get_or_build_wheel_metadata(&dist)
                .instrument(debug_span!("predict_metadata", %dist, ?trigger))
                .boxed_local() => result,
        };
        if let Ok(MetadataResponse::Found(metadata)) = result {
            let _ = send.send((dist, metadata));
        }
    }

    pub(super) async fn get(
        &self,
        provider: &impl ResolverProvider,
        dist: &Dist,
    ) -> WheelMetadataResult {
        let prediction = self
            .pending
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
    use super::{Lookahead, Trigger};

    #[test]
    fn completed_downloads_return_their_permits() {
        let lookahead = Lookahead::new();
        let mut permits = Vec::new();
        for (trigger, count) in [
            (Trigger::Further, 4),
            (Trigger::Startup, 2),
            (Trigger::Refill, 2),
        ] {
            for _ in 0..count {
                permits.push(lookahead.try_acquire(trigger).unwrap());
            }
            assert!(lookahead.try_acquire(trigger).is_none());
        }
        drop(permits.pop());
        assert!(lookahead.try_acquire(Trigger::Startup).is_none());
        assert!(lookahead.try_acquire(Trigger::Refill).is_some());
        permits.clear();
        assert!(lookahead.try_acquire(Trigger::Further).is_some());
    }
}
