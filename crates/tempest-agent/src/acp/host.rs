use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempest_lsp::rpc::{Responder, ResponseError, Router};
use tempest_project::atomic::WriteOutcome;
use tokio::sync::mpsc;

use crate::{
    claude::edit::file_text,
    event::{AgentEvent, Decision, PermissionMode, ProposedEdit, ToolKind},
    session::Config,
};

use super::{
    paths::{Refusal, confine},
    types::{self, Tool},
};

type Reply = Result<Value, ResponseError>;
type Events = mpsc::UnboundedSender<AgentEvent>;

/// File access supplied by the editor. Paths are absolute and checked against the
/// canonical project root. Implementations can refuse operations, including dirty writes.
pub trait FsHost: Send + Sync {
    /// Returns `None` for a missing file.
    fn read_text<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Result<Option<String>, Refusal>>;
    /// Check editor state before offering or committing a write.
    fn check_write<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Result<(), Refusal>>;
    /// Write only if the disk still matches `before`. A missing base requires a new file.
    fn write_text<'a>(
        &'a self,
        path: &'a Path,
        content: &'a str,
        before: Option<&'a str>,
    ) -> BoxFuture<'a, Result<WriteOutcome, Refusal>>;
}

struct Target {
    original: PathBuf,
    canonical: PathBuf,
}

impl Target {
    fn new(root: &Path, path: PathBuf) -> Result<Self, ResponseError> {
        let canonical = confine(root, &path).map_err(|refusal| {
            error(if path.is_absolute() { -32002 } else { -32602 }, refusal.0)
        })?;
        Ok(Self {
            original: path,
            canonical,
        })
    }

    fn recheck(&self, root: &Path) -> Result<(), ResponseError> {
        if confine(root, &self.original).ok().as_ref() == Some(&self.canonical) {
            Ok(())
        } else {
            Err(error(
                -32002,
                "The file path changed or is outside this project.",
            ))
        }
    }
}

pub(super) struct PeerRequest {
    method: Method,
    params: Value,
    reply: Responder,
}

pub(super) enum Incoming {
    Update(Value),
    Request(Box<PeerRequest>),
}

#[derive(Clone, Copy)]
enum Method {
    Permission,
    Read,
    Write,
}

pub(super) fn register(router: &Router) -> mpsc::UnboundedReceiver<Incoming> {
    let (sender, receiver) = mpsc::unbounded_channel();
    let updates = sender.clone();
    router.register_notification_handler("session/update", move |params| {
        let _ = updates.send(Incoming::Update(params));
    });
    for (name, method) in [
        ("session/request_permission", Method::Permission),
        ("fs/read_text_file", Method::Read),
        ("fs/write_text_file", Method::Write),
    ] {
        let sender = sender.clone();
        router.register_deferred_request_handler(name, cancelled(method), move |params, reply| {
            let _ = sender.send(Incoming::Request(Box::new(PeerRequest {
                method,
                params,
                reply,
            })));
        });
    }
    receiver
}

impl PeerRequest {
    pub(super) fn cancel(self) {
        self.reply.respond(cancelled(self.method));
    }

    pub(super) async fn outside_turn(self, config: &Config, session: Option<&str>) {
        if matches!(self.method, Method::Read) && session.is_some() {
            let result = self
                .check_session(session)
                .and_then(|()| parse(self.params));
            let result = match result {
                Ok(request) => read(config, request).await,
                Err(error) => Err(error),
            };
            self.reply.respond(result);
        } else {
            self.cancel();
        }
    }

    fn check_session(&self, session: Option<&str>) -> Result<(), ResponseError> {
        if session.is_some() && self.params["sessionId"].as_str() == session {
            Ok(())
        } else {
            Err(error(-32602, "Invalid ACP session id."))
        }
    }
}

#[derive(Default)]
pub(super) struct TurnHost {
    pending: HashMap<String, Pending>,
    accepted: HashMap<(PathBuf, [u8; 32]), Option<[u8; 32]>>,
    asked: HashSet<String>,
    held_paths: HashSet<PathBuf>,
}

enum Pending {
    Permission {
        reply: Responder,
        allow: String,
        reject: Option<String>,
        approvals: Vec<(Target, ProposedEdit)>,
        edit_request: bool,
    },
    Write {
        reply: Responder,
        target: Target,
        content: String,
        before: Option<String>,
    },
}

impl TurnHost {
    pub(super) async fn request(
        &mut self,
        peer: PeerRequest,
        session: &str,
        config: &Config,
        counter: &mut u64,
        events: &Events,
    ) {
        if let Err(error) = peer.check_session(Some(session)) {
            peer.reply.respond(Err(error));
            return;
        }
        let PeerRequest {
            method,
            params,
            reply,
        } = peer;
        match method {
            Method::Permission => match parse(params) {
                Ok(permission) => self.permission(permission, reply, config, counter, events),
                Err(error) => reply.respond(Err(error)),
            },
            Method::Read => {
                let result = match parse(params) {
                    Ok(request) => read(config, request).await,
                    Err(error) => Err(error),
                };
                reply.respond(result);
            }
            Method::Write => match parse(params) {
                Ok(request) => self.write(request, reply, config, counter, events).await,
                Err(error) => reply.respond(Err(error)),
            },
        }
    }

    fn permission(
        &mut self,
        permission: Permission,
        reply: Responder,
        config: &Config,
        counter: &mut u64,
        events: &Events,
    ) {
        let Permission {
            tool_call: tool,
            options,
        } = permission;
        let reject = options
            .iter()
            .find(|option| option.kind == OptionKind::RejectOnce)
            .map(|option| option.option_id.as_str());
        self.asked.insert(tool.tool_call_id.clone());
        let kind = tool.kind.map(ToolKind::from).unwrap_or(ToolKind::Other);
        let content = tool.content.as_deref().unwrap_or_default();
        let edit_request = kind == ToolKind::Edit || types::tool_edit(content).is_some();
        let path = if edit_request {
            if let Some(outside) = tool
                .paths()
                .find(|path| confine(&config.root, path).is_err())
            {
                reply.respond(Ok(selected(reject)));
                let request_id = request_id(counter);
                let _ = events.send(AgentEvent::PermissionRequest {
                    request_id: request_id.clone(),
                    tool: kind,
                    title: "Edit refused".into(),
                    detail: Some(format!(
                        "{} — outside this project — refused",
                        config.root.join(outside).display()
                    )),
                    edit: None,
                });
                let _ = events.send(AgentEvent::EditDecision {
                    request_id,
                    decision: deny("outside this project — refused"),
                });
                return;
            }
            tool.paths().next()
        } else {
            None
        };
        let target = match path
            .map(|path| Target::new(&config.root, path.into()))
            .transpose()
        {
            Ok(target) => target,
            Err(_) => {
                reply.respond(Ok(selected(reject)));
                return;
            }
        };
        let title = tool
            .title
            .as_deref()
            .unwrap_or("Tool permission")
            .to_owned();
        if kind == ToolKind::Edit && target.is_none() {
            reply.respond(Ok(selected(reject)));
            return;
        }
        let detail = target
            .as_ref()
            .map(|target| {
                relative(&config.root, &target.canonical)
                    .display()
                    .to_string()
            })
            .or_else(|| tool.input_detail());
        let approvals: Result<Vec<_>, ResponseError> = types::tool_edits(content)
            .map(|(path, _, new)| {
                let target = Target::new(&config.root, path.into())?;
                let edit = ProposedEdit {
                    path: relative(&config.root, &target.canonical),
                    old_text: disk_text(&config.root, &target)?,
                    new_text: new.into(),
                };
                Ok((target, edit))
            })
            .collect();
        let Ok(approvals) = approvals else {
            reply.respond(Ok(selected(reject)));
            return;
        };
        let mut edits: Vec<_> = approvals.iter().map(|(_, edit)| edit.clone()).collect();
        let offer = |request_id, detail| {
            if edits.len() > 1 {
                AgentEvent::MultiEditPermission {
                    request_id,
                    title,
                    detail,
                    edits,
                }
            } else {
                AgentEvent::PermissionRequest {
                    request_id,
                    tool: kind,
                    title,
                    detail,
                    edit: edits.pop(),
                }
            }
        };
        let Some(allow) = options
            .iter()
            .find(|option| option.kind == OptionKind::AllowOnce)
            .map(|option| option.option_id.as_str())
        else {
            reply.respond(Ok(selected(reject)));
            let id = request_id(counter);
            let _ = events.send(offer(
                id.clone(),
                Some("The ACP agent offered no one-time approval.".into()),
            ));
            let _ = events.send(AgentEvent::PermissionCancelled { request_id: id });
            return;
        };
        if config.permission_mode == PermissionMode::FullAccess {
            reply.respond(Ok(selected(Some(allow))));
            return;
        }
        let id = request_id(counter);
        self.pending.insert(
            id.clone(),
            Pending::Permission {
                reply,
                allow: allow.into(),
                reject: reject.map(str::to_owned),
                approvals,
                edit_request,
            },
        );
        let _ = events.send(offer(id, detail));
    }

    async fn write(
        &mut self,
        request: WriteFile,
        reply: Responder,
        config: &Config,
        counter: &mut u64,
        events: &Events,
    ) {
        let (target, host) = match file_access(config, request.path) {
            Ok(access) => access,
            Err(error) => {
                reply.respond(Err(error));
                return;
            }
        };
        let full_access = config.permission_mode == PermissionMode::FullAccess;
        let approval = self
            .accepted
            .remove(&(target.canonical.clone(), hash(&request.content)));
        if let Err(refusal) = host.check_write(&target.canonical).await {
            reply.respond(Err(error(-32603, refusal.0)));
            return;
        }
        let old_text = match disk_text(&config.root, &target) {
            Ok(text) => text,
            Err(refusal) => {
                reply.respond(Err(refusal));
                return;
            }
        };
        if full_access || approval.is_some_and(|base| base == text_hash(old_text.as_deref())) {
            let result = write(
                config,
                &target,
                &request.content,
                old_text.as_deref(),
                events,
            )
            .await;
            if result.is_ok() {
                self.held_paths.insert(target.canonical.clone());
                if full_access {
                    let _ = events.send(AgentEvent::AppliedEdit {
                        id: request_id(counter),
                        title: "Applied edit".into(),
                        edit: Some(ProposedEdit {
                            path: relative(&config.root, &target.canonical),
                            old_text,
                            new_text: request.content,
                        }),
                    });
                }
            }
            reply.respond(result);
            return;
        }
        let id = request_id(counter);
        let edit = ProposedEdit {
            path: relative(&config.root, &target.canonical),
            old_text: old_text.clone(),
            new_text: request.content.clone(),
        };
        self.held_paths.insert(target.canonical.clone());
        self.pending.insert(
            id.clone(),
            Pending::Write {
                reply,
                target,
                content: request.content,
                before: old_text,
            },
        );
        let _ = events.send(AgentEvent::WriteRequest {
            request_id: id,
            edit,
        });
    }

    pub(super) async fn decide(
        &mut self,
        id: &str,
        decision: Decision,
        config: &Config,
        events: &Events,
    ) {
        match self.pending.remove(id) {
            Some(Pending::Permission {
                reply,
                allow,
                reject,
                approvals,
                edit_request,
            }) => {
                let decision = if decision == Decision::Allow && edit_request {
                    self.accept_edits(config, approvals).await
                } else {
                    decision
                };
                if edit_request {
                    let _ = events.send(AgentEvent::EditDecision {
                        request_id: id.into(),
                        decision: decision.clone(),
                    });
                }
                reply.respond(Ok(selected(if decision == Decision::Allow {
                    Some(&allow)
                } else {
                    reject.as_deref()
                })));
            }
            Some(Pending::Write {
                reply,
                target,
                content,
                before,
            }) => {
                let result = if decision == Decision::Allow {
                    write(config, &target, &content, before.as_deref(), events).await
                } else {
                    Err(error(-32603, "The user rejected this write."))
                };
                let decision = match &result {
                    Ok(_) => Decision::Allow,
                    Err(reason) if decision == Decision::Allow => deny(&reason.message),
                    Err(_) => decision,
                };
                let _ = events.send(AgentEvent::EditDecision {
                    request_id: id.into(),
                    decision,
                });
                reply.respond(result);
            }
            None => {}
        }
    }

    async fn accept_edits(
        &mut self,
        config: &Config,
        approvals: Vec<(Target, ProposedEdit)>,
    ) -> Decision {
        if approvals.is_empty() {
            return deny("The edit has no file diff to review.");
        }
        let Some(host) = config.acp_fs_host.as_deref() else {
            return deny("File access is unavailable for this ACP session.");
        };
        let mut accepted = Vec::with_capacity(approvals.len());
        for (target, edit) in approvals {
            if let Err(refusal) = host.check_write(&target.canonical).await {
                return deny(&refusal.0);
            }
            let base = text_hash(edit.old_text.as_deref());
            match disk_text(&config.root, &target) {
                Ok(text) if text_hash(text.as_deref()) == base => {
                    accepted.push(((target.canonical, hash(&edit.new_text)), base));
                }
                Ok(_) => return deny(STALE_WRITE),
                Err(error) => return deny(&error.message),
            }
        }
        self.accepted.extend(accepted);
        Decision::Allow
    }

    pub(super) fn cancel(&mut self, events: &Events) {
        self.accepted.clear();
        for (id, pending) in self.pending.drain() {
            match pending {
                Pending::Permission { reply, .. } => reply.respond(cancelled(Method::Permission)),
                Pending::Write { reply, .. } => reply.respond(cancelled(Method::Write)),
            }
            let _ = events.send(AgentEvent::PermissionCancelled { request_id: id });
        }
    }

    pub(super) fn saw_approval(&mut self, tool_id: &str, path: Option<&Path>, ask: bool) -> bool {
        let held = path.is_some_and(|path| self.held_paths.remove(path));
        (self.asked.remove(tool_id) && ask) || held
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Permission {
    tool_call: Tool,
    options: Vec<PermissionOption>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionOption {
    option_id: String,
    kind: OptionKind,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum OptionKind {
    AllowOnce,
    RejectOnce,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct ReadFile {
    path: PathBuf,
    line: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct WriteFile {
    path: PathBuf,
    content: String,
}

fn request_id(counter: &mut u64) -> String {
    *counter += 1;
    format!("acp-{}", *counter)
}

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, ResponseError> {
    serde_json::from_value(params).map_err(|_| error(-32602, "Invalid ACP request parameters."))
}

fn hash(content: &str) -> [u8; 32] {
    Sha256::digest(content.as_bytes()).into()
}

fn text_hash(content: Option<&str>) -> Option<[u8; 32]> {
    content.map(hash)
}

const STALE_WRITE: &str = "The file changed on disk. Ask the agent to propose the edit again.";

fn deny(message: &str) -> Decision {
    Decision::Deny {
        message: message.into(),
    }
}

fn disk_text(root: &Path, target: &Target) -> Result<Option<String>, ResponseError> {
    target.recheck(root)?;
    file_text(&target.canonical).map_err(|_| error(-32002, "Could not read the edit target."))
}

fn relative(root: &Path, canonical: &Path) -> PathBuf {
    canonical.strip_prefix(root).unwrap_or(canonical).to_owned()
}

fn file_access(config: &Config, path: PathBuf) -> Result<(Target, &dyn FsHost), ResponseError> {
    let target = Target::new(&config.root, path)?;
    let host = config
        .acp_fs_host
        .as_deref()
        .ok_or_else(|| error(-32002, "File access is unavailable for this ACP session."))?;
    Ok((target, host))
}

async fn read(config: &Config, request: ReadFile) -> Reply {
    let (target, host) = file_access(config, request.path)?;
    let start = request
        .line
        .unwrap_or(1)
        .checked_sub(1)
        .ok_or_else(|| error(-32602, "ACP file line numbers start at one."))?;
    let content = host
        .read_text(&target.canonical)
        .await
        .map_err(|refusal| error(-32002, refusal.0))?
        .ok_or_else(|| error(-32002, "The file was not found."))?;
    let content = if start == 0 && request.limit.is_none() {
        content
    } else {
        let lines = content.split_inclusive('\n').skip(start);
        match request.limit {
            Some(limit) => lines.take(limit).collect::<String>(),
            None => lines.collect::<String>(),
        }
    };
    Ok(json!({"content": content}))
}

async fn write(
    config: &Config,
    target: &Target,
    content: &str,
    before: Option<&str>,
    events: &Events,
) -> Reply {
    let host = config
        .acp_fs_host
        .as_deref()
        .ok_or_else(|| error(-32002, "File access is unavailable for this ACP session."))?;
    let current = disk_text(&config.root, target)?;
    if text_hash(current.as_deref()) != text_hash(before) {
        return Err(error(-32603, STALE_WRITE));
    }
    let outcome = host
        .write_text(&target.canonical, content, before)
        .await
        .map_err(|refusal| error(-32603, refusal.0))?;
    if matches!(outcome, WriteOutcome::DirectorySyncFailed(_)) {
        let _ = events.send(AgentEvent::FileWriteWarning(relative(
            &config.root,
            &target.canonical,
        )));
    }
    Ok(json!({}))
}

fn error(code: i64, message: impl Into<String>) -> ResponseError {
    ResponseError {
        code,
        message: message.into(),
        data: None,
    }
}

fn selected(id: Option<&str>) -> Value {
    match id {
        Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}

fn cancelled(method: Method) -> Reply {
    match method {
        Method::Permission => Ok(selected(None)),
        _ => Err(error(-32800, "The ACP request was cancelled.")),
    }
}
