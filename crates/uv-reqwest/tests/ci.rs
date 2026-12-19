// This fixture propagates a panic from the server thread back to the test task.
#![cfg(panic = "unwind")]
#![cfg(not(target_arch = "wasm32"))]
#![cfg(any(not(feature = "rustls-no-provider"), feature = "rustls"))]
mod support;
use support::server;

#[tokio::test]
#[should_panic(expected = "test server should not panic")]
async fn server_panics_should_propagate() {
    let server = server::http(|_| async {
        panic!("kaboom");
    });

    let _ = uv_reqwest::get(format!("http://{}/ci", server.addr())).await;
}
