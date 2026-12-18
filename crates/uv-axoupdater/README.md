# uv-axoupdater

This internal component of uv reads [cargo-dist](https://github.com/axodotdev/cargo-dist)
install receipts and checks for updates on GitHub Releases. It is based on
[`axoupdater` 0.10.3](https://crates.io/crates/axoupdater/0.10.3)
([upstream source](https://github.com/axodotdev/axoupdater/tree/752f746fb72fdfab65b23bd02a6e2b0efe242bb8/axoupdater)).

`uv self update` supplies a `uv_reqwest::Client` through `AxoUpdater::set_client`.
GitHub API requests identify the fork as `uv-axoupdater/<version>` in the
`User-Agent` header. The updater uses `axoasset` with only the `json-serde` feature
to read local receipts and write downloaded installers.
The `github_releases` feature enables the GitHub backend by default. The optional
`blocking` feature adds synchronous methods.

## License

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT) at your option.
