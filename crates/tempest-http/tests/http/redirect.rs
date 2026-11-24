use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
};

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::{
    Method, Response, StatusCode,
    body::{Body, Frame},
    header,
};
use tempest_http::{Event, HttpClient, HttpError, RedirectPolicy};

use crate::{
    stream::{collect, request, runtime},
    support::{Server, TestBody, body, certificate, tls_config},
};

fn redirect(status: u16, location: &str) -> Response<TestBody> {
    Response::builder()
        .status(status)
        .header(header::LOCATION, location)
        .body(body("redirect"))
        .unwrap()
}

#[test]
fn follows_a_chain_and_reports_each_hop() {
    runtime(async {
        let server = Server::start(None, |req| async move {
            match req.uri().path() {
                "/a" => redirect(302, "/b"),
                "/b" => redirect(307, "/c"),
                _ => Response::new(body("done")),
            }
        });
        let client = HttpClient::new().unwrap();
        let mut exchange = client.send(request(server.url("/a")));
        let mut hops = Vec::new();
        while let Some(event) = exchange.events().recv().await {
            if let Event::Redirected { status, location } = event {
                hops.push((status.as_u16(), location.to_string()));
            }
        }
        assert_eq!(hops, [(302, server.url("/b")), (307, server.url("/c"))]);
        assert_eq!(exchange.collected().await.unwrap().body, "done");
    });
}

async fn method_redirect(status: u16, from: Method, expected: Method) {
    let server = Server::start(None, move |req| {
        let expected = expected.clone();
        async move {
            if req.uri().path() == "/start" {
                // Consume the original upload before issuing a redirect.
                assert_eq!(
                    req.into_body().collect().await.unwrap().to_bytes(),
                    "upload"
                );
                return redirect(status, "/target");
            }
            assert_eq!(req.method(), expected);
            if expected == Method::GET {
                assert!(!req.headers().contains_key(header::CONTENT_LENGTH));
                assert!(!req.headers().contains_key(header::CONTENT_TYPE));
                assert!(!req.headers().contains_key(header::TRANSFER_ENCODING));
                assert!(
                    req.into_body()
                        .collect()
                        .await
                        .unwrap()
                        .to_bytes()
                        .is_empty()
                );
            } else {
                assert_eq!(req.headers()[header::CONTENT_LENGTH], "6");
                assert_eq!(
                    req.into_body().collect().await.unwrap().to_bytes(),
                    "upload"
                );
            }
            Response::new(body("ok"))
        }
    });
    let client = HttpClient::new().unwrap();
    let mut req = request(server.url("/start"));
    req.method = from;
    req.headers
        .push((header::CONTENT_LENGTH, "6".parse().unwrap()));
    req.headers
        .push((header::CONTENT_TYPE, "text/plain".parse().unwrap()));
    req.body = Bytes::from_static(b"upload");
    assert_eq!(collect(client.send(req)).await.unwrap().body, "ok");
}

#[test]
fn see_other_becomes_get_without_a_body() {
    runtime(method_redirect(303, Method::PUT, Method::GET));
}

#[test]
fn post_moved_or_found_becomes_get_without_a_body() {
    runtime(async {
        for status in [301, 302] {
            method_redirect(status, Method::POST, Method::GET).await;
        }
    });
}

#[test]
fn temporary_and_permanent_redirects_keep_method_and_body() {
    runtime(async {
        for status in [307, 308] {
            method_redirect(status, Method::POST, Method::POST).await;
        }
    });
}

async fn redirected_credentials(cross_origin: bool) {
    let target = Server::start(None, |req| async move {
        assert!(!req.headers().contains_key(header::AUTHORIZATION));
        assert!(!req.headers().contains_key(header::COOKIE));
        assert!(!req.headers().contains_key(header::PROXY_AUTHORIZATION));
        Response::new(body("ok"))
    });
    let location = if cross_origin {
        target.url("/end")
    } else {
        "/end".to_owned()
    };
    let server = Server::start(None, move |req| {
        let location = location.clone();
        async move {
            assert_eq!(req.headers()[header::AUTHORIZATION], "Bearer example");
            assert_eq!(req.headers()[header::COOKIE], "session=example");
            if req.uri().path() == "/start" {
                redirect(302, &location)
            } else {
                Response::new(body("ok"))
            }
        }
    });
    let client = HttpClient::new().unwrap();
    let mut req = request(server.url("/start"));
    req.headers
        .push((header::AUTHORIZATION, "Bearer example".parse().unwrap()));
    req.headers
        .push((header::COOKIE, "session=example".parse().unwrap()));
    req.headers.push((
        header::PROXY_AUTHORIZATION,
        "Basic example".parse().unwrap(),
    ));
    assert_eq!(collect(client.send(req)).await.unwrap().body, "ok");
}

#[test]
fn strips_authorization_and_cookie_across_origins() {
    runtime(redirected_credentials(true));
}

#[test]
fn keeps_credentials_on_the_same_origin() {
    runtime(redirected_credentials(false));
}

async fn redirect_tls_options(verify: bool) {
    let key = certificate();
    let target = Server::start(Some(tls_config(&key)), |_| async {
        Response::new(body("target"))
    });
    let url = target.url("/");
    let source = Server::start(Some(tls_config(&key)), move |req| {
        let url = url.clone();
        async move {
            match req.uri().path() {
                "/same" => redirect(302, "/done"),
                "/done" => Response::new(body("same origin")),
                _ => redirect(302, &url),
            }
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let mut req = request(source.url("/same"));
    req.tls.verify = verify;
    if verify {
        let ca = temp.path().join("ca.pem");
        std::fs::write(&ca, key.cert.pem()).unwrap();
        req.tls.ca = Some(ca);
    }
    let client = HttpClient::new().unwrap();
    assert_eq!(
        collect(client.send(req.clone())).await.unwrap().body,
        "same origin"
    );
    req.url = source.url("/cross").parse().unwrap();
    let result = collect(client.send(req)).await;
    assert!(
        matches!(result, Err(HttpError::Transport(ref detail)) if detail.contains("UnknownIssuer")),
        "cross-origin redirect accepted the untrusted target"
    );
}

#[test]
fn cross_origin_redirect_restores_certificate_verification() {
    runtime(redirect_tls_options(false));
}

#[test]
fn cross_origin_redirect_drops_the_custom_ca() {
    runtime(redirect_tls_options(true));
}

#[test]
fn refuses_a_downgrade_from_https_to_http() {
    runtime(async {
        let contacted = Arc::new(AtomicBool::new(false));
        let seen = contacted.clone();
        let plain = Server::start(None, move |_| {
            seen.store(true, Ordering::Relaxed);
            async { Response::new(body("unexpected")) }
        });
        let url = plain.url("/");
        let key = certificate();
        let tls = Server::start(Some(tls_config(&key)), move |_| {
            let url = url.clone();
            async move { redirect(302, &url) }
        });
        let temp = tempfile::TempDir::new().unwrap();
        let ca = temp.path().join("ca.pem");
        std::fs::write(&ca, key.cert.pem()).unwrap();
        let client = HttpClient::new().unwrap();
        let mut req = request(tls.url("/"));
        req.tls.ca = Some(ca);
        assert!(matches!(
            collect(client.send(req)).await,
            Err(HttpError::RedirectDowngrade)
        ));
        assert!(!contacted.load(Ordering::Relaxed));
    });
}

#[test]
fn stops_at_the_hop_limit() {
    runtime(async {
        let server = Server::start(None, |_| async { redirect(302, "/") });
        let client = HttpClient::new().unwrap();
        let mut exchange = client.send(request(server.url("/")));
        let mut number = 0;
        while let Some(event) = exchange.events().recv().await {
            if matches!(event, Event::Redirected { .. }) {
                number += 1;
            }
        }
        assert_eq!(number, 10);
        assert!(matches!(
            exchange.collected().await,
            Err(HttpError::RedirectLimit { max: 10 })
        ));
    });
}

#[test]
fn resolves_a_relative_location() {
    runtime(async {
        let server = Server::start(None, |req| async move {
            if req.uri().path() == "/dir/start" {
                redirect(302, "../final?query=1")
            } else {
                Response::new(body(req.uri().to_string()))
            }
        });
        let client = HttpClient::new().unwrap();
        assert_eq!(
            collect(client.send(request(server.url("/dir/start"))))
                .await
                .unwrap()
                .body,
            "/final?query=1"
        );
    });
}

#[test]
fn rejects_a_missing_or_invalid_location() {
    runtime(async {
        let server = Server::start(None, |req| async move {
            if req.uri().path() == "/missing" {
                Response::builder()
                    .status(302)
                    .body(body("redirect"))
                    .unwrap()
            } else {
                redirect(302, "http://")
            }
        });
        let client = HttpClient::new().unwrap();
        for path in ["/missing", "/invalid"] {
            assert!(matches!(
                collect(client.send(request(server.url(path)))).await,
                Err(HttpError::InvalidRedirectLocation)
            ));
        }
    });
}

#[test]
fn returns_the_redirect_response_when_following_is_off() {
    runtime(async {
        let server = Server::start(None, |_| async { redirect(302, "/") });
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.options.redirects = RedirectPolicy::Off;
        let response = collect(client.send(req)).await.unwrap();
        assert_eq!(response.head.status, StatusCode::FOUND);
        assert_eq!(response.body, "redirect");
    });
}

struct Endless(Option<tokio::sync::oneshot::Sender<()>>);

impl Body for Endless {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b"never ends")))))
    }
}
impl Drop for Endless {
    fn drop(&mut self) {
        let _ = self.0.take().unwrap().send(());
    }
}

#[test]
fn does_not_read_an_endless_redirect_body() {
    runtime(async {
        let (dropped, closed) = tokio::sync::oneshot::channel();
        let dropped = Arc::new(std::sync::Mutex::new(Some(dropped)));
        let server = Server::start(None, move |req| {
            let dropped = dropped.clone();
            async move {
                if req.uri().path() == "/end" {
                    return Response::new(body("ok"));
                }
                Response::builder()
                    .status(302)
                    .header(header::LOCATION, "/end")
                    .body(Endless(dropped.lock().unwrap().take()).boxed_unsync())
                    .unwrap()
            }
        });
        let client = HttpClient::new().unwrap();
        assert_eq!(
            collect(client.send(request(server.url("/"))))
                .await
                .unwrap()
                .body,
            "ok"
        );
        closed.await.unwrap();
    });
}
