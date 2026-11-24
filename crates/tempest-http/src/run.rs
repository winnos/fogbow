use std::{
    fmt, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use tempest_project::TrustStore;
use tokio::sync::{Mutex, watch};

use crate::{
    Canceller, EnvError, Environments, Event, HandlerOutcome, History, HttpClient, HttpError,
    ParseError, ParsedRequest, RequestEntry, RequestFile, ResolveContext, ResolveError, Variables,
    client::{Transport, cancellable},
    redact::SecretValues,
    resolve,
    run_buffer::{self, RunInput, RunOutput},
    script,
};

#[derive(Debug)]
pub enum RunError {
    RequestNotFound(String),
    RequestIndexOutOfBounds(usize),
    Parse(ParseError),
    Environment(EnvError),
    Resolve(ResolveError),
    Http(HttpError),
    UntrustedHandler,
    PreRequest(HandlerOutcome),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RequestNotFound(name) => write!(f, "request {name:?} was not found"),
            Self::RequestIndexOutOfBounds(index) => {
                write!(f, "request index {index} is out of bounds")
            }
            Self::Parse(error) => error.fmt(f),
            Self::Environment(error) => error.fmt(f),
            Self::Resolve(error) => error.fmt(f),
            Self::Http(error) => error.fmt(f),
            Self::UntrustedHandler => f.write_str("handlers require a trusted project"),
            Self::PreRequest(_) => f.write_str("pre-request handler failed"),
        }
    }
}

impl std::error::Error for RunError {}

#[derive(Debug)]
pub enum RunEvent {
    Started { index: usize, name: Option<String> },
    Exchange(Event),
    Handled(HandlerOutcome),
    Failed(RunError),
}

pub struct RunHandle {
    input: RunInput,
    canceller: Canceller,
    closed: bool,
}

impl RunHandle {
    pub fn canceller(&self) -> Canceller {
        self.canceller.clone()
    }

    pub async fn recv(&mut self) -> Option<RunEvent> {
        if self.closed {
            return None;
        }
        match self.input.recv().await {
            Ok(event) => event,
            Err(error) => {
                self.closed = true;
                self.canceller.cancel();
                Some(RunEvent::Failed(RunError::Http(error)))
            }
        }
    }
}

impl Drop for RunHandle {
    fn drop(&mut self) {
        self.canceller.cancel();
    }
}

pub struct Session {
    client: HttpClient,
    state: Arc<SessionState>,
}

struct SessionState {
    root: PathBuf,
    app_support: PathBuf,
    environment: String,
    globals: Mutex<Variables>,
}

impl Session {
    pub fn new(
        project_root: &Path,
        app_support: &Path,
        environment: impl Into<String>,
    ) -> io::Result<Self> {
        let root = project_root.canonicalize()?;
        Ok(Self {
            client: HttpClient::new()?,
            state: Arc::new(SessionState {
                root,
                app_support: app_support.to_owned(),
                environment: environment.into(),
                globals: Mutex::default(),
            }),
        })
    }

    pub fn run(&self, file: &RequestFile, path: &Path, name: &str) -> RunHandle {
        let entry = file.requests.iter().enumerate().find(|(_, entry)| {
            entry
                .request
                .as_ref()
                .is_ok_and(|request| request.name.as_deref() == Some(name))
        });
        self.start(
            file,
            path,
            entry
                .map(|(index, entry)| vec![(index, entry.clone())])
                .ok_or_else(|| RunError::RequestNotFound(name.to_owned())),
        )
    }

    pub fn run_at(&self, file: &RequestFile, path: &Path, index: usize) -> RunHandle {
        let entry = file
            .requests
            .get(index)
            .cloned()
            .map(|entry| vec![(index, entry)]);
        self.start(
            file,
            path,
            entry.ok_or(RunError::RequestIndexOutOfBounds(index)),
        )
    }

    pub fn run_all(&self, file: &RequestFile, path: &Path) -> RunHandle {
        self.start(
            file,
            path,
            Ok(file.requests.iter().cloned().enumerate().collect()),
        )
    }

    fn start(
        &self,
        file: &RequestFile,
        path: &Path,
        entries: Result<Vec<(usize, RequestEntry)>, RunError>,
    ) -> RunHandle {
        let (mut output, input) = run_buffer::channel();
        let (canceller, cancelled) = Canceller::new();
        let session = self.state.clone();
        let path = path.to_owned();
        let file_variables = file.variables.clone();
        self.client.submit(move |transport| async move {
            let entries = match entries {
                Ok(entries) => entries,
                Err(error) => {
                    let _ = output.event(RunEvent::Failed(error));
                    return;
                }
            };
            let locked = cancellable(cancelled.clone(), async {
                Ok(session.globals.lock().await)
            })
            .await;
            let mut globals = match locked {
                Ok(globals) => globals,
                Err(error) => {
                    let _ = output.event(RunEvent::Failed(RunError::Http(error)));
                    return;
                }
            };
            for (index, entry) in entries {
                if *cancelled.borrow() {
                    break;
                }
                let name = entry
                    .request
                    .as_ref()
                    .ok()
                    .and_then(|request| request.name.clone());
                if output.event(RunEvent::Started { index, name }).is_err() {
                    break;
                }
                let result = match entry.request {
                    Ok(request) => {
                        let mut run = RequestRun {
                            session: &session,
                            path: &path,
                            file_variables: &file_variables,
                            globals: &mut globals,
                            output: &mut output,
                            cancelled: &cancelled,
                            transport: &transport,
                        };
                        run.execute(request).await
                    }
                    Err(error) => Err(RunError::Parse(error)),
                };
                let event = match result {
                    Ok(outcome) => RunEvent::Handled(outcome),
                    Err(error) => RunEvent::Failed(error),
                };
                if output.event(event).is_err() {
                    break;
                }
            }
        });
        RunHandle {
            input,
            canceller,
            closed: false,
        }
    }
}

struct RequestRun<'a> {
    session: &'a SessionState,
    path: &'a Path,
    file_variables: &'a Variables,
    globals: &'a mut Variables,
    output: &'a mut RunOutput,
    cancelled: &'a watch::Receiver<bool>,
    transport: &'a Transport,
}

impl RequestRun<'_> {
    async fn execute(&mut self, request: ParsedRequest) -> Result<HandlerOutcome, RunError> {
        let environments = Environments::load(&self.session.root, &self.session.app_support)
            .map_err(RunError::Environment)?;
        let mut request_variables = Variables::new();
        let mut outcome = HandlerOutcome::default();
        let capture = !request.directives.no_log;
        let mut secrets = SecretValues::default();
        if capture {
            for (name, value) in self
                .globals
                .iter()
                .chain(environments.private_values(&self.session.environment))
            {
                secrets.insert(name, value);
            }
        }
        let trust = TrustStore::load(&self.session.app_support);
        if (request.pre_request.is_some() || request.response_handler.is_some())
            && !trust.is_trusted(&self.session.root)
        {
            return Err(RunError::UntrustedHandler);
        }
        if let Some(source) = &request.pre_request {
            let (handled, captured) = script::execute(
                source,
                self.globals,
                Some(&mut request_variables),
                None,
                capture,
            );
            outcome = handled;
            secrets.extend(captured);
            if outcome.error.is_some() {
                return Err(RunError::PreRequest(outcome));
            }
        }
        let resolved = resolve(
            &request,
            &ResolveContext {
                project_root: &self.session.root,
                request_file: self.path,
                trust: &TrustStore::load(&self.session.app_support),
                environment: &self.session.environment,
                environments: &environments,
                file_variables: self.file_variables,
                globals: self.globals,
                request_variables: &request_variables,
            },
        )
        .map_err(RunError::Resolve)?;
        let (response, buffer_error) = cancellable(
            self.cancelled.clone(),
            self.transport.exchange(&resolved, |event| {
                std::future::ready(self.output.transport(event))
            }),
        )
        .await
        .map_err(RunError::Http)?;
        if buffer_error.is_none() {
            self.output
                .event(RunEvent::Exchange(Event::Finished {
                    timings: response.timings,
                    bytes: response.bytes,
                }))
                .map_err(RunError::Http)?;
        }
        let handler_refused = buffer_error.is_none()
            && request.response_handler.is_some()
            && !TrustStore::load(&self.session.app_support).is_trusted(&self.session.root);
        if let Some(source) = request
            .response_handler
            .filter(|_| buffer_error.is_none() && !handler_refused)
        {
            let (mut handled, captured) =
                script::execute(&source, self.globals, None, Some(&response), capture);
            secrets.extend(captured);
            if !outcome.log.is_empty() && !handled.log.is_empty() {
                outcome.log.push('\n');
            }
            outcome.log.push_str(&handled.log);
            handled.log = outcome.log;
            handled.globals_changed |= outcome.globals_changed;
            outcome = handled;
        }
        if *self.cancelled.borrow() {
            return Err(RunError::Http(HttpError::Cancelled));
        }
        if capture {
            let result = History::open(&self.session.app_support, &self.session.root)
                .and_then(|history| history.record(&resolved, &response, &outcome, secrets));
            if let Err(error) = result {
                self.output
                    .transport(Event::Warning(format!(
                        "could not save HTTP history: {error}"
                    )))
                    .map_err(RunError::Http)?;
            }
        }
        if handler_refused {
            return Err(RunError::UntrustedHandler);
        }
        if let Some(error) = buffer_error {
            return Err(RunError::Http(error));
        }
        Ok(outcome)
    }
}
