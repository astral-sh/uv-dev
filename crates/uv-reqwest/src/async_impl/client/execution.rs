//! Async interpreter for the redirect state machine.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use http::header::Entry;

use super::timeout::Timed;
use super::transport::SingleHop;
use super::Client;
use crate::redirect::{Chain, Policy, Redirect, Transition};
use crate::{Error, Request, Response};

/// Sends a request to one destination in an [`Execution`].
///
/// The driver lends the sender mutably for each call. For example, it can
/// own a retry budget across redirects while keeping an authentication
/// challenge local to one call. Calls within an execution are sequential.
/// Dropping the execution drops the outstanding send future.
///
/// Forward the supplied request, or its [`Request::try_clone`], to
/// [`Client::execute`] on the destination's transport. The transport
/// returns the first response, including a redirect. See
/// [`Execution::send_with`] for sender responsibilities and a closure example.
pub trait HopSender: Send {
    /// Error returned by the transport or its middleware.
    type Error: From<Error>;

    /// Whether inherited credentials may cross this redirect within an origin.
    ///
    /// For example, two indexes on the same host may serve different tenants.
    /// Returning `false` strips sensitive headers, custom request extensions
    /// and the referer before applying any fresh destination credentials.
    /// Returning `true` retains reqwest's origin and downgrade checks.
    ///
    /// This controls the replay snapshot. A sender is still responsible
    /// for credentials it discovers for each destination. The target URL
    /// comes from the server and may itself contain credentials.
    fn shares_credential_scope(&self, _redirect: Redirect<'_>) -> bool {
        true
    }

    /// Handle one destination and return its response to the redirect driver.
    fn send(
        &mut self,
        request: Request,
    ) -> impl Future<Output = Result<Response, Self::Error>> + Send;
}

impl<T: HopSender + ?Sized> HopSender for &mut T {
    type Error = T::Error;

    fn shares_credential_scope(&self, redirect: Redirect<'_>) -> bool {
        (**self).shares_credential_scope(redirect)
    }

    fn send(
        &mut self,
        request: Request,
    ) -> impl Future<Output = Result<Response, Self::Error>> + Send {
        (**self).send(request)
    }
}

struct Callback<F>(F);

impl<F, Fut, E> HopSender for Callback<F>
where
    F: FnMut(Request) -> Fut + Send,
    Fut: Future<Output = Result<Response, E>> + Send,
    E: From<Error>,
{
    type Error = E;

    fn send(&mut self, request: Request) -> impl Future<Output = Result<Response, E>> + Send {
        (self.0)(request)
    }
}

/// Configuration for one request and its redirect chain.
///
/// Created by [`Client::execution`].
#[must_use = "call send or send_with to execute the request"]
pub struct Execution {
    client: Client,
    request: Request,
    policy: Arc<Policy>,
    read_timeout: Option<Duration>,
}

impl fmt::Debug for Execution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Execution")
            .field("policy", &self.policy)
            .field("read_timeout", &self.read_timeout)
            .finish_non_exhaustive()
    }
}

impl Execution {
    /// Override the client's redirect policy for this operation.
    ///
    /// For example, use [`Policy::none`] for a publishing endpoint while
    /// sharing the connection pool with a client that follows redirects.
    /// The client's HTTPS-only restriction still applies.
    pub fn redirect(mut self, policy: Policy) -> Self {
        self.policy = Arc::new(policy);
        self
    }

    /// Let each selected transport enforce its own read timeout.
    ///
    /// By default, the owner's read timer runs until the final response
    /// headers arrive. Use this when the sender may wait for credentials
    /// or sleep between attempts. The total timeout still covers those waits.
    pub fn transport_read_timeout_only(mut self) -> Self {
        self.read_timeout = None;
        self
    }

    /// Execute a request using an asynchronous sender for each destination.
    ///
    /// Use this to select a connection pool, sign a request, or handle an
    /// authentication challenge at the URL that issued it. The sender sees
    /// each redirect target after redirect policy and header stripping.
    /// Changes the sender makes (such as adding a signature) are local to
    /// that invocation. Sender errors are returned unchanged.
    /// Relative locations resolve against the URL passed to the sender,
    /// before any sender-side signing or path rewriting.
    ///
    /// Pass the supplied request, or a clone from [`Request::try_clone`],
    /// to [`Client::execute`] on the chosen transport. It returns the first
    /// response without applying default headers or following redirects.
    /// Its connection pool, proxies, cookies, decoding, protocol retries
    /// and transport timeouts apply to this destination.
    ///
    /// This client's default headers apply once to the initial request. Its
    /// total timeout covers all sender calls and the final response body.
    /// Dropping the future cancels the active sender.
    ///
    /// # Sender responsibilities
    ///
    /// The sender is trusted code. Forwarding the supplied request through
    /// reqwest retains these guarantees. Building a fresh request discards
    /// the context that disables nested redirects. Treat redirect targets
    /// as untrusted when deciding whether to look up credentials, attach
    /// secrets, retry side effects, or relax certificate verification.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # async fn example(primary: uv_reqwest::Client, mirror_client: uv_reqwest::Client)
    /// #     -> Result<(), Box<dyn std::error::Error>> {
    /// let mirror = uv_reqwest::Url::parse("https://mirror.example")?.origin();
    /// let request = primary.get("https://index.example/package").build()?;
    /// let response = primary.execution(request).send_with(|hop| {
    ///     let transport = if hop.url().origin() == mirror { &mirror_client } else { &primary };
    ///     transport.execute(hop)
    /// }).await?;
    /// # let _ = response;
    /// # Ok(()) }
    /// ```
    pub fn send_with<F, Fut, E>(self, send: F) -> impl Future<Output = Result<Response, E>>
    where
        F: FnMut(Request) -> Fut + Send,
        Fut: Future<Output = Result<Response, E>> + Send,
        E: From<Error>,
    {
        self.send(Callback(send))
    }

    /// Execute with a stateful [`HopSender`] subject to the same security
    /// and timeout contract as [`send_with`](Self::send_with).
    ///
    /// Pass a mutable reference to retain the state after the execution.
    pub fn send<S: HopSender>(self, sender: S) -> impl Future<Output = Result<Response, S::Error>> {
        let total = self
            .client
            .inner
            .total_timeout
            .fetch(self.request.extensions())
            .copied();
        Timed::new(
            total,
            self.read_timeout,
            self.request.diagnostic_url().clone(),
            drive(self.start(), sender),
        )
    }

    fn start(self) -> crate::Result<Start> {
        let Self {
            client,
            mut request,
            policy,
            ..
        } = self;
        client.validate(&request)?;
        if request.extensions().get::<SingleHop>().is_some() {
            return Ok(Start::Forward(request));
        }
        for (name, value) in &client.inner.headers {
            if let Entry::Vacant(entry) = request.headers_mut().entry(name) {
                entry.insert(value.clone());
            }
        }
        Ok(Start::Chain(Chain::new(
            policy,
            client.inner.referer,
            client.inner.https_only,
            request,
        )))
    }
}

enum Start {
    Chain(Chain),
    // Another driver owns redirect decisions for this prepared request.
    Forward(Request),
}

impl Client {
    /// Prepare to execute a request through an async sender of your choice.
    ///
    /// See [`Execution::send_with`] for a transport selection example.
    pub fn execution(&self, request: Request) -> Execution {
        Execution {
            client: self.clone(),
            request,
            policy: self.inner.redirect_policy.clone(),
            read_timeout: self.inner.read_timeout,
        }
    }
}

async fn drive<S: HopSender>(
    start: crate::Result<Start>,
    mut sender: S,
) -> Result<Response, S::Error> {
    let mut chain = match start? {
        Start::Chain(chain) => chain,
        Start::Forward(request) => return sender.send(request).await,
    };
    loop {
        let redirects = chain.redirect_count();
        let hop = SingleHop {
            diagnostic: chain.error_url(),
            redirects,
        };
        let (mut request, awaiting) = chain.prepare();
        request.extensions_mut().insert(hop);
        let mut response = sender.send(request).await?;
        // Synthetic responses (for example, cache hits) do not pass through dispatch.
        response.set_redirect_count(redirects);
        match awaiting.advance(response, |redirect| {
            sender.shares_credential_scope(redirect)
        })? {
            Transition::Complete(response) => return Ok(response),
            Transition::Follow(next) => chain = next,
        }
        // Give cancellation and deadlines a turn even if a custom
        // policy follows an infinite series of immediate responses.
        tokio::task::yield_now().await;
    }
}
