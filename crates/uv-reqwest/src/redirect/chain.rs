//! A chain alternates between a request ready to send and a response to
//! await. Only the latter owns the replay state for the outstanding hop.

use std::sync::Arc;

use http_body::Body as _;

use super::location::{self, redact_url, remove_userinfo};
use super::retarget::retarget;
use super::{ActionKind, Policy, PolicyKind, Profile, REGISTRY_MAX_REDIRECTS};
use crate::header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, TRANSFER_ENCODING};
use crate::{Method, Request, Response, StatusCode, Url};

#[must_use]
pub(crate) struct Chain {
    history: History,
    request: Request,
}

#[must_use]
pub(crate) struct AwaitingResponse {
    history: History,
    replay: Option<Replay>,
}

#[must_use]
pub(crate) enum Transition {
    Follow(Chain),
    Complete(Response),
}

struct History {
    policy: Arc<Policy>,
    referer: bool,
    https_only: bool,
    previous: Vec<Url>,
}

impl Chain {
    pub(crate) fn new(
        policy: Arc<Policy>,
        referer: bool,
        https_only: bool,
        initial_request: Request,
    ) -> Self {
        let history = History {
            policy,
            referer,
            https_only,
            previous: Vec::new(),
        };
        Self {
            history,
            request: initial_request,
        }
    }

    pub(crate) fn redirect_count(&self) -> usize {
        self.history.previous.len()
    }

    /// Redirect targets can contain signed secrets in paths or queries.
    pub(crate) fn error_url(&self) -> Url {
        let url = self.request.url().clone();
        if self.redirect_count() == 0 {
            url
        } else {
            redact_url(url)
        }
    }

    /// Snapshot before dispatch so headers added by a sender (including
    /// proxy and signing credentials) belong only to this send.
    pub(crate) fn prepare(self) -> (Request, AwaitingResponse) {
        let Self { history, request } = self;
        let replay =
            (!matches!(history.policy.inner, PolicyKind::None)).then(|| Replay::snapshot(&request));
        (request, AwaitingResponse { history, replay })
    }
}

impl AwaitingResponse {
    pub(crate) fn advance(
        self,
        response: Response,
        shares_scope: impl FnOnce(super::Redirect<'_>) -> bool,
    ) -> crate::Result<Transition> {
        let Self {
            mut history,
            replay,
        } = self;
        let profile = history.policy.profile();
        let Some(request) =
            replay.and_then(|snapshot| snapshot.for_status(response.status(), profile))
        else {
            return Ok(Transition::Complete(response));
        };
        // At the registry limit even a malformed 3xx response belongs to the caller.
        if profile == Profile::Registry && history.previous.len() >= REGISTRY_MAX_REDIRECTS {
            return Ok(Transition::Complete(response));
        }

        let mut previous = request.url().clone();
        remove_userinfo(&mut previous);
        if profile == Profile::Standard {
            previous.set_fragment(None);
        }
        let Some(target) = location::resolve(&previous, response.headers(), profile)? else {
            return Ok(Transition::Complete(response));
        };

        history.previous.push(previous.clone());
        match history
            .policy
            .check(response.status(), &target, &history.previous)
        {
            ActionKind::Stop => return Ok(Transition::Complete(response)),
            ActionKind::Error(err) => {
                if history.previous.len() > 1 {
                    previous = redact_url(previous);
                }
                return Err(crate::error::redirect(err, previous));
            }
            ActionKind::Follow => {}
        }

        location::validate_scheme(&target, &previous, profile, history.https_only)?;
        let request = retarget(
            request,
            previous,
            target,
            profile,
            history.referer,
            shares_scope,
        )?;
        Ok(Transition::Follow(Chain { history, request }))
    }
}

/// Streaming bodies leave enough metadata to follow a redirect that
/// discards the body. They cannot be sent a second time.
enum Replay {
    Reusable(Request),
    Streaming(Request),
}

impl Replay {
    fn snapshot(request: &Request) -> Self {
        match request.try_clone() {
            Some(request) => Self::Reusable(request),
            // A zero data length still allows trailers. Require end-of-stream.
            None if request.body().is_some_and(|body| body.is_end_stream()) => {
                let mut empty = request.clone_head();
                *empty.body_mut() = Some(crate::Body::default());
                Self::Reusable(empty)
            }
            None => Self::Streaming(request.clone_head()),
        }
    }

    fn for_status(self, status: StatusCode, profile: Profile) -> Option<Request> {
        let (Self::Reusable(request) | Self::Streaming(request)) = &self;
        let discard_body = match status {
            StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND => {
                profile == Profile::Standard && request.method() == Method::POST
            }
            StatusCode::SEE_OTHER => true,
            StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT => false,
            _ => return None,
        };
        if !discard_body {
            return match self {
                Self::Reusable(request) => Some(request),
                Self::Streaming(_) => None,
            };
        }

        let (Self::Reusable(mut request) | Self::Streaming(mut request)) = self;
        if request.method() != Method::HEAD {
            *request.method_mut() = Method::GET;
        }
        *request.body_mut() = None;
        for name in [
            CONTENT_TYPE,
            CONTENT_LENGTH,
            CONTENT_ENCODING,
            TRANSFER_ENCODING,
        ] {
            request.headers_mut().remove(name);
        }
        Some(request)
    }
}

#[cfg(test)]
mod tests;
