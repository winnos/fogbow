use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{Response, Version};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{client::legacy::Client, rt::TokioExecutor};

use crate::support::{Server, body, certificate, tls_config};

fn probe(prior_knowledge: bool, tls: bool) -> (Version, Bytes) {
    let key = certificate();
    let server = Server::start(tls.then(|| tls_config(&key)), |request| async move {
        Response::new(body(format!("{:?}", request.version())))
    });
    let mut roots = rustls::RootCertStore::empty();
    roots.add(key.cert.der().clone()).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = HttpsConnectorBuilder::new()
        .with_tls_config(config)
        .https_or_http()
        .enable_http1()
        .enable_http2()
        .build();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(3), async {
                let client: Client<_, Empty<Bytes>> = Client::builder(TokioExecutor::new())
                    .http2_only(prior_knowledge)
                    .build(connector);
                let response = client.get(server.url("/").parse().unwrap()).await.unwrap();
                (
                    response.version(),
                    response.into_body().collect().await.unwrap().to_bytes(),
                )
            })
            .await
            .unwrap()
        })
}

#[test]
fn default_client_speaks_http1_over_cleartext() {
    assert_eq!(
        probe(false, false),
        (Version::HTTP_11, Bytes::from_static(b"HTTP/1.1"))
    );
}

#[test]
fn prior_knowledge_client_speaks_http2_over_cleartext() {
    assert_eq!(
        probe(true, false),
        (Version::HTTP_2, Bytes::from_static(b"HTTP/2.0"))
    );
}

#[test]
fn alpn_negotiates_http2_over_tls() {
    assert_eq!(
        probe(false, true),
        (Version::HTTP_2, Bytes::from_static(b"HTTP/2.0"))
    );
}

#[test]
fn server_stops_listening_when_dropped() {
    let server = Server::start(None, |_| async { Response::new(body("ok")) });
    let addr = server.addr;
    assert!(std::net::TcpStream::connect(addr).is_ok());
    drop(server);
    assert_eq!(
        std::net::TcpStream::connect(addr).unwrap_err().kind(),
        std::io::ErrorKind::ConnectionRefused
    );
}
