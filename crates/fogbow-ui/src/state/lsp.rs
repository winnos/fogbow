//! Session commands own snapshots; all I/O and serialization runs on its runtime thread.
use fogbow_lsp::rpc::{Direction, Error, Responder, ResponseError};
use fogbow_lsp::sync::{Position, Range};
use fogbow_lsp::{
    code_action, diagnostics::Diagnostic, file_ops, rename, workspace_edit::WorkspaceEdit,
};
use fogbow_lsp::{
    completion, highlight, hover,
    lifecycle::{Connection, Encoding, Event as ServerEvent, Options, Server, ServerId, State},
    locations,
    progress::Progress,
    rpc::{TraceRecord, TraceSink},
    signature,
    sync::{Documents, uri_to_key},
    web::ServerKind,
};
use fogbow_project::DocumentKey;
use fogbow_text::{AppliedTransaction, Buffer};
use futures::{
    FutureExt,
    future::{Either, select},
    stream::{self, StreamExt},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::watch;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

pub enum Command {
    Open {
        key: DocumentKey,
        language: String,
        buffer: Buffer,
        version: u64,
    },
    Change {
        key: DocumentKey,
        records: Vec<AppliedTransaction>,
        version: u64,
    },
    Definition {
        key: DocumentKey,
        byte: usize,
        version: u64,
        generation: u64,
        reply: oneshot::Sender<Result<Option<DefinitionTarget>, fogbow_lsp::rpc::Error>>,
    },
    Request {
        key: Option<DocumentKey>,
        version: u64,
        generation: u64,
        query: Query,
        reply: oneshot::Sender<Result<Answer, fogbow_lsp::rpc::Error>>,
    },
    Save(DocumentKey),
    Close(DocumentKey),
    Trace(String),
    Configure(fogbow_lsp::inlay_hints::Preferences),
    Style {
        key: DocumentKey,
        style: Arc<fogbow_lsp::configuration::Style>,
    },
    WatchedFiles(Vec<serde_json::Value>),
    ConfigureWeb(serde_json::Value),
    Resync {
        key: DocumentKey,
        buffer: Buffer,
        version: u64,
    },
    Notify {
        method: &'static str,
        params: Value,
        generation: u64,
    },
}
#[derive(Clone, Debug)]
pub struct DefinitionTarget {
    pub key: DocumentKey,
    pub position: fogbow_lsp::sync::Position,
    pub encoding: Encoding,
}
/// A definition target with the end of the range the server answered.
#[derive(Clone, Debug)]
pub struct Definition {
    pub target: DefinitionTarget,
    pub end: fogbow_lsp::sync::Position,
}
#[derive(Clone, Debug)]
pub struct UsageTarget {
    pub key: DocumentKey,
    pub range: fogbow_lsp::sync::Range,
    pub encoding: Encoding,
}

pub use fogbow_lsp::references::REFERENCE_LIMIT as USAGE_LIMIT;
pub(crate) const LANGUAGE_REQUEST_TIMEOUT: &str = "Language request timed out";
pub(crate) const REFACTOR_PREVIEW_WAITING: &str = "A refactoring preview is waiting";
const FOLLOWUP_EDIT_LIMIT: &str = "Only one follow-up edit is supported per command";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemIdentity {
    pub list: u64,
    pub index: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MainEdit {
    Default { invalid: bool },
    Range(std::ops::Range<usize>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdditionalReason {
    InvalidRange,
    Overlap,
    MainConflict,
    Bounds,
    Stale,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Additional {
    Valid(Vec<(std::ops::Range<usize>, String)>),
    Rejected(AdditionalReason),
}
#[derive(Clone, Debug)]
pub struct ItemPayload {
    pub label: String,
    pub label_detail: Option<String>,
    pub label_description: Option<String>,
    pub kind: u32,
    pub detail: Option<String>,
    pub documentation: Option<hover::Markup>,
    pub deprecated: bool,
    pub preselect: bool,
    pub sort_text: Option<String>,
    pub filter_text: String,
    pub insert: String,
    pub snippet: bool,
    pub edit_text: Option<String>,
    pub raw: Arc<serde_json::Value>,
}
#[derive(Clone, Debug)]
pub struct ItemRanges {
    pub version: u64,
    pub main: MainEdit,
    pub additional: Additional,
}
#[derive(Clone, Debug)]
pub struct ItemAnswer {
    pub payload: ItemPayload,
    pub ranges: ItemRanges,
}
#[derive(Clone, Debug)]
pub struct CompletionAnswer {
    pub version: u64,
    pub items: Vec<ItemAnswer>,
    pub incomplete: bool,
    pub truncated: bool,
}
impl CompletionAnswer {
    pub const LIMIT: usize = 20_000;
    pub const PAYLOAD_LIMIT: usize = 8 * 1024 * 1024;
}
#[derive(Clone, Debug)]
pub struct ResolvedAnswer {
    pub version: u64,
    pub identity: ItemIdentity,
    pub text: Option<(String, bool)>,
    pub detail: Option<String>,
    pub documentation: Option<hover::Markup>,
    pub edit_text: Option<String>,
    pub edit_range: Option<std::ops::Range<usize>>,
    pub additional: Additional,
}

struct EditConverter<'a> {
    buffer: &'a Buffer,
    encoding: Encoding,
    boundaries: HashMap<usize, Vec<usize>>,
}
impl<'a> EditConverter<'a> {
    fn new(buffer: &'a Buffer, encoding: Encoding) -> Self {
        Self {
            buffer,
            encoding,
            boundaries: HashMap::new(),
        }
    }
    fn point(&mut self, point: fogbow_lsp::sync::Position) -> Option<usize> {
        use unicode_segmentation::UnicodeSegmentation;
        let line = self.buffer.line(point.line)?;
        let byte = self.encoding.byte(self.buffer, point);
        if self.encoding.position(self.buffer, byte) != point {
            return None;
        }
        let start = self.buffer.line_to_byte(point.line);
        let boundaries = self.boundaries.entry(point.line).or_insert_with(|| {
            let text = line.to_string();
            text.grapheme_indices(true)
                .map(|(i, _)| start + i)
                .chain(std::iter::once(start + text.len()))
                .collect()
        });
        boundaries.binary_search(&byte).ok().map(|_| byte)
    }
    fn range(&mut self, range: fogbow_lsp::sync::Range) -> Option<std::ops::Range<usize>> {
        let start = self.point(range.start)?;
        let end = self.point(range.end)?;
        (start <= end).then_some(start..end)
    }
    fn additional(
        &mut self,
        edits: Vec<(fogbow_lsp::sync::Range, String)>,
        main: Option<&std::ops::Range<usize>>,
    ) -> Additional {
        if edits.len() > 64 || edits.iter().map(|(_, text)| text.len()).sum::<usize>() > 65_536 {
            return Additional::Rejected(AdditionalReason::Bounds);
        }
        let mut converted = Vec::with_capacity(edits.len());
        for (range, text) in edits {
            let Some(range) = self.range(range) else {
                return Additional::Rejected(AdditionalReason::InvalidRange);
            };
            if main.is_some_and(|main| edits_conflict(&range, main)) {
                return Additional::Rejected(AdditionalReason::MainConflict);
            }
            if converted
                .iter()
                .any(|(other, _)| edits_conflict(&range, other))
            {
                return Additional::Rejected(AdditionalReason::Overlap);
            }
            converted.push((range, text));
        }
        Additional::Valid(converted)
    }
}
/// Insertions conflict at either endpoint; nonempty adjacent replacements do not.
pub fn edits_conflict(a: &std::ops::Range<usize>, b: &std::ops::Range<usize>) -> bool {
    if a.is_empty() || b.is_empty() {
        a.start <= b.end && b.start <= a.end
    } else {
        a.start < b.end && b.start < a.end
    }
}
fn cut(text: &mut String, limit: usize) {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}
fn cut_optional(text: &mut Option<String>, limit: usize) {
    if let Some(text) = text {
        cut(text, limit);
    }
}
fn bound_display(item: &mut completion::Item) {
    cut(&mut item.label, 512);
    cut_optional(&mut item.filter_text, 512);
    cut_optional(&mut item.label_detail, 512);
    cut_optional(&mut item.label_description, 512);
    cut_optional(&mut item.detail, 4096);
    if let Some(doc) = &mut item.documentation {
        cut(&mut doc.text, super::markdown::INPUT_LIMIT);
    }
}
fn convert_completion(
    buffer: &Buffer,
    encoding: Encoding,
    version: u64,
    byte: usize,
    list: completion::List,
) -> CompletionAnswer {
    let mut converter = EditConverter::new(buffer, encoding);
    let mut answer = CompletionAnswer {
        version,
        items: Vec::new(),
        incomplete: list.incomplete,
        truncated: false,
    };
    let mut budget = 0;
    let mut dropped = false;
    for mut item in list.items {
        if answer.items.len() == CompletionAnswer::LIMIT {
            answer.truncated = true;
            break;
        }
        if item.insert.len() > 65_536
            || item
                .edit
                .as_ref()
                .is_some_and(|(_, text)| text.len() > 65_536)
        {
            dropped = true;
            answer.truncated = true;
            continue;
        }
        bound_display(&mut item);
        let main = item.edit.as_ref().and_then(|(range, _)| {
            (range.start.line == range.end.line)
                .then(|| converter.range(*range))
                .flatten()
                .filter(|range| range.start <= byte && byte <= range.end)
        });
        let additional = converter.additional(item.additional, main.as_ref());
        let payload = ItemPayload {
            filter_text: item.filter_text.unwrap_or_else(|| item.label.clone()),
            label: item.label,
            label_detail: item.label_detail,
            label_description: item.label_description,
            kind: item.kind,
            detail: item.detail,
            documentation: item.documentation,
            deprecated: item.deprecated,
            preselect: item.preselect,
            sort_text: item.sort_text,
            insert: item.insert,
            snippet: item.snippet,
            edit_text: item.edit.as_ref().map(|(_, text)| text.clone()),
            raw: item.raw,
        };
        let size = payload.label.len()
            + payload.filter_text.len()
            + payload.insert.len()
            + payload.sort_text.as_ref().map_or(0, String::len)
            + [
                &payload.label_detail,
                &payload.label_description,
                &payload.detail,
                &payload.edit_text,
            ]
            .into_iter()
            .map(|s| s.as_ref().map_or(0, String::len))
            .sum::<usize>()
            + payload
                .documentation
                .as_ref()
                .map_or(0, |doc| doc.text.len())
            + match &additional {
                Additional::Valid(edits) => edits.iter().map(|(_, text)| text.len()).sum(),
                _ => 0,
            };
        if budget + size > CompletionAnswer::PAYLOAD_LIMIT {
            answer.truncated = true;
            break;
        }
        budget += size;
        answer.items.push(ItemAnswer {
            payload,
            ranges: ItemRanges {
                version,
                main: main.map(MainEdit::Range).unwrap_or(MainEdit::Default {
                    invalid: item.edit.is_some(),
                }),
                additional,
            },
        });
    }
    if dropped {
        eprintln!("fogbow-lsp-failed: completion insertion exceeds the payload bound");
    }
    answer
}
fn convert_resolved(
    buffer: &Buffer,
    encoding: Encoding,
    version: u64,
    identity: ItemIdentity,
    mut item: completion::Item,
) -> ResolvedAnswer {
    bound_display(&mut item);
    let mut converter = EditConverter::new(buffer, encoding);
    let edit_range = item
        .edit
        .as_ref()
        .and_then(|(range, _)| converter.range(*range));
    let edit_text = item
        .edit
        .map(|(_, text)| text)
        .filter(|text| text.len() <= 65_536);
    let text = item
        .raw
        .get("insertText")
        .and_then(|_| (item.insert.len() <= 65_536).then_some((item.insert, item.snippet)));
    let additional = converter.additional(item.additional, edit_range.as_ref());
    ResolvedAnswer {
        version,
        identity,
        text,
        detail: item.detail,
        documentation: item.documentation,
        edit_text,
        edit_range,
        additional,
    }
}
pub enum Query {
    Completion {
        byte: usize,
        trigger: completion::Trigger,
    },
    Resolve {
        raw: Arc<serde_json::Value>,
        identity: ItemIdentity,
    },
    Locations {
        kind: locations::Kind,
        byte: usize,
    },
    Hover {
        byte: usize,
    },
    Signature {
        byte: usize,
        trigger: signature::Trigger,
        active: Option<Arc<signature::Help>>,
    },
    Highlights {
        byte: usize,
    },
    DocumentSymbols,
    WorkspaceSymbols {
        text: String,
    },
    References {
        byte: usize,
    },
    CodeActions {
        range: std::ops::Range<usize>,
        only: Vec<String>,
        trigger: code_action::Trigger,
    },
    Deliver {
        action: code_action::Action,
        purpose: code_action::Purpose,
    },
    ApplyAction {
        action: code_action::Action,
        owner_id: u64,
    },
    Followup {
        command: fogbow_lsp::command::Command,
        owner_id: u64,
    },
    PrepareRename {
        byte: usize,
    },
    Rename {
        byte: usize,
        new_name: String,
    },
    WillRenameFiles {
        renames: Vec<file_ops::FileRename>,
    },
    Formatting {
        range: Option<std::ops::Range<usize>>,
        options: fogbow_lsp::formatting::FormattingOptions,
    },
    PrepareCallHierarchy {
        byte: usize,
    },
    CallHierarchyCalls {
        item: Arc<Value>,
        direction: CallDirection,
    },
    InlayHints {
        range: std::ops::Range<usize>,
    },
    Definitions {
        byte: usize,
    },
    CodeFixes {
        range: std::ops::Range<usize>,
        codes: Vec<i64>,
    },
    OverrideDefinitions {
        path: PathBuf,
        position: fogbow_lsp::sync::Position,
    },
    SignatureSource {
        target: DefinitionTarget,
        operation: SignatureQuery,
    },
    TypeScriptProjectConfigured,
    SignatureCallDefinitions {
        callers: Vec<DefinitionTarget>,
        declaration: DefinitionTarget,
    },
    TsserverRequest {
        command: String,
        args: Value,
    },
}

pub enum SignatureQuery {
    References,
    Implementations,
    Rename { new_name: String },
}
#[derive(Debug)]
pub struct HoverAnswer {
    pub contents: Vec<hover::Markup>,
    pub range: Option<std::ops::Range<usize>>,
}
#[derive(Debug)]
pub struct SymbolNode {
    pub name: String,
    pub detail: Option<String>,
    pub kind: u32,
    pub deprecated: bool,
    pub range: std::ops::Range<usize>,
    pub selection: std::ops::Range<usize>,
    pub depth: u16,
}
#[derive(Debug)]
pub struct SymbolTarget {
    pub name: String,
    pub kind: u32,
    pub container: Option<String>,
    pub target: DefinitionTarget,
}
pub const CALL_LIMIT: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallDirection {
    Incoming,
    Outgoing,
}

#[derive(Clone, Debug)]
pub struct CallItem {
    pub name: String,
    pub detail: Option<String>,
    pub kind: u32,
    pub deprecated: bool,
    pub key: DocumentKey,
    pub range: Range,
    pub selection: Range,
    pub raw: Arc<Value>,
}

#[derive(Clone, Debug)]
pub struct Call {
    pub item: CallItem,
    /// Call sites are in the caller's file, which is the parent for outgoing calls.
    pub from_ranges: Vec<Range>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct InlayHint {
    pub byte: usize,
    pub label: String,
    pub kind: fogbow_lsp::inlay_hints::Kind,
    pub padding_left: bool,
    pub padding_right: bool,
}
#[derive(Debug)]
pub enum Answer {
    Completion(CompletionAnswer),
    Resolved(ResolvedAnswer),
    Locations(Vec<DefinitionTarget>),
    Hover(Option<HoverAnswer>),
    Signature(Option<signature::Help>),
    Highlights(Vec<(std::ops::Range<usize>, highlight::Kind)>),
    DocumentSymbols {
        nodes: Vec<SymbolNode>,
        truncated: bool,
    },
    WorkspaceSymbols {
        rows: Vec<SymbolTarget>,
        truncated: bool,
    },
    References {
        targets: Vec<UsageTarget>,
        capped: bool,
        answered: std::time::Instant,
    },
    Stale,
    CodeActions(Vec<code_action::Action>),
    Delivered(code_action::Delivered),
    PrepareRename(Option<rename::Prepared>),
    WorkspaceEdit {
        edit: Option<WorkspaceEdit>,
        encoding: Encoding,
    },
    TextEdits(Vec<fogbow_text::Change>),
    CallHierarchyItems {
        items: Vec<CallItem>,
        encoding: Encoding,
    },
    CallHierarchyCalls {
        calls: Vec<Call>,
        truncated: bool,
        encoding: Encoding,
    },
    InlayHints(Vec<InlayHint>),
    Definitions(Vec<Definition>),
    TypeScriptProjectConfigured(bool),
    SignatureCallDefinitions(Vec<bool>),
    Json(Value),
}
pub enum Event {
    State {
        server: ServerId,
        state: State,
        connection: Option<Connection>,
    },
    Progress(Progress),
    TypeScriptVersion {
        server: ServerId,
        version: String,
        source: String,
    },
    Synced {
        server: ServerId,
        key: DocumentKey,
        local: u64,
        protocol: i32,
    },
    Diagnostics {
        batch: fogbow_lsp::diagnostics::Batch,
        key: DocumentKey,
        local: u64,
        buffer: Buffer,
        encoding: Encoding,
    },
    TsdkWarning(String),
    Error(String),
    ApplyEdit {
        server: ServerId,
        generation: u64,
        encoding: Encoding,
        label: Option<String>,
        edit: WorkspaceEdit,
        responder: Responder,
        unsolicited: bool,
    },
    HeldApplyEdit {
        server: ServerId,
        encoding: Encoding,
        label: Option<String>,
        edit: WorkspaceEdit,
        responder: ApplyResponder,
        owner: ApplyOwner,
    },
    RenameRequest {
        server: ServerId,
        generation: u64,
        encoding: Encoding,
        uri: String,
        position: Position,
        responder: Responder,
    },
    InlayHintRefresh {
        server: ServerId,
        generation: u64,
    },
    Memory {
        server: ServerId,
        generation: u64,
        readout: super::server_memory::Readout,
    },
    OutOfMemory {
        server: ServerId,
        limit_mb: u32,
    },
    ServerNotification {
        server: ServerId,
        generation: u64,
        method: String,
        params: Value,
    },
    VueTypeScriptPlugin(bool),
}

/// Read once per app window. Never accesses the filesystem on the UI thread.
#[derive(Clone)]
pub struct Environment {
    pub path: OsString,
    pub log: Option<PathBuf>,
    pub memory_mb: u32,
    pub request_timeout: std::time::Duration,
    pub vue_typescript_plugin: bool,
    pub python: Option<fogbow_lsp::python::Configuration>,
    pub ruff_bin: Option<PathBuf>,
}
const LOG_ENV: &str = "FOGBOW_LSP_LOG";
const LEGACY_LOG_ENV: &str = "TEMPEST_LSP_LOG";

fn log_path(lookup: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    fogbow_project::legacy::env_or_legacy(lookup, LOG_ENV, LEGACY_LOG_ENV).map(PathBuf::from)
}

#[cfg(test)]
#[path = "legacy_lsp_env_tests.rs"]
mod legacy_lsp_env_tests;

impl Default for Environment {
    fn default() -> Self {
        Self {
            request_timeout: std::time::Duration::from_secs(10),
            vue_typescript_plugin: false,
            python: None,
            ruff_bin: None,
            path: std::env::var_os("PATH").unwrap_or_default(),
            log: log_path(|name| std::env::var_os(name)),
            memory_mb: fogbow_lsp::lifecycle::memory_override()
                .unwrap_or(super::server_memory::DEFAULT_MB),
        }
    }
}
pub struct Session {
    commands: mpsc::UnboundedSender<Command>,
    finished: oneshot::Receiver<()>,
    shutdown: oneshot::Sender<()>,
    vue_plugin_status: Option<Arc<std::sync::OnceLock<String>>>,
}

enum Launch {
    TypeScript(Option<PathBuf>),
    Web(fogbow_lsp::web::ServerKind),
    Vue(Arc<std::sync::OnceLock<String>>),
    Python,
    Rust(
        Option<crate::run_environment::Lookup>,
        fogbow_lsp::rust::Settings,
        bool,
    ),
}

impl Session {
    pub fn start(
        root: PathBuf,
        trusted: bool,
        environment: Environment,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        Self::start_with_tsdk(root, trusted, environment, None)
    }
    pub fn start_with_tsdk(
        root: PathBuf,
        trusted: bool,
        environment: Environment,
        tsdk: Option<PathBuf>,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        Self::spawn(root, trusted, environment, Launch::TypeScript(tsdk))
    }

    fn spawn(
        root: PathBuf,
        trusted: bool,
        environment: Environment,
        launch: Launch,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (commands, rx) = mpsc::unbounded_channel();
        let (events, incoming) = mpsc::unbounded_channel();
        let (done, finished) = oneshot::channel();
        let (shutdown, quit) = oneshot::channel();
        let vue_plugin_status = match &launch {
            Launch::Vue(status) => Some(status.clone()),
            _ => None,
        };
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match result {
                Ok(runtime) => {
                    runtime.block_on(run(root, trusted, environment, launch, rx, events, quit))
                }
                Err(error) => {
                    let _ = events.send(Event::Error(error.to_string()));
                }
            }
            let _ = done.send(());
        });
        (
            Self {
                commands,
                finished,
                shutdown,
                vue_plugin_status,
            },
            incoming,
        )
    }
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
    pub async fn shutdown(self) {
        drop(self.commands);
        let _ = self.shutdown.send(());
        let _ = self.finished.await;
    }

    pub(crate) fn start_web(
        kind: fogbow_lsp::web::ServerKind,
        root: PathBuf,
        trusted: bool,
        environment: Environment,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        if kind == fogbow_lsp::web::ServerKind::Vue {
            return Self::spawn(root, trusted, environment, Launch::Vue(Arc::default()));
        }
        if kind == fogbow_lsp::web::ServerKind::Python {
            return Self::spawn(root, trusted, environment, Launch::Python);
        }
        Self::spawn(root, trusted, environment, Launch::Web(kind))
    }

    pub(crate) fn start_rust(
        root: PathBuf,
        trusted: bool,
        environment: Environment,
        login_path: Option<crate::run_environment::Lookup>,
        settings: fogbow_lsp::rust::Settings,
        diagnostics: bool,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        Self::spawn(
            root,
            trusted,
            environment,
            Launch::Rust(login_path, settings, diagnostics),
        )
    }

    pub(crate) fn vue_plugin_status(&self) -> Option<&str> {
        self.vue_plugin_status.as_ref()?.get().map(String::as_str)
    }
}
fn trace(path: Option<PathBuf>) -> std::io::Result<Option<TraceSink>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let file = Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?,
    );
    Ok(Some(Arc::new(move |record| {
        let value = match record {
            TraceRecord::Message { direction, message } => {
                serde_json::json!({"direction":format!("{direction:?}"), "message":message})
            }
            TraceRecord::Stderr(text) => serde_json::json!({"stderr":text}),
            TraceRecord::Client(text) => serde_json::json!({"client":text}),
        };
        if let Err(error) = writeln!(file.lock().unwrap(), "{value}") {
            eprintln!("fogbow-lsp-log-failed: {error}");
        }
    })))
}
async fn run(
    root: PathBuf,
    trusted: bool,
    mut environment: Environment,
    launch: Launch,
    commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
    mut quit: oneshot::Receiver<()>,
) {
    let uri = match fogbow_lsp::sync::path_to_uri(&root) {
        Ok(uri) => uri,
        Err(error) => {
            let _ = events.send(Event::Error(error.to_string()));
            return;
        }
    };
    let typescript = matches!(&launch, Launch::TypeScript(_));
    let python = matches!(&launch, Launch::Python);
    let kind = match &launch {
        Launch::TypeScript(_) => None,
        Launch::Web(kind) => Some(*kind),
        Launch::Vue(_) => Some(ServerKind::Vue),
        Launch::Python => Some(ServerKind::Python),
        Launch::Rust(..) => Some(ServerKind::Rust),
    };
    let (discovery, mut options, warning) = match launch {
        Launch::Web(kind @ fogbow_lsp::web::ServerKind::Ruff) => {
            let discovery = fogbow_lsp::python::discover_ruff(
                &root,
                environment.ruff_bin.as_deref(),
                trusted,
                &environment.path,
            );
            (
                discovery,
                fogbow_lsp::web::options(kind, root, uri, trusted),
                None,
            )
        }
        Launch::TypeScript(tsdk) => {
            let (discovery, warning) = fogbow_lsp::discovery::discover_with_tsdk_warning(
                &root,
                trusted,
                &environment.path,
                tsdk.as_deref(),
            );
            (discovery, Options::new(root, uri), warning)
        }
        Launch::Web(kind) => {
            let discovery = fogbow_lsp::web::discover(kind, &root, trusted, &environment.path);
            let options = fogbow_lsp::web::options(kind, root, uri, trusted);
            let options =
                fogbow_lsp::framework::with_discovered_launch_options(kind, &discovery, options);
            (discovery, options, None)
        }
        Launch::Vue(status) => {
            let kind = fogbow_lsp::web::ServerKind::Vue;
            let discovery = fogbow_lsp::web::discover(kind, &root, trusted, &environment.path);
            if let fogbow_lsp::discovery::Discovery::Found(found) = &discovery
                && let Some(detail) = vue_plugin_status(&root, &found.command)
            {
                let _ = status.set(detail);
            }
            let options = fogbow_lsp::web::options(kind, root, uri, trusted);
            let options =
                fogbow_lsp::framework::with_discovered_launch_options(kind, &discovery, options);
            (discovery, options, None)
        }
        Launch::Python => {
            let configuration = environment.python.as_ref().cloned().unwrap_or_default();
            let bin = configuration
                .interpreter
                .as_deref()
                .and_then(std::path::Path::parent);
            let discovery = fogbow_lsp::python::discover(&root, bin, trusted, &environment.path);
            let project_has_config =
                trusted && fogbow_python::tools::has_language_server_config(&root);
            let options =
                fogbow_lsp::python::options(root, uri, trusted, &configuration, project_has_config);
            (discovery, options, None)
        }
        Launch::Rust(login_path, settings, diagnostics) => {
            use fogbow_lsp::rust;

            if let Some(login_path) = login_path {
                match select(&mut quit, login_path).await {
                    Either::Left(_) => return,
                    Either::Right((resolved, _)) => environment.path = resolved.path,
                }
            }
            let quit_signal = std::cell::RefCell::new(&mut quit);
            let cancelled = || {
                !matches!(
                    quit_signal.borrow_mut().try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                )
            };
            let discovery = rust::discover_cancellable(
                &root,
                trusted,
                &environment.path,
                &settings,
                &cancelled,
            );
            if cancelled() {
                return;
            }
            // Document keys use canonical paths even when the project was opened via a symlink.
            let uri = root
                .canonicalize()
                .ok()
                .and_then(|root| fogbow_lsp::sync::path_to_uri(&root).ok())
                .unwrap_or(uri);
            (
                discovery,
                rust::options(root, uri, &settings, diagnostics),
                None,
            )
        }
    };
    if typescript
        && trusted
        && environment.vue_typescript_plugin
        && matches!(discovery, fogbow_lsp::discovery::Discovery::Found(_))
    {
        let plugin = match fogbow_lsp::web::discover(
            fogbow_lsp::web::ServerKind::Vue,
            &options.root,
            true,
            &environment.path,
        ) {
            fogbow_lsp::discovery::Discovery::Found(found) => {
                fogbow_lsp::framework::vue_typescript_plugin(&options.root, &found.command)
            }
            fogbow_lsp::discovery::Discovery::NotFound(_) => None,
        };
        let _ = events.send(Event::VueTypeScriptPlugin(plugin.is_some()));
        options.typescript_plugins.extend(plugin);
    }
    options.memory_limit_mb = environment.memory_mb;
    options.path = environment.path.clone();
    match trace(environment.log.take()) {
        Ok(sink) => options.trace = sink,
        Err(error) => {
            let _ = events.send(Event::Error(format!("trace log: {error}")));
        }
    }
    let apply_commands = Arc::new(ApplyCommands::default());
    let command_observer = apply_commands.clone();
    let sink = options.trace.take();
    let command_trace = sink.clone();
    options.trace = Some(Arc::new(move |record| {
        command_observer.observe(&record);
        if let Some(sink) = &sink {
            sink(record);
        }
    }));
    if let Some(warning) = warning {
        let _ = events.send(Event::TsdkWarning(warning));
    }
    let python_settings = if python {
        options.settings.clone()
    } else {
        None
    };
    let (mut server, incoming) = Server::start(discovery, options);
    let session = Box::pin(sync_documents(
        &server,
        commands,
        incoming,
        events,
        &environment,
        apply_commands,
        command_trace,
        kind,
        python_settings,
    ));
    if let Either::Right((_, session)) = select(session, quit).await {
        // Give queued save notifications time to reach the server. Keep most
        // of the quit deadline available for the process group's teardown.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(250), session).await;
    }
    server.shutdown().await;
}

fn vue_plugin_status(root: &std::path::Path, command: &std::path::Path) -> Option<String> {
    use fogbow_lsp::framework;

    if framework::vue_typescript_plugin(root, command).is_none() {
        return Some(
            "Completion and diagnostics in .vue files need `@vue/typescript-plugin`".into(),
        );
    }
    let (server, plugin) = framework::vue_plugin_version_mismatch(root, command)?;
    Some(format!(
        "Vue language server {server} and @vue/typescript-plugin {plugin} have different versions"
    ))
}

async fn sync_documents(
    server: &Server,
    mut commands: mpsc::UnboundedReceiver<Command>,
    mut incoming: mpsc::UnboundedReceiver<ServerEvent>,
    events: mpsc::UnboundedSender<Event>,
    environment: &Environment,
    apply_commands: Arc<ApplyCommands>,
    command_trace: Option<TraceSink>,
    kind: Option<ServerKind>,
    python_settings: Option<Value>,
) {
    let request_timeout = environment.request_timeout;
    let mut style_sync = super::style_sync::StyleSync::default();
    let mut last_memory = None;
    let mut web_settings = None;
    if let Some(settings) = &python_settings {
        web_settings = Some(settings.clone());
    }
    let mut documents = Documents::new(server.id());
    let mut versions = HashMap::<DocumentKey, u64>::new();
    let mut diagnostics = HashMap::<DocumentKey, Vec<Diagnostic>>::new();
    let acknowledge = |documents: &Documents, key: &DocumentKey, local| {
        if let Some(protocol) = documents.version(key) {
            let _ = events.send(Event::Synced {
                server: server.id(),
                key: key.clone(),
                local,
                protocol,
            });
        }
    };
    loop {
        let next = if let Some(command) = style_sync.next_deferred() {
            Either::Left(Some(command))
        } else {
            let command = std::pin::pin!(commands.recv());
            let event = std::pin::pin!(incoming.recv());
            let inputs = select(command, event);
            match select(std::pin::pin!(style_sync.written()), inputs).await {
                Either::Left(_) => continue,
                Either::Right((Either::Left((command, _)), _)) => Either::Left(command),
                Either::Right((Either::Right((event, _)), _)) => Either::Right(event),
            }
        };
        match next {
            Either::Left(Some(command)) => {
                let Some(command) = style_sync.defer_if_busy(command) else {
                    continue;
                };
                let result = match command {
                    Command::Open {
                        key,
                        language,
                        buffer,
                        version,
                    } => {
                        style_sync.opened(&key);
                        versions.insert(key.clone(), version);
                        diagnostics.remove(&key);
                        let result = documents
                            .open(key.clone(), language, buffer)
                            .await
                            .map(|_| ());
                        acknowledge(&documents, &key, version);
                        result
                    }
                    Command::Change {
                        key,
                        records,
                        version,
                    } => {
                        let mut result = Ok(());
                        for record in records {
                            // Local snapshots must keep advancing even if this generation loses its pipe.
                            if let Err(error) = documents.change(&key, &record).await {
                                result = Err(error);
                                documents.disconnected();
                            }
                        }
                        versions.insert(key.clone(), version);
                        diagnostics.remove(&key);
                        acknowledge(&documents, &key, version);
                        result
                    }
                    Command::Resync {
                        key,
                        buffer,
                        version,
                    } => {
                        let result = documents.resync(&key, buffer).await.map(|_| ());
                        if result.is_err() {
                            documents.disconnected();
                        }
                        versions.insert(key.clone(), version);
                        diagnostics.remove(&key);
                        acknowledge(&documents, &key, version);
                        result
                    }
                    Command::Definition {
                        key,
                        byte,
                        version,
                        generation,
                        mut reply,
                    } => {
                        if let Some(connection) = documents.connection().cloned()
                            && connection.generation == generation
                            && versions.get(&key) == Some(&version)
                            && let Some(buffer) = documents.buffer(&key)
                        {
                            let position = connection.encoding.position(buffer, byte);
                            let timeout = request_timeout;
                            tokio::spawn(async move {
                                let request = async {
                                    let uri = fogbow_lsp::sync::key_to_uri(&key)?;
                                    let encoding = connection.encoding;
                                    let targets =
                                        fogbow_lsp::definition::request(connection, uri, position)
                                            .await?;
                                    targets
                                        .into_iter()
                                        .next()
                                        .map(|target| {
                                            Ok(DefinitionTarget {
                                                key: uri_to_key(&target.uri)?,
                                                position: target.range.start,
                                                encoding,
                                            })
                                        })
                                        .transpose()
                                };
                                let result = match select(
                                    Box::pin(tokio::time::timeout(timeout, request)),
                                    Box::pin(reply.closed()),
                                )
                                .await
                                {
                                    Either::Left((Ok(result), _)) => result,
                                    Either::Left((Err(_), _)) => {
                                        Err(fogbow_lsp::rpc::Error::Protocol(
                                            "Definition request timed out".into(),
                                        ))
                                    }
                                    Either::Right(_) => return,
                                };
                                let _ = reply.send(result);
                            });
                        } else {
                            let _ = reply.send(Ok(None));
                        }
                        Ok(())
                    }
                    Command::Request {
                        key,
                        version,
                        generation,
                        query,
                        mut reply,
                    } => {
                        let connection = documents
                            .connection()
                            .filter(|c| c.generation == generation)
                            .cloned();
                        let snapshot = key.as_ref().and_then(|key| {
                            (versions.get(key) == Some(&version))
                                .then(|| documents.buffer(key).map(Buffer::snapshot))
                                .flatten()
                        });
                        let workspace = matches!(
                            query,
                            Query::WorkspaceSymbols { .. }
                                | Query::WillRenameFiles { .. }
                                | Query::CallHierarchyCalls { .. }
                        ) && key.is_none();
                        let workspace = workspace
                            || (key.is_none() && matches!(query, Query::TsserverRequest { .. }));
                        if let Some(connection) = connection
                            && (workspace || snapshot.is_some())
                        {
                            if reply.is_closed() {
                                continue;
                            }
                            let deadline = Instant::now() + request_timeout;
                            let mut style_request =
                                match style_sync.before(&connection, key.as_ref(), &query).await {
                                    Ok(request) => request,
                                    Err(error) => {
                                        let _ = reply.send(Err(error));
                                        continue;
                                    }
                                };
                            let style_trace =
                                style_request.as_ref().and_then(|_| command_trace.clone());
                            let timeout = request_timeout;
                            let apply_commands = apply_commands.clone();
                            let followup = matches!(query, Query::Followup { .. });
                            let owner_id = match &query {
                                Query::ApplyAction { owner_id, .. }
                                | Query::Followup { owner_id, .. } => Some(*owner_id),
                                Query::Deliver {
                                    purpose: code_action::Purpose::Apply,
                                    ..
                                } => Some(0),
                                _ => None,
                            };
                            let origin =
                                key.clone().zip(owner_id).map(|(key, owner_id)| ApplyOwner {
                                    key,
                                    version,
                                    generation,
                                    owner_id,
                                    request_id: 0,
                                });
                            let diagnostics = match (&query, &key, &snapshot) {
                                (Query::CodeActions { range, .. }, Some(key), Some(buffer)) => {
                                    let line = buffer.byte_to_line(range.start);
                                    diagnostics
                                        .get(key)
                                        .into_iter()
                                        .flatten()
                                        .filter(|diagnostic| {
                                            intersects_line(diagnostic.range, line)
                                        })
                                        .cloned()
                                        .collect()
                                }
                                _ => Vec::new(),
                            };
                            tokio::spawn(async move {
                                if reply.is_closed() {
                                    return;
                                }
                                let timeout = if let Some(style_request) = &mut style_request {
                                    match style_request
                                        .prepare(deadline, style_trace.as_ref(), reply.closed())
                                        .await
                                    {
                                        Ok(remaining) => remaining,
                                        Err(error) => {
                                            let _ = reply.send(Err(error));
                                            return;
                                        }
                                    }
                                } else {
                                    timeout
                                };
                                let request = async {
                                    let request = request_at_version(
                                        connection.clone(),
                                        key,
                                        snapshot,
                                        query,
                                        version,
                                        &diagnostics,
                                        kind,
                                    );
                                    if let Some(style_request) = style_request {
                                        style_request.write(request).await
                                    } else {
                                        request.await
                                    }
                                };
                                let result = if let Some(origin) = origin {
                                    apply_commands
                                        .deliver(
                                            &connection,
                                            timeout,
                                            origin,
                                            request,
                                            reply.closed(),
                                            followup,
                                        )
                                        .await
                                } else {
                                    let timed = tokio::time::timeout(timeout, request);
                                    match select(Box::pin(timed), Box::pin(reply.closed())).await {
                                        Either::Left((result, _)) => {
                                            result.unwrap_or_else(|_| Err(request_timeout_error()))
                                        }
                                        Either::Right(_) => return,
                                    }
                                };
                                let _ = reply.send(result);
                            });
                        } else {
                            let _ = reply.send(Ok(Answer::Stale));
                        }
                        Ok(())
                    }
                    Command::Save(key) => documents.save(&key).await,
                    Command::WatchedFiles(changes) => {
                        if let Some(connection) = documents.connection() {
                            connection
                                .router
                                .notify(
                                    "workspace/didChangeWatchedFiles",
                                    serde_json::json!({"changes": changes}),
                                )
                                .await
                        } else {
                            Ok(())
                        }
                    }
                    Command::Close(key) => {
                        style_sync.closed(&key);
                        apply_commands.refuse(|pending| pending.owner.key == key);
                        versions.remove(&key);
                        diagnostics.remove(&key);
                        documents.close(&key).await
                    }
                    Command::Trace(text) => {
                        if let Some(trace) = &command_trace {
                            trace(TraceRecord::Client(text));
                        }
                        Ok(())
                    }
                    Command::Configure(preferences) => {
                        let connection = current_connection(&documents, server);
                        style_sync.configure(connection.as_ref(), preferences).await
                    }
                    // Generic web validation toggles must retain the selected Python settings.
                    Command::ConfigureWeb(_) if python_settings.is_some() => Ok(()),
                    Command::ConfigureWeb(settings) => {
                        let settings = web_settings.insert(settings);
                        if let Some(connection) = current_connection(&documents, server) {
                            fogbow_lsp::web::configure(&connection, settings).await
                        } else {
                            Ok(())
                        }
                    }
                    Command::Style { key, style } => {
                        style_sync.set(key, style);
                        Ok(())
                    }
                    Command::Notify {
                        method,
                        params,
                        generation,
                    } => {
                        if let Some(connection) = current_connection(&documents, server)
                            .filter(|connection| connection.generation == generation)
                        {
                            connection.router.notify_with_params(method, params).await
                        } else {
                            Ok(())
                        }
                    }
                };
                if let Err(error) = result {
                    let _ = events.send(Event::Error(error.to_string()));
                }
            }
            Either::Left(None) => break,
            Either::Right(Some(event)) => match event {
                ServerEvent::State { server: id, state } => {
                    let mut connection = None;
                    match &state {
                        State::Ready { generation, .. } => {
                            if let Some(current) =
                                server.connection().filter(|c| c.generation == *generation)
                            {
                                let ready = async {
                                    if let Some(settings) = &web_settings {
                                        fogbow_lsp::web::configure(&current, settings).await?;
                                    }
                                    documents.ready(current.clone()).await
                                }
                                .await;
                                match ready {
                                    Ok(()) => {
                                        connection = Some(current);
                                        for (key, local) in &versions {
                                            acknowledge(&documents, key, *local);
                                        }
                                    }
                                    Err(error) => {
                                        documents.disconnected();
                                        let _ = events.send(Event::Error(error.to_string()));
                                    }
                                }
                            }
                            // A queued Ready from a dead generation cannot make the UI ready.
                            if connection.is_none() {
                                continue;
                            }
                        }
                        _ => {
                            apply_commands.refuse(|_| true);
                            documents.disconnected();
                            style_sync.disconnected();
                        }
                    }
                    if connection.is_none() {
                        diagnostics.clear();
                    }
                    let _ = events.send(Event::State {
                        server: id,
                        state,
                        connection,
                    });
                }
                ServerEvent::Progress(progress) => {
                    let _ = events.send(Event::Progress(progress));
                }
                ServerEvent::ApplyEdit {
                    server: id,
                    label,
                    edit,
                    responder,
                } => {
                    if let Some(connection) = current_connection(&documents, server)
                        && responder.belongs_to(&connection.router)
                    {
                        let event = match apply_commands.hold(
                            responder,
                            connection.generation,
                            &versions,
                        ) {
                            ApplyReply::Owned(owner, responder) => Event::HeldApplyEdit {
                                server: id,
                                encoding: connection.encoding,
                                label,
                                edit,
                                responder,
                                owner,
                            },
                            ApplyReply::Refused => continue,
                            ApplyReply::Unsolicited(responder) => Event::ApplyEdit {
                                server: id,
                                generation: connection.generation,
                                encoding: connection.encoding,
                                label,
                                edit,
                                responder,
                                unsolicited: true,
                            },
                        };
                        let _ = events.send(event);
                    }
                }
                ServerEvent::RenameRequest {
                    server: id,
                    uri,
                    position,
                    responder,
                } => {
                    if let Some(connection) = current_connection(&documents, server)
                        && responder.belongs_to(&connection.router)
                    {
                        let _ = events.send(Event::RenameRequest {
                            server: id,
                            generation: connection.generation,
                            encoding: connection.encoding,
                            uri,
                            position,
                            responder,
                        });
                    }
                }
                ServerEvent::TypeScriptVersion { server, params } => {
                    if let (Some(version), Some(source)) =
                        (params["version"].as_str(), params["source"].as_str())
                    {
                        let _ = events.send(Event::TypeScriptVersion {
                            server,
                            version: version.into(),
                            source: source.into(),
                        });
                    }
                }
                ServerEvent::Diagnostics(batch) => {
                    if let Ok(key) = uri_to_key(&batch.uri)
                        && let (Some(buffer), Some(&local), Some(connection)) = (
                            documents.buffer(&key),
                            versions.get(&key),
                            documents.connection(),
                        )
                        && batch
                            .version
                            .is_none_or(|v| Some(v) == documents.version(&key))
                    {
                        diagnostics.insert(key.clone(), batch.diagnostics.clone());
                        let _ = events.send(Event::Diagnostics {
                            batch,
                            key,
                            local,
                            buffer: buffer.snapshot(),
                            encoding: connection.encoding,
                        });
                    }
                }
                ServerEvent::InlayHintRefresh { server: id } => {
                    if id == server.id()
                        && let Some(connection) = current_connection(&documents, server)
                    {
                        let _ = events.send(Event::InlayHintRefresh {
                            server: id,
                            generation: connection.generation,
                        });
                    }
                }
                ServerEvent::Memory { server: id, sample } => {
                    if id == server.id()
                        && let Some(connection) = current_connection(&documents, server)
                        && sample.leader == connection.process_id
                    {
                        let reading = super::server_memory::readout(&sample, environment.memory_mb);
                        let current = (connection.generation, reading);
                        if last_memory.as_ref() != Some(&current) {
                            let _ = events.send(Event::Memory {
                                server: id,
                                generation: current.0,
                                readout: current.1.clone(),
                            });
                            last_memory = Some(current);
                        }
                    }
                }
                ServerEvent::OutOfMemory {
                    server: id,
                    limit_mb,
                } if id == server.id() => {
                    let _ = events.send(Event::OutOfMemory {
                        server: id,
                        limit_mb,
                    });
                }
                ServerEvent::Notification {
                    server: id,
                    method,
                    params,
                } if id == server.id() && method == super::vue_bridge::REQUEST => {
                    if let Some(connection) = current_connection(&documents, server) {
                        let _ = events.send(Event::ServerNotification {
                            server: id,
                            generation: connection.generation,
                            method,
                            params,
                        });
                    }
                }
                _ => (),
            },
            Either::Right(None) => {
                // A terminal session cannot reopen. Release its snapshots now;
                // later UI commands are consumed and dropped until the owner quits.
                drop(documents);
                drop(versions);
                drop(diagnostics);
                while commands.recv().await.is_some() {}
                break;
            }
        }
    }
}

pub(crate) fn byte_range(
    buffer: &Buffer,
    encoding: Encoding,
    range: fogbow_lsp::sync::Range,
) -> std::ops::Range<usize> {
    #[cfg(test)]
    RANGE_POINT_QUERIES.with(|count| count.set(count.get() + 2));
    let start = encoding.byte(buffer, range.start);
    start..encoding.byte(buffer, range.end).max(start)
}

#[cfg(test)]
thread_local! {
    static RANGE_POINT_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RANGE_SCALARS_SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn byte_ranges(
    buffer: &Buffer,
    encoding: Encoding,
    ranges: &[fogbow_lsp::sync::Range],
) -> Vec<std::ops::Range<usize>> {
    if ranges.len() == 1 {
        return vec![byte_range(buffer, encoding, ranges[0])];
    }
    // Protocol order need not order the endpoints (nested ranges are common).
    // Resolve each distinct position while walking each requested line once.
    let mut positions = ranges
        .iter()
        .flat_map(|range| [range.start, range.end])
        .map(|position| (position, 0))
        .collect::<Vec<_>>();
    positions.sort_unstable_by_key(|(position, _)| (position.line, position.character));
    positions.dedup_by_key(|(position, _)| (position.line, position.character));
    let mut first = 0;
    while first < positions.len() {
        let row = positions[first].0.line;
        let end = first + positions[first..].partition_point(|(position, _)| position.line == row);
        if row >= buffer.line_count() {
            for (_, byte) in &mut positions[first..end] {
                *byte = buffer.len_bytes();
            }
        } else {
            let line = buffer.line(row).unwrap();
            let mut characters = line.chunks().flat_map(str::chars).peekable();
            let mut column = 0;
            let mut byte = buffer.line_to_byte(row);
            for (position, converted) in &mut positions[first..end] {
                while let Some(&character) = characters.peek() {
                    let width = match encoding {
                        Encoding::Utf8 => character.len_utf8(),
                        Encoding::Utf16 => character.len_utf16(),
                    };
                    if character == '\n' || width > position.character.saturating_sub(column) {
                        break;
                    }
                    characters.next();
                    #[cfg(test)]
                    RANGE_SCALARS_SCANNED.with(|count| count.set(count.get() + 1));
                    column += width;
                    byte += character.len_utf8();
                }
                *converted = byte;
            }
        }
        first = end;
    }
    let lookup = |position: fogbow_lsp::sync::Position| {
        let index = positions
            .binary_search_by_key(&(position.line, position.character), |(position, _)| {
                (position.line, position.character)
            })
            .unwrap();
        positions[index].1
    };
    ranges
        .iter()
        .map(|range| {
            let start = lookup(range.start);
            start..lookup(range.end).max(start)
        })
        .collect()
}
#[cfg(test)]
async fn request(
    connection: Connection,
    key: Option<DocumentKey>,
    buffer: Option<Buffer>,
    query: Query,
) -> Result<Answer, fogbow_lsp::rpc::Error> {
    request_at_version(connection, key, buffer, query, 0, &[], None).await
}

async fn request_at_version(
    connection: Connection,
    key: Option<DocumentKey>,
    buffer: Option<Buffer>,
    query: Query,
    version: u64,
    diagnostics: &[Diagnostic],
    kind: Option<ServerKind>,
) -> Result<Answer, fogbow_lsp::rpc::Error> {
    let encoding = connection.encoding;
    if let Query::WorkspaceSymbols { text } = query {
        let symbols = fogbow_lsp::symbols::workspace(connection, text).await?;
        let truncated = symbols.len() > 500;
        let rows = symbols
            .into_iter()
            .take(500)
            .filter_map(|symbol| {
                Some(SymbolTarget {
                    name: symbol.name,
                    kind: symbol.kind,
                    container: symbol.container,
                    target: DefinitionTarget {
                        key: uri_to_key(&symbol.uri).ok()?,
                        position: symbol.range.start,
                        encoding,
                    },
                })
            })
            .collect();
        return Ok(Answer::WorkspaceSymbols { rows, truncated });
    }
    if let Query::WillRenameFiles { renames } = query {
        return Ok(Answer::WorkspaceEdit {
            edit: file_ops::will_rename_files(connection, &renames).await?,
            encoding,
        });
    }
    if let Query::CallHierarchyCalls { item, direction } = query {
        return Ok(match direction {
            CallDirection::Incoming => call_hierarchy_answer(
                fogbow_lsp::call_hierarchy::incoming(connection, &item)
                    .await?
                    .into_iter()
                    .map(|call| (call.from, call.from_ranges)),
                encoding,
            ),
            CallDirection::Outgoing => call_hierarchy_answer(
                fogbow_lsp::call_hierarchy::outgoing(connection, &item)
                    .await?
                    .into_iter()
                    .map(|call| (call.to, call.from_ranges)),
                encoding,
            ),
        });
    }
    if let Query::TsserverRequest { command, args } = query {
        return connection
            .router
            .request(
                "workspace/executeCommand",
                serde_json::json!({
                    "command": super::vue_bridge::EXECUTE, "arguments":[command, args],
                }),
            )
            .await
            .map(Answer::Json);
    }
    let (Some(key), Some(buffer)) = (key, buffer) else {
        return Ok(Answer::Stale);
    };
    let uri = fogbow_lsp::sync::key_to_uri(&key)?;
    let position = |byte| encoding.position(&buffer, byte);
    Ok(match query {
        Query::Completion { byte, trigger } => {
            let list = completion::request(connection, uri, position(byte), trigger).await?;
            Answer::Completion(convert_completion(&buffer, encoding, version, byte, list))
        }
        Query::Resolve { raw, identity } => {
            let item = completion::resolve(connection, &raw).await?;
            Answer::Resolved(convert_resolved(&buffer, encoding, version, identity, item))
        }
        Query::Locations { kind, byte } => Answer::Locations(
            locations::request(connection, kind, uri, position(byte))
                .await?
                .into_iter()
                .filter_map(|target| {
                    Some(DefinitionTarget {
                        key: uri_to_key(&target.uri).ok()?,
                        position: target.range.start,
                        encoding,
                    })
                })
                .collect(),
        ),
        Query::Hover { byte } => Answer::Hover(
            hover::request(connection, uri, position(byte))
                .await?
                .map(|hover| HoverAnswer {
                    contents: hover.contents,
                    range: hover
                        .range
                        .map(|range| byte_range(&buffer, encoding, range)),
                }),
        ),
        Query::Signature {
            byte,
            trigger,
            active,
        } => Answer::Signature(
            signature::request(connection, uri, position(byte), trigger, active.as_deref()).await?,
        ),
        Query::Highlights { byte } => {
            let mut highlights = highlight::request(connection, uri, position(byte)).await?;
            highlights.sort_by_key(|h| {
                (
                    h.range.start.line,
                    h.range.start.character,
                    h.range.end.line,
                    h.range.end.character,
                )
            });
            let ranges = highlights
                .iter()
                .take(20_000)
                .map(|h| h.range)
                .collect::<Vec<_>>();
            let ranges = byte_ranges(&buffer, encoding, &ranges);
            Answer::Highlights(
                highlights
                    .into_iter()
                    .take(20_000)
                    .zip(ranges)
                    .map(|(h, range)| (range, h.kind))
                    .collect(),
            )
        }
        Query::DocumentSymbols => {
            let mut roots = fogbow_lsp::symbols::document(connection, uri).await?;
            roots.sort_by_key(|s| (s.range.start.line, s.range.start.character));
            let mut pending: Vec<_> = roots.into_iter().rev().map(|s| (s, 0u16)).collect();
            let mut flattened = Vec::new();
            while flattened.len() < 50_000 {
                let Some((mut symbol, depth)) = pending.pop() else {
                    break;
                };
                symbol
                    .children
                    .sort_by_key(|s| (s.range.start.line, s.range.start.character));
                pending.extend(
                    std::mem::take(&mut symbol.children)
                        .into_iter()
                        .rev()
                        .map(|s| (s, depth.saturating_add(1))),
                );
                flattened.push((symbol, depth));
            }
            let ranges = flattened
                .iter()
                .flat_map(|(symbol, _)| [symbol.range, symbol.selection_range])
                .collect::<Vec<_>>();
            let mut ranges = byte_ranges(&buffer, encoding, &ranges).into_iter();
            let nodes = flattened
                .into_iter()
                .map(|(symbol, depth)| SymbolNode {
                    name: symbol.name,
                    detail: symbol.detail,
                    kind: symbol.kind,
                    deprecated: symbol.deprecated,
                    range: ranges.next().unwrap(),
                    selection: ranges.next().unwrap(),
                    depth,
                })
                .collect();
            Answer::DocumentSymbols {
                nodes,
                truncated: !pending.is_empty(),
            }
        }
        Query::WorkspaceSymbols { .. } => unreachable!(),
        Query::References { byte } => {
            let locations =
                fogbow_lsp::references::request(connection, uri, position(byte)).await?;
            let answered = std::time::Instant::now();
            let capped = locations.len() > USAGE_LIMIT;
            let targets = locations
                .into_iter()
                .take(USAGE_LIMIT)
                .map(|target| UsageTarget {
                    key: target.key,
                    range: target.range,
                    encoding,
                })
                .collect();
            Answer::References {
                targets,
                capped,
                answered,
            }
        }
        Query::TypeScriptProjectConfigured => Answer::TypeScriptProjectConfigured(
            fogbow_lsp::references::configured_typescript_project(connection, uri).await?,
        ),
        Query::CodeActions {
            range,
            only,
            trigger,
        } => {
            let range = Range {
                start: position(range.start),
                end: position(range.end),
            };
            let only = only.iter().map(String::as_str).collect::<Vec<_>>();
            Answer::CodeActions(
                code_action::request(connection, &uri, range, diagnostics, &only, trigger).await?,
            )
        }
        Query::Deliver { action, purpose } => Answer::Delivered(
            code_action::deliver_for_server(connection, &uri, &action, purpose, kind).await?,
        ),
        Query::ApplyAction { action, .. } => Answer::Delivered(
            code_action::deliver_for_server(
                connection,
                &uri,
                &action,
                code_action::Purpose::Apply,
                kind,
            )
            .await?,
        ),
        Query::Followup { command, .. } => {
            code_action::execute_followup(connection, &command).await?;
            Answer::Delivered(code_action::Delivered::Held)
        }
        Query::PrepareRename { byte } => {
            Answer::PrepareRename(rename::prepare(connection, &uri, position(byte)).await?)
        }
        Query::Rename { byte, new_name } => Answer::WorkspaceEdit {
            edit: rename::request(connection, &uri, position(byte), &new_name).await?,
            encoding,
        },
        Query::WillRenameFiles { .. } => unreachable!(),
        Query::Formatting { range, options } => {
            let range = range.map(|range| Range {
                start: position(range.start),
                end: position(range.end),
            });
            let edits = fogbow_lsp::formatting::request(connection, &uri, range, options).await?;
            let offsets =
                workspace_edit_offsets(&buffer, encoding, edits.iter().map(|edit| edit.range))
                    .ok_or_else(|| {
                        fogbow_lsp::rpc::Error::Protocol("Invalid formatting edit range".into())
                    })?;
            Answer::TextEdits(
                offsets
                    .into_iter()
                    .zip(edits)
                    .map(|(range, edit)| fogbow_text::Change::new(range, edit.new_text))
                    .collect(),
            )
        }
        Query::PrepareCallHierarchy { byte } => Answer::CallHierarchyItems {
            items: fogbow_lsp::call_hierarchy::prepare(connection, uri, position(byte))
                .await?
                .into_iter()
                .filter_map(CallItem::from_lsp)
                .collect(),
            encoding,
        },
        Query::CallHierarchyCalls { .. } => unreachable!(),
        Query::InlayHints { range } => {
            let range = Range {
                start: position(range.start),
                end: position(range.end),
            };
            let mut hints: Vec<_> = fogbow_lsp::inlay_hints::request(connection, uri, range)
                .await?
                .into_iter()
                .map(|hint| InlayHint {
                    byte: encoding.byte(&buffer, hint.position),
                    label: hint.label,
                    kind: hint.kind,
                    padding_left: hint.padding_left,
                    padding_right: hint.padding_right,
                })
                .collect();
            hints.sort_by_key(|hint| hint.byte);
            Answer::InlayHints(hints)
        }
        Query::Definitions { byte } => Answer::Definitions(
            fogbow_lsp::definition::request(connection, uri, position(byte))
                .await?
                .into_iter()
                .filter_map(|target| {
                    Some(Definition {
                        target: DefinitionTarget {
                            key: uri_to_key(&target.uri).ok()?,
                            position: target.range.start,
                            encoding,
                        },
                        end: target.range.end,
                    })
                })
                .collect(),
        ),
        Query::CodeFixes { range, codes } => {
            let range = Range {
                start: position(range.start),
                end: position(range.end),
            };
            let diagnostics = codes
                .into_iter()
                .map(|code| Diagnostic {
                    range,
                    severity: Some(1),
                    code: Some(code.into()),
                    source: Some("ts".into()),
                    message: String::new(),
                    tags: Vec::new(),
                    data: None,
                })
                .collect::<Vec<_>>();
            Answer::CodeActions(
                code_action::request(
                    connection,
                    &uri,
                    range,
                    &diagnostics,
                    &["quickfix"],
                    code_action::Trigger::Invoked,
                )
                .await?,
            )
        }
        Query::OverrideDefinitions { path, position } => Answer::Definitions(
            fogbow_lsp::definition::request_tsserver(connection, &path, position)
                .await?
                .into_iter()
                .filter_map(|location| {
                    Some(Definition {
                        target: DefinitionTarget {
                            key: uri_to_key(&location.uri).ok()?,
                            position: location.range.start,
                            encoding: Encoding::Utf16,
                        },
                        end: location.range.end,
                    })
                })
                .collect(),
        ),
        Query::SignatureSource { target, operation } => {
            let path = target.key.path();
            let position = target.position;
            match operation {
                SignatureQuery::References => {
                    let locations =
                        fogbow_lsp::signature_edits::references(connection, path, position).await?;
                    let answered = std::time::Instant::now();
                    let capped = locations.len() > USAGE_LIMIT;
                    let targets = locations
                        .into_iter()
                        .take(USAGE_LIMIT)
                        .map(|reference| UsageTarget {
                            key: reference.key,
                            range: reference.range,
                            encoding: Encoding::Utf16,
                        })
                        .collect();
                    Answer::References {
                        targets,
                        capped,
                        answered,
                    }
                }
                SignatureQuery::Implementations => Answer::Locations(
                    fogbow_lsp::signature_edits::implementations(connection, path, position)
                        .await?
                        .into_iter()
                        .filter_map(|location| {
                            Some(DefinitionTarget {
                                key: uri_to_key(&location.uri).ok()?,
                                position: location.range.start,
                                encoding: Encoding::Utf16,
                            })
                        })
                        .collect(),
                ),
                SignatureQuery::Rename { new_name } => Answer::WorkspaceEdit {
                    edit: fogbow_lsp::signature_edits::rename(
                        connection, path, position, &new_name,
                    )
                    .await?,
                    encoding: Encoding::Utf16,
                },
            }
        }
        Query::SignatureCallDefinitions {
            callers,
            declaration,
        } => {
            fogbow_lsp::signature_edits::refresh_projects(&connection).await?;
            let matches = stream::iter(callers.into_iter().map(|caller| {
                let connection = connection.clone();
                let declaration = &declaration;
                async move {
                    fogbow_lsp::signature_edits::definitions(
                        connection,
                        caller.key.path(),
                        caller.position,
                    )
                    .await
                    .is_ok_and(|locations| {
                        locations.iter().any(|location| {
                            location.range.start == declaration.position
                                && uri_to_key(&location.uri).as_ref().ok() == Some(&declaration.key)
                        })
                    })
                }
            }))
            .buffered(16)
            .collect()
            .await;
            Answer::SignatureCallDefinitions(matches)
        }
        Query::TsserverRequest { .. } => {
            unreachable!("workspace query handled before document queries")
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Busy,
    Ready,
    Off,
}
#[derive(Default)]
pub struct Status {
    pub state: Option<State>,
    pub server: Option<ServerId>,
    pub connection: Option<Connection>,
    pub typescript: Option<(String, String)>,
    pub tsdk_warning: Option<String>,
    progress: Vec<Progress>,
}
impl Status {
    pub fn update(&mut self, event: &Event) {
        match event {
            Event::State {
                server,
                state,
                connection,
            } => {
                if self.server != Some(*server) || !matches!(state, State::Ready { .. }) {
                    self.typescript = None;
                }
                self.server = Some(*server);
                self.state = Some(state.clone());
                self.connection = connection.clone();
                if !matches!(state, State::Ready { .. }) {
                    self.progress.clear();
                }
            }
            Event::TypeScriptVersion {
                server,
                version,
                source,
            } if self.server == Some(*server) => {
                self.typescript = Some((version.clone(), source.clone()));
            }
            Event::TsdkWarning(warning) => self.tsdk_warning = Some(warning.clone()),
            Event::Progress(progress) if self.server == Some(progress.server) => {
                self.progress.retain(|p| p.token != progress.token);
                if !progress.done {
                    self.progress.push(progress.clone());
                }
            }
            _ => (),
        }
    }
    pub(crate) fn has_progress(&self) -> bool {
        !self.progress.is_empty()
    }

    pub fn presentation(&self, trust: Option<bool>) -> (Mark, String) {
        if trust.is_none() {
            return (
                Mark::None,
                "TypeScript not started · waiting for trust".into(),
            );
        }
        if let Some(progress) = self.progress.last() {
            return (
                Mark::Busy,
                format!(
                    "TypeScript: {}{}",
                    progress.title,
                    progress
                        .percentage
                        .map(|p| format!(" · {p}%"))
                        .unwrap_or_default()
                ),
            );
        }
        match self.state.as_ref() {
            Some(State::Ready { .. }) => (Mark::Ready, "TypeScript ready".into()),
            Some(State::NotFound(reason)) if reason.starts_with("typescript.tsdk") => {
                (Mark::Off, reason.clone())
            }
            Some(State::NotFound(_)) => (
                Mark::Off,
                "TypeScript server not found — npm i -g typescript-language-server typescript"
                    .into(),
            ),
            Some(State::Stopped(_)) => (Mark::Off, "TypeScript stopped".into()),
            Some(State::Starting) => (Mark::Busy, "TypeScript starting…".into()),
            None => (Mark::None, "TypeScript not started".into()),
        }
    }

    pub(crate) fn progress(&self) -> &[Progress] {
        &self.progress
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod refactor_tests;

/// Convert workspace edit ranges against a single immutable buffer snapshot.
pub(crate) fn workspace_edit_offsets(
    buffer: &Buffer,
    encoding: Encoding,
    ranges: impl Iterator<Item = fogbow_lsp::sync::Range>,
) -> Option<Vec<std::ops::Range<usize>>> {
    let mut converter = EditConverter::new(buffer, encoding);
    let mut ascii_lines = HashMap::new();
    let mut point = |position: fogbow_lsp::sync::Position| {
        let ascii = ascii_lines.entry(position.line).or_insert_with(|| {
            let text = buffer.line(position.line)?.to_string();
            let content = text.strip_suffix('\n').unwrap_or(&text);
            // Plain ASCII bytes are also UTF-16 units and grapheme boundaries.
            // Cache the line extent so bulk edits avoid repeated rope traversals.
            (content.is_ascii() && !content.contains('\r'))
                .then(|| (buffer.line_to_byte(position.line), content.len()))
        });
        match *ascii {
            Some((start, len)) => (position.character <= len).then(|| start + position.character),
            None => converter.point(position),
        }
    };
    ranges
        .map(|range| {
            let start = point(range.start)?;
            let end = point(range.end)?;
            (start <= end).then_some(start..end)
        })
        .collect()
}

fn current_connection(documents: &Documents, server: &Server) -> Option<Connection> {
    let current = server.connection()?;
    (documents.connection()?.generation == current.generation).then_some(current)
}

fn intersects_line(range: Range, line: usize) -> bool {
    range.start.line <= line
        && (range.end.line > line
            || (range.end.line == line && (range.end.character != 0 || range.start.line == line)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyOwner {
    pub key: DocumentKey,
    pub version: u64,
    pub generation: u64,
    pub request_id: u64,
    pub owner_id: u64,
}

/// Owns an applyEdit response while the corresponding command is waiting.
pub struct ApplyResponder(Arc<Mutex<Option<Responder>>>, ApplyWait);

struct ApplyWait {
    phase: watch::Sender<ApplyPhase>,
    timeout: std::time::Duration,
    followup: bool,
}

enum ApplyReply {
    Refused,
    Owned(ApplyOwner, ApplyResponder),
    Unsolicited(Responder),
}

impl ApplyResponder {
    pub fn respond(self, result: Result<Value, ResponseError>) {
        if let Some(responder) = self.0.lock().unwrap().take() {
            let wait = &self.1;
            if wait.followup && result.as_ref().is_ok_and(|value| value["applied"] == true) {
                wait.phase.send_if_modified(|phase| {
                    if matches!(phase, ApplyPhase::Held) {
                        *phase = ApplyPhase::Followup {
                            deadline: Instant::now() + wait.timeout,
                            refused: false,
                        };
                        true
                    } else {
                        false
                    }
                });
            }
            responder.respond(result);
        }
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
}

impl Drop for ApplyResponder {
    fn drop(&mut self) {
        let abandoned = self.0.lock().unwrap().take().is_some();
        let wait = &self.1;
        wait.phase.send_if_modified(|phase| {
            if matches!(phase, ApplyPhase::Held) {
                let deadline = Instant::now() + wait.timeout;
                *phase = if abandoned {
                    ApplyPhase::Refused(deadline)
                } else {
                    ApplyPhase::Waiting(deadline)
                };
                true
            } else {
                false
            }
        });
    }
}

#[derive(Clone, Copy)]
enum ApplyPhase {
    Waiting(Instant),
    Held,
    Followup { deadline: Instant, refused: bool },
    Refused(Instant),
}

#[derive(Default)]
struct ApplyCommands {
    serial: tokio::sync::Mutex<()>,
    pending: Mutex<Option<PendingApply>>,
}

struct ExecuteFrame {
    id: u64,
    sent_at: std::time::Instant,
    completed: bool,
}

struct PendingApply {
    execute: Option<ExecuteFrame>,
    owner: ApplyOwner,
    timeout: std::time::Duration,
    followup: bool,
    phase: watch::Sender<ApplyPhase>,
    responder: Option<Weak<Mutex<Option<Responder>>>>,
}

impl PendingApply {
    fn drop_response(&self) {
        if let Some(response) = self.responder.as_ref().and_then(Weak::upgrade) {
            drop(response.lock().unwrap().take());
        }
    }
}

struct ApplySlot<'a>(&'a Mutex<Option<PendingApply>>);

impl Drop for ApplySlot<'_> {
    fn drop(&mut self) {
        if let Some(pending) = self.0.lock().unwrap().take() {
            pending.drop_response();
        }
    }
}

fn request_timeout_error() -> Error {
    Error::Protocol(LANGUAGE_REQUEST_TIMEOUT.into())
}

impl ApplyCommands {
    fn observe(&self, record: &TraceRecord) {
        let TraceRecord::Message { direction, message } = record else {
            return;
        };
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            return;
        };
        let method = message.get("method").and_then(Value::as_str);
        let executing = *direction == Direction::Sent
            && method == Some("workspace/executeCommand")
            && message["params"]["command"] != "typescript.tsserverRequest";
        let completed = *direction == Direction::Received
            && method.is_none()
            && (message.get("result").is_some() || message.get("error").is_some());
        if !executing && !completed {
            return;
        }
        // Resolve and tsserver lookups cannot own an applyEdit.
        if let Some(pending) = self.pending.lock().unwrap().as_mut() {
            if executing {
                pending.execute = Some(ExecuteFrame {
                    id,
                    sent_at: std::time::Instant::now(),
                    completed: false,
                });
            } else if completed
                && let Some(execute) = pending.execute.as_mut().filter(|execute| execute.id == id)
            {
                execute.completed = true;
            }
        }
    }

    fn hold(
        &self,
        response: Responder,
        generation: u64,
        versions: &HashMap<DocumentKey, u64>,
    ) -> ApplyReply {
        let mut pending = self.pending.lock().unwrap();
        let Some(pending) = pending.as_mut() else {
            return ApplyReply::Unsolicited(response);
        };
        // The event can wait in the session queue past its command's response.
        let Some(execute) = pending.execute.as_ref().filter(|execute| {
            !execute.completed
                && response.received_at() > execute.sent_at
                && pending.owner.generation == generation
        }) else {
            return ApplyReply::Unsolicited(response);
        };
        let phase = *pending.phase.borrow();
        if let ApplyPhase::Followup { deadline, .. } = phase {
            pending.phase.send_replace(ApplyPhase::Followup {
                deadline,
                refused: true,
            });
            response.respond(Ok(serde_json::json!({
                "applied": false, "failureReason": FOLLOWUP_EDIT_LIMIT,
            })));
            return ApplyReply::Refused;
        }
        if matches!(phase, ApplyPhase::Waiting(deadline) if Instant::now() < deadline)
            && versions.get(&pending.owner.key) == Some(&pending.owner.version)
        {
            let response = Arc::new(Mutex::new(Some(response)));
            pending.responder = Some(Arc::downgrade(&response));
            pending.phase.send_replace(ApplyPhase::Held);
            let mut owner = pending.owner.clone();
            owner.request_id = execute.id;
            let wait = ApplyWait {
                phase: pending.phase.clone(),
                timeout: pending.timeout,
                followup: pending.followup,
            };
            return ApplyReply::Owned(owner, ApplyResponder(response, wait));
        }
        ApplyReply::Unsolicited(response)
    }

    fn refuse(&self, belongs: impl FnOnce(&PendingApply) -> bool) {
        if let Some(pending) = self.pending.lock().unwrap().as_ref()
            && belongs(pending)
        {
            pending.phase.send_if_modified(|phase| {
                if matches!(phase, ApplyPhase::Refused(_)) {
                    return false;
                }
                *phase = ApplyPhase::Refused(Instant::now() + pending.timeout);
                true
            });
            pending.drop_response();
        }
    }

    fn preview_waiting(&self) -> bool {
        self.pending
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|pending| matches!(*pending.phase.borrow(), ApplyPhase::Held))
    }

    async fn deliver<T>(
        &self,
        connection: &Connection,
        timeout: std::time::Duration,
        owner: ApplyOwner,
        request: impl Future<Output = Result<T, Error>>,
        cancelled: impl Future<Output = ()>,
        followup: bool,
    ) -> Result<T, Error> {
        // applyEdit carries no parent ID. Keep one executeCommand in flight.
        let mut cancelled = std::pin::pin!(cancelled.fuse());
        let deadline = Instant::now() + timeout;
        let _serial = match self.serial.try_lock() {
            Ok(slot) => slot,
            Err(_) => {
                let waiting = || Error::Protocol(REFACTOR_PREVIEW_WAITING.into());
                if self.preview_waiting() {
                    return Err(waiting());
                }
                let lock = tokio::time::timeout_at(deadline, self.serial.lock());
                match select(&mut cancelled, Box::pin(lock)).await {
                    Either::Left(_) => return Err(Error::Closed),
                    Either::Right((slot, _)) => slot.map_err(|_| {
                        if self.preview_waiting() {
                            waiting()
                        } else {
                            request_timeout_error()
                        }
                    })?,
                }
            }
        };
        let (phase_sender, mut state) = watch::channel(ApplyPhase::Waiting(deadline));
        *self.pending.lock().unwrap() = Some(PendingApply {
            execute: None,
            owner,
            timeout,
            followup,
            phase: phase_sender.clone(),
            responder: None,
        });
        let _pending = ApplySlot(&self.pending);
        let mut request = std::pin::pin!(request);
        let result = loop {
            let phase = *state.borrow_and_update();
            let changed = async {
                match phase {
                    ApplyPhase::Held => {
                        let _ = state.changed().await;
                        Ok(())
                    }
                    ApplyPhase::Waiting(deadline)
                    | ApplyPhase::Refused(deadline)
                    | ApplyPhase::Followup { deadline, .. } => {
                        tokio::time::timeout_at(deadline, state.changed())
                            .await
                            .map(|_| ())
                            .map_err(|_| request_timeout_error())
                    }
                }
            };
            let wait = select(Box::pin(changed), &mut cancelled);
            match select(&mut request, wait).await {
                Either::Left((result, _)) => break result,
                Either::Right((Either::Left((Ok(()), _)), _)) => {}
                Either::Right((Either::Left((Err(error), _)), _)) => {
                    if matches!(phase, ApplyPhase::Refused(_)) {
                        connection.router.close();
                    }
                    break Err(error);
                }
                Either::Right((Either::Right(_), _)) => {
                    self.refuse(|_| true);
                    // A command can still send edits after its UI waiter drops.
                    // Keep an observed execute request alive until its response.
                    // Without a sent frame, the request may still be queued, so
                    // retire the transport before relinquishing ownership.
                    if self
                        .pending
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_none_or(|pending| pending.execute.is_none())
                    {
                        connection.router.close();
                        return Err(Error::Closed);
                    }
                }
            }
        };
        if matches!(
            *phase_sender.borrow(),
            ApplyPhase::Followup { refused: true, .. }
        ) {
            Err(Error::Protocol(FOLLOWUP_EDIT_LIMIT.into()))
        } else {
            result
        }
    }
}

impl CallItem {
    fn from_lsp(item: fogbow_lsp::call_hierarchy::Item) -> Option<Self> {
        Some(Self {
            key: uri_to_key(&item.uri).ok()?,
            name: item.name,
            detail: item.detail,
            kind: item.kind,
            deprecated: item.deprecated,
            range: item.range,
            selection: item.selection_range,
            raw: item.raw,
        })
    }
}

fn call_hierarchy_answer(
    calls: impl ExactSizeIterator<Item = (fogbow_lsp::call_hierarchy::Item, Vec<Range>)>,
    encoding: Encoding,
) -> Answer {
    let truncated = calls.len() > CALL_LIMIT;
    let calls = calls
        .take(CALL_LIMIT)
        .filter_map(|(item, from_ranges)| {
            Some(Call {
                item: CallItem::from_lsp(item)?,
                from_ranges,
            })
        })
        .collect();
    Answer::CallHierarchyCalls {
        calls,
        truncated,
        encoding,
    }
}
