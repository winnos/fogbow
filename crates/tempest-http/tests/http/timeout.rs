use std::{
    future::pending,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::{
    Response,
    body::{Body, Frame},
};
use tempest_http::{HttpClient, HttpError, RunOptions, parse};

use crate::{
    stream::{collect, request, runtime},
    support::{Server, body},
};

struct Paced {
    frames: usize,
    pause: Duration,
    timer: Pin<Box<tokio::time::Sleep>>,
}

impl Body for Paced {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.frames == 0 {
            return Poll::Ready(None);
        }
        if self.timer.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        self.frames -= 1;
        let until = tokio::time::Instant::now() + self.pause;
        self.timer.as_mut().reset(until);
        Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b"x")))))
    }
}

fn paced(pause: Duration, frames: usize) -> Server {
    Server::start(None, move |_| async move {
        Response::new(
            Paced {
                frames,
                pause,
                timer: Box::pin(tokio::time::sleep(Duration::ZERO)),
            }
            .boxed_unsync(),
        )
    })
}

#[test]
fn idle_timeout_fires_when_the_server_stalls_before_the_head() {
    runtime(async {
        let server = Server::start(None, |_| pending());
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.options.idle_timeout = Duration::from_millis(50);
        assert!(matches!(
            collect(client.send(req)).await,
            Err(HttpError::IdleTimedOut)
        ));
    });
}

#[test]
fn idle_timeout_fires_when_the_body_stalls() {
    runtime(async {
        let server = paced(Duration::from_secs(10), 2);
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.options.idle_timeout = Duration::from_millis(150);
        let mut exchange = client.send(req);
        assert!(matches!(
            exchange.events().recv().await,
            Some(tempest_http::Event::Head(_))
        ));
        assert!(matches!(
            exchange.events().recv().await,
            Some(tempest_http::Event::Body(_))
        ));
        assert!(matches!(
            collect(exchange).await,
            Err(HttpError::IdleTimedOut)
        ));
    });
}

#[test]
fn a_slow_but_steady_body_is_not_cut_off() {
    runtime(async {
        let server = paced(Duration::from_millis(60), 10);
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.options.idle_timeout = Duration::from_millis(300);
        let result = collect(client.send(req)).await.unwrap();
        assert_eq!(result.body.len(), 10);
        assert!(result.timings.total > Duration::from_millis(300));
    });
}

#[test]
fn the_request_directive_overrides_the_default() {
    runtime(async {
        let server = Server::start(None, |_| async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            Response::new(body("late"))
        });
        let client = HttpClient::new().unwrap();
        let source = format!(
            "# @timeout 50ms\n# @connect-timeout 2s\nGET {}",
            server.url("/")
        );
        let f = parse(&source);
        let tmp = tempfile::TempDir::new().unwrap();
        let env = tempest_http::Environments::load(tmp.path(), tmp.path()).unwrap();
        let vars = tempest_http::Variables::new();
        let req = tempest_http::resolve(
            f.requests[0].request.as_ref().unwrap(),
            &tempest_http::ResolveContext {
                project_root: tmp.path(),
                request_file: &tmp.path().join("requests.http"),
                trust: &tempest_project::TrustStore::load(tmp.path()),
                environment: "",
                environments: &env,
                file_variables: &f.variables,
                globals: &vars,
                request_variables: &vars,
            },
        )
        .unwrap();
        assert_eq!(RunOptions::default().idle_timeout, Duration::from_secs(60));
        assert_eq!(
            RunOptions::default().connect_timeout,
            Duration::from_secs(10)
        );
        assert_eq!(req.options.connect_timeout, Duration::from_secs(2));
        assert!(matches!(
            collect(client.send(req)).await,
            Err(HttpError::IdleTimedOut)
        ));
    });
}
