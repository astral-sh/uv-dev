//! Terminal transport. Each call returns the first response, including redirects.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use sync_wrapper::SyncWrapper;
use tower::Service;

use super::{timeout::Timed, Client};
use crate::async_impl::body;
use crate::into_url::try_uri;
use crate::{error, Body, Error, Request, Response, Url};

// Travels through middleware and Request::try_clone. The URL identifies the
// permitted origin and is safe to attach to transport errors. For redirects
// it contains only the origin, since even the path can contain a token.
#[derive(Clone)]
pub(super) struct SingleHop {
    pub(super) diagnostic: Url,
    pub(super) redirects: usize,
}

impl Request {
    /// Number of redirects followed to produce this request.
    ///
    /// A newly built request has count zero. In a [`HopSender`](crate::HopSender),
    /// a nonzero count means a server chose the destination. For example, a
    /// successful response cannot establish that forwarded credentials should
    /// be cached for subsequent independent requests at that URL.
    ///
    /// The count survives `try_clone` and HTTP request conversions. An
    /// adapter that rebuilds the request must carry its extensions.
    pub fn redirect_count(&self) -> usize {
        self.extensions()
            .get::<SingleHop>()
            .map_or(0, |hop| hop.redirects)
    }

    /// URL for reporting requests to a server-selected destination.
    ///
    /// After a redirect this contains only the origin. The initial request
    /// URL may itself contain secrets. Apply your application's redaction
    /// rules to it before logging.
    pub fn diagnostic_url(&self) -> &Url {
        self.extensions()
            .get::<SingleHop>()
            .map_or(self.url(), |hop| &hop.diagnostic)
    }
}

impl Client {
    pub(in crate::async_impl) fn execute_request(&self, req: Request) -> Pending {
        let transport = self.clone();
        if let Some(hop) = req.extensions().get::<SingleHop>() {
            if let Err(err) = self.validate(&req) {
                return Pending::new_err(err);
            }
            return Pending::new(Timed::new(
                self.inner.total_timeout.fetch(req.extensions()).copied(),
                self.inner.read_timeout,
                hop.diagnostic.clone(),
                transport.dispatch(req),
            ));
        }
        Pending::new(
            self.execution(req)
                .send_with(move |hop| transport.clone().dispatch(hop)),
        )
    }

    pub(super) fn validate(&self, req: &Request) -> crate::Result<()> {
        let url = req.url();
        if let Some(hop) = req.extensions().get::<SingleHop>() {
            // `Origin` accounts for the scheme and the effective port.
            if url.origin() != hop.diagnostic.origin() {
                return Err(error::builder("sender changed request origin"));
            }
        }
        if !(url.scheme() == "https" || (url.scheme() == "http" && !self.inner.https_only)) {
            return Err(error::url_bad_scheme(req.diagnostic_url().clone()));
        }
        try_uri(url).map_err(|e| e.with_url(req.diagnostic_url().clone()))?;
        Ok(())
    }

    async fn dispatch(self, req: Request) -> crate::Result<Response> {
        let (method, mut url, mut headers, body, version, mut extensions) = req.pieces();
        url.set_fragment(None);
        let SingleHop {
            diagnostic,
            redirects,
        } = extensions
            .remove::<SingleHop>()
            .expect("dispatch only accepts prepared requests");
        drop(extensions);
        let uri = try_uri(&url).map_err(|e| e.with_url(diagnostic.clone()))?;

        // Proxy credentials belong to the selected route. Inject them
        // after the replay snapshot, so a redirect can take another route.
        self.proxy_auth(&uri, &mut headers);
        self.proxy_custom_headers(&uri, &mut headers);
        let mut req = hyper::Request::new(body.unwrap_or_else(Body::empty));
        *req.headers_mut() = headers;
        *req.method_mut() = method;
        *req.uri_mut() = uri;
        *req.version_mut() = version;

        #[cfg(feature = "http3")]
        if version == http::Version::HTTP_3 {
            if let Some(mut h3) = self.inner.h3_client.clone() {
                let res = h3
                    .call(req)
                    .await
                    .map_err(|e| error::request(e).with_url(diagnostic))?;
                return Ok(Response::new(
                    res.map(body::boxed),
                    url,
                    redirects,
                    self.inner.read_timeout,
                ));
            }
        }
        let res = self
            .inner
            .hyper
            .clone()
            .call(req)
            .await
            .map_err(|e| e.with_url(diagnostic))?;
        Ok(Response::new(
            res.map(body::boxed),
            url,
            redirects,
            self.inner.read_timeout,
        ))
    }
}

/// The future returned by a client's `Service` implementation.
pub struct Pending(SyncWrapper<Pin<Box<dyn Future<Output = crate::Result<Response>> + Send>>>);

impl Pending {
    fn new(future: impl Future<Output = crate::Result<Response>> + Send + 'static) -> Self {
        Self(SyncWrapper::new(Box::pin(future)))
    }

    pub(in crate::async_impl) fn new_err(err: Error) -> Self {
        Self::new(std::future::ready(Err(err)))
    }
}

impl Future for Pending {
    type Output = crate::Result<Response>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.get_mut().0.get_mut().as_mut().poll(cx)
    }
}

impl fmt::Debug for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pending").finish_non_exhaustive()
    }
}
