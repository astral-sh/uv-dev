# How a request moves through uv-reqwest

Suppose an index redirects a wheel download to storage. Storage challenges
the client and then returns a transient error. Three decisions are involved.

| Decision | Owner | State lifetime |
| --- | --- | --- |
| Follow the redirect with this method, body and headers? | reqwest's `Chain` | History for the operation, one replay snapshot for the outstanding request |
| Answer the challenge or retry storage? | uv's `HopSender` | Credentials for this destination, one application retry budget for the operation |
| Which proxy and TLS settings apply? | uv selects a client from the destination URL, then reqwest dispatches | Route selected per send, connection pools shared across operations |

Retrying storage does not contact the index again. Receiving a redirect
does not replenish the retry budget. A challenge does not consume a
transient-failure retry.

## Follow one redirect

```mermaid
stateDiagram-v2
    [*] --> Chain
    Chain --> AwaitingResponse: prepare and hand request to sender
    AwaitingResponse --> Chain: follow with sanitized request
    AwaitingResponse --> Complete: final response, stop policy, or cannot replay
    AwaitingResponse --> Failed: sender error or rejected transition
    Complete --> [*]
    Failed --> [*]
```

[`Chain::prepare`](src/redirect/chain.rs) **consumes** the ready state.
While the sender owns the request, the only continuation is an
`AwaitingResponse` paired with that request's snapshot. Its `advance`
method also consumes itself. A terminal response transfers to the caller
with its body still unread.

The snapshot is taken before the sender runs. Proxy headers, cookies or
signatures it adds are absent from the replay.

## Follow the code

| To change… | Start here | Boundary to keep |
| --- | --- | --- |
| Redirect decisions or body replay | [chain.rs](src/redirect/chain.rs) | Pure transitions, no network I/O |
| Interpretation of `Location` | [location.rs](src/redirect/location.rs) | Ordinary HTTP and registry compatibility rules are distinct |
| Data crossing an origin boundary | [retarget.rs](src/redirect/retarget.rs) | Strip before applying credentials from the new URL |
| Async execution | [execution.rs](src/async_impl/client/execution.rs) | Interpret transitions and propagate the sender's typed error |
| Proxy routing, cookies, protocol retries | [transport.rs](src/async_impl/client/transport.rs) | Return the first response, including any 3xx |
| Deadline ownership | [timeout.rs](src/async_impl/client/timeout.rs) | The total timer moves into the final body |
| TLS trust for origin and proxy | [connect.rs](src/connect.rs) | The proxy verifier is independent of the origin verifier |

## State that may outlive a hop

A sender can borrow its own state across an `await`. Use
`Execution::send(&mut sender)` for a budget that must survive redirects or
be inspected on failure. Use `send_with` for a simple transport selector.
Forwarding the supplied request through `Client::execute` selects
single-hop dispatch. That client checks the destination origin and skips
default headers and nested redirect handling. An adapter that rebuilds
the request must carry its extensions.

The [uv sender](../uv-client/src/base_client.rs) selects the transport.
[Auth middleware](../uv-auth/src/middleware.rs) uses `Request::redirect_count()`
to choose an operation-local cache view for redirected requests.

## Credentials across requests

Consider two indexes on the same server. A redirect between them crosses
an account boundary even though the host and TLS connection are unchanged.
uv uses three scopes to handle that distinction.

| Scope | What establishes it | When it ends |
| --- | --- | --- |
| Configured account | Caller configuration, credential store or provider | According to that provider's scope |
| Feed alias | The original configured index authenticated and redirected to an unconfigured path on the same origin | End of chain, change of origin, another configured index, or another account |
| Advertised artifact | A listing fetched using its server-supplied credential names an exact artifact URL on the same origin | In memory for that initiating index and artifact URL |

**Feed aliases.** An Azure feed can redirect from a named path to a
UUID-based path outside its index root. uv first tries the destination's
own credentials. If the alias challenges and has none, uv can try the
account used by the originating feed. This trusts the feed to delegate
within its own origin. Revocation is permanent for the chain, even if it
later returns to that origin.

**Advertised artifacts.** A listing can redirect with a download token and
serve HTML naming wheel URLs that require the same token. uv can answer a
challenge for a listed URL, including an advertised metadata sidecar. The
grant requires an unchanged `Location` credential. Filling in a password
from the keyring cannot turn a local password into a listing grant.
Independent index lookups, direct URLs and artifacts from another index
cannot use it. The parser publishes grants only
after successful completion. A credential-bearing 304 requires a fresh
listing so that a new account cannot authorize stale links. Lock entries
omit source userinfo. uv consults current configuration to identify the
account and declines the grant if it's ambiguous.

Listings from one source can rotate the token for an exact URL. Tokens
are never serialized. A later process using just a
lockfile or a cached listing needs its own destination credentials or a
fresh listing response.

**Lookups during redirects.** uv honors explicit provider scopes such as
a host-wide netrc entry. A redirected request cannot promote a credential
into the shared realm or URL cache. Provider results for anonymous redirects
can be reused only at the same URL, separately from direct requests.
This redirect policy does not change uv's realm fallback for direct requests.

## Retry limits

A cached download can fail after the HTTP sender returns. Its budget therefore lives with the cache
operation and carries over through revalidation, a replacement GET and resumed sends. A failed body
read and a transient status on the resumed request therefore share the same limit. The count is
available even when the last attempt returned headers successfully.

The unit of accounting is an operation. Independent reads issued by a ZIP
range reader, for example, start separate operations. Auth challenges,
redirects and transport-level retries retain their own bounds.

## Why these boundaries matter in uv

- [Destination authentication](https://github.com/astral-sh/uv/issues/5595)
  requires middleware to see the challenge at the redirected URL.
  [Relative GCP locations](https://github.com/astral-sh/uv/issues/13037)
  and [Azure 303s](https://github.com/astral-sh/uv/issues/13208)
  belong in the same redirect machine.
- [Wheel range requests](https://github.com/astral-sh/uv/issues/21349)
  need a fresh chain for each method. Start each GET from the artifact URL.
  Reusing a signed HEAD target can fail because the signature binds the method.
  A response or status error exposes the redirect count so uv can distinguish
  a rejected redirected range from a direct authorization failure.
- [Interrupted body reads](https://github.com/astral-sh/uv/pull/15567)
  happen after the sender has returned. uv passes the cumulative application
  retry count to the body reader. The reader owns decisions about resuming
  partial input. Similarly, the publisher owns reopening upload files.
