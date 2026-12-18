# uv-reqwest

uv's HTTP client, derived from
[reqwest 0.13.5](https://github.com/seanmonstar/reqwest/tree/v0.13.5). See the
[upstream version map](UPSTREAM.md) when updating the client or one of its consumers.

When an index delegates a download to a CDN, uv can choose a
connection pool and answer the CDN's authentication challenge at the
point where reqwest is ready to send the request.

[`Client::execution(request).send_with`](src/async_impl/client/execution.rs) accepts an async
sender for each destination. By the time it runs, reqwest has resolved the
URL, checked the redirect policy, stripped sensitive headers and decided
whether the method and body can be replayed. uv supplies the decisions it
owns, including which credentials to use and which connection pool to select.

See [How a request moves through uv-reqwest](DESIGN.md) for the state machine,
module boundaries and worked examples from uv.

## Where to put middleware

Consider a registry at A redirecting to B, where B responds with a challenge
and then a transient error. Middleware **inside** the sender can authenticate
and retry B without revisiting A. Middleware **around** `send_with` sees
the result of the whole operation. Both placements select a transport for
every destination. The [integration tests](tests/execution.rs) assert the
request sequence at the servers.

| uv caller | Where auth and application retries run | Redirect handling |
| --- | --- | --- |
| Registry | Each destination, sharing one retry budget | `Policy::registry()` |
| Standard client | Whole operation | Client's policy |
| Publish upload | Caller manages upload attempts | Return the first response to the publisher |

Forward the supplied request or its `try_clone()` to the selected client.
It sends a single hop. The selected transport applies its proxy settings,
cookie jar, decoding and protocol retries.

The total timeout includes time in middleware and extends through consumption
of the final body. Ordinary requests keep reqwest's cumulative read timeout
through final headers. uv uses `transport_read_timeout_only()` for registry
requests. This excludes keyring lookups and retry sleeps from the read
timeout on each send.

## What the sender owns

- Select the connection pool using the current destination. A pool's
  rustls settings distinguish the origin connection from an HTTPS proxy.
- Add per-request credentials and signatures inside the sender. Relative
  locations resolve against the URL before signing. Mark custom secret
  header values with `HeaderValue::set_sensitive(true)`.
- Use `HopSender::shares_credential_scope` to distinguish tenants on one
  origin. A sender can also enforce a destination allowlist before
  consulting a credential provider.
- Forward the supplied request, or carry its extensions if rebuilding
  it. Those extensions select the single-hop transport.

## Compatibility and maintenance

Native async, blocking, HTTP/3 and caller-supplied senders share the
[redirect implementation](src/redirect.rs). A streaming body is sent once.
A 303 can discard it and follow the redirect. A 307 that requires replay
returns the redirect response. The browser continues to own redirects on Wasm.

The registry profile retains uv's rules for method preservation, fragments,
malformed locations and redirect limits. Ordinary clients retain reqwest's
browser-compatible POST rewriting and use the RFC resolution rules from
uv's pinned `tower-http` 0.6.8. If a resolved HTTP URI changes authority,
path or query when converted to a `Url`, the client returns the 3xx. This
avoids replaying a body to a different destination or changing a signature.
After a redirect, reqwest-generated transport, status and decode errors
identify only the origin. Response headers and bodies can still contain
secrets. Use `Response::url()` for the effective
HTTP URL. The old transitive Tower `RequestUri` extension is absent.
uv disables automatic `Referer` headers to protect signed URLs.

When updating from upstream, review changes to reqwest's execution path and
to the `tower-http` redirect behavior upstream uses. Compare both the
ordinary and middleware paths with the [redirect](tests/redirect.rs),
[sender](tests/execution.rs) and [TLS](tests/origin_tls.rs) tests.

## Features

- Async and blocking `Client`s
- Plain bodies, JSON, urlencoded, multipart
- Customizable redirect policy
- HTTP Proxies
- HTTPS via rustls (or optionally, system-native TLS)
- Cookie Store
- WASM


## Example

This asynchronous example uses [Tokio](https://tokio.rs) and enables some
optional features, so your `Cargo.toml` could look like this:

```toml
[dependencies]
uv-reqwest = { version = "0.0.110", features = ["json"] }
tokio = { version = "1", features = ["full"] }
```

And then the code:

```rust,no_run
use std::collections::HashMap;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let resp = uv_reqwest::get("https://httpbin.org/ip")
        .await?
        .json::<HashMap<String, String>>()
        .await?;
    println!("{resp:#?}");
    Ok(())
}
```

## Commercial Support

For private advice, support, reviews, access to the maintainer, and the like, reach out for
[commercial support][sponsor].

## Requirements

By default, Reqwest uses [rustls](https://github.com/rustls/rustls), but when the `native-tls`
feature is enabled it will use the operating system TLS framework if available, meaning Windows and
macOS. On Linux, it will use the available OpenSSL (see https://docs.rs/openssl for supported
versions and more details) or fail to build if not found. Alternatively you can enable the
`native-tls-vendored` feature to compile a copy of OpenSSL.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
    http://apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.

## Sponsors

Support this project by becoming a [sponsor][].

[sponsor]: https://seanmonstar.com/sponsor
