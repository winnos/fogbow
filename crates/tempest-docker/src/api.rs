use std::ffi::OsStr;
use std::future::poll_fn;
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::task::Poll;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::Empty;
use hyper::{Method, Request, Response, StatusCode, header};
use serde::Deserialize;
use tempest_project::TrustStore;
use tokio::sync::{mpsc as jobs, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::cli::CliEnv;
use crate::stream::StreamJob;
use crate::transport::{Connector, EngineRequest, Transport};
use crate::{DockerError, Endpoint};

pub(crate) const DEADLINE: Duration = Duration::from_secs(10);
const MINIMUM_VERSION: (u16, u16) = (1, 41);
const MAXIMUM_VERSION: (u16, u16) = (1, 47);

pub struct DockerEnv<'a> {
    pub project_root: &'a Path,
    pub trust: &'a TrustStore,
    pub path_env: &'a OsStr,
    /// The Docker config directory, normally `~/.docker`.
    pub config_dir: &'a Path,
}

pub struct Docker {
    pub(crate) connector: Connector,
    pub(crate) endpoint: Endpoint,
    commands: Option<jobs::UnboundedSender<Command>>,
    worker: Option<JoinHandle<()>>,
    version: Option<String>,
}

pub(crate) enum Command {
    Request {
        request: Box<EngineRequest>,
        deadline: Instant,
        reply: mpsc::SyncSender<Result<Response<Bytes>, DockerError>>,
    },
    Stream(StreamJob),
}

impl Docker {
    /// Dials the endpoint and negotiates the Engine API version through `GET /_ping`.
    pub fn connect(endpoint: &Endpoint, env: &DockerEnv<'_>) -> Result<Self, DockerError> {
        let cli = CliEnv::from(env);
        let transport = match endpoint {
            Endpoint::Context(name) => {
                let resolved = crate::context::resolve_context(name, &cli)?;
                if matches!(resolved, Endpoint::Ssh { .. }) {
                    endpoint.clone()
                } else {
                    resolved
                }
            }
            _ => endpoint.clone(),
        };
        Self::connect_with_deadline(endpoint.clone(), transport, cli, DEADLINE)
    }

    fn connect_with_deadline(
        endpoint: Endpoint,
        transport_endpoint: Endpoint,
        cli: CliEnv,
        deadline: Duration,
    ) -> Result<Self, DockerError> {
        let (commands, receiver) = jobs::unbounded_channel::<Command>();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(DockerError::Io)?;
        let connector = Connector {
            endpoint: transport_endpoint,
            cli,
        };
        let transport = Transport::new(connector.clone());
        let worker = thread::Builder::new()
            .name("tempest-docker".into())
            .spawn(move || runtime.block_on(run(receiver, transport)))
            .map_err(DockerError::Io)?;

        let mut docker = Self {
            connector,
            endpoint,
            commands: Some(commands),
            worker: Some(worker),
            version: None,
        };
        let response = docker.request(Method::GET, "/_ping", deadline)?;
        if response.status() != StatusCode::OK {
            return Err(api_error(&response));
        }
        let (major, minor) = negotiate(&response)?;
        docker.version = Some(format!("/v{major}.{minor}"));
        Ok(docker)
    }

    pub(crate) fn request(
        &self,
        method: Method,
        path: &str,
        timeout: Duration,
    ) -> Result<Response<Bytes>, DockerError> {
        let request = self.make_request(method, path)?;
        let (reply, result) = mpsc::sync_channel(1);
        self.submit(Command::Request {
            request: Box::new(request),
            deadline: Instant::now() + timeout,
            reply,
        })?;
        result.recv().map_err(|_| closed_client())?
    }

    pub(crate) fn make_request(
        &self,
        method: Method,
        path: &str,
    ) -> Result<EngineRequest, DockerError> {
        let path = match &self.version {
            Some(version) => format!("{version}{path}"),
            None => path.to_owned(),
        };
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "api.moby.localhost")
            .body(Empty::new())
            .map_err(|error| DockerError::Invalid(error.to_string()))
    }

    pub(crate) fn submit(&self, command: Command) -> Result<(), DockerError> {
        self.commands
            .as_ref()
            .ok_or_else(closed_client)?
            .send(command)
            .map_err(|_| closed_client())
    }
}

async fn run(mut commands: jobs::UnboundedReceiver<Command>, transport: Transport) {
    let (shutdown, _) = watch::channel(());
    let mut tasks = JoinSet::new();
    while let Some(command) = poll_fn(|cx| {
        while let Poll::Ready(Some(_)) = tasks.poll_join_next(cx) {}
        commands.poll_recv(cx)
    })
    .await
    {
        match command {
            Command::Request {
                request,
                deadline,
                reply,
            } => {
                let transport = transport.clone();
                tasks.spawn(async move {
                    let _ = reply.send(transport.request(*request, deadline).await);
                });
            }
            Command::Stream(serve) => {
                tasks.spawn(serve(transport.connector.clone(), shutdown.subscribe()));
            }
        }
    }
    drop(shutdown);
    while tasks.join_next().await.is_some() {}
    transport.close().await;
}

pub(crate) fn api_error(response: &Response<Bytes>) -> DockerError {
    #[derive(Deserialize)]
    struct ErrorBody {
        message: String,
    }

    let message = serde_json::from_slice::<ErrorBody>(response.body())
        .map(|body| body.message)
        .unwrap_or_else(|_| String::from_utf8_lossy(response.body()).into_owned());
    DockerError::Api {
        status: response.status().as_u16(),
        message,
    }
}

impl Drop for Docker {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn negotiate(response: &Response<Bytes>) -> Result<(u16, u16), DockerError> {
    let parse = || {
        let version = response.headers().get("api-version")?.to_str().ok()?;
        let (major, minor) = version.split_once('.')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    };
    let (major, minor) = parse()
        .ok_or_else(|| DockerError::Decode("missing or invalid API-Version header".into()))?;
    if (major, minor) < MINIMUM_VERSION {
        return Err(DockerError::UnsupportedApiVersion { major, minor });
    }
    Ok((major, minor).min(MAXIMUM_VERSION))
}

pub(crate) fn closed_client() -> DockerError {
    DockerError::Io(io::Error::new(
        io::ErrorKind::BrokenPipe,
        "Docker client is closed",
    ))
}

#[cfg(test)]
#[allow(dead_code)] // The integration tests exercise the TCP and TLS cases in this fixture.
#[path = "../tests/support/engine.rs"]
mod engine;

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::engine::{Engine, body};
    use super::*;

    fn connect(endpoint: Endpoint, deadline: Duration) -> Result<Docker, DockerError> {
        let root = tempfile::tempdir().unwrap();
        let trust = TrustStore::load(root.path());
        let env = DockerEnv {
            project_root: root.path(),
            trust: &trust,
            path_env: OsStr::new(""),
            config_dir: root.path(),
        };
        Docker::connect_with_deadline(endpoint.clone(), endpoint, (&env).into(), deadline)
    }

    #[test]
    fn times_out_when_the_daemon_never_answers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silent");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        thread::scope(|scope| {
            let (release, wait) = mpsc::channel::<()>();
            scope.spawn(move || {
                loop {
                    match listener.accept() {
                        Ok((_connection, _)) => {
                            let _ = wait.recv();
                            break;
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            if wait.recv_timeout(Duration::from_millis(5))
                                == Err(mpsc::RecvTimeoutError::Disconnected)
                            {
                                break;
                            }
                        }
                        Err(error) => panic!("{error}"),
                    }
                }
            });
            let result = connect(Endpoint::Unix(path), Duration::from_millis(100));
            drop(release);
            assert!(matches!(result, Err(DockerError::Timeout)));
        });
    }

    #[test]
    fn negotiates_the_daemon_api_version() {
        for (advertised, minimum, expected) in [
            ("1.42", (1, 42), "/v1.42/probe"),
            ("1.52", (1, 41), "/v1.47/probe"),
        ] {
            let engine = Engine::unix_versioned(advertised, minimum, |_| Response::new(body("ok")));
            let docker = connect(engine.endpoint(), DEADLINE).unwrap();
            let response = docker.request(Method::GET, "/probe", DEADLINE).unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let requests = engine.requests();
            assert_eq!(requests[1].path, expected);
            assert_eq!(requests[1].method, Method::GET);
            assert!(requests[1].host.is_some());
            assert_eq!(engine.active_connections(), 1);
        }
    }

    #[test]
    fn redials_after_the_daemon_closes_an_idle_connection() {
        let engine = Engine::unix(|request| {
            let mut response = Response::new(body("ok"));
            if request.uri().path().ends_with("/first") {
                response
                    .headers_mut()
                    .insert(header::CONNECTION, "close".parse().unwrap());
            }
            response
        });
        let docker = connect(engine.endpoint(), DEADLINE).unwrap();
        docker.request(Method::GET, "/first", DEADLINE).unwrap();
        engine.wait_for_idle();
        assert_eq!(
            docker
                .request(Method::POST, "/second", DEADLINE)
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            engine
                .requests()
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            ["/_ping", "/v1.47/first", "/v1.47/second"]
        );
    }
}
