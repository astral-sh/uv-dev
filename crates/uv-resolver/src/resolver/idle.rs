//! After a conflict, use spare download capacity to fetch Simple pages from the
//! previous lock. Keep these responses private until the solver asks for them.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;

use futures::stream::{FuturesUnordered, poll_fn};
use futures::{Stream, StreamExt};
use rustc_hash::FxHashMap;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use tracing::trace;
use uv_normalize::PackageName;

use super::{InMemoryIndex, Request, ResolveError, Response, VersionsResponse};

pub(super) struct Plan {
    pub(super) names: Vec<PackageName>,
    pub(super) downloads: Arc<Semaphore>,
    pub(super) conflict: AtomicBool,
}

impl Plan {
    pub(super) fn note_conflict(&self) {
        // This hint does not publish data. Admission can wait until the next poll.
        self.conflict.store(true, Ordering::Relaxed);
    }
}

type Outcome = Result<Option<Response>, ResolveError>;

#[derive(Default)]
pub(super) struct Inbox {
    pending: RefCell<FxHashMap<PackageName, oneshot::Receiver<Response>>>,
    cursor: Cell<usize>,
}

pub(super) fn stream<Fut: Future<Output = Outcome>>(
    requests: mpsc::Receiver<Request>,
    process: &impl Fn(Request) -> Fut,
    index: &InMemoryIndex,
    plan: &Plan,
    inbox: &Inbox,
) -> impl Stream<Item = Outcome> {
    let positions: FxHashMap<&str, _> = plan
        .names
        .iter()
        .enumerate()
        .map(|(position, name)| (name.as_str(), position))
        .collect();
    let mut demand = ReceiverStream::new(requests)
        .map(move |request| {
            let receiver = if let Request::Package(name, None) = &request {
                // Names the solver passed over may no longer be dependencies.
                // Never rewind this cursor, even after a backjump.
                if let Some(position) = positions.get(name.as_str()) {
                    inbox.cursor.set(inbox.cursor.get().max(position + 1));
                }
                inbox.pending.borrow_mut().remove(name)
            } else {
                None
            };
            async move {
                // A speculative error closes the channel. Retry on demand so that
                // an unused hint cannot turn a successful solve into an error.
                if let Some(receiver) = receiver
                    && let Ok(reply) = receiver.await
                {
                    return Ok(Some(reply));
                }
                process(request).await
            }
        })
        .buffer_unordered(usize::MAX);
    let mut background = FuturesUnordered::new();

    poll_fn(move |context| {
        loop {
            // Drain ready demand first. End-of-stream drops unused work, including
            // replies for packages that disappeared from the updated graph.
            if let Poll::Ready(reply) = demand.poll_next_unpin(context) {
                return Poll::Ready(reply);
            }
            if let Poll::Ready(Some(())) = background.poll_next_unpin(context) {
                continue;
            }

            // The lower bound includes buffered futures and queued requests.
            // These soft limits concern admission only. Demand can always start.
            let outstanding = demand.size_hint().0;
            if outstanding == 0
                || outstanding.saturating_add(background.len()) >= 8
                || background.len() >= 4
                || !plan.conflict.load(Ordering::Relaxed)
                || plan.downloads.available_permits() <= 4
            {
                return Poll::Pending;
            }
            let cursor = inbox.cursor.get();
            let Some(name) = plan.names.get(cursor) else {
                return Poll::Pending;
            };
            inbox.cursor.set(cursor + 1);
            if index.implicit().get_registered(name.clone()).is_some() {
                continue;
            }
            let (sender, receiver) = oneshot::channel();
            inbox.pending.borrow_mut().insert(name.clone(), receiver);
            background.push(async move {
                trace!("Prefetching previously locked PyPI index page for {name}");
                let result = process(Request::Package(name.clone(), None)).await;
                if let Ok(Some(reply @ Response::Package(_, None, VersionsResponse::Found(_)))) =
                    result
                {
                    let _ = sender.send(reply);
                }
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::sync::Arc;

    use futures::{FutureExt, StreamExt};
    use tokio::sync::{Semaphore, mpsc, oneshot};

    use super::{
        InMemoryIndex, Inbox, Outcome, PackageName, Plan, Request, ResolveError, Response,
        VersionsResponse, stream,
    };

    fn name(value: &str) -> PackageName {
        value.parse().expect("valid name")
    }

    fn found(value: &str) -> Outcome {
        Ok(Some(Response::Package(
            name(value),
            None,
            VersionsResponse::Found(Vec::new()),
        )))
    }

    #[derive(Default)]
    struct Provider(RefCell<VecDeque<(Request, oneshot::Sender<Outcome>)>>);

    impl Provider {
        async fn fetch(&self, request: Request) -> Outcome {
            let (sender, reply) = oneshot::channel();
            self.0.borrow_mut().push_back((request, sender));
            reply.await.expect("fetch cancelled by test")
        }

        fn pending(&self, expected: &str) -> oneshot::Sender<Outcome> {
            let (request, sender) = self.0.borrow_mut().pop_front().expect("fetch started");
            assert!(matches!(request, Request::Package(key, None) if key == name(expected)));
            sender
        }
    }

    /// End of input must wait for a promoted hint even when its original
    /// speculative fetch is the last outstanding request. Seeing `root` must
    /// advance past `stale` before speculation starts.
    #[test]
    fn promotion_at_shutdown() {
        let plan = Plan {
            names: vec![name("stale"), name("root"), name("hint")],
            downloads: Arc::new(Semaphore::new(16)),
            conflict: false.into(),
        };
        let provider = Provider::default();
        let fetch = |request| provider.fetch(request);
        let index = InMemoryIndex::default();
        let inbox = Inbox::default();
        let (sender, receiver) = mpsc::channel(2);
        let mut replies = stream(receiver, &fetch, &index, &plan, &inbox).boxed_local();

        sender
            .try_send(Request::Package(name("root"), None))
            .expect("send root");
        assert!(replies.next().now_or_never().is_none());
        let root = provider.pending("root");
        assert!(provider.0.borrow().is_empty());

        let permits = plan.downloads.try_acquire_many(12).expect("permits");
        plan.note_conflict();
        assert!(replies.next().now_or_never().is_none());
        assert!(provider.0.borrow().is_empty());
        drop(permits);
        assert!(replies.next().now_or_never().is_none());
        let hint = provider.pending("hint");

        sender
            .try_send(Request::Package(name("hint"), None))
            .expect("send hint");
        drop(sender);
        assert!(root.send(found("root")).is_ok());
        assert!(matches!(
            replies.next().now_or_never(),
            Some(Some(Ok(Some(Response::Package(key, None, _))))) if key == name("root")
        ));
        assert!(replies.next().now_or_never().is_none());
        assert!(hint.send(found("hint")).is_ok());
        assert!(matches!(
            replies.next().now_or_never(),
            Some(Some(Ok(Some(Response::Package(key, None, _))))) if key == name("hint")
        ));
        assert!(matches!(replies.next().now_or_never(), Some(None)));
        assert!(provider.0.borrow().is_empty());
    }

    /// A failed hint must stay private. Demand retries the lookup, and its
    /// error must reach the caller even if another hint never completes.
    #[test]
    fn retries_failed_hint_and_cancels_orphan() {
        let plan = Plan {
            names: vec![name("hint"), name("orphan")],
            downloads: Arc::new(Semaphore::new(16)),
            conflict: true.into(),
        };
        let provider = Provider::default();
        let fetch = |request| provider.fetch(request);
        let index = InMemoryIndex::default();
        let inbox = Inbox::default();
        let (sender, receiver) = mpsc::channel(2);
        let mut replies = stream(receiver, &fetch, &index, &plan, &inbox).boxed_local();

        sender
            .try_send(Request::Package(name("root"), None))
            .expect("send root");
        assert!(replies.next().now_or_never().is_none());
        let root = provider.pending("root");
        let error = || Err(ResolveError::UnhashedPackage(name("hint")));
        assert!(provider.pending("hint").send(error()).is_ok());
        let orphan = provider.pending("orphan");
        assert!(replies.next().now_or_never().is_none());
        assert!(provider.0.borrow().is_empty());

        sender
            .try_send(Request::Package(name("hint"), None))
            .expect("send hint");
        drop(sender);
        assert!(replies.next().now_or_never().is_none());
        assert!(provider.pending("hint").send(error()).is_ok());
        assert!(matches!(
            replies.next().now_or_never(),
            Some(Some(Err(ResolveError::UnhashedPackage(key)))) if key == name("hint")
        ));
        assert!(root.send(found("root")).is_ok());
        assert!(matches!(
            replies.next().now_or_never(),
            Some(Some(Ok(Some(Response::Package(key, None, _))))) if key == name("root")
        ));
        assert!(matches!(replies.next().now_or_never(), Some(None)));
        drop(replies);
        assert!(orphan.is_closed());
    }
}
