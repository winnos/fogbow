use std::io;

use bytes::Bytes;
use http_body_util::{BodyExt, Empty, LengthLimitError, Limited};
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};
use tokio::task::JoinHandle;

use crate::{DockerError, Endpoint};

pub(crate) type EngineRequest = Request<Empty<Bytes>>;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct Transport {
    endpoint: Endpoint,
    pooled: Option<Connection>,
}

impl Transport {
    pub(crate) fn new(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            pooled: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.pooled.take();
    }

    pub(crate) async fn request(
        &mut self,
        request: EngineRequest,
    ) -> Result<Response<Bytes>, DockerError> {
        let request = if let Some(connection) = &mut self.pooled {
            match connection.send(request).await {
                Ok(response) => return collect(response).await,
                Err(SendFailure::Undelivered(request, _)) => request,
                Err(SendFailure::Sent(error)) => return Err(error),
            }
        } else {
            request
        };

        self.reset();
        let connection = self.dial().await?;
        let connection = self.pooled.insert(connection);
        let response = connection
            .send(request)
            .await
            .map_err(|failure| match failure {
                SendFailure::Undelivered(_, error) | SendFailure::Sent(error) => error,
            })?;
        collect(response).await
    }

    async fn dial(&self) -> Result<Connection, DockerError> {
        match &self.endpoint {
            Endpoint::Unix(path) => {
                let socket = UnixStream::connect(path)
                    .await
                    .map_err(DockerError::Connect)?;
                Connection::new(socket).await
            }
            Endpoint::Tcp {
                host,
                port,
                tls: Some(files),
            } => Connection::new(crate::tls::connect(host, *port, files).await?).await,
            Endpoint::Tcp {
                host,
                port,
                tls: None,
            } => {
                let socket = TcpStream::connect((host.as_str(), *port))
                    .await
                    .map_err(DockerError::Connect)?;
                Connection::new(socket).await
            }
            _ => Err(DockerError::Connect(io::Error::new(
                io::ErrorKind::Unsupported,
                "Docker endpoint transport is unavailable",
            ))),
        }
    }
}

pub(crate) async fn collect(response: Response<Incoming>) -> Result<Response<Bytes>, DockerError> {
    let (parts, body) = response.into_parts();
    let bytes = Limited::new(body, MAX_RESPONSE_BYTES)
        .collect()
        .await
        .map_err(|error| {
            if error.is::<LengthLimitError>() {
                DockerError::Decode("Docker response exceeds the 16 MiB limit".into())
            } else {
                DockerError::Connect(io::Error::other(error))
            }
        })?
        .to_bytes();
    Ok(Response::from_parts(parts, bytes))
}

struct Connection {
    sender: SendRequest<Empty<Bytes>>,
    driver: JoinHandle<()>,
}

// Hyper returns the original request only when it can prove dispatch never sent it.
enum SendFailure {
    Undelivered(EngineRequest, DockerError),
    Sent(DockerError),
}

impl Connection {
    async fn new(
        socket: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    ) -> Result<Self, DockerError> {
        let (sender, driver) = http1::handshake(TokioIo::new(socket))
            .await
            .map_err(http_error)?;
        let driver = tokio::spawn(async move {
            let _ = driver.await;
        });
        Ok(Self { sender, driver })
    }

    async fn send(&mut self, request: EngineRequest) -> Result<Response<Incoming>, SendFailure> {
        if let Err(error) = self.sender.ready().await {
            return Err(SendFailure::Undelivered(request, http_error(error)));
        }
        self.sender
            .try_send_request(request)
            .await
            .map_err(|mut failure| {
                let request = failure.take_message();
                let error = http_error(failure.into_error());
                match request {
                    Some(request) => SendFailure::Undelivered(request, error),
                    None => SendFailure::Sent(error),
                }
            })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

pub(crate) fn http_error(error: hyper::Error) -> DockerError {
    DockerError::Connect(io::Error::other(error))
}
