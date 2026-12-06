//! Claude Code subprocess session.

use std::{collections::VecDeque, io, pin::pin, process::ExitStatus};

use futures::future::{Either, select};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::unix::pipe::{Receiver, Sender},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

use crate::{
    event::{AgentEvent, TurnEnd},
    ndjson::{LineSplitter, Record},
    process::{AgentProcess, SpawnError},
    session::{Command, Config},
};

use super::{
    launch_args,
    wire::{self, Decoder, Message},
};

type Events = mpsc::UnboundedSender<AgentEvent>;
const INITIALIZE_ID: &str = "tempest-initialize";

pub(crate) fn start(
    config: Config,
    commands: mpsc::UnboundedReceiver<Command>,
    closing: oneshot::Receiver<bool>,
    events: Events,
) -> Result<JoinHandle<Option<ExitStatus>>, SpawnError> {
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
    let initialized = {
        let initialize = timeout(config.initialize_timeout, connection.initialize());
        match select(&mut closing, pin!(initialize)).await {
            Either::Left((immediate, _)) => Either::Left(immediate),
            Either::Right((result, _)) => Either::Right(result),
        }
    };
    let mut session_id = match initialized {
        Either::Left(immediate) => {
            return connection.close(immediate.unwrap_or(false), &events).await;
        }
        Either::Right(Ok(Ok(ready))) => {
            if let Some(event) = ready {
                let _ = events.send(event.clone());
                id_from_ready(event)
            } else {
                None
            }
        }
        Either::Right(result) => {
            let reason = match result {
                Ok(Err(reason)) => reason,
                Err(_) => wire::error_with_hint("Claude Code did not finish initialization."),
                Ok(Ok(_)) => unreachable!(),
            };
            report_start_failure(&events, config.resume.is_some(), reason);
            return connection.close(true, &events).await;
        }
    };
    let mut turn_active = false;
    let immediate = loop {
        let activity = {
            let command_or_message = async {
                match select(pin!(commands.recv()), pin!(connection.output.next())).await {
                    Either::Left((command, _)) => Activity::Command(command),
                    Either::Right((message, _)) => Activity::Message(message),
                }
            };
            match select(&mut closing, pin!(command_or_message)).await {
                Either::Left((immediate, _)) => break immediate.unwrap_or(false),
                Either::Right((activity, _)) => activity,
            }
        };
        match activity {
            Activity::Command(None) => break false,
            Activity::Command(Some(Command::Prompt(parts))) if !turn_active => {
                turn_active = true;
                let prompt =
                    wire::user_turn(session_id.as_deref().or(config.resume.as_deref()), parts);
                if connection.send(prompt).await.is_err() {
                    report_exit(
                        &events,
                        config.resume.is_some() && session_id.is_none(),
                        true,
                    );
                    break true;
                }
            }
            Activity::Command(Some(Command::Decide(id, decision))) => drop((id, decision)),
            Activity::Command(_) => {}
            Activity::Message(Ok(Some(message))) => match message {
                Message::Event(event) => {
                    match &event {
                        AgentEvent::SessionReady { session_id: id, .. } => {
                            session_id = Some(id.clone())
                        }
                        AgentEvent::TurnEnd(end) => {
                            turn_active = false;
                            if let TurnEnd::Error(reason) = end
                                && config.resume.is_some()
                                && session_id.is_none()
                            {
                                let _ = events.send(AgentEvent::ResumeFailed(reason.clone()));
                                let _ = events.send(event);
                                break true;
                            }
                        }
                        _ => {}
                    }
                    let _ = events.send(event);
                }
                Message::Tool(tool) => {
                    let _ = events.send(tool.event());
                }
                Message::Permission(permission) => {
                    let _ = events.send(permission.event());
                }
                Message::ControlResponse { .. } => {}
            },
            Activity::Message(_) => {
                report_exit(
                    &events,
                    config.resume.is_some() && session_id.is_none(),
                    turn_active,
                );
                break false;
            }
        }
    };
    connection.close(immediate, &events).await
}

enum Activity {
    Command(Option<Command>),
    Message(io::Result<Option<Message>>),
}

fn id_from_ready(event: AgentEvent) -> Option<String> {
    match event {
        AgentEvent::SessionReady { session_id, .. } => Some(session_id),
        _ => None,
    }
}

fn report_start_failure(events: &Events, resuming: bool, reason: String) {
    if resuming {
        let _ = events.send(AgentEvent::ResumeFailed(reason.clone()));
    }
    let _ = events.send(AgentEvent::ProtocolError(reason));
}

fn report_exit(events: &Events, resuming: bool, turn_active: bool) {
    let reason = wire::error_with_hint("Claude Code exited before finishing.");
    if resuming {
        let _ = events.send(AgentEvent::ResumeFailed(reason.clone()));
    }
    if turn_active {
        let _ = events.send(AgentEvent::TurnEnd(TurnEnd::Error(reason)));
    }
}

struct Connection {
    process: AgentProcess,
    stdin: Option<Sender>,
    output: Output,
}

impl Connection {
    fn spawn(config: &Config) -> Result<Self, SpawnError> {
        let mut process = AgentProcess::spawn(
            &config.root,
            &config.trust_directory,
            &config.executable,
            launch_args(config.permission_mode, config.resume.as_deref()),
            &config.path,
        )?;
        let stdin = process.stdin.take();
        let stdout = process.stdout.take().expect("piped agent stdout");
        Ok(Self {
            process,
            stdin,
            output: Output {
                stdout,
                splitter: LineSplitter::default(),
                decoder: Decoder::default(),
                pending: VecDeque::new(),
            },
        })
    }

    async fn send(&mut self, message: Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        self.stdin
            .as_mut()
            .expect("piped agent stdin")
            .write_all(&bytes)
            .await
    }

    async fn initialize(&mut self) -> Result<Option<AgentEvent>, String> {
        self.send(wire::initialize(INITIALIZE_ID))
            .await
            .map_err(|_| wire::error_with_hint("Could not initialize Claude Code."))?;
        let mut ready = None;
        loop {
            match self.output.next().await {
                Ok(Some(Message::ControlResponse {
                    request_id,
                    success,
                })) if request_id == INITIALIZE_ID => {
                    return if success {
                        Ok(ready)
                    } else {
                        Err(wire::error_with_hint(
                            "Claude Code rejected initialization.",
                        ))
                    };
                }
                Ok(Some(Message::Event(event @ AgentEvent::SessionReady { .. }))) => {
                    ready = Some(event)
                }
                Ok(Some(Message::Event(AgentEvent::TurnEnd(TurnEnd::Error(reason))))) => {
                    return Err(reason);
                }
                Ok(Some(_)) => {}
                _ => {
                    return Err(wire::error_with_hint(
                        "Claude Code exited during initialization.",
                    ));
                }
            }
        }
    }

    async fn close(&mut self, immediate: bool, events: &Events) -> Option<ExitStatus> {
        self.stdin.take();
        let status = if immediate {
            self.process.shutdown_now().await.ok()
        } else {
            self.process.shutdown().await.ok()
        };
        let _ = events.send(AgentEvent::Exited {
            status,
            stderr_tail: self.process.stderr_tail(),
        });
        status
    }
}

struct Output {
    stdout: Receiver,
    splitter: LineSplitter,
    decoder: Decoder,
    pending: VecDeque<Message>,
}

impl Output {
    async fn next(&mut self) -> io::Result<Option<Message>> {
        let mut buffer = [0; 8192];
        loop {
            if let Some(message) = self.pending.pop_front() {
                return Ok(Some(message));
            }
            let count = self.stdout.read(&mut buffer).await?;
            let decode = |record| {
                if let Record::Json(line) = record {
                    self.decoder
                        .decode(&line, |message| self.pending.push_back(message));
                }
            };
            if count == 0 {
                std::mem::take(&mut self.splitter)
                    .finish()
                    .into_iter()
                    .for_each(decode);
                return Ok(self.pending.pop_front());
            }
            self.splitter.push(&buffer[..count], decode);
        }
    }
}
