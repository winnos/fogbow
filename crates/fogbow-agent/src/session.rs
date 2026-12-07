//! Protocol-neutral session handle.

use std::{ffi::OsString, path::PathBuf, process::ExitStatus, sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

use crate::{
    acp, claude,
    event::{AgentEvent, Decision, PermissionMode, PromptPart},
    preset::Protocol,
    process::SpawnError,
};

pub struct Config {
    pub root: PathBuf,
    pub trust_directory: PathBuf,
    pub executable: PathBuf,
    pub path: OsString,
    pub protocol: Protocol,
    pub acp_args: Vec<OsString>,
    pub acp_fs_host: Option<Arc<dyn acp::FsHost>>,
    pub permission_mode: PermissionMode,
    pub resume: Option<String>,
    pub initialize_timeout: Duration,
    pub stop_timeout: Duration,
}

impl Config {
    pub fn new(
        root: PathBuf,
        trust_directory: PathBuf,
        executable: PathBuf,
        path: OsString,
    ) -> Self {
        Self {
            root,
            trust_directory,
            executable,
            path,
            protocol: Protocol::ClaudeStreamJson,
            acp_args: Vec::new(),
            acp_fs_host: None,
            permission_mode: PermissionMode::Ask,
            resume: None,
            initialize_timeout: Duration::from_secs(60),
            stop_timeout: Duration::from_secs(5),
        }
    }
}

pub struct Session {
    commands: mpsc::UnboundedSender<Command>,
    shutdown: oneshot::Sender<bool>,
    task: JoinHandle<Option<ExitStatus>>,
}

pub(super) enum Command {
    Prompt(Vec<PromptPart>),
    Interrupt,
    Decide(String, Decision),
}

pub fn start(config: Config) -> Result<(Session, mpsc::UnboundedReceiver<AgentEvent>), SpawnError> {
    let (commands, pending) = mpsc::unbounded_channel();
    let (events, receiver) = mpsc::unbounded_channel();
    let (shutdown, closing) = oneshot::channel();
    let task = match config.protocol {
        Protocol::ClaudeStreamJson => claude::session::start(config, pending, closing, events)?,
        Protocol::Acp => acp::client::start(config, pending, closing, events)?,
    };
    Ok((
        Session {
            commands,
            shutdown,
            task,
        },
        receiver,
    ))
}

impl Session {
    /// Returns whether the session accepted the command for delivery.
    pub fn prompt(&self, parts: Vec<PromptPart>) -> bool {
        self.commands.send(Command::Prompt(parts)).is_ok()
    }

    pub fn interrupt(&self) -> bool {
        self.commands.send(Command::Interrupt).is_ok()
    }

    pub fn decide(&self, request_id: impl Into<String>, decision: Decision) -> bool {
        self.commands
            .send(Command::Decide(request_id.into(), decision))
            .is_ok()
    }

    pub async fn shutdown(self) -> Option<ExitStatus> {
        self.close(false).await
    }

    pub async fn shutdown_now(self) -> Option<ExitStatus> {
        self.close(true).await
    }

    async fn close(self, immediate: bool) -> Option<ExitStatus> {
        let _ = self.shutdown.send(immediate);
        self.task.await.ok().flatten()
    }
}
