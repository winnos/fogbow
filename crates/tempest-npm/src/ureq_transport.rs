use std::{io, io::Read, sync::Arc, time::Duration};

use ureq::{
    Agent,
    http::{HeaderName, HeaderValue},
    tls::{Certificate, RootCerts, TlsConfig, TlsProvider},
};

use crate::{Request, Response, Transport, TransportError};

pub(crate) const BODY_LIMIT: u64 = 32 * 1024 * 1024;

pub struct UreqTransport {
    agent: Agent,
}

impl UreqTransport {
    pub fn new() -> Result<Self, TransportError> {
        Self::with_config(Duration::from_secs(5), Duration::from_secs(10), false)
    }

    fn with_config(
        connect_timeout: Duration,
        global_timeout: Duration,
        loopback_test: bool,
    ) -> Result<Self, TransportError> {
        let roots = rustls_native_certs::load_native_certs();
        if roots.certs.is_empty() {
            return Err(TransportError::Tls("No native root certificates".into()));
        }
        let roots = roots
            .certs
            .iter()
            .map(|cert| Certificate::from_der(cert.as_ref()).to_owned());
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::from(roots))
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .build();
        let mut config = Agent::config_builder()
            .https_only(!loopback_test)
            .max_redirects(0)
            .http_status_as_error(false)
            .accept("")
            .accept_encoding("")
            .user_agent("")
            .timeout_connect(Some(connect_timeout))
            .timeout_global(Some(global_timeout))
            .tls_config(tls);
        if loopback_test {
            config = config.proxy(None);
        }
        Ok(Self {
            agent: config.build().new_agent(),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_loopback(
        connect_timeout: Duration,
        global_timeout: Duration,
    ) -> Result<Self, TransportError> {
        Self::with_config(connect_timeout, global_timeout, true)
    }
}

impl Transport for UreqTransport {
    fn get(&self, request: &Request) -> Result<Response, TransportError> {
        let mut call = self.agent.get(&request.url);
        for (name, value) in &request.headers {
            let name = HeaderName::try_from(name.as_str())
                .map_err(|_| TransportError::Io("Invalid request header name".into()))?;
            let mut wire = HeaderValue::from_str(value.as_str())
                .map_err(|_| TransportError::Io("Invalid request header value".into()))?;
            wire.set_sensitive(value.is_secret());
            call = call.header(name, wire);
        }
        let mut response = call.call().map_err(transport_error)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        // Bound the decoded body as well as the bytes ureq reads from the wire.
        let mut body = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT + 1)
            .reader()
            .take(BODY_LIMIT + 1)
            .read_to_end(&mut body)
            .map_err(|error| transport_error(error.into()))?;
        if body.len() as u64 > BODY_LIMIT {
            return Err(TransportError::TooLarge);
        }
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

fn transport_error(error: ureq::Error) -> TransportError {
    use ureq::Error;

    match error {
        Error::Timeout(_) => TransportError::Timeout,
        Error::Io(error) if error.kind() == io::ErrorKind::TimedOut => TransportError::Timeout,
        Error::BodyExceedsLimit(_) => TransportError::TooLarge,
        Error::Tls(_) | Error::Rustls(_) | Error::TlsRequired | Error::RequireHttpsOnly(_) => {
            TransportError::Tls("Secure connection could not be established".into())
        }
        Error::HostNotFound | Error::ConnectionFailed | Error::ConnectProxyFailed(_) => {
            TransportError::Connect("Could not reach registry".into())
        }
        _ => TransportError::Io("Could not complete HTTP exchange".into()),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc,
        thread,
    };

    use super::*;

    fn exchange(
        serve: impl FnOnce(TcpStream) + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/pkg", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            serve(stream);
        });
        (url, server)
    }

    fn request_headers(stream: &TcpStream) -> String {
        let mut reader = BufReader::new(stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                return headers;
            }
            headers.push_str(&line);
        }
    }

    fn transport() -> UreqTransport {
        UreqTransport::for_loopback(Duration::from_secs(1), Duration::from_secs(2)).unwrap()
    }

    #[test]
    fn ureq_transport_returns_a_redirect_without_following_it() {
        let (url, server) = exchange(|mut stream| {
            assert!(request_headers(&stream).starts_with("GET /pkg "));
            stream.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ).unwrap();
        });
        let response = transport()
            .get(&Request {
                url,
                headers: vec![],
            })
            .unwrap();
        server.join().unwrap();
        assert_eq!(response.status, 302);
        assert_eq!(response.header("location"), Some("/next"));
    }

    #[test]
    fn ureq_transport_returns_404_as_a_response() {
        let (url, server) = exchange(|mut stream| {
            request_headers(&stream);
            stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\n\r\ngone")
                .unwrap();
        });
        let response = transport()
            .get(&Request {
                url,
                headers: vec![],
            })
            .unwrap();
        server.join().unwrap();
        assert_eq!(response.status, 404);
        assert_eq!(response.body, b"gone");
    }

    #[test]
    fn ureq_transport_sends_the_given_headers() {
        let (url, server) = exchange(|mut stream| {
            let headers = request_headers(&stream).to_ascii_lowercase();
            assert!(headers.contains("x-npm-test: example\r\n"));
            assert!(!headers.contains("accept:"));
            assert!(!headers.contains("accept-encoding:"));
            assert!(!headers.contains("user-agent:"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });
        let response = transport()
            .get(&Request {
                url,
                headers: vec![("X-Npm-Test".into(), crate::HeaderValue::new("example"))],
            })
            .unwrap();
        server.join().unwrap();
        assert_eq!(response.status, 200);
    }

    #[test]
    fn ureq_transport_times_out_on_a_silent_server() {
        let (received, wait_for_request) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (url, server) = exchange(move |stream| {
            request_headers(&stream);
            received.send(()).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(2));
        });
        let transport =
            UreqTransport::for_loopback(Duration::from_millis(200), Duration::from_millis(500))
                .unwrap();
        let result = transport.get(&Request {
            url,
            headers: vec![],
        });
        assert!(matches!(result, Err(TransportError::Timeout)));
        wait_for_request
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        release.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn ureq_transport_builds_with_ring_and_native_roots() {
        let transport = UreqTransport::new().unwrap();
        let config = transport.agent.config();
        let tls = config.tls_config();
        assert!(config.https_only());
        assert_eq!(tls.provider(), TlsProvider::Rustls);
        assert!(tls.unversioned_rustls_crypto_provider().is_some());
        assert!(matches!(tls.root_certs(), RootCerts::Specific(roots) if !roots.is_empty()));
    }

    #[test]
    #[ignore = "Uses the live public npm registry"]
    fn live_registry_packument_is_fetched_over_tls() {
        let response = UreqTransport::new()
            .unwrap()
            .get(&Request {
                url: "https://registry.npmjs.org/is-number".into(),
                headers: vec![(
                    "Accept".into(),
                    crate::HeaderValue::new("application/vnd.npm.install-v1+json"),
                )],
            })
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200);
        assert!(body["dist-tags"]["latest"].is_string());
    }
}
