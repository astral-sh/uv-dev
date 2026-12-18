#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "rustls")]

use std::sync::Arc;
use std::time::Duration;

use rustls::{AlertDescription, ClientConfig, RootCertStore, ServerConfig};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use uv_reqwest::{Client, ClientBuilder, Proxy};

fn acceptor() -> TlsAcceptor {
    let cert = include_bytes!("support/server.cert").as_slice().into();
    let key = include_bytes!("support/server.key")
        .as_slice()
        .try_into()
        .unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

fn client() -> ClientBuilder {
    Client::builder()
        .tls_backend_rustls()
        .tls_certs_only([])
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .tls_danger_accept_invalid_origin_certs(true)
}

fn preconfigured() -> ClientBuilder {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
    client().tls_backend_preconfigured(tls)
}

async fn rejects_proxy_certificate(builder: ClientBuilder, target: &str) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = Proxy::all(format!("https://{}", listener.local_addr().unwrap())).unwrap();
    let client = builder.proxy(proxy).build().unwrap();
    let proxy_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        acceptor().accept(stream).await.map(drop)
    });

    let error = client.get(target).send().await.unwrap_err();
    assert!(error.is_connect(), "{error:?}");
    // Even a proxy that completes TLS could cause a connect error by refusing
    // the tunnel. Check that this proxy was rejected during the handshake.
    let alert = tokio::time::timeout(Duration::from_secs(5), proxy_task)
        .await
        .unwrap()
        .unwrap()
        .expect_err("client accepted untrusted proxy");
    assert!(
        matches!(
            alert.get_ref().unwrap().downcast_ref::<rustls::Error>(),
            Some(rustls::Error::AlertReceived(
                AlertDescription::UnknownCA | AlertDescription::CertificateExpired
            ))
        ),
        "{alert:?}"
    );
}

#[tokio::test]
async fn verifies_https_proxy_before_sending_connect() {
    rejects_proxy_certificate(client(), "https://index.test").await;
}

#[tokio::test]
async fn verifies_https_forward_proxy_for_http_destination() {
    rejects_proxy_certificate(client(), "http://index.test").await;
}

#[tokio::test]
async fn preconfigured_verifier_still_applies_to_proxy() {
    rejects_proxy_certificate(preconfigured(), "https://index.test").await;
}

#[tokio::test]
async fn preconfigured_client_accepts_untrusted_origin() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    let origin = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(acceptor().accept(tcp).await.unwrap());
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut request).await.unwrap(), 0);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
    });

    let response = preconfigured()
        .build()
        .unwrap()
        .get(url)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    origin.await.unwrap();
}

#[cfg(feature = "__native-tls")]
#[test]
fn rejects_native_backend() {
    assert!(client()
        .tls_backend_native()
        .build()
        .unwrap_err()
        .is_builder());
}
