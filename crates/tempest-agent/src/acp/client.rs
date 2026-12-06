use std::process::ExitStatus;

use futures::FutureExt;
use serde_json::json;
use tempest_lsp::rpc::{Error, Event, Router};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

use crate::{
    discovery::trusted_root,
    event::AgentEvent,
    process::{AgentProcess, SpawnError},
    session::{Command, Config},
};

use super::types::{self, Initialized, NewSession};

type Events = mpsc::UnboundedSender<AgentEvent>;

pub(crate) fn start(
    mut config: Config,
    commands: mpsc::UnboundedReceiver<Command>,
    closing: oneshot::Receiver<bool>,
    events: Events,
) -> Result<JoinHandle<Option<ExitStatus>>, SpawnError> {
    config.root =
        trusted_root(&config.root, &config.trust_directory).ok_or(SpawnError::Untrusted)?;
    let connection = Connection::spawn(&config)?;
    Ok(tokio::spawn(run(
        config, connection, commands, closing, events,
    )))
}

async fn run(
    config: Config,
    mut connection: Connection,
    mut commands: mpsc::UnboundedReceiver<Command>,
    mut closing: oneshot::Receiver<bool>,
    events: Events,
) -> Option<ExitStatus> {
    let ready = futures::select_biased! {
        immediate = (&mut closing).fuse() => Err(immediate.unwrap_or(false)),
        ready = timeout(config.initialize_timeout, connection.open(&config)).fuse() => Ok(ready),
    };
    let ready = match ready {
        Ok(ready) => ready,
        Err(immediate) => return connection.close(immediate, &events).await,
    };
    let event = match ready {
        Ok(Ok(open)) => AgentEvent::SessionReady {
            session_id: open.id,
            can_load: open.can_load,
        },
        Ok(Err(error)) => error.event(config.resume.is_some()),
        Err(_) => {
            OpenError::Invalid("Timed out opening the ACP session.").event(config.resume.is_some())
        }
    };
    let ready = matches!(event, AgentEvent::SessionReady { .. });
    let _ = events.send(event);
    let immediate = if ready {
        loop {
            futures::select_biased! {
                immediate = (&mut closing).fuse() => break immediate.unwrap_or(false),
                incoming = connection.incoming.recv().fuse() => {
                    if !matches!(incoming, Some(Event::Notification { .. })) {
                        break false;
                    }
                }
                command = commands.recv().fuse() => {
                    if command.is_none() {
                        break false;
                    }
                }
            }
        }
    } else {
        false
    };
    connection.close(immediate, &events).await
}

struct Connection {
    process: AgentProcess,
    router: Router,
    incoming: mpsc::UnboundedReceiver<Event>,
}

struct Open {
    id: String,
    can_load: bool,
}

enum OpenError {
    AuthRequired,
    Invalid(&'static str),
}

impl OpenError {
    fn event(self, resuming: bool) -> AgentEvent {
        let message = match self {
            Self::AuthRequired if !resuming => return AgentEvent::AuthRequired,
            Self::AuthRequired => "Sign in with the agent's own CLI, then start a new session.",
            Self::Invalid(message) => message,
        };
        if resuming {
            AgentEvent::ResumeFailed(message.into())
        } else {
            AgentEvent::ProtocolError(message.into())
        }
    }
}

impl From<Error> for OpenError {
    fn from(error: Error) -> Self {
        if matches!(error, Error::Remote(error) if error.code == -32000) {
            Self::AuthRequired
        } else {
            Self::Invalid("Could not open the ACP session.")
        }
    }
}

impl Connection {
    fn spawn(config: &Config) -> Result<Self, SpawnError> {
        let mut process = AgentProcess::spawn(
            &config.root,
            &config.trust_directory,
            &config.executable,
            config.acp_args.clone(),
            &config.path,
        )?;
        let (router, incoming) = Router::start_lines(
            process.stdout.take().expect("piped ACP stdout"),
            process.stdin.take().expect("piped ACP stdin"),
        );
        Ok(Self {
            process,
            router,
            incoming,
        })
    }

    async fn open(&mut self, config: &Config) -> Result<Open, OpenError> {
        let response = self
            .router
            .request("initialize", types::initialize())
            .await?;
        let initialized: Initialized = serde_json::from_value(response)
            .map_err(|_| OpenError::Invalid("Invalid ACP initialize response."))?;
        if initialized.protocol_version != types::VERSION {
            return Err(OpenError::Invalid("Unsupported ACP version."));
        }
        let can_load = initialized.agent_capabilities.load_session;
        let mut params = json!({"cwd": config.root, "mcpServers": []});
        let id = if let Some(id) = &config.resume {
            if !can_load {
                return Err(OpenError::Invalid(
                    "This ACP agent cannot load saved sessions.",
                ));
            }
            params["sessionId"] = json!(id);
            self.router.request("session/load", params).await?;
            // Notifications sent during load replay are already in the router's queue.
            // The saved transcript is authoritative and the next prompt has not been sent.
            while let Ok(event) = self.incoming.try_recv() {
                if matches!(event, Event::Closed(_)) {
                    return Err(Error::Closed.into());
                }
            }
            id.clone()
        } else {
            let response = self.router.request("session/new", params).await?;
            let session: NewSession = serde_json::from_value(response)
                .map_err(|_| OpenError::Invalid("Invalid ACP session response."))?;
            session.session_id
        };
        Ok(Open { id, can_load })
    }

    async fn close(mut self, immediate: bool, events: &Events) -> Option<ExitStatus> {
        self.router.close();
        let status = if immediate {
            self.process.shutdown_now().await
        } else {
            self.process.shutdown().await
        }
        .ok();
        let _ = events.send(AgentEvent::Exited {
            status,
            stderr_tail: self.process.stderr_tail(),
        });
        status
    }
}
