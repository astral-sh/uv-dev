#![cfg(not(target_arch = "wasm32"))]
#![cfg(any(not(feature = "rustls-no-provider"), feature = "rustls"))]

#[cfg(feature = "__tls")]
#[tokio::test]
#[ignore = "requires direct network access to badssl.com"]
async fn test_badssl_modern() {
    let text = uv_reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get("https://mozilla-modern.badssl.com/")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert!(text.contains("<title>mozilla-modern.badssl.com</title>"));
}

#[cfg(feature = "__tls")]
#[tokio::test]
#[ignore = "requires direct network access to badssl.com"]
async fn test_badssl_self_signed() {
    let text = uv_reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .no_proxy()
        .build()
        .unwrap()
        .get("https://self-signed.badssl.com/")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert!(text.contains("<title>self-signed.badssl.com</title>"));
}

#[cfg(feature = "__tls")]
#[tokio::test]
#[ignore = "requires direct network access to badssl.com"]
async fn test_badssl_no_built_in_roots() {
    let result = uv_reqwest::Client::builder()
        .tls_certs_only([])
        .no_proxy()
        .build()
        .unwrap()
        .get("https://mozilla-modern.badssl.com/")
        .send()
        .await;

    assert!(result.is_err());
}

#[cfg(feature = "__native-tls")]
#[tokio::test]
#[ignore = "requires direct network access to badssl.com"]
async fn test_badssl_wrong_host() {
    let text = uv_reqwest::Client::builder()
        .tls_backend_native()
        .tls_danger_accept_invalid_hostnames(true)
        .no_proxy()
        .build()
        .unwrap()
        .get("https://wrong.host.badssl.com/")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert!(text.contains("<title>wrong.host.badssl.com</title>"));

    let result = uv_reqwest::Client::builder()
        .tls_backend_native()
        .tls_danger_accept_invalid_hostnames(true)
        .build()
        .unwrap()
        .get("https://self-signed.badssl.com/")
        .send()
        .await;

    assert!(result.is_err());
}
