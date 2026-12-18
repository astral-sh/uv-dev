#![cfg(not(target_arch = "wasm32"))]
#![cfg(any(not(feature = "rustls-no-provider"), feature = "rustls"))]
mod support;

use std::sync::mpsc;
use std::time::Duration;

use bytes::Bytes;
use http::header::{HeaderMap, HeaderValue, AUTHORIZATION, LOCATION, PROXY_AUTHORIZATION};
use http::Response;
use http_body_util::{BodyExt, Full, StreamBody};
use support::server;
use uv_reqwest::{redirect::Policy, Body, Client, StatusCode, Url};

fn found(location: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::FOUND)
        .header(LOCATION, location)
        .body(Body::default())
        .unwrap()
}

#[tokio::test]
async fn redirected_server_can_challenge_a_single_hop() {
    let (sent, received) = mpsc::channel();
    let target = server::http({
        let sent = sent.clone();
        move |req| {
            assert_eq!(req.headers()["x-request-id"], "42");
            let (event, response) = match (req.uri().path(), req.headers().get(AUTHORIZATION)) {
                ("/private", None) => (
                    "challenge",
                    Response::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .header("www-authenticate", "Bearer")
                        .body(Body::default())
                        .unwrap(),
                ),
                ("/private", Some(auth)) => {
                    assert_eq!(auth, "Bearer target");
                    ("authorized", Response::new("artifact".into()))
                }
                _ => panic!("unexpected request to {}", req.uri()),
            };
            sent.send(event).unwrap();
            async { response }
        }
    });
    let trusted = Url::parse(&format!("http://{}/private", target.addr())).unwrap();
    let location = trusted.to_string();
    let index = server::http(move |req| {
        assert_eq!(req.headers()[AUTHORIZATION], "Bearer index");
        sent.send("index").unwrap();
        let response = found(&location);
        async { response }
    });

    let mut defaults = HeaderMap::new();
    defaults.insert("x-request-id", HeaderValue::from_static("42"));
    defaults.insert(AUTHORIZATION, HeaderValue::from_static("Bearer index"));
    let client = Client::builder()
        .no_proxy()
        .default_headers(defaults.clone())
        .build()
        .unwrap();
    defaults.insert(AUTHORIZATION, HeaderValue::from_static("Bearer transport"));
    let transport = &Client::builder()
        .no_proxy()
        .default_headers(defaults)
        .build()
        .unwrap();

    let request = client
        .get(format!("http://{}/index", index.addr()))
        .build()
        .unwrap();
    let response = client
        .execution(request)
        .send_with(|mut hop| {
            let may_authorize = hop.url() == &trusted;
            async move {
                let res = transport.execute(hop.try_clone().unwrap()).await?;
                if may_authorize && res.status() == StatusCode::UNAUTHORIZED {
                    hop.headers_mut()
                        .insert(AUTHORIZATION, HeaderValue::from_static("Bearer target"));
                    return transport.execute(hop).await;
                }
                Ok(res)
            }
        })
        .await
        .unwrap();

    assert_eq!(response.url(), &trusted);
    assert_eq!(response.text().await.unwrap(), "artifact");
    assert_eq!(
        received.try_iter().collect::<Vec<_>>(),
        ["index", "challenge", "authorized"]
    );
}

// A proxy's custom headers may contain credentials even when they have
// ordinary names and are not marked sensitive.
#[tokio::test]
async fn proxy_to_direct_redirect() {
    let destination = server::http(|req| async move {
        assert_eq!(req.uri(), "/artifact");
        assert!(!req.headers().contains_key(PROXY_AUTHORIZATION));
        assert!(!req.headers().contains_key("x-proxy-token"));
        Response::new("direct".into())
    });
    let addr = destination.addr();
    let proxy = server::http(move |req| async move {
        assert_eq!(req.uri(), "http://index.test/simple");
        assert_eq!(req.headers()[PROXY_AUTHORIZATION], "Basic YTpi");
        assert_eq!(req.headers()["x-proxy-token"], "secret");
        found(&format!("http://{addr}/artifact"))
    });
    let mut headers = HeaderMap::new();
    headers.insert("x-proxy-token", HeaderValue::from_static("secret"));
    let proxied = Client::builder()
        .proxy(
            uv_reqwest::Proxy::http(format!("http://{}", proxy.addr()))
                .unwrap()
                .basic_auth("a", "b")
                .headers(headers),
        )
        .build()
        .unwrap();
    let direct = Client::builder().no_proxy().build().unwrap();

    let request = direct.get("http://index.test/simple").build().unwrap();
    let response = direct
        .execution(request)
        .send_with(|hop| {
            let transport = if hop.url().host_str() == Some("index.test") {
                &proxied
            } else {
                &direct
            };
            transport.execute(hop)
        })
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "direct");
}

#[tokio::test]
async fn redirect_replays_only_reusable_uploads() {
    let server = server::http(|req| async move {
        assert_eq!(req.method(), "PUT");
        let (parts, body) = req.into_parts();
        assert_eq!(body.collect().await.unwrap().to_bytes(), "payload");
        match parts.uri.path() {
            "/upload" => Response::builder()
                .status(StatusCode::TEMPORARY_REDIRECT)
                .header(LOCATION, "/done")
                .body("redirect".into())
                .unwrap(),
            "/done" => Response::new("uploaded".into()),
            path => panic!("unexpected request to {path}"),
        }
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{}/upload", server.addr());

    let reusable = client.put(&url).body("payload").build().unwrap();
    let response = client
        .execution(reusable)
        .send_with(|hop| client.execute(hop))
        .await
        .unwrap();
    assert_eq!(response.url().path(), "/done");
    assert_eq!(response.text().await.unwrap(), "uploaded");

    let stream = Body::wrap(Full::new(Bytes::from_static(b"payload")));
    let request = client.put(&url).body(stream).build().unwrap();
    let response = client
        .execution(request)
        .send_with(|hop| client.execute(hop))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(response.url().as_str(), url);
    assert_eq!(response.text().await.unwrap(), "redirect");
}

#[tokio::test]
async fn redirect_override_is_request_scoped() {
    let server = server::http(|req| async move {
        match req.uri().path() {
            "/" => found("/done"),
            "/done" => Response::new("done".into()),
            path => panic!("unexpected request to {path}"),
        }
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let request = client
        .get(format!("http://{}/", server.addr()))
        .build()
        .unwrap();
    let (stopped, followed) = tokio::join!(
        client
            .execution(request.try_clone().unwrap())
            .redirect(Policy::none())
            .send_with(|hop| client.execute(hop)),
        client
            .execution(request)
            .send_with(|hop| client.execute(hop)),
    );
    assert_eq!(stopped.unwrap().status(), StatusCode::FOUND);
    assert_eq!(followed.unwrap().text().await.unwrap(), "done");
}

#[tokio::test]
async fn https_only_rejects_downgrade_before_dispatch() {
    let client = Client::builder().https_only(true).build().unwrap();
    let request = client.get("https://origin.test/").build().unwrap();
    let err = client
        .execution(request)
        .send_with(async |hop| {
            assert_eq!(hop.url().scheme(), "https");
            Ok::<_, uv_reqwest::Error>(found("http://origin.test/plaintext").into())
        })
        .await
        .unwrap_err();
    assert!(err.is_redirect());
}

// Both callbacks fit inside the request timeout individually.
#[tokio::test(start_paused = true)]
async fn request_timeout_spans_hops() {
    let client = Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap();
    let request = client
        .get("http://origin.test/")
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let err = client
        .execution(request)
        .transport_read_timeout_only()
        .send_with(async |hop| {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let res = if hop.url().path() == "/" {
                found("/final")
            } else {
                Response::default()
            };
            Ok::<_, uv_reqwest::Error>(res.into())
        })
        .await
        .unwrap_err();
    assert!(err.is_timeout());
}

// A cache or middleware can synthesize a response that never passed through
// the transport. Its body still has to finish before the original deadline.
#[tokio::test(start_paused = true)]
async fn client_deadline_covers_synthetic_response_body() {
    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let request = client.get("http://origin.test/").build().unwrap();
    let res = client
        .execution(request)
        .send_with(async |_| {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let stream = futures_util::stream::once(async {
                tokio::time::sleep(Duration::from_secs(3)).await;
                Ok::<_, std::io::Error>(hyper::body::Frame::data(Bytes::from_static(b"late")))
            });
            let body = Body::wrap(StreamBody::new(stream));
            Ok::<_, uv_reqwest::Error>(Response::new(body).into())
        })
        .await
        .unwrap();
    assert!(res.bytes().await.unwrap_err().is_timeout());
}

#[tokio::test]
async fn registry_upload_redirects_within_index_then_to_storage() {
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::registry())
        .build()
        .unwrap();

    for (status, method, payload) in [
        (301, "POST", "archive"),
        (302, "POST", "archive"),
        (303, "GET", ""),
        (307, "POST", "archive"),
        (308, "POST", "archive"),
    ] {
        let storage = server::http(move |req| async move {
            assert_eq!(req.uri(), "/artifact");
            assert!(!req.headers().contains_key(AUTHORIZATION));
            assert!(!req.headers().contains_key("referer"));
            assert_eq!(req.headers().contains_key("content-type"), method == "POST");
            assert_eq!(req.method(), method);
            assert_eq!(req.into_body().collect().await.unwrap().to_bytes(), payload);
            Response::new("stored".into())
        });
        let addr = storage.addr();
        let index = server::http(move |req| async move {
            assert_eq!(req.headers()[AUTHORIZATION], "Bearer index");
            assert!(!req.headers().contains_key("referer"));
            let location = match req.uri().path() {
                "/upload" => "/signed?secret=token".to_owned(),
                "/signed" => {
                    assert_eq!(req.method(), method);
                    format!("http://{addr}/artifact")
                }
                _ => panic!("unexpected request to {}", req.uri()),
            };
            Response::builder()
                .status(status)
                .header(LOCATION, location)
                .body(Body::default())
                .unwrap()
        });
        let request = client
            .post(format!("http://{}/upload#sha256=abc", index.addr()))
            .bearer_auth("index")
            .header("content-type", "application/zip")
            .body("archive")
            .build()
            .unwrap();
        let response = client
            .execution(request)
            .send_with(|hop| {
                assert_eq!(hop.url().fragment(), Some("sha256=abc"));
                client.execute(hop)
            })
            .await
            .unwrap();
        assert_eq!(response.url().as_str(), format!("http://{addr}/artifact"));
        assert_eq!(response.text().await.unwrap(), "stored");
    }
}

#[tokio::test]
async fn registry_read_timeout_applies_while_waiting_for_headers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let client = Client::builder()
        .redirect(Policy::registry())
        .read_timeout(Duration::from_secs(60))
        .no_proxy()
        .build()
        .unwrap();

    let mut request = std::pin::pin!(client.get(url).send());
    let _silent_peer = tokio::select! {
        peer = listener.accept() => peer.unwrap(),
        res = &mut request => panic!("request completed before connecting: {res:?}"),
    };
    tokio::time::pause();

    let err = tokio::time::timeout(Duration::from_secs(120), request)
        .await
        .expect("read timeout should expire while the peer is silent")
        .unwrap_err();
    assert!(err.is_timeout());
}

#[tokio::test]
async fn sender_cannot_forward_a_hop_to_another_origin() {
    let sink = server::http(|_| async { Response::default() });
    let sink_url = Url::parse(&format!("http://{}/", sink.addr())).unwrap();
    let client = Client::builder().no_proxy().build().unwrap();
    let request = client
        .get("http://index.test/")
        .bearer_auth("index")
        .build()
        .unwrap();

    let err = client
        .execution(request)
        .send_with(|mut hop| {
            *hop.url_mut() = sink_url.clone();
            client.execute(hop)
        })
        .await
        .unwrap_err();
    assert!(err.is_builder());
}

#[tokio::test]
async fn transport_error_diagnostics_do_not_expose_signed_redirect_targets() {
    let (sent, received) = mpsc::channel();
    let storage = server::http_with_config(
        move |req| {
            sent.send(req.uri().clone()).unwrap();
            async { Err(std::io::Error::other("close without replying")) }
        },
        |_| {},
    );
    let addr = storage.addr();
    let index = server::http(move |_| async move {
        found(&format!("http://{addr}/path-secret?sig=query-secret"))
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let request = client
        .get(format!("http://{}/index", index.addr()))
        .build()
        .unwrap();
    let ordinary = client.execute(request.try_clone().unwrap()).await;
    let registry = client
        .execution(request)
        .redirect(Policy::registry())
        .send_with(|hop| client.execute(hop))
        .await;

    for result in [ordinary, registry] {
        let err = result.unwrap_err();
        assert!(err.is_request());
        assert_eq!(
            received.try_recv().unwrap(),
            "/path-secret?sig=query-secret"
        );
        let mut cause = Some(&err as &dyn std::error::Error);
        while let Some(error) = cause {
            let diagnostic = format!("{error} {error:?}");
            assert!(!diagnostic.contains("path-secret"));
            assert!(!diagnostic.contains("query-secret"));
            cause = error.source();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn transport_read_timeout_can_exclude_credential_lookup() {
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    let request = client.get("http://index.test").build().unwrap();
    let send = |_| async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        Ok::<_, uv_reqwest::Error>(Response::new(Body::default()).into())
    };
    let err = client
        .execution(request.try_clone().unwrap())
        .send_with(send)
        .await
        .unwrap_err();
    assert!(err.is_timeout());

    let res = client
        .execution(request)
        .transport_read_timeout_only()
        .send_with(send)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

/// Middleware can inspect a failing status before returning it to the driver.
#[tokio::test]
async fn sender_can_distinguish_direct_and_redirected_status_errors() {
    struct CheckStatus<'a> {
        client: &'a Client,
        statuses: Vec<StatusCode>,
    }

    impl uv_reqwest::HopSender for CheckStatus<'_> {
        type Error = uv_reqwest::Error;

        async fn send(
            &mut self,
            request: uv_reqwest::Request,
        ) -> uv_reqwest::Result<uv_reqwest::Response> {
            let response = self.client.execute(request).await?;
            self.statuses.push(response.status());
            response.error_for_status()
        }
    }

    let server = server::http(|req| async move {
        match req.uri().path() {
            "/index" => found("/path-secret?sig=query-secret"),
            _ => Response::builder()
                .status(403)
                .body(Body::default())
                .unwrap(),
        }
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{}/", server.addr());
    let mut sender = CheckStatus {
        client: &client,
        statuses: Vec::new(),
    };
    let direct = client.get(format!("{base}direct")).build().unwrap();
    let error = client
        .execution(direct)
        .send(&mut sender)
        .await
        .unwrap_err();
    assert_eq!(error.redirect_count(), Some(0));
    assert_eq!(error.url().unwrap().path(), "/direct");
    assert_eq!(sender.statuses, [StatusCode::FORBIDDEN]);

    sender.statuses.clear();
    let redirected = client.get(format!("{base}index")).build().unwrap();
    let error = client
        .execution(redirected.try_clone().unwrap())
        .send(&mut sender)
        .await
        .unwrap_err();
    assert_eq!(error.redirect_count(), Some(1));
    assert_eq!(error.url().unwrap().as_str(), base);
    assert_eq!(sender.statuses, [StatusCode::FOUND, StatusCode::FORBIDDEN]);

    let response = client.execute(redirected).await.unwrap();
    assert_eq!(response.redirect_count(), 1);
    assert_eq!(response.url().query(), Some("sig=query-secret"));
    let diagnostic = format!("{response:?}");
    assert!(!diagnostic.contains("path-secret"));
    assert!(!diagnostic.contains("query-secret"));
}

#[tokio::test]
async fn trailer_only_upload_is_not_replayable() {
    let mut trailers = HeaderMap::new();
    trailers.insert("x-signature", "signed".parse().unwrap());
    let body =
        http_body_util::Empty::<Bytes>::new().with_trailers(std::future::ready(Some(Ok(trailers))));
    assert_eq!(http_body::Body::size_hint(&body).exact(), Some(0));

    let client = Client::new();
    let request = client
        .put("https://upload.test/start")
        .body(Body::wrap(body))
        .build()
        .unwrap();
    let response = client
        .execution(request)
        .send_with(|mut hop| async move {
            assert_eq!(hop.url().path(), "/start");
            let body = hop.body_mut().take().unwrap().collect().await.unwrap();
            assert_eq!(body.trailers().unwrap()["x-signature"], "signed");
            let response = Response::builder()
                .status(307)
                .header(LOCATION, "/retry")
                .body("")
                .unwrap();
            Ok::<_, uv_reqwest::Error>(response.into())
        })
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
}

#[tokio::test]
async fn sender_can_narrow_the_credential_scope_within_an_origin() {
    struct TenantSender;
    impl uv_reqwest::HopSender for TenantSender {
        type Error = uv_reqwest::Error;

        fn shares_credential_scope(&self, redirect: uv_reqwest::redirect::Redirect<'_>) -> bool {
            redirect.from.path().starts_with("/tenant/")
                == redirect.to.path().starts_with("/tenant/")
        }

        async fn send(
            &mut self,
            request: uv_reqwest::Request,
        ) -> uv_reqwest::Result<uv_reqwest::Response> {
            let response = match request.url().path() {
                "/tenant/index" => {
                    assert_eq!(request.headers()[AUTHORIZATION], "Bearer source");
                    found("/other/index")
                }
                "/other/index" => {
                    assert!(!request.headers().contains_key(AUTHORIZATION));
                    assert!(!request.headers().contains_key("referer"));
                    found("https://a:b@host.test/tenant/final")
                }
                "/tenant/final" => {
                    // The transition strips inherited headers before applying fresh credentials.
                    assert_eq!(request.headers()[AUTHORIZATION], "Basic YTpi");
                    Response::default()
                }
                path => panic!("unexpected path {path}"),
            };
            Ok(response.into())
        }
    }

    let client = Client::new();
    let request = client
        .get("https://host.test/tenant/index")
        .bearer_auth("source")
        .header("referer", "https://host.test/private")
        .build()
        .unwrap();
    let mut sender = TenantSender;
    let response = client
        .execution(request)
        .redirect(Policy::registry())
        .send(&mut sender)
        .await
        .unwrap();
    assert_eq!(response.redirect_count(), 2);
}
