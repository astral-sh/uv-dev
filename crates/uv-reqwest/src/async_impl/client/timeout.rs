//! The read timer ends at headers. The total timer moves into the final body.

use std::future::Future;
use std::pin::Pin;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use pin_project_lite::pin_project;
use tokio::time::{self, Sleep};

use crate::async_impl::body;
use crate::{error, Error, Response, Url};

pin_project! {
    pub(super) struct Timed<F> {
        #[pin]
        send: F,
        total: Option<Pin<Box<Sleep>>>,
        read: Option<Pin<Box<Sleep>>>,
        url: Url,
    }
}

impl<F> Timed<F> {
    pub(super) fn new(total: Option<Duration>, read: Option<Duration>, url: Url, send: F) -> Self {
        Self {
            send,
            total: total.map(time::sleep).map(Box::pin),
            read: read.map(time::sleep).map(Box::pin),
            url,
        }
    }
}

impl<F, E> Future for Timed<F>
where
    F: Future<Output = Result<Response, E>>,
    E: From<Error>,
{
    type Output = Result<Response, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        for timer in this.total.iter_mut().chain(this.read.iter_mut()) {
            if timer.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(error::request(error::TimedOut)
                    .with_url(this.url.clone())
                    .into()));
            }
        }
        let mut response = ready!(this.send.poll(cx))?;
        if let Some(total) = this.total.take() {
            response.res = response
                .res
                .map(|body| body::response(body, Some(total), None));
        }
        Poll::Ready(Ok(response))
    }
}
