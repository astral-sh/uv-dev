use std::cell::RefCell;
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

/// Metadata that has no registered consumer yet. A normal request can claim a receiver
/// and wait for the producer even while the download is in progress.
pub(super) struct Lookahead(RefCell<Option<Predictions>>);

impl Lookahead {
    /// Bound both speculative downloads and completed responses retained for possible use.
    const MAX_UNCLAIMED: usize = 8;

    pub(super) fn new() -> Self {
        Self(RefCell::new(Some(FxHashMap::default())))
    }

    /// Dropping unclaimed receivers wakes their producers, including downloads blocked
    /// on a concurrency permit. Registered requests own their receivers and will finish.
    pub(super) fn close(&self) {
        *self.0.borrow_mut() = None;
    }

    pub(super) async fn prefetch(
        &self,
        provider: &impl ResolverProvider,
        dist: Dist,
        trigger: Trigger,
    ) {
        let mut send = {
            let mut state = self.0.borrow_mut();
            let Some(predictions) = state.as_mut() else {
                return;
            };
            // A series of unrelated two-choice searches could spend the entire
            // prediction budget. Reserve two places for walks already in progress.
            let limit = match trigger {
                Trigger::Startup => Self::MAX_UNCLAIMED - 2,
                // Leave four spaces for immediate successors and refills.
                Trigger::Further => Self::MAX_UNCLAIMED - 4,
                Trigger::Refill => Self::MAX_UNCLAIMED,
            };
            if predictions.len() >= limit {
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
            .0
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
