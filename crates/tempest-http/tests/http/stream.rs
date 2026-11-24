use std::{
    future::{Future, pending},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::{
    Method, Response, StatusCode, Version,
    body::{Body, Frame},
    header,
};
use tempest_http::{
    CollectedResponse, EVENT_CAPACITY, Event, Exchange, HttpClient, HttpError,
    RETAINED_BODY_CAPACITY, ResolvedRequest, RunOptions, TlsOptions,
};
use tokio::sync::oneshot;

use crate::support::{Server, body};

pub(crate) fn runtime<T>(test: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(12), test)
                .await
                .unwrap()
        })
}

pub(crate) fn request(url: String) -> ResolvedRequest {
    ResolvedRequest {
        method: Method::GET,
        url: url.parse().unwrap(),
        version: None,
        headers: Vec::new(),
        body: Bytes::new(),
        options: RunOptions::default(),
        tls: TlsOptions::default(),
        sensitive: Vec::new(),
    }
}

pub(crate) async fn collect(mut exchange: Exchange) -> Result<CollectedResponse, HttpError> {
    while exchange.events().recv().await.is_some() {}
    exchange.collected().await
}

struct HeldBody {
    release: Option<oneshot::Receiver<()>>,
    first: bool,
    dropped: Option<oneshot::Sender<()>>,
}
impl Body for HeldBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.first {
            self.first = false;
            return Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b"first")))));
        }
        let Some(release) = self.release.as_mut() else {
            return Poll::Ready(None);
        };
        match Pin::new(release).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(())) => {
                self.release = None;
                Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b"second")))))
            }
            Poll::Ready(Err(_)) => Poll::Ready(None),
        }
    }
}
impl Drop for HeldBody {
    fn drop(&mut self) {
        if let Some(dropped) = self.dropped.take() {
            let _ = dropped.send(());
        }
    }
}
fn held_server() -> (Server, oneshot::Sender<()>, oneshot::Receiver<()>) {
    let (release, held) = oneshot::channel();
    let (dropped, closed) = oneshot::channel();
    let channels = Arc::new(std::sync::Mutex::new(Some((held, dropped))));
    let server = Server::start(None, move |_| {
        let (held, dropped) = channels.lock().unwrap().take().unwrap();
        async move {
            Response::new(
                HeldBody {
                    release: Some(held),
                    first: true,
                    dropped: Some(dropped),
                }
                .boxed_unsync(),
            )
        }
    });
    (server, release, closed)
}

struct ManyChunks {
    remaining: usize,
    count: Arc<AtomicUsize>,
    chunk: Bytes,
}
impl Body for ManyChunks {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.remaining == 0 {
            return Poll::Ready(None);
        }
        self.remaining -= 1;
        self.count.fetch_add(1, Ordering::Relaxed);
        Poll::Ready(Some(Ok(Frame::data(self.chunk.clone()))))
    }
}

pub(crate) fn many_chunks(count: usize) -> (Server, Arc<AtomicUsize>) {
    let produced = Arc::new(AtomicUsize::new(0));
    let server_count = produced.clone();
    let server = Server::start(None, move |_| {
        let count_so_far = server_count.clone();
        async move {
            Response::new(
                ManyChunks {
                    remaining: count,
                    count: count_so_far,
                    chunk: Bytes::from(vec![b'x'; 32 * 1024]),
                }
                .boxed_unsync(),
            )
        }
    });
    (server, produced)
}

#[test]
fn sends_method_headers_and_body() {
    runtime(async {
        let server = Server::start(None, |req| async {
            assert_eq!(req.method(), Method::POST);
            assert_eq!(req.headers().get_all("x-value").iter().count(), 2);
            assert!(!req.headers().contains_key(header::ACCEPT_ENCODING));
            assert_eq!(
                req.into_body().collect().await.unwrap().to_bytes(),
                "some data"
            );
            Response::builder()
                .status(201)
                .header(header::CONTENT_ENCODING, "gzip")
                .body(body("raw bytes"))
                .unwrap()
        });
        let client = HttpClient::new().unwrap();
        let mut req = request(server.url("/"));
        req.method = Method::POST;
        req.headers.extend([
            ("x-value".parse().unwrap(), "one".parse().unwrap()),
            ("x-value".parse().unwrap(), "two".parse().unwrap()),
        ]);
        req.body = Bytes::from_static(b"some data");
        let response = collect(client.send(req)).await.unwrap();
        assert_eq!(response.head.status, StatusCode::CREATED);
        assert_eq!(response.body, "raw bytes");
    });
}

#[test]
fn delivers_the_head_before_the_body_ends() {
    runtime(async {
        let (server, release, _closed) = held_server();
        let client = HttpClient::new().unwrap();
        let mut exchange = client.send(request(server.url("/")));
        assert!(matches!(
            exchange.events().recv().await,
            Some(Event::Head(_))
        ));
        assert!(
            matches!(exchange.events().recv().await, Some(Event::Body(bytes)) if bytes == "first")
        );
        release.send(()).unwrap();
        let mut tail = Vec::new();
        while let Some(event) = exchange.events().recv().await {
            if let Event::Body(bytes) = event {
                tail.extend_from_slice(&bytes);
            }
        }
        assert_eq!(&tail, b"second");
        assert_eq!(exchange.collected().await.unwrap().body, "firstsecond");
    });
}

#[test]
fn applies_backpressure_when_events_are_not_read() {
    runtime(async {
        const CHUNKS: usize = 2048;
        let (server, produced) = many_chunks(CHUNKS);
        let client = HttpClient::new().unwrap();
        let mut exchange = client.send(request(server.url("/")));
        while exchange.events().len() < EVENT_CAPACITY {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(produced.load(Ordering::Relaxed) < CHUNKS);
        assert_eq!(exchange.events().len(), EVENT_CAPACITY);
        exchange.canceller().cancel();
    });
}

async fn first_chunk(client: &HttpClient, server: &Server) -> Exchange {
    let mut exchange = client.send(request(server.url("/")));
    assert!(matches!(
        exchange.events().recv().await,
        Some(Event::Head(_))
    ));
    assert!(matches!(exchange.events().recv().await, Some(Event::Body(bytes)) if bytes == "first"));
    exchange
}

#[test]
fn cancelling_closes_the_connection() {
    runtime(async {
        let (server, _release, closed) = held_server();
        let client = HttpClient::new().unwrap();
        let mut exchange = first_chunk(&client, &server).await;
        exchange.canceller().cancel();
        assert!(matches!(
            exchange.events().recv().await,
            Some(Event::Failed(HttpError::Cancelled))
        ));
        closed.await.unwrap();
    });
}

#[test]
fn dropping_the_exchange_cancels_it() {
    runtime(async {
        let (server, _release, closed) = held_server();
        let client = HttpClient::new().unwrap();
        drop(first_chunk(&client, &server).await);
        closed.await.unwrap();
    });
}

#[test]
fn marks_the_retained_copy_truncated_past_the_cap_while_the_stream_continues() {
    runtime(async {
        let (server, _) = many_chunks(520);
        let client = HttpClient::new().unwrap();
        let mut exchange = client.send(request(server.url("/")));
        let mut streamed = 0;
        let mut finished = None;
        while let Some(event) = exchange.events().recv().await {
            match event {
                Event::Body(chunk) => streamed += chunk.len() as u64,
                Event::Finished { bytes, .. } => finished = Some(bytes),
                Event::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        assert_eq!(streamed, 520 * 32 * 1024);
        assert_eq!(finished, Some(streamed));
        let response = exchange.collected().await.unwrap();
        assert_eq!(response.body.len(), RETAINED_BODY_CAPACITY);
        assert!(response.truncated);
    });
}

#[test]
fn honours_the_protocol_named_on_the_request_line() {
    runtime(async {
        let server = Server::start(None, |req| async move {
            Response::new(body(format!("{:?}", req.version())))
        });
        let client = HttpClient::new().unwrap();
        for (version, expected) in [
            (Version::HTTP_2, "HTTP/2.0"),
            (Version::HTTP_11, "HTTP/1.1"),
        ] {
            let mut req = request(server.url("/"));
            req.version = tempest_http::parse(&format!(
                "GET {} {}",
                req.url,
                expected.trim_end_matches(".0")
            ))
            .requests
            .remove(0)
            .request
            .unwrap()
            .version;
            let response = collect(client.send(req)).await.unwrap();
            assert_eq!(response.head.version, version);
            assert_eq!(response.body, expected);
        }
    });
}

#[test]
fn reports_a_refused_connection() {
    runtime(async {
        let server = Server::start(None, |_| async {
            pending::<Response<crate::support::TestBody>>().await
        });
        let url = server.url("/");
        drop(server);
        let client = HttpClient::new().unwrap();
        let result = collect(client.send(request(url))).await;
        assert!(
            matches!(result, Err(HttpError::Transport(message)) if message.to_lowercase().contains("refused"))
        );
    });
}

#[test]
fn dropping_the_client_joins_its_runtime_thread() {
    runtime(async {
        let (server, _release, closed) = held_server();
        let client = HttpClient::new().unwrap();
        let mut exchange = first_chunk(&client, &server).await;
        drop(client);
        assert!(exchange.events().try_recv().is_err());
        assert!(exchange.events().is_closed());
        closed.await.unwrap();
    });
}
