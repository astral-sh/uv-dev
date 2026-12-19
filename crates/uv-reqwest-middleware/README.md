# uv-reqwest-middleware

This crate is a fork of
[`astral-reqwest-middleware 0.5.1`](https://crates.io/crates/astral-reqwest-middleware/0.5.1) from
[astral-sh/reqwest-middleware](https://github.com/astral-sh/reqwest-middleware).

Use `ClientBuilder` to attach middleware to a [`uv-reqwest`](../uv-reqwest) client.
Middleware runs in the order you attach it. Request initialisers run when the
client starts building a request.

```rust
use uv_reqwest::Client;
use uv_reqwest_middleware::{ClientBuilder, Extension};

#[derive(Clone)]
struct RequestName(&'static str);

let client = ClientBuilder::new(Client::new())
    .with_init(Extension(RequestName("index")))
    .build();
let request = client.get("https://example.org/");
```

See [`uv-reqwest-retry`](../uv-reqwest-retry) for an example of middleware
that retries transient failures.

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
