#![cfg(not(target_arch = "wasm32"))]
#![cfg(any(not(feature = "rustls-no-provider"), feature = "rustls"))]

mod support;

use std::sync::Mutex;

use log::{LevelFilter, Log, Metadata, Record};

struct Capture(Mutex<Vec<String>>);

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &Record<'_>) {
        self.0.lock().unwrap().push(record.target().to_owned());
    }
    fn flush(&self) {}
}

#[tokio::test]
async fn connection_logging_has_a_separate_verbosity_target() {
    static LOG: Capture = Capture(Mutex::new(Vec::new()));
    log::set_logger(&LOG).unwrap();
    log::set_max_level(LevelFilter::Debug);

    let server = support::server::http(|_| async { http::Response::default() });
    let client = uv_reqwest::Client::builder().no_proxy().build().unwrap();
    client
        .get(format!("http://{}", server.addr()))
        .send()
        .await
        .unwrap();

    let targets = LOG.0.lock().unwrap();
    assert!(targets.iter().any(|target| target == "reqwest::connect"));
    assert!(targets.iter().all(|target| !target.starts_with("uv")));
}
