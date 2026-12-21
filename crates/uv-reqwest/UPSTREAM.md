# Updating the HTTP client and its consumers

uv passes the same HTTP client to registry requests, trusted publishing and self-update.
The range reader and signing adapter also exchange concrete request and response types
with that client. Keeping these crates together lets Rust check both sides of a change.

| Workspace crate | Imported release |
| --- | --- |
| [`uv-reqwest`](../uv-reqwest) | [`reqwest 0.13.5`](https://crates.io/crates/reqwest/0.13.5) |
| [`uv-ambient-id`](../uv-ambient-id) | [`ambient-id 0.0.11`](https://crates.io/crates/ambient-id/0.0.11) |
| [`uv-reqsign-http-send`](../uv-reqsign-http-send) | [`reqsign-http-send-reqwest 4.0.7`](https://crates.io/crates/reqsign-http-send-reqwest/4.0.7) |
| [`uv-reqwest-middleware`](../uv-reqwest-middleware) | [`astral-reqwest-middleware 0.5.1`](https://crates.io/crates/astral-reqwest-middleware/0.5.1) |
| [`uv-reqwest-retry`](../uv-reqwest-retry) | [`astral-reqwest-retry 0.9.1`](https://crates.io/crates/astral-reqwest-retry/0.9.1) |
| [`uv-http-range-reader`](../uv-http-range-reader) | [`astral_async_http_range_reader 0.12.0`](https://crates.io/crates/astral_async_http_range_reader/0.12.0) |
| [`uv-axoupdater`](../uv-axoupdater) | [`axoupdater 0.10.3`](https://crates.io/crates/axoupdater/0.10.3) |

The versions in the workspace manifests follow uv's release cycle. Use the releases above as
the starting points for upstream comparisons. Each crate retains its upstream license files.

To take an upstream change, compare it with the imported release so the adaptations already
made for uv stay visible. For example, an upstream signature change in the client may also
affect the middleware and range reader. Update the table when adopting a new release.

Check the graph with the optional self-updater enabled.

```sh
cargo tree --locked -p uv --all-features -i uv-reqwest
```

Every consumer should resolve to the same workspace package. A second HTTP client is worth
investigating even when the types compile. It may have its own proxy settings or connection pool.
