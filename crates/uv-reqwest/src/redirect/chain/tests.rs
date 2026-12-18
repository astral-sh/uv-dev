use super::*;
use crate::header::{
    HeaderValue, AUTHORIZATION, COOKIE, HOST, LOCATION, PROXY_AUTHORIZATION, REFERER,
};

fn respond(waiting: AwaitingResponse, location: &str) -> crate::Result<Transition> {
    let response = http::Response::builder()
        .status(302)
        .header(LOCATION, location)
        .body("")
        .unwrap()
        .into();
    waiting.advance(response, |_| true)
}

fn follow(waiting: AwaitingResponse, location: &str) -> (Request, AwaitingResponse) {
    match respond(waiting, location).unwrap() {
        Transition::Follow(next) => next.prepare(),
        Transition::Complete(_) => panic!("expected to follow redirect"),
    }
}

fn registry(request: Request) -> AwaitingResponse {
    Chain::new(Arc::new(Policy::registry()), true, false, request)
        .prepare()
        .1
}

#[test]
fn sender_edits_apply_to_one_request() {
    let url = Url::parse("https://files.example/packages/latest").unwrap();
    let request = Request::new(Method::GET, url);
    let (mut outgoing, waiting) = Chain::new(Arc::default(), false, false, request).prepare();
    outgoing.url_mut().set_path("/mirror/latest");
    outgoing
        .headers_mut()
        .insert("x-request-id", HeaderValue::from_static("42"));

    let (next, _) = follow(waiting, "archive");
    assert_eq!(next.url().path(), "/packages/archive");
    assert!(!next.headers().contains_key("x-request-id"));
}

#[test]
fn downgrade_on_same_host_and_port() {
    for referer in [false, true] {
        let mut req = Request::new(Method::GET, "https://files.example:8443/".parse().unwrap());
        let headers = req.headers_mut();
        for name in [AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION, REFERER, HOST] {
            headers.insert(name, HeaderValue::from_static("origin-only"));
        }
        let mut secret = HeaderValue::from_static("private");
        secret.set_sensitive(true);
        headers.append("x-token", HeaderValue::from_static("public"));
        headers.append("x-token", secret);
        headers.insert("accept", HeaderValue::from_static("text/plain"));

        let (initial, waiting) = Chain::new(Arc::default(), referer, false, req).prepare();
        let (same, waiting) = follow(waiting, "/simple");
        assert_eq!(same.headers().len(), initial.headers().len());
        assert_eq!(same.headers()[AUTHORIZATION], "origin-only");

        let (next, _) = follow(waiting, "http://files.example:8443/");
        assert_eq!(next.headers().len(), 1);
        assert_eq!(next.headers()["accept"], "text/plain");
        assert!(!next.headers().contains_key(AUTHORIZATION));
    }
}

#[test]
fn extensions_are_scoped_to_the_origin() {
    #[derive(Clone)]
    struct ApiKey;

    let mut req = Request::new(Method::GET, "https://index.example".parse().unwrap());
    *req.timeout_mut() = Some(std::time::Duration::from_secs(5));
    req.extensions_mut().insert(ApiKey);

    let (initial, waiting) = Chain::new(Arc::default(), true, false, req).prepare();
    let (same, waiting) = follow(waiting, "/other");
    assert!(same.extensions().get::<ApiKey>().is_some());
    let (redirected, _) = follow(waiting, "//files.example");
    assert!(redirected.extensions().get::<ApiKey>().is_none());
    assert_eq!(redirected.timeout(), initial.timeout());
}

#[test]
fn forbidden_locations_are_redacted_including_error_sources() {
    for (location, expected) in [
        ("ftp://user:secret@index.example/secret", "about:blank"),
        (
            "http://user:secret@index.example:8080/secret?secret",
            "http://index.example:8080/",
        ),
    ] {
        let req = Request::new(Method::GET, "https://index.example/path".parse().unwrap());
        let (_, waiting) = Chain::new(Arc::default(), true, true, req).prepare();
        let err = respond(waiting, location).err().unwrap();
        assert_eq!(err.url().unwrap().as_str(), expected);
        assert!(!format!("{err:?}").contains("secret"));
    }
}

#[test]
fn registry_absolute_location_with_matching_scheme() {
    let mut req = Request::new(
        Method::GET,
        "https://index.example/simple/".parse().unwrap(),
    );
    req.headers_mut()
        .insert(AUTHORIZATION, HeaderValue::from_static("origin-only"));
    let (next, _) = follow(registry(req), "https:mirror.example/");
    assert_eq!(next.url().as_str(), "https://mirror.example/");
    assert!(!next.headers().contains_key(AUTHORIZATION));
}

#[test]
fn registry_credentials_and_hash() {
    let url = Url::parse("https://index.example/?signed#sha256=abc").unwrap();
    let mut req = Request::new(Method::POST, url.clone());
    *req.body_mut() = Some("payload".into());

    let (file, waiting) = follow(registry(req), "https://%61:b@files.example/first#other");
    assert_eq!(
        file.url().as_str(),
        "https://files.example/first#sha256=abc"
    );
    assert_eq!(file.method(), Method::POST);
    assert_eq!(file.body().unwrap().as_bytes().unwrap(), b"payload");
    assert!(file.headers()[AUTHORIZATION].is_sensitive());
    assert_eq!(file.headers()[AUTHORIZATION], "Basic YTpi");
    assert!(!file.headers().contains_key(REFERER));

    let (same, waiting) = follow(waiting, "second");
    assert_eq!(same.headers()[AUTHORIZATION], "Basic YTpi");

    let (back, _) = follow(waiting, url.as_str());
    assert!(!back.headers().contains_key(AUTHORIZATION));
}

#[test]
fn registry_errors_do_not_echo_signed_urls() {
    for location in [
        "https://[?secret",
        "https://user:%ffsecret@files.example",
        "https://:%ffsecret@files.example",
        "ftp://files.example/?secret",
    ] {
        let req = Request::new(
            Method::GET,
            "https://index.example/path-secret/?secret#fragment"
                .parse()
                .unwrap(),
        );
        let err = respond(registry(req), location).err().unwrap();
        assert!(err.is_redirect());
        assert!(!format!("{err:?}").contains("secret"));
        assert_eq!(err.url().unwrap().as_str(), "https://index.example/");
    }
}

#[test]
fn registry_returns_last_response_at_limit() {
    let missing_location = || {
        http::Response::builder()
            .status(302)
            .body("")
            .unwrap()
            .into()
    };
    let req = Request::new(Method::GET, "https://index.example/".parse().unwrap());
    let err = registry(req.try_clone().unwrap())
        .advance(missing_location(), |_| true)
        .err()
        .unwrap();
    assert!(err.is_redirect());

    let mut waiting = registry(req);
    for count in 1..=10 {
        let Transition::Follow(next) = respond(waiting, "/loop").unwrap() else {
            panic!("stopped at redirect {count}");
        };
        assert_eq!(next.redirect_count(), count);
        (_, waiting) = next.prepare();
    }
    assert!(matches!(
        waiting.advance(missing_location(), |_| true).unwrap(),
        Transition::Complete(_)
    ));
}

#[test]
fn location_authorization_requires_an_unambiguous_server_supplied_value() {
    let request = Request::new(Method::GET, "https://index.example/".parse().unwrap());
    let (mut file, waiting) = follow(registry(request), "https://a:b@files.example/first");
    let supplied = file.location_authorization().unwrap();
    assert_eq!(supplied, "Basic YTpi");
    assert!(supplied.is_sensitive());

    file.headers_mut()
        .append(AUTHORIZATION, HeaderValue::from_static("Bearer local"));
    assert!(file.location_authorization().is_none());
    file.headers_mut()
        .insert(AUTHORIZATION, HeaderValue::from_static("Basic YTpj"));
    assert!(file.location_authorization().is_none());

    let (sibling, waiting) = follow(waiting, "/sibling");
    assert!(sibling.location_authorization().is_some());
    let (other_origin, _) = follow(waiting, "https://cdn.example/file");
    assert!(other_origin.location_authorization().is_none());
}
