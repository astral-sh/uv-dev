# uv-reqwest-retry

This crate is a fork of
[`astral-reqwest-retry 0.9.1`](https://crates.io/crates/astral-reqwest-retry/0.9.1) from
[astral-sh/reqwest-middleware](https://github.com/astral-sh/reqwest-middleware).

Add `RetryTransientMiddleware` to a [`uv-reqwest-middleware`](../uv-reqwest-middleware) client to
retry transient failures. A policy from [`retry-policies`](https://crates.io/crates/retry-policies)
controls the delay and the retry limit.

```rust
use uv_reqwest::Client;
use uv_reqwest_middleware::ClientBuilder;
use uv_reqwest_retry::{RetryTransientMiddleware, policies::ExponentialBackoff};

let policy = ExponentialBackoff::builder().build_with_max_retries(3);
let client = ClientBuilder::new(Client::new())
    .with(RetryTransientMiddleware::new_with_policy(policy))
    .build();
```

## License

<sup>
Licensed under either of <a href="LICENSE-APACHE">Apache License, Version
2.0</a> or <a href="LICENSE-MIT">MIT license</a> at your option.
</sup>

<br>

<sub>
Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
</sub>
