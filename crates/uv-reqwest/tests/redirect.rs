#![cfg(not(target_arch = "wasm32"))]
#![cfg(any(not(feature = "rustls-no-provider"), feature = "rustls"))]
mod support;
use http_body_util::BodyExt;
use support::server;
use uv_reqwest::Body;

#[tokio::test]
async fn test_redirect_301_and_302_and_303_changes_post_to_get() {
    let client = uv_reqwest::Client::new();
    let codes = [301u16, 302, 303];

    for &code in &codes {
        let redirect = server::http(move |req| async move {
            if req.method() == "POST" {
                assert_eq!(req.uri(), &*format!("/{code}"));
                http::Response::builder()
                    .status(code)
                    .header("location", "/dst")
                    .header("server", "test-redirect")
                    .body(Body::default())
                    .unwrap()
            } else {
                assert_eq!(req.method(), "GET");

                http::Response::builder()
                    .header("server", "test-dst")
                    .body(Body::default())
                    .unwrap()
            }
        });

        let url = format!("http://{}/{}", redirect.addr(), code);
        let dst = format!("http://{}/{}", redirect.addr(), "dst");
        let res = client.post(&url).send().await.unwrap();
        assert_eq!(res.url().as_str(), dst);
        assert_eq!(res.status(), uv_reqwest::StatusCode::OK);
        assert_eq!(
            res.headers().get(uv_reqwest::header::SERVER).unwrap(),
            &"test-dst"
        );
    }
}

#[tokio::test]
async fn test_redirect_307_and_308_tries_to_get_again() {
    let client = uv_reqwest::Client::new();
    let codes = [307u16, 308];
    for &code in &codes {
        let redirect = server::http(move |req| async move {
            assert_eq!(req.method(), "GET");
            if req.uri() == &*format!("/{code}") {
                http::Response::builder()
                    .status(code)
                    .header("location", "/dst")
                    .header("server", "test-redirect")
                    .body(Body::default())
                    .unwrap()
            } else {
                assert_eq!(req.uri(), "/dst");

                http::Response::builder()
                    .header("server", "test-dst")
                    .body(Body::default())
                    .unwrap()
            }
        });

        let url = format!("http://{}/{}", redirect.addr(), code);
        let dst = format!("http://{}/{}", redirect.addr(), "dst");
        let res = client.get(&url).send().await.unwrap();
        assert_eq!(res.url().as_str(), dst);
        assert_eq!(res.status(), uv_reqwest::StatusCode::OK);
        assert_eq!(
            res.headers().get(uv_reqwest::header::SERVER).unwrap(),
            &"test-dst"
        );
    }
}

#[tokio::test]
async fn test_redirect_307_and_308_tries_to_post_again() {
    let _ = env_logger::try_init();
    let client = uv_reqwest::Client::new();
    let codes = [307u16, 308];
    for &code in &codes {
        let redirect = server::http(move |mut req| async move {
            assert_eq!(req.method(), "POST");
            assert_eq!(req.headers()["content-length"], "5");

            let data = req
                .body_mut()
                .frame()
                .await
                .unwrap()
                .unwrap()
                .into_data()
                .unwrap();
            assert_eq!(&*data, b"Hello");

            if req.uri() == &*format!("/{code}") {
                http::Response::builder()
                    .status(code)
                    .header("location", "/dst")
                    .header("server", "test-redirect")
                    .body(Body::default())
                    .unwrap()
            } else {
                assert_eq!(req.uri(), "/dst");

                http::Response::builder()
                    .header("server", "test-dst")
                    .body(Body::default())
                    .unwrap()
            }
        });

        let url = format!("http://{}/{}", redirect.addr(), code);
        let dst = format!("http://{}/{}", redirect.addr(), "dst");
        let res = client.post(&url).body("Hello").send().await.unwrap();
        assert_eq!(res.url().as_str(), dst);
        assert_eq!(res.status(), uv_reqwest::StatusCode::OK);
        assert_eq!(
            res.headers().get(uv_reqwest::header::SERVER).unwrap(),
            &"test-dst"
        );
    }
}

#[cfg(feature = "blocking")]
#[test]
fn test_redirect_307_does_not_try_if_reader_cannot_reset() {
    let client = uv_reqwest::blocking::Client::new();
    let codes = [307u16, 308];
    for &code in &codes {
        let redirect = server::http(move |mut req| async move {
            assert_eq!(req.method(), "POST");
            assert_eq!(req.uri(), &*format!("/{code}"));
            assert_eq!(req.headers()["transfer-encoding"], "chunked");

            let data = req
                .body_mut()
                .frame()
                .await
                .unwrap()
                .unwrap()
                .into_data()
                .unwrap();
            assert_eq!(&*data, b"Hello");

            http::Response::builder()
                .status(code)
                .header("location", "/dst")
                .header("server", "test-redirect")
                .body(Body::default())
                .unwrap()
        });

        let url = format!("http://{}/{}", redirect.addr(), code);
        let res = client
            .post(&url)
            .body(uv_reqwest::blocking::Body::new(&b"Hello"[..]))
            .send()
            .unwrap();
        assert_eq!(res.url().as_str(), url);
        assert_eq!(res.status(), code);
    }
}

#[tokio::test]
async fn test_redirect_removes_sensitive_headers() {
    use tokio::sync::watch;

    let (tx, rx) = watch::channel::<Option<std::net::SocketAddr>>(None);

    let end_server = server::http(move |req| {
        let mut rx = rx.clone();
        async move {
            assert_eq!(req.headers().get("cookie"), None);

            rx.changed().await.unwrap();
            let mid_addr = rx.borrow().unwrap();
            assert_eq!(
                req.headers()["referer"],
                format!("http://{mid_addr}/sensitive")
            );
            http::Response::default()
        }
    });

    let end_addr = end_server.addr();

    let mid_server = server::http(move |req| async move {
        assert_eq!(req.headers()["cookie"], "foo=bar");
        http::Response::builder()
            .status(302)
            .header("location", format!("http://{end_addr}/end"))
            .body(Body::default())
            .unwrap()
    });

    tx.send(Some(mid_server.addr())).unwrap();

    uv_reqwest::Client::builder()
        .build()
        .unwrap()
        .get(format!("http://{}/sensitive", mid_server.addr()))
        .header(
            uv_reqwest::header::COOKIE,
            uv_reqwest::header::HeaderValue::from_static("foo=bar"),
        )
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn registry_password_only_location() {
    use uv_reqwest::redirect::Policy;

    let files = server::http(|req| async move {
        assert_eq!(req.headers()["authorization"], "Basic OnRva2Vu");
        assert_eq!(req.uri(), "/wheel");
        http::Response::default()
    });
    let addr = files.addr();
    let index = server::http(move |_| async move {
        http::Response::builder()
            .status(302)
            .header("location", format!("http://:to%6Ben@{addr}/wheel"))
            .body(Body::default())
            .unwrap()
    });

    let client = uv_reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::registry())
        .build()
        .unwrap();
    let request = client
        .get(format!("http://{}/simple", index.addr()))
        .basic_auth("caller", Some("password"))
        .build()
        .unwrap();
    let response = client
        .execution(request)
        .send_with(async |hop| {
            // Middleware that clones or adapts a request must see the same provenance.
            let adapted = http::Request::<Body>::try_from(hop.try_clone().unwrap())?;
            let hop = uv_reqwest::Request::try_from(adapted)?;
            let expected = match hop.url().path() {
                "/simple" => 0,
                "/wheel" => 1,
                path => panic!("unexpected hop {path}"),
            };
            assert_eq!(hop.redirect_count(), expected);
            assert!(hop.headers()["authorization"].is_sensitive());
            assert_eq!(hop.url().password(), None);
            client.execute(hop).await
        })
        .await
        .unwrap();

    assert_eq!(response.status(), 200);
    assert_eq!(response.url().as_str(), format!("http://{addr}/wheel"));
}

#[tokio::test]
async fn test_redirect_policy_can_return_errors() {
    let server = server::http(move |req| async move {
        assert_eq!(req.uri(), "/loop");
        http::Response::builder()
            .status(302)
            .header("location", "/loop")
            .body(Body::default())
            .unwrap()
    });

    let url = format!("http://{}/loop", server.addr());
    let err = uv_reqwest::get(&url).await.unwrap_err();
    assert!(err.is_redirect());
}

#[tokio::test]
async fn test_redirect_policy_can_stop_redirects_without_an_error() {
    let server = server::http(move |req| async move {
        assert_eq!(req.uri(), "/no-redirect");
        http::Response::builder()
            .status(302)
            .header("location", "/dont")
            .body(Body::default())
            .unwrap()
    });

    let url = format!("http://{}/no-redirect", server.addr());

    let res = uv_reqwest::Client::builder()
        .redirect(uv_reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(&url)
        .send()
        .await
        .unwrap();

    assert_eq!(res.url().as_str(), url);
    assert_eq!(res.status(), uv_reqwest::StatusCode::FOUND);
}

#[tokio::test]
async fn test_referer_is_not_set_if_disabled() {
    let server = server::http(move |req| async move {
        if req.uri() == "/no-refer" {
            http::Response::builder()
                .status(302)
                .header("location", "/dst")
                .body(Body::default())
                .unwrap()
        } else {
            assert_eq!(req.uri(), "/dst");
            assert_eq!(req.headers().get("referer"), None);

            http::Response::default()
        }
    });

    uv_reqwest::Client::builder()
        .referer(false)
        .build()
        .unwrap()
        .get(format!("http://{}/no-refer", server.addr()))
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn test_invalid_location_stops_redirect_gh484() {
    let server = server::http(move |_req| async move {
        http::Response::builder()
            .status(302)
            .header("location", "http://www.yikes{KABOOM}")
            .body(Body::default())
            .unwrap()
    });

    let url = format!("http://{}/yikes", server.addr());

    let res = uv_reqwest::get(&url).await.unwrap();

    assert_eq!(res.url().as_str(), url);
    assert_eq!(res.status(), uv_reqwest::StatusCode::FOUND);
}

#[tokio::test]
async fn malformed_location_does_not_retarget_post() {
    let destination = server::http(|_| async { http::Response::default() });
    let addr = destination.addr();
    let origin = server::http(move |req| async move {
        assert_eq!(req.uri(), "/upload");
        http::Response::builder()
            .status(307)
            .header("location", format!(r"\\{addr}\receive"))
            .body(Body::default())
            .unwrap()
    });

    let response = uv_reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{}/upload", origin.addr()))
        .body("origin-only")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 307);
}

#[tokio::test]
async fn test_invalid_scheme_is_rejected() {
    let server = server::http(move |_req| async move {
        http::Response::builder()
            .status(302)
            .header("location", "htt://www.yikes.com/")
            .body(Body::default())
            .unwrap()
    });

    let url = format!("http://{}/yikes", server.addr());

    let err = uv_reqwest::get(&url).await.unwrap_err();
    assert!(err.is_builder());
}

#[cfg(feature = "cookies")]
#[tokio::test]
async fn test_redirect_302_with_set_cookies() {
    let code = 302;
    let server = server::http(move |req| async move {
        if req.uri() == "/302" {
            http::Response::builder()
                .status(302)
                .header("location", "/dst")
                .header("set-cookie", "key=value")
                .body(Body::default())
                .unwrap()
        } else {
            assert_eq!(req.uri(), "/dst");
            assert_eq!(req.headers()["cookie"], "key=value");
            http::Response::default()
        }
    });

    let url = format!("http://{}/{}", server.addr(), code);
    let dst = format!("http://{}/{}", server.addr(), "dst");

    let client = uv_reqwest::ClientBuilder::new()
        .cookie_store(true)
        .build()
        .unwrap();
    let res = client.get(&url).send().await.unwrap();

    assert_eq!(res.url().as_str(), dst);
    assert_eq!(res.status(), uv_reqwest::StatusCode::OK);
}

#[cfg(feature = "__rustls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_redirect_https_only_enforced_gh1312() {
    let server = server::https(|| {
        http::Response::builder()
            .status(302)
            .header("location", "http://127.0.0.1/")
            .body(Body::default())
            .unwrap()
    });

    let url = format!("https://{}/yikes", server.addr());

    let res = uv_reqwest::Client::builder()
        .no_proxy()
        .tls_danger_accept_invalid_certs(true)
        .tls_backend_rustls()
        .https_only(true)
        .build()
        .expect("client builder")
        .get(&url)
        .send()
        .await;

    let err = res.unwrap_err();
    assert!(err.is_redirect());
}

#[tokio::test]
async fn test_redirect_limit_to_1() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let server = server::http(move |req| {
        let number = count.fetch_add(1, Ordering::SeqCst);
        async move {
            match number {
                0 => assert_eq!(req.uri(), "/index"),
                1 => assert_eq!(req.uri(), "/signed/path-secret?secret"),
                _ => panic!("followed too many redirects"),
            }
            http::Response::builder()
                .status(302)
                .header("location", "/signed/path-secret?secret")
                .body(Body::default())
                .unwrap()
        }
    });

    let origin = format!("http://{}/", server.addr());
    let client = uv_reqwest::Client::builder()
        .no_proxy()
        .redirect(uv_reqwest::redirect::Policy::limited(1))
        .build()
        .unwrap();
    let err = client
        .get(format!("{origin}index"))
        .send()
        .await
        .unwrap_err();
    assert!(err.is_redirect());
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    assert_eq!(err.url().unwrap().as_str(), origin);
    assert!(!format!("{err:?}").contains("secret"));
}

#[tokio::test]
async fn test_redirect_custom() {
    let server = server::http(move |req| async move {
        assert!(req.uri().path().ends_with("/foo"));
        http::Response::builder()
            .status(302)
            .header("location", "/should_not_be_called")
            .body(Body::default())
            .unwrap()
    });

    let url = format!("http://{}/foo", server.addr());

    let res = uv_reqwest::Client::builder()
        .redirect(uv_reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().path().ends_with("/should_not_be_called") {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .unwrap()
        .get(&url)
        .send()
        .await
        .unwrap();

    assert_eq!(res.url().as_str(), url);
    assert_eq!(res.status(), uv_reqwest::StatusCode::FOUND);
}

#[tokio::test]
async fn test_scheme_only_check_after_policy_return_follow() {
    let server = server::http(move |_| async move {
        http::Response::builder()
            .status(302)
            .header("location", "htt://www.yikes.com/")
            .body(Body::default())
            .unwrap()
    });

    let url = format!("http://{}/yikes", server.addr());
    let res = uv_reqwest::Client::builder()
        .redirect(uv_reqwest::redirect::Policy::custom(|attempt| {
            attempt.stop()
        }))
        .build()
        .unwrap()
        .get(&url)
        .send()
        .await;

    assert!(res.is_ok());
    assert_eq!(res.unwrap().status(), uv_reqwest::StatusCode::FOUND);

    let res = uv_reqwest::Client::builder()
        .redirect(uv_reqwest::redirect::Policy::custom(|attempt| {
            attempt.follow()
        }))
        .build()
        .unwrap()
        .get(&url)
        .send()
        .await;

    assert!(res.is_err());
    assert!(res.unwrap_err().is_builder());
}

#[tokio::test]
async fn test_redirect_301_302_303_empty_payload_headers() {
    let client = uv_reqwest::Client::new();
    let codes = [301u16, 302, 303];
    for &code in &codes {
        let redirect = server::http(move |mut req| async move {
            if req.method() == "POST" {
                let data = req
                    .body_mut()
                    .frame()
                    .await
                    .unwrap()
                    .unwrap()
                    .into_data()
                    .unwrap();

                assert_eq!(&*data, b"Hello");
                if req
                    .headers()
                    .get(uv_reqwest::header::CONTENT_LENGTH)
                    .is_some()
                {
                    assert_eq!(req.headers()[uv_reqwest::header::CONTENT_LENGTH], "5");
                }
                assert_eq!(req.uri(), &*format!("/{code}"));

                http::Response::builder()
                    .header("location", "/dst")
                    .header("server", "test-dst")
                    .status(code)
                    .body(Body::default())
                    .unwrap()
            } else {
                assert_eq!(req.method(), "GET");
                assert!(req
                    .headers()
                    .get(uv_reqwest::header::CONTENT_TYPE)
                    .is_none());
                assert!(req
                    .headers()
                    .get(uv_reqwest::header::CONTENT_LENGTH)
                    .is_none());
                assert!(req
                    .headers()
                    .get(uv_reqwest::header::CONTENT_ENCODING)
                    .is_none());
                http::Response::builder()
                    .header("server", "test-dst")
                    .body(Body::default())
                    .unwrap()
            }
        });

        let url = format!("http://{}/{}", redirect.addr(), code);
        let dst = format!("http://{}/{}", redirect.addr(), "dst");
        let res = client
            .post(&url)
            .body("Hello")
            .header(uv_reqwest::header::CONTENT_TYPE, "text/plain")
            .header(uv_reqwest::header::CONTENT_LENGTH, "5")
            .header(uv_reqwest::header::CONTENT_ENCODING, "identity")
            .send()
            .await
            .unwrap();
        assert_eq!(res.url().as_str(), dst);
        assert_eq!(res.status(), 200);
        assert_eq!(
            res.headers().get(uv_reqwest::header::SERVER).unwrap(),
            &"test-dst"
        );
    }
}
