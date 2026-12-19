# uv-reqsign-http-send

This crate is a fork of
[`reqsign-http-send-reqwest 4.0.7`](https://crates.io/crates/reqsign-http-send-reqwest/4.0.7) from
[Apache OpenDAL Reqsign](https://github.com/apache/opendal-reqsign).

`ReqwestHttpSend` implements `reqsign_core::HttpSend` using [`uv-reqwest`](../uv-reqwest).
It sends the HTTP requests that credential providers make when obtaining tokens.

```rust
use reqsign_core::Context;
use uv_reqsign_http_send::ReqwestHttpSend;
use uv_reqwest::Client;

let client = Client::builder()
    .timeout(std::time::Duration::from_secs(30))
    .build()?;
let context = Context::new().with_http_send(ReqwestHttpSend::new(client));
```

Enable a TLS backend on `uv-reqwest` to make HTTPS requests.
The [custom client example](examples/custom_client.rs) uses the `default-tls` feature.

## License

Licensed under the [Apache License, Version 2.0](./LICENSE). See the [NOTICE](./NOTICE).
