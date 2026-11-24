use std::io;
use std::sync::{Arc, Mutex};

use crate::auth::{Credentialed, insecure_daemon};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty, LengthLimitError, Limited};
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout_at};

use crate::cli::CliEnv;
use crate::tunnel::{Tunnel, TunnelExit};
use crate::{DockerError, Endpoint};

pub(crate) type EngineRequest = Request<Empty<Bytes>>;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Transport {
    pub(crate) connector: Connector,
    pooled: Arc<Mutex<Option<Connection>>>,
}

#[derive(Clone)]
pub(crate) struct Connector {
    pub(crate) endpoint: Endpoint,
    pub(crate) cli: CliEnv,
}

impl Transport {
    pub(crate) fn new(connector: Connector) -> Self {
        Self {
            connector,
            pooled: Arc::default(),
        }
    }

    pub(crate) async fn close(&self) {
        let connection = self.pooled.lock().unwrap().take();
        if let Some(connection) = connection {
            connection.close().await;
        }
    }

    pub(crate) async fn request(
        &self,
        request: EngineRequest,
        deadline: Instant,
    ) -> Result<Response<Bytes>, DockerError> {
        if Instant::now() >= deadline {
            return Err(DockerError::Timeout);
        }
        let pooled = self.pooled.lock().unwrap().take();
        let request = if let Some(mut connection) = pooled {
            match connection.send_before(request, deadline).await {
                Ok(response) => return self.receive(connection, response, deadline).await,
                Err(SendFailure::Undelivered(request, _)) => {
                    connection.close().await;
                    *request
                }
                Err(SendFailure::Sent(error)) => {
                    return Err(report(connection.close().await, error));
                }
            }
        } else {
            request
        };

        let mut connection = self.connector.dial(deadline).await?;
        match connection.send_before(request, deadline).await {
            Ok(response) => self.receive(connection, response, deadline).await,
            Err(SendFailure::Undelivered(_, error) | SendFailure::Sent(error)) => {
                Err(report(connection.close().await, error))
            }
        }
    }

    async fn receive(
        &self,
        connection: Connection,
        response: Response<Incoming>,
        deadline: Instant,
    ) -> Result<Response<Bytes>, DockerError> {
        let error = match timeout_at(deadline, collect(response)).await {
            Ok(Ok(response)) => {
                let excess = {
                    let mut pooled = self.pooled.lock().unwrap();
                    if pooled.is_none() {
                        *pooled = Some(connection);
                        None
                    } else {
                        Some(connection)
                    }
                };
                if let Some(connection) = excess {
                    connection.close().await;
                }
                return Ok(response);
            }
            Ok(Err(error)) => error,
            Err(_) => DockerError::Timeout,
        };
        Err(report(connection.close().await, error))
    }
}

impl Connector {
    pub(crate) async fn open_stream(
        &self,
        request: EngineRequest,
        deadline: Instant,
    ) -> Result<(Connection, Response<Incoming>), DockerError> {
        let mut connection = self.dial(deadline).await?;
        if connection.cleartext_remote && request.extensions().get::<Credentialed>().is_some() {
            connection.close().await;
            return Err(insecure_daemon());
        }
        match connection.send_before(request, deadline).await {
            Ok(response) => Ok((connection, response)),
            Err(SendFailure::Undelivered(_, error) | SendFailure::Sent(error)) => {
                Err(report(connection.close().await, error))
            }
        }
    }

    async fn dial(&self, deadline: Instant) -> Result<Connection, DockerError> {
        if Instant::now() >= deadline {
            return Err(DockerError::Timeout);
        }
        if matches!(self.endpoint, Endpoint::Ssh { .. } | Endpoint::Context(_)) {
            let (stream, tunnel) = Tunnel::spawn(&self.endpoint, &self.cli)?;
            return match Connection::new(stream).await {
                Ok(mut connection) => {
                    connection.tunnel = Some(tunnel);
                    Ok(connection)
                }
                Err(error) => Err(tunnel.close().await.report(error)),
            };
        }
        timeout_at(deadline, self.dial_socket())
            .await
            .map_err(|_| DockerError::Timeout)?
    }

    async fn dial_socket(&self) -> Result<Connection, DockerError> {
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
                let address = socket.peer_addr().map_err(DockerError::Connect)?;
                let mut connection = Connection::new(socket).await?;
                connection.cleartext_remote = !address.ip().is_loopback();
                Ok(connection)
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

pub(crate) struct Connection {
    sender: SendRequest<Empty<Bytes>>,
    driver: JoinHandle<()>,
    tunnel: Option<Tunnel>,
    cleartext_remote: bool,
}

// Hyper returns the original request only when it can prove dispatch never sent it.
enum SendFailure {
    Undelivered(Box<EngineRequest>, DockerError),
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
        Ok(Self {
            sender,
            driver,
            tunnel: None,
            cleartext_remote: false,
        })
    }

    pub(crate) async fn close(mut self) -> Option<TunnelExit> {
        self.driver.abort();
        let _ = (&mut self.driver).await;
        Some(self.tunnel.take()?.close().await)
    }

    async fn send_before(
        &mut self,
        request: EngineRequest,
        deadline: Instant,
    ) -> Result<Response<Incoming>, SendFailure> {
        if Instant::now() >= deadline {
            return Err(SendFailure::Sent(DockerError::Timeout));
        }
        timeout_at(deadline, self.send(request))
            .await
            .map_err(|_| SendFailure::Sent(DockerError::Timeout))?
    }

    async fn send(&mut self, request: EngineRequest) -> Result<Response<Incoming>, SendFailure> {
        if let Err(error) = self.sender.ready().await {
            return Err(SendFailure::Undelivered(
                Box::new(request),
                http_error(error),
            ));
        }
        self.sender
            .try_send_request(request)
            .await
            .map_err(|mut failure| {
                let request = failure.take_message();
                let error = http_error(failure.into_error());
                match request {
                    Some(request) => SendFailure::Undelivered(Box::new(request), error),
                    None => SendFailure::Sent(error),
                }
            })
    }
}

pub(crate) fn report(exit: Option<TunnelExit>, error: DockerError) -> DockerError {
    match exit {
        Some(exit) => exit.report(error),
        None => error,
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
