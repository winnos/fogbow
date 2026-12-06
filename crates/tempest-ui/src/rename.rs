//! Workbench controller for symbol rename and its linked editing session.
use crate::{
    actions,
    anchored::AnchoredLayer,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    refactor::Origin,
    state::{
        actions::{ActionContext, ActionId},
        anchored::Side,
        documents::DocumentId,
        focus::FocusRegion,
        intention_bulb::Target,
        line_input::LineInput,
        lsp::{Answer, Command, Query, workspace_edit_offsets},
        measurement,
        refactor::{Sources, resolve},
        rename::RenameSession,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
    web_completion,
    web_lsp::Incoming,
};
use gpui::{
    AnyElement, App, Context, Div, ElementInputHandler, EntityInputHandler, KeyDownEvent,
    MouseButton, MouseDownEvent, Stateful, Task, Window, canvas, div, prelude::*, relative,
};
use std::{
    cell::Cell,
    ops::Range,
    path::Path,
    rc::Rc,
    sync::{Arc, LazyLock},
};
use tempest_lsp::{
    lifecycle::{Encoding, ServerId},
    rename::Prepared,
    rpc::Error,
    web::ServerKind,
    workspace_edit::WorkspaceEdit,
};
use tempest_project::DocumentKey;
use tempest_text::{Buffer, Selection, SelectionSet};

const UNAVAILABLE: &str = "This symbol cannot be renamed";

#[derive(Default)]
pub(crate) struct Rename {
    pending: Option<Pending>,
    linked: Option<Linked>,
    dialog: Option<NameDialog>,
    error: Option<(Target, String)>,
}

struct Pending {
    target: Target,
    byte: usize,
    task: Option<Task<()>>,
    continue_history: Option<u64>,
    field_members: Option<Arc<[String]>>,
}

struct Linked {
    target: Target,
    byte: usize,
    session: RenameSession,
    server: Option<ServerId>,
    protocol: i32,
    name_kind: NameKind,
    validation: Option<&'static str>,
    request: Option<Task<()>>,
    continue_history: Option<u64>,
    field_members: Option<Arc<[String]>>,
}

#[derive(Clone, Copy)]
enum NameKind {
    Identifier,
    Member,
    Private,
    Quoted,
    ServerValidated,
}

impl NameKind {
    fn prepared(buffer: &Buffer, range: &Range<usize>, path: &Path) -> Self {
        if tempest_syntax::language_for_path(path).is_some_and(|language| language.id == "rust") {
            Self::ServerValidated
        } else if quoted_range(buffer, range) {
            Self::Quoted
        } else if buffer.slice(range.clone()).is_ok_and(|name| {
            name.chunks()
                .next()
                .is_some_and(|part| part.starts_with('#'))
        }) {
            Self::Private
        } else if member_name(buffer, range, path) {
            Self::Member
        } else {
            Self::Identifier
        }
    }

    fn accepts(self, name: &str) -> bool {
        match self {
            Self::Identifier => identifier(name) && !reserved(name),
            Self::Member => identifier(name),
            Self::Private => {
                name != "#constructor" && name.strip_prefix('#').is_some_and(identifier)
            }
            Self::Quoted => {
                !name.trim().is_empty()
                    && !name.contains(['\r', '\n', '\u{2028}', '\u{2029}', '\\', '\'', '"'])
            }
            Self::ServerValidated => !name.trim().is_empty() && !name.contains(['\r', '\n']),
        }
    }
}

fn member_name(buffer: &Buffer, range: &Range<usize>, path: &Path) -> bool {
    let Some(syntax) = tempest_syntax::language_for_path(path)
        .and_then(|language| tempest_syntax::SyntaxState::new(language, buffer).ok())
    else {
        return false;
    };
    syntax
        .tree()
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
        .is_some_and(|node| {
            node.byte_range() == *range
                && node.kind() == "property_identifier"
                && node.parent().is_some_and(|parent| {
                    matches!(
                        parent.kind(),
                        "member_expression"
                            | "method_definition"
                            | "field_definition"
                            | "public_field_definition"
                            | "pair"
                            | "pair_pattern"
                            | "property_signature"
                            | "method_signature"
                            | "abstract_method_signature"
                    )
                })
        })
}

fn identifier(name: &str) -> bool {
    static IDENTIFIER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\A[\p{ID_Start}$_][\p{ID_Continue}$\u{200C}\u{200D}]*\z")
            .expect("ECMAScript identifier pattern")
    });
    IDENTIFIER.is_match(name)
}

fn reserved(name: &str) -> bool {
    // Use the binding rules for strict mode and modules so the spelling can
    // be inserted into imports and other files.
    matches!(
        name,
        "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "implements"
            | "import"
            | "in"
            | "instanceof"
            | "interface"
            | "let"
            | "new"
            | "null"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "static"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
            | "arguments"
            | "eval"
    )
}

fn quoted_range(buffer: &Buffer, range: &Range<usize>) -> bool {
    let Some(left) = range.start.checked_sub(1) else {
        return false;
    };
    let (Ok(before), Ok(after)) = (
        buffer.slice(left..range.start),
        buffer.slice(range.end..range.end.saturating_add(1)),
    ) else {
        return false;
    };
    ["'", "\""]
        .into_iter()
        .any(|quote| before.chunks().eq([quote]) && after.chunks().eq([quote]))
}

struct NameDialog {
    input: LineInput,
    focused: usize,
    scroll: Cell<f32>,
}

impl NameDialog {
    fn new(name: &str) -> Self {
        Self {
            input: LineInput {
                buffer: Buffer::new(name),
                selections: SelectionSet {
                    selections: vec![Selection {
                        anchor: 0,
                        head: name.len(),
                    }],
                },
                ..LineInput::default()
            },
            focused: 0,
            scroll: Cell::new(0.),
        }
    }
}

impl Rename {
    pub(crate) fn holds(&self, document: DocumentId) -> bool {
        self.linked
            .as_ref()
            .is_some_and(|linked| linked.target.document == document)
    }

    pub(crate) fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub(crate) fn text(&self) -> Option<&LineInput> {
        let dialog = self.dialog.as_ref()?;
        (dialog.focused == 0 && self.linked.as_ref()?.request.is_none()).then_some(&dialog.input)
    }

    pub(crate) fn text_mut(&mut self) -> Option<&mut LineInput> {
        let dialog = self.dialog.as_mut()?;
        (dialog.focused == 0 && self.linked.as_ref()?.request.is_none())
            .then_some(&mut dialog.input)
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(ActionId::RenameSymbol.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::RenameSymbol, window, cx| {
            this.rename_symbol(window, cx);
        }))
    })
}

impl Foundation {
    pub(crate) fn rename_target(&self) -> Option<Target> {
        let doc = self.documents.active()?;
        if self.server_trust() != Some(true)
            || doc.read_only_reason.is_some()
            || doc.view.is_some()
            || doc.file.is_none()
            || !doc.mode.language_features_enabled()
            || self.file_operation
            || self.active_document_is_trashing()
        {
            return None;
        }
        let picked = self.language_action_target(doc.id)?;
        picked.connection.capabilities.rename.as_ref()?;
        Some(Target {
            epoch: self.rename_epoch(&picked),
            generation: picked.connection.generation,
            document: doc.id,
            version: doc.version,
            key: picked.key?.clone(),
            selection: *doc.selections.selections.first()?,
        })
    }

    fn rename_epoch(&self, picked: &web_completion::Target<'_>) -> u64 {
        // Replacing a web session can reuse the old handshake generation.
        picked.origin.map_or(self.lsp_epoch, |(server, _)| server.0)
    }

    fn rename_connection(&self, target: &Target) -> Option<web_completion::Target<'_>> {
        let picked = self.language_action_target(target.document)?;
        (self.server_trust() == Some(true)
            && picked.key == Some(&target.key)
            && self.rename_epoch(&picked) == target.epoch
            && picked.connection.generation == target.generation)
            .then_some(picked)
    }

    fn rename_request(&self, target: &Target, query: Query) -> Option<Incoming> {
        Some(self.rename_connection(target)?.send(target.version, query))
    }

    fn rename_version(
        &self,
        kind: Option<ServerKind>,
        server: ServerId,
        key: &DocumentKey,
    ) -> Option<(u64, i32)> {
        match kind {
            None => self.lsp_versions.get(&(server, key.clone())).copied(),
            Some(kind) => self.web_document_version(kind, key),
        }
    }

    fn rename_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_composition().is_some() {
            return;
        }
        if self.defer_starting_rust_window_action(window, cx, Self::rename_symbol) {
            return;
        }
        if self.rename.linked.is_some() {
            if self.rename.dialog.is_none()
                && self
                    .rename
                    .linked
                    .as_ref()
                    .is_some_and(|linked| linked.request.is_none())
                && let Some(name) = self.documents.active().and_then(RenameSession::name)
            {
                self.open_symbol_rename_dialog(&name, cx);
                window.notify_text_input_changed(&self.focus_handle);
            }
        } else if let Some(byte) = self
            .documents
            .active()
            .map(|doc| doc.selections.selections[0].head)
        {
            self.begin_symbol_rename(byte, None, cx);
        }
    }

    // An extraction can supply its post-edit byte and current undo identity.
    // Prepare still waits for the extraction's didChange to be acknowledged.
    pub(crate) fn begin_symbol_rename(
        &mut self,
        byte: usize,
        history_version: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        self.begin_rename(byte, history_version, None, None, cx);
    }

    pub(crate) fn begin_extract_rename(
        &mut self,
        byte: usize,
        history_version: u64,
        history_revision: u64,
        field_members: Option<Arc<[String]>>,
        cx: &mut Context<Self>,
    ) {
        self.begin_rename(
            byte,
            Some(history_version),
            Some(history_revision),
            field_members,
            cx,
        );
    }

    fn begin_rename(
        &mut self,
        byte: usize,
        history_version: Option<u64>,
        continue_history: Option<u64>,
        field_members: Option<Arc<[String]>>,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_focused() || self.composition().is_some() || self.rename.linked.is_some() {
            return;
        }
        self.flush_pending_command(cx);
        let Some(target) = self.rename_target() else {
            return;
        };
        let doc = self.documents.active().unwrap();
        if history_version.is_some_and(|version| version != doc.history.version())
            || doc
                .buffer
                .as_ref()
                .is_none_or(|buffer| !buffer.is_char_boundary(byte))
        {
            return;
        }
        self.rename.error = None;
        self.rename.pending = Some(Pending {
            target,
            byte,
            task: None,
            continue_history,
            field_members,
        });
        self.sync_language_server(cx);
        if let Some(id) = self.documents.active
            && self.web_action_server_kind(id).is_some()
        {
            self.sync_web_document_for_action(id, cx);
        }
        self.sync_symbol_rename(cx);
        cx.notify();
    }

    pub(crate) fn validate_symbol_rename(&mut self, cx: &mut Context<Self>) {
        if let Some(linked) = &self.rename.linked {
            let target = &linked.target;
            let editor_owns_rename = self.editor_focused()
                || self.rename.dialog.is_some()
                    && self.focus.owns(FocusRegion::Editor)
                    && self.dialog.is_none()
                    && self.popup.is_none()
                    && self.menu.is_none()
                    && !self.quit_started;
            let valid_document = self.documents.active().is_some_and(|doc| {
                doc.id == target.document
                    && doc.key() == Some(&target.key)
                    && doc.read_only_reason.is_none()
                    && doc.view.is_none()
                    && doc
                        .snippet
                        .as_ref()
                        .is_some_and(|snippet| snippet.mirror_complete(&doc.selections))
            });
            let valid_connection =
                linked.server.is_none() || self.rename_connection(target).is_some();
            if !editor_owns_rename || !valid_document || !valid_connection {
                self.cancel_symbol_rename(cx);
            }
        }
    }

    pub(crate) fn sync_symbol_rename(&mut self, cx: &mut Context<Self>) {
        if self.rename.error.as_ref().is_some_and(|(target, _)| {
            target.generation != 0
                && (!self.editor_focused() || self.rename_target().as_ref() != Some(target))
        }) {
            self.rename.error = None;
        }
        let Some(pending) = &self.rename.pending else {
            return;
        };
        let target = pending.target.clone();
        let byte = pending.byte;
        let continue_history = pending.continue_history;
        let field_members = pending.field_members.clone();
        if !self.editor_focused()
            || self.composition().is_some()
            || self.rename_target().as_ref() != Some(&target)
        {
            self.rename.pending = None;
            return;
        }
        if pending.task.is_some() {
            return;
        }
        let Some(picked) = self.rename_connection(&target) else {
            return;
        };
        let Some(server) = picked
            .origin
            .map(|(server, _)| server)
            .or(self.lsp_status.server)
        else {
            return;
        };
        let kind = self.web_action_server_kind(target.document);
        let Some((_, protocol)) = self
            .rename_version(kind, server, &target.key)
            .filter(|(local, _)| *local == target.version)
        else {
            return;
        };
        let connection = picked.connection;
        let encoding = connection.encoding;
        let prepare = connection
            .capabilities
            .rename
            .as_ref()
            .is_some_and(|rename| rename.prepare)
            .then(|| picked.send(target.version, Query::PrepareRename { byte }));
        let highlights = picked.send(target.version, Query::Highlights { byte });
        let buffer = self
            .documents
            .get(target.document)
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .snapshot();
        let path = target.key.path().to_owned();
        self.rename.pending.as_mut().unwrap().task = Some(cx.spawn(async move |this, cx| {
            let prepared = if let Some(reply) = prepare {
                match reply.await {
                    Ok(Ok(Answer::PrepareRename(Some(prepared)))) => Ok(prepared),
                    Ok(Err(Error::Remote(error))) => Err(error.message),
                    Ok(Err(error)) => Err(error.to_string()),
                    _ => Err(UNAVAILABLE.into()),
                }
            } else {
                Ok(Prepared::DefaultBehavior {
                    default_behavior: true,
                })
            };
            let ranges = if prepared.is_ok() {
                match highlights.await {
                    Ok(Ok(Answer::Highlights(ranges))) => {
                        ranges.into_iter().map(|(range, _)| range).collect()
                    }
                    _ => Vec::new(),
                }
            } else {
                Vec::new()
            };
            let (primary, ranges) = cx
                .background_executor()
                .spawn(async move {
                    let primary = prepared.and_then(|prepared| {
                        let primary = prepared_range(&buffer, encoding, prepared, byte, &ranges)
                            .ok_or_else(|| UNAVAILABLE.to_owned())?;
                        let name_kind = NameKind::prepared(&buffer, &primary, &path);
                        Ok((primary, name_kind))
                    });
                    (primary, ranges)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rename.pending = None;
                if !this.editor_focused()
                    || this.composition().is_some()
                    || this.rename_target().as_ref() != Some(&target)
                {
                    return;
                }
                let doc = this.documents.get_mut(target.document).unwrap();
                match primary {
                    Ok((primary, name_kind)) => {
                        if let Some(session) = RenameSession::start(doc, primary, ranges) {
                            let dialog_name = session.dialog_only.then(|| session.original.clone());
                            this.rename.linked = Some(Linked {
                                target,
                                byte,
                                session,
                                server: Some(server),
                                protocol,
                                name_kind,
                                validation: None,
                                request: None,
                                continue_history,
                                field_members,
                            });
                            if let Some(name) = dialog_name {
                                this.open_symbol_rename_dialog(&name, cx);
                            }
                            this.close_completion();
                            this.close_signature();
                            this.stop_hover_documentation();
                            this.reset_caret(cx);
                            this.notify_selection_changed(cx);
                        } else {
                            this.rename.error = Some((target, UNAVAILABLE.into()));
                        }
                    }
                    Err(message) => this.rename.error = Some((target, message)),
                }
                cx.notify();
            });
        }));
    }

    fn open_symbol_rename_dialog(&mut self, name: &str, cx: &mut Context<Self>) {
        self.rename.dialog = Some(NameDialog::new(name));
        self.input.line_bounds = None;
        self.reset_caret(cx);
    }

    pub(crate) fn cancel_symbol_rename(&mut self, cx: &mut Context<Self>) {
        self.rename.pending = None;
        self.rename.error = None;
        if let Some(linked) = self.rename.linked.take() {
            self.release_symbol_rename(linked, cx);
        }
    }

    fn release_symbol_rename(&mut self, linked: Linked, cx: &mut Context<Self>) -> Option<u64> {
        self.clear_composition();
        self.rename.dialog = None;
        self.input.line_bounds = None;
        let id = linked.target.document;
        let doc = self.documents.get_mut(id)?;
        let restored = linked.session.restore(doc);
        let version = doc.version;
        doc.viewport.borrow_mut().reveal_caret = true;
        if restored
            && version != linked.target.version
            && let Some(server) = linked.server
        {
            let kind = self.web_action_server_kind(id);
            if let Some(picked) = self.rename_connection(&linked.target) {
                let key = linked.target.key;
                // The server already holds the reverted bytes and protocol version.
                picked.session.send(Command::Change {
                    key: key.clone(),
                    records: Vec::new(),
                    version,
                });
                if let Some(kind) = kind {
                    self.record_web_document_version(kind, key, (version, linked.protocol));
                } else {
                    self.lsp_versions
                        .insert((server, key), (version, linked.protocol));
                }
            } else if kind.is_some() {
                // A crash replay can still hold the pre-rename local version.
                // Reopen the restored snapshot through the normal web sync.
                self.documents.get_mut(id).unwrap().web_edits = None;
            }
        }
        self.request_syntax(id, Vec::new(), cx);
        self.reset_caret(cx);
        self.notify_selection_changed(cx);
        cx.notify();
        restored.then_some(version)
    }

    fn submit_symbol_rename(&mut self, preview: bool, cx: &mut Context<Self>) {
        let Some(linked) = &self.rename.linked else {
            return;
        };
        if linked.request.is_some() || self.input_composition().is_some() {
            return;
        }
        let Some(new_name) = self
            .rename
            .dialog
            .as_ref()
            .map(|dialog| dialog.input.text())
            .or_else(|| self.documents.active().and_then(RenameSession::name))
        else {
            self.cancel_symbol_rename(cx);
            return;
        };
        if new_name == linked.session.original {
            self.cancel_symbol_rename(cx);
            return;
        }
        if !linked.name_kind.accepts(&new_name) {
            self.rename.linked.as_mut().unwrap().validation = Some(match linked.name_kind {
                NameKind::Identifier | NameKind::Member => {
                    "Enter a valid JavaScript or TypeScript identifier."
                }
                NameKind::Private => "Enter a valid private identifier other than #constructor.",
                NameKind::Quoted => "Enter a property name without quotes or escapes.",
                NameKind::ServerValidated => "Enter a name on one line.",
            });
            cx.notify();
            return;
        }
        if linked
            .field_members
            .as_ref()
            .is_some_and(|members| members.contains(&new_name))
        {
            self.rename.linked.as_mut().unwrap().validation =
                Some("A class member already has this name.");
            cx.notify();
            return;
        }
        let quoted_only = matches!(linked.name_kind, NameKind::Quoted)
            && (!identifier(&new_name) || reserved(&new_name));
        let server = linked.server;
        let kind = self.web_action_server_kind(linked.target.document);
        let versions = Sources::capture(&self.documents, |key| {
            self.rename_version(kind, server?, key)
        })
        .versions();
        let Some(reply) = self.rename_request(
            &linked.target,
            Query::Rename {
                byte: linked.byte,
                new_name,
            },
        ) else {
            self.cancel_symbol_rename(cx);
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let answer = reply.await;
            let pending = this
                .update(cx, |this, cx| {
                    this.validate_symbol_rename(cx);
                    let mut linked = this.rename.linked.take()?;
                    // Keep the currently executing task alive through plan resolution.
                    let task = linked.request.take()?;
                    let mut target = linked.target.clone();
                    let server = linked.server;
                    let continue_history = linked.continue_history;
                    let label = format!("Rename {}", linked.session.original);
                    target.version = this.release_symbol_rename(linked, cx)?;
                    let (edit, encoding) = match answer {
                        Ok(Ok(Answer::WorkspaceEdit {
                            edit: Some(edit),
                            encoding,
                        })) => (edit, encoding),
                        other => {
                            let message = match other {
                                Ok(Err(Error::Remote(error))) => error.message,
                                Ok(Err(error)) => error.to_string(),
                                _ => UNAVAILABLE.into(),
                            };
                            this.rename.error =
                                this.rename_target().map(|target| (target, message));
                            return None;
                        }
                    };
                    let root = this.canonical_file_operation_root.clone()?;
                    let sources = Sources::capture(&this.documents, |key| {
                        this.rename_version(kind, server?, key)
                    })
                    .at_request(&versions, Some(target.key.path()));
                    this.rename.pending = Some(Pending {
                        byte: target.selection.head,
                        target: target.clone(),
                        task: Some(task),
                        continue_history,
                        field_members: None,
                    });
                    Some((
                        edit,
                        encoding,
                        root,
                        sources,
                        target,
                        label,
                        continue_history,
                    ))
                })
                .ok()
                .flatten();
            let Some((edit, encoding, root, sources, target, label, continue_history)) = pending
            else {
                return;
            };
            let multi_file = multiple_files(&edit);
            let result = cx
                .background_executor()
                .spawn(async move { resolve(&edit, encoding, &sources, &root) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rename.pending = None;
                let Some(current) = this.rename_target() else {
                    return;
                };
                if current.epoch != target.epoch
                    || current.generation != target.generation
                    || current.document != target.document
                    || current.version != target.version
                    || current.key != target.key
                    || !this.editor_focused()
                {
                    return;
                }
                match result {
                    Ok(plan) => {
                        if quoted_only
                            && plan.files.iter().any(|file| {
                                file.changes
                                    .iter()
                                    .any(|change| !quoted_range(&file.before, &change.range))
                            })
                        {
                            this.rename.error =
                                Some((current, "Some references require an identifier.".into()));
                            cx.notify();
                            return;
                        }
                        let mut origin = Origin::new(label);
                        origin.preview = preview || multi_file;
                        origin.continue_history = continue_history;
                        this.start_refactor(plan, origin, cx);
                    }
                    Err(error) => {
                        this.rename.error = Some((current, error.to_string()));
                        cx.notify();
                    }
                }
            });
        });
        let linked = self.rename.linked.as_mut().unwrap();
        linked.validation = None;
        linked.request = Some(task);
        cx.notify();
    }

    pub(crate) fn symbol_rename_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.rename.error = None;
        if let Some(linked) = &mut self.rename.linked {
            linked.validation = None;
        }
        if event.keystroke.key == "escape" && self.rename.pending.is_some() {
            self.cancel_symbol_rename(cx);
            return true;
        }
        let Some(linked) = &self.rename.linked else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        if matches!(key, "enter" | "escape" | "tab") && self.input_composition().is_some() {
            match key {
                "enter" => self.commit_composition(),
                "escape" => self.clear_composition(),
                _ => (),
            }
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        if key == "escape" {
            self.cancel_symbol_rename(cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        if linked.request.is_some() {
            return true;
        }
        let Some(dialog) = &mut self.rename.dialog else {
            if key == "enter" {
                self.submit_symbol_rename(false, cx);
            }
            return matches!(key, "enter" | "tab");
        };
        let focused = dialog.focused;
        match key {
            "enter" => self.symbol_rename_button(focused, cx),
            "tab" => {
                dialog.focused = (dialog.focused
                    + if event.keystroke.modifiers.shift {
                        3
                    } else {
                        1
                    })
                    % 4;
                self.input.line_bounds = None;
                self.reset_caret(cx);
            }
            _ if dialog.focused == 0 => return self.line_input_key(event, cx),
            _ => (),
        }
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    fn symbol_rename_button(&mut self, button: usize, cx: &mut Context<Self>) {
        if self.input_composition().is_some() {
            self.commit_composition();
            self.reset_caret(cx);
        } else if button == 3 {
            self.cancel_symbol_rename(cx);
        } else {
            self.submit_symbol_rename(button == 1, cx);
        }
    }

    pub(crate) fn render_symbol_rename_error(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnchoredLayer> {
        let (byte, message) = if let Some((target, message)) = &self.rename.error {
            (target.selection.head, message.as_str())
        } else {
            let linked = self.rename.linked.as_ref()?;
            if self.rename.dialog.is_some() {
                return None;
            }
            (linked.target.selection.head, linked.validation?)
        };
        let (anchor, area) = self.caret_anchor_rect(byte, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        Some(AnchoredLayer {
            anchor,
            area,
            prefer: Side::Below,
            gap: s.space.step_1,
            margin: s.space.step_2,
            bounds: Rc::new(Cell::new(Rect::default())),
            child: div()
                .debug_selector(|| "rename-unavailable".into())
                .max_w(length(s.metric.tooltip_max_width))
                .px(length(s.space.step_2))
                .py(length(s.space.step_1))
                .rounded(length(s.radius.sm))
                .bg(color(c.surface_overlay))
                .border(length(a.theme.shadow.popover.ring.width))
                .border_color(color(a.theme.shadow.popover.ring.color))
                .shadow(shadow(a.theme.shadow.popover))
                .text_color(color(c.text_primary))
                .child(message.to_owned())
                .into_any_element(),
        })
    }

    pub(crate) fn render_symbol_rename_dialog(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.rename.dialog.as_ref()?;
        let linked = self.rename.linked.as_ref()?;
        let waiting = linked.request.is_some();
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        let field = div()
            .id("rename-name")
            .debug_selector(|| "rename-name".into())
            .h(length(s.metric.form_field_height))
            .border(length(s.border.hairline))
            .border_color(color(if dialog.focused == 0 {
                c.focus_ring
            } else {
                c.border_default
            }))
            .rounded(length(s.radius.sm))
            .bg(color(c.surface_editor))
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let position = if this.rename.text().is_some() {
                        this.character_index_for_point(event.position, window, cx)
                    } else {
                        None
                    };
                    this.commit_composition();
                    if let Some(dialog) = &mut this.rename.dialog {
                        dialog.focused = 0;
                        if let Some(position) = position {
                            let byte = dialog.input.buffer.utf16_offset_to_byte(position);
                            dialog.input.select_pointer(
                                byte,
                                event.modifiers.shift,
                                event.click_count,
                            );
                        }
                        this.reset_caret(cx);
                        window.notify_text_input_changed(&this.focus_handle);
                    }
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx: &mut App| {
                        let Some((focus, bounds)) = owner.update(cx, |view, cx| {
                            let dialog = view.rename.dialog.as_ref()?;
                            let bounds = paint_query(
                                view,
                                QueryPaint {
                                    input: &dialog.input,
                                    placeholder: "New name",
                                    scroll: &dialog.scroll,
                                    target: measurement::Target::LineInput {
                                        session: view.popup_generation,
                                        revision: dialog.input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            view.rename.text()?;
                            view.input.line_bounds = Some(bounds);
                            Some((view.focus_handle.clone(), bounds))
                        }) else {
                            return;
                        };
                        window.handle_input(&focus, ElementInputHandler::new(bounds, owner), cx);
                    },
                )
                .size_full(),
            );
        let buttons = [(1, "Preview"), (2, "Rename"), (3, "Cancel")]
            .into_iter()
            .map(|(id, label)| {
                div()
                    .id(("rename-button", id))
                    .debug_selector(move || format!("rename-button-{label}"))
                    .h(length(s.metric.button_height))
                    .min_w(length(s.metric.button_min_width))
                    .px(length(s.space.step_3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(length(s.radius.md))
                    .border(length(s.border.hairline))
                    .border_color(color(if dialog.focused == id {
                        c.focus_ring
                    } else {
                        c.border_default
                    }))
                    .bg(color(if id == 2 {
                        c.accent_base
                    } else {
                        c.fill_active
                    }))
                    .text_color(color(if id == 2 {
                        c.text_on_accent
                    } else {
                        c.text_primary
                    }))
                    .child(label)
                    .when(!waiting || id == 3, |el| {
                        el.on_click(cx.listener(move |this, _, window, cx| {
                            this.symbol_rename_button(id, cx);
                            window.notify_text_input_changed(&this.focus_handle);
                        }))
                    })
            });
        Some(
            div()
                .id("rename-dialog-scrim")
                .absolute()
                .inset(length(s.space.step_0))
                .size_full()
                .occlude()
                .bg(color(c.surface_scrim))
                .flex()
                .justify_center()
                .child(
                    div()
                        .debug_selector(|| "rename-dialog".into())
                        .absolute()
                        .top(relative(s.metric.dialog_top_fraction))
                        .w(length(s.metric.dialog_width))
                        .p(length(s.space.step_5))
                        .bg(color(c.surface_overlay))
                        .rounded(length(s.radius.lg))
                        .shadow(shadow(a.theme.shadow.dialog))
                        .border(length(a.theme.shadow.dialog.ring.width))
                        .border_color(color(a.theme.shadow.dialog.ring.color))
                        .flex()
                        .flex_col()
                        .gap(length(s.space.step_2))
                        .child(
                            div()
                                .text_size(length(s.typography.ui_lg.size))
                                .child("Rename Symbol"),
                        )
                        .child(div().child("New name"))
                        .child(field)
                        .children(linked.validation.map(|message| div().child(message)))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(length(s.space.step_2))
                                .children(buttons),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn arrange_symbol_rename_scene(
        &mut self,
        scene: crate::state::refactor_scenes::RefactorScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.canonical_file_operation_root.as_ref() else {
            return;
        };
        let path = root.join("src/refactor/consumer.ts");
        self.open_document(path.clone(), cx);
        self.focus_editor(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..300 {
                if this
                    .update_in(cx, |this, window, cx| {
                        if !this
                            .documents
                            .active()
                            .is_some_and(|doc| doc.matches_file_path(&path) && doc.file.is_some())
                        {
                            return false;
                        }
                        this.seed_symbol_rename_scene(scene, "namedExample", window, cx);
                        true
                    })
                    .ok()
                    != Some(false)
                {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(10))
                    .await;
            }
        })
        .detach();
    }

    pub(crate) fn seed_symbol_rename_scene(
        &mut self,
        scene: crate::state::refactor_scenes::RefactorScene,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::refactor_scenes::RefactorScene::*;
        let Some(id) = self.documents.active else {
            return;
        };
        let doc = self.documents.get_mut(id).unwrap();
        let Some(key) = doc.key().cloned() else {
            return;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return;
        };
        let source = buffer.to_string();
        let mut occurrences = source
            .match_indices(name)
            .map(|(byte, name)| byte..byte + name.len());
        let Some(primary) = occurrences.next() else {
            return;
        };
        doc.selections = SelectionSet::caret(primary.start);
        let target = Target {
            epoch: self.lsp_epoch,
            generation: 0,
            document: id,
            version: doc.version,
            key,
            selection: doc.selections.selections[0],
        };
        if scene == RenameUnavailable {
            self.rename.error = Some((target, "You cannot rename this element.".into()));
        } else if let Some(session) =
            RenameSession::start(doc, primary.clone(), occurrences.collect())
        {
            let name = session.original.clone();
            self.rename.linked = Some(Linked {
                target,
                byte: primary.start,
                session,
                server: None,
                protocol: 0,
                name_kind: NameKind::Identifier,
                validation: None,
                request: None,
                continue_history: None,
                field_members: None,
            });
            if matches!(scene, RenameDialog | RenameDialogTelex) {
                self.open_symbol_rename_dialog(&name, cx);
            }
            if matches!(scene, RenameInPlaceTelex | RenameDialogTelex) {
                self.replace_and_mark_text_in_range(None, "tiếng", Some(5..5), window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn symbol_rename_scene_ready(
        &self,
        scene: crate::state::refactor_scenes::RefactorScene,
    ) -> bool {
        use crate::state::refactor_scenes::RefactorScene::*;
        match scene {
            RenameUnavailable => self.rename.error.is_some(),
            RenameInPlace => self.rename.linked.is_some() && self.composition().is_none(),
            RenameInPlaceTelex => self.rename.linked.is_some() && self.composition().is_some(),
            RenameDialog => self
                .rename
                .text()
                .is_some_and(|input| input.composition().is_none()),
            RenameDialogTelex => self
                .rename
                .text()
                .is_some_and(|input| input.composition().is_some()),
            _ => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn symbol_rename_error(&self) -> Option<&str> {
        self.rename
            .error
            .as_ref()
            .map(|(_, message)| message.as_str())
    }
}

fn prepared_range(
    buffer: &Buffer,
    encoding: Encoding,
    prepared: Prepared,
    byte: usize,
    ranges: &[Range<usize>],
) -> Option<Range<usize>> {
    match prepared {
        Prepared::Range(range) | Prepared::Placeholder { range, .. } => {
            workspace_edit_offsets(buffer, encoding, std::iter::once(range))?.pop()
        }
        Prepared::DefaultBehavior {
            default_behavior: true,
        } => ranges
            .iter()
            .find(|range| range.contains(&byte))
            .cloned()
            .or_else(|| tempest_text::word_range_at_offset(buffer, byte).ok()),
        Prepared::DefaultBehavior {
            default_behavior: false,
        } => None,
    }
}

fn multiple_files(edit: &WorkspaceEdit) -> bool {
    use tempest_lsp::workspace_edit::Operation;
    let mut first = None;
    edit.operations.iter().any(|op| match op {
        Operation::Edit { uri, .. } => *first.get_or_insert(uri) != uri,
        _ => true,
    })
}

#[cfg(test)]
#[path = "rename_tests.rs"]
mod rename_tests;
