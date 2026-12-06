//! The caret popup uses the session for delivery and the shared workspace transaction for apply.
use crate::{
    actions,
    anchored::{AnchoredLayer, CaretOverlays},
    diff_view::RowStyle,
    eslint_actions,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    refactor::{ExtractRename, Origin, PendingAction},
    refactor_popup::Mode,
    state::{
        actions::{ActionContext, ActionId},
        anchored::Side,
        dialog::Dialog,
        documents::DocumentId,
        focus::FocusRegion,
        intention_bulb::Target,
        intentions::{ActionList, EslintAction, Row, Section},
        line_input::LineInput,
        lsp::{Answer, Query, REFACTOR_PREVIEW_WAITING},
        measurement,
        refactor::{
            EditPlan, FsOp, PlanError, Preview, SourceVersions, Sources, resolve_bytes,
            resolve_with_source,
        },
        tooltip::Rect,
    },
    stylelint::FixTarget,
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{
    AnyElement, App, Context, Div, ElementInputHandler, Entity, KeyDownEvent, Modifiers,
    MouseDownEvent, ScrollStrategy, Stateful, Task, UniformListScrollHandle, Window, canvas, div,
    prelude::*, uniform_list,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempest_lsp::{
    code_action::{Action, ClientFollowup, Delivered, EditSource, Purpose, Trigger},
    lifecycle::Encoding,
    rpc::Error,
};
use tempest_text::Change;
use tokio::sync::oneshot;

const PREVIEW_DELAY: Duration = Duration::from_millis(120);
const UNAVAILABLE: &str = "Preview is not available for this action";

pub(crate) struct IntentionsPopup {
    document: DocumentId,
    anchor: usize,
    at_bulb: bool,
    pub(crate) mode: Mode,
    target: Option<Target>,
    stylelint_target: Option<FixTarget>,
    pub(crate) input: LineInput,
    pub(crate) list: ActionList,
    parent: Option<(LineInput, ActionList)>,
    pub(crate) preview: PreviewState,
    fetch: Option<Task<()>>,
    versions: Option<Rc<SourceVersions>>,
    delivery: Option<Task<()>>,
    accept_after_preview: bool,
    scroll: UniformListScrollHandle,
    query_scroll: Cell<f32>,
    bounds: Rc<Cell<Rect>>,
    preview_bounds: Rc<Cell<Rect>>,
    window: Option<gpui::AnyWindowHandle>,
    npm: Option<npm_intentions::Intention>,
    ruff: Option<python_ruff_intentions::Intention>,
}

#[derive(Default)]
pub(crate) struct IntentionsEslint {
    cached: HashMap<DocumentId, (EslintVersion, eslint_actions::Actions)>,
    running: Option<EslintRun>,
}

#[derive(Clone, PartialEq, Eq)]
struct EslintVersion {
    epoch: u64,
    key: tempest_project::DocumentKey,
    version: u64,
}

struct EslintRun {
    document: DocumentId,
    version: EslintVersion,
    cancelled: Arc<AtomicBool>,
}

impl Drop for EslintRun {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl IntentionsEslint {
    fn cancel(&self) {
        if let Some(run) = &self.running {
            run.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
pub(crate) enum PreviewState {
    #[default]
    Empty,
    Loading,
    Scope,
    Unavailable,
    Error(String),
    Ready(Rc<Prepared>),
    Hint(&'static str),
}

pub(crate) struct Prepared {
    rename: Option<ExtractRename>,
    followup: Option<(Target, tempest_lsp::command::Command)>,
    client_followup: Option<(Target, ClientFollowup)>,
    pub(crate) plan: EditPlan,
    pub(crate) model: Option<RefCell<Preview>>,
    offsets: Vec<usize>,
    diff_rows: usize,
    affected_files: usize,
}

impl Prepared {
    pub(crate) fn new(plan: EditPlan) -> Self {
        let mut paths: HashSet<_> = plan.files.iter().map(|file| file.key.path()).collect();
        paths.extend(
            plan.conflicts
                .iter()
                .map(|conflict| conflict.path.as_path()),
        );
        for op in &plan.ops {
            match op {
                FsOp::Create { path } | FsOp::Delete { path } => {
                    paths.insert(path);
                }
                FsOp::Rename { from, to } => {
                    paths.remove(to.as_path());
                    paths.insert(from);
                }
            }
        }
        let affected_files = paths.len();
        let mut offsets = Vec::new();
        let mut diff_rows = 0;
        let model = if plan.files.len() == 1 && plan.ops.is_empty() && plan.conflicts.is_empty() {
            let mut model = Preview::new(plan.clone());
            if let Some(diff) = model.diff(0) {
                for hunk in &diff.rows {
                    offsets.push(diff_rows);
                    diff_rows += hunk.len() + 1;
                }
            }
            Some(RefCell::new(model))
        } else {
            None
        };
        Self {
            rename: None,
            followup: None,
            client_followup: None,
            plan,
            model,
            offsets,
            diff_rows,
            affected_files,
        }
    }

    fn origin(&self, open_dock: bool) -> Origin {
        let mut origin = Origin::new(&self.plan.label);
        origin.preview = open_dock || self.needs_dock();
        origin.continuation = self.rename.clone();
        origin.followup = self.followup.clone();
        origin.client_followup = self.client_followup.clone();
        origin
    }

    fn needs_dock(&self) -> bool {
        self.plan.files.len() > 1 || !self.plan.ops.is_empty() || !self.plan.conflicts.is_empty()
    }
}

impl IntentionsPopup {
    pub(crate) fn new(document: DocumentId, anchor: usize, max_rows: usize) -> Self {
        Self {
            document,
            anchor,
            at_bulb: false,
            mode: Mode::Context,
            target: None,
            stylelint_target: None,
            npm: None,
            ruff: None,
            input: LineInput::default(),
            list: ActionList::new(max_rows, false),
            parent: None,
            preview: PreviewState::Empty,
            fetch: None,
            versions: None,
            delivery: None,
            accept_after_preview: false,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            bounds: Rc::default(),
            preview_bounds: Rc::default(),
            window: None,
        }
    }

    fn filter_visible(&self) -> bool {
        self.mode == Mode::Context || self.mode == Mode::Refactor && !self.list.is_scope()
    }

    pub(crate) fn numbered(&self) -> bool {
        self.mode == Mode::Refactor
            && !self.list.is_scope()
            && self.input.buffer.len_bytes() == 0
            && self.list.loaded
            && self.fetch.is_none()
            && !self.list.eslint_loading
    }

    pub(crate) fn refactor_scene_ready(&self) -> bool {
        self.bounds.get().width > 0.
    }

    fn reveal_selection(&self) {
        self.scroll.scroll_to_item(
            self.list.selected_row().unwrap_or(0),
            ScrollStrategy::Nearest,
        );
    }

    pub(crate) fn scene_ready(&self) -> bool {
        self.bounds.get().width > 0. && self.preview_bounds.get().width > 0.
    }

    pub(crate) fn measurement_scroll(&self) -> &UniformListScrollHandle {
        &self.scroll
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::ShowContextActions.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ShowContextActions, window, cx| {
                    this.open_intentions(window, cx);
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn intentions_target(&self) -> Option<Target> {
        let doc = self.documents.active()?;
        if self.server_trust() != Some(true)
            || doc.read_only_reason.is_some()
            || !doc.mode.language_features_enabled()
        {
            return None;
        }
        let picked = self.language_action_target(doc.id)?;
        picked.connection.capabilities.code_action.as_ref()?;
        Some(Target {
            epoch: self.intentions_epoch(&picked),
            generation: picked.connection.generation,
            document: doc.id,
            version: doc.version,
            key: picked.key?.clone(),
            selection: *doc.selections.selections.first()?,
        })
    }

    fn intentions_epoch(&self, picked: &crate::web_completion::Target<'_>) -> u64 {
        // Replacing a web session can reuse the old handshake generation.
        picked.origin.map_or(self.lsp_epoch, |(server, _)| server.0)
    }

    pub(crate) fn intentions_connection(
        &self,
        target: &Target,
    ) -> Option<crate::web_completion::Target<'_>> {
        let picked = self.language_action_target(target.document)?;
        (self.server_trust() == Some(true)
            && picked.key == Some(&target.key)
            && self.intentions_epoch(&picked) == target.epoch
            && picked.connection.generation == target.generation)
            .then_some(picked)
    }

    fn intentions_sources(&self, document: DocumentId) -> Sources {
        if let Some(kind) = self.web_action_server_kind(document) {
            return Sources::capture(&self.documents, |key| self.web_document_version(kind, key));
        }
        self.refactor_sources()
    }

    pub(crate) fn open_intentions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.defer_starting_rust_window_action(window, cx, Self::open_intentions) {
            return;
        }
        self.open_intentions_at(false, window, cx);
    }

    pub(crate) fn open_intentions_at(
        &mut self,
        at_bulb: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_caret_actions(Mode::Context, at_bulb, window, cx);
    }

    pub(crate) fn open_refactor_picker(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_caret_actions(mode, false, window, cx);
    }

    fn open_caret_actions(
        &mut self,
        mode: Mode,
        at_bulb: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.break_edit_run();
        self.sync_language_server(cx);
        if mode == Mode::Context && self.open_stylelint_intentions(window, cx) {
            return;
        }
        if mode == Mode::Context && self.open_npm_intentions(window, cx) {
            return;
        }
        if mode == Mode::Context && self.open_ruff_intentions(window, cx) {
            return;
        }
        let Some(target) = self.intentions_target() else {
            return;
        };
        let kind = self.web_action_server_kind(target.document);
        if kind.is_some() {
            self.sync_web_document_for_action(target.document, cx);
        }
        self.close_completion();
        self.close_signature();
        let mut popup = IntentionsPopup::new(
            target.document,
            target.selection.head,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        popup.at_bulb = at_bulb;
        popup.window = Some(window.window_handle());
        popup.mode = mode;
        popup.list.server = kind;
        popup.list.rename = !matches!(mode, Mode::Family(_)) && self.rename_target().is_some();
        popup.list.refactor_families = mode == Mode::Refactor;
        popup.list.project_file = mode == Mode::Refactor
            && self
                .canonical_file_operation_root
                .as_ref()
                .is_some_and(|root| target.key.path().starts_with(root));
        if mode == Mode::Refactor
            && crate::refactor_gen::script_language(target.key.path()).is_some()
        {
            popup.list.local.push(ActionId::IntroduceField);
            popup.list.local.push(ActionId::ChangeSignature);
            popup.list.local.push(ActionId::SafeDelete);
        }
        if mode == Mode::Refactor && crate::state::react_refactor::jsx_path(target.key.path()) {
            popup.list.local.push(ActionId::ExtractComponent);
            popup.list.local.push(ActionId::ConvertToFunctionComponent);
            popup.list.local.push(ActionId::ConvertToClassComponent);
        }
        if !matches!(mode, Mode::Family(_))
            && let Some(actions) = self.cached_intentions(&target)
        {
            let mut actions: Vec<_> = actions
                .iter()
                .filter(|action| match mode {
                    Mode::Context => action.is_supported_for(kind),
                    _ => crate::state::refactor_menu::is_refactoring(action),
                })
                .cloned()
                .collect();
            crate::state::move_symbol::retain_eligible_actions(&mut actions, || {
                self.move_symbol_eligible(&target)
            });
            if !actions.is_empty() {
                popup.list.replace(actions, "");
            }
        }
        self.intentions = Some(popup);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        self.request_intentions(target.clone(), cx);
        if !matches!(mode, Mode::Family(_)) {
            self.request_eslint(target, cx);
        } else {
            self.intentions_eslint.cancel();
        }
    }

    fn request_eslint(&mut self, target: Target, cx: &mut Context<Self>) {
        if !self.eslint_intentions_allowed(target.document) {
            return;
        }
        let (Some(popup), Some(buffer)) = (
            self.intentions.as_mut(),
            self.documents
                .get(target.document)
                .and_then(|doc| doc.buffer.as_ref()),
        ) else {
            return;
        };
        let version = EslintVersion {
            epoch: target.epoch,
            key: target.key,
            version: target.version,
        };
        self.intentions_eslint.cached.retain(|id, (cached, _)| {
            cached.epoch == self.lsp_epoch
                && self
                    .documents
                    .get(*id)
                    .is_some_and(|doc| doc.version == cached.version)
        });
        if let Some((cached, actions)) = self.intentions_eslint.cached.get(&target.document)
            && cached == &version
        {
            let actions = actions.for_line(buffer.byte_to_line(target.selection.head));
            self.install_eslint_actions(actions, cx);
            return;
        }
        let list = popup
            .parent
            .as_mut()
            .map_or(&mut popup.list, |(_, list)| list);
        if !list.eslint_loading {
            list.begin_eslint();
        }
        if let Some(run) = &self.intentions_eslint.running {
            if run.document != target.document || run.version != version {
                self.intentions_eslint.cancel();
            }
            // Finish the current request before queuing another picker snapshot.
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let Some(actions) = self.eslint_intention_actions(target.document, cancelled.clone(), cx)
        else {
            self.install_eslint_actions(Vec::new(), cx);
            return;
        };
        self.intentions_eslint.running = Some(EslintRun {
            document: target.document,
            version,
            cancelled,
        });
        cx.spawn(async move |this, cx| {
            let actions = actions.await;
            let _ = this.update(cx, |this, cx| {
                let failed = this.intentions_eslint.running.take().and_then(|run| {
                    if run.cancelled.load(Ordering::Relaxed) {
                        return None;
                    }
                    if let Some(actions) = actions {
                        this.intentions_eslint
                            .cached
                            .insert(run.document, (run.version.clone(), actions));
                        return None;
                    }
                    Some(run)
                });
                let waiting = this
                    .intentions
                    .as_ref()
                    .filter(|popup| {
                        popup.list.eslint_loading
                            || popup
                                .parent
                                .as_ref()
                                .is_some_and(|(_, list)| list.eslint_loading)
                    })
                    .and_then(|popup| popup.target.clone());
                if let Some(target) = waiting
                    && this.ensure_current_intentions(cx)
                {
                    if failed.is_some_and(|run| {
                        run.document == target.document
                            && run.version.epoch == target.epoch
                            && run.version.key == target.key
                            && run.version.version == target.version
                    }) {
                        this.install_eslint_actions(Vec::new(), cx);
                    } else {
                        this.request_eslint(target, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn clear_intentions_eslint(&mut self, cx: &mut Context<Self>) -> bool {
        self.intentions_eslint.cancel();
        self.intentions_eslint.cached.clear();
        let Some(popup) = self.intentions.as_ref().filter(|popup| {
            popup.target.is_some()
                && (popup.list.has_eslint()
                    || popup
                        .parent
                        .as_ref()
                        .is_some_and(|(_, list)| list.has_eslint()))
        }) else {
            return false;
        };
        let selected = popup
            .list
            .selected()
            .is_some_and(|entry| entry.eslint.is_some());
        self.install_eslint_actions(Vec::new(), cx);
        selected
    }

    fn install_eslint_actions(&mut self, actions: Vec<EslintAction>, cx: &mut Context<Self>) {
        let popup = self.intentions.as_mut().unwrap();
        if let Some((input, list)) = &mut popup.parent {
            list.replace_eslint(actions, &input.text());
        } else if popup.list.replace_eslint(actions, &popup.input.text()) {
            self.preview_intention(cx);
        }
        cx.notify();
    }

    pub(crate) fn intentions_request(
        &self,
        target: &Target,
        query: Query,
    ) -> Option<oneshot::Receiver<Result<Answer, Error>>> {
        Some(
            self.intentions_connection(target)?
                .send(target.version, query),
        )
    }

    fn request_intentions(&mut self, target: Target, cx: &mut Context<Self>) {
        let mode = self.intentions.as_ref().unwrap().mode;
        let query = Query::CodeActions {
            range: target.selection.range(),
            only: if mode == Mode::Context {
                Vec::new()
            } else {
                vec!["refactor".into()]
            },
            trigger: Trigger::Invoked,
        };
        let versions = Rc::new(self.intentions_sources(target.document).versions());
        let Some(incoming) = self.intentions_request(&target, query) else {
            self.close_intentions(cx);
            return;
        };
        let popup = self.intentions.as_mut().unwrap();
        popup.versions = Some(versions);
        if let Some((input, list)) = popup.parent.take() {
            popup.input = input;
            popup.list = list;
        }
        if popup.list.has_eslint() {
            popup.list.replace_eslint(Vec::new(), &popup.input.text());
        }
        popup.anchor = target.selection.head;
        popup.target = Some(target.clone());
        popup.delivery = None;
        popup.preview = PreviewState::Empty;
        popup.accept_after_preview = false;
        popup.fetch = Some(cx.spawn(async move |this, cx| {
            let response = incoming.await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .intentions
                    .as_ref()
                    .and_then(|popup| popup.target.as_ref())
                    != Some(&target)
                {
                    return;
                }
                this.intentions.as_mut().unwrap().fetch = None;
                if !this.ensure_current_intentions(cx) {
                    return;
                }
                match response {
                    Ok(Ok(Answer::CodeActions(actions))) => {
                        if mode == Mode::Context {
                            this.refresh_intention_bulb(&target, &actions);
                        }
                        this.receive_caret_actions(mode, target, actions, cx);
                    }
                    Ok(Err(error)) if matches!(mode, Mode::Family(_)) => {
                        this.close_intentions(cx);
                        this.intention_failed(error.to_string(), cx);
                    }
                    _ => this.receive_caret_actions(mode, target, Vec::new(), cx),
                }
            });
        }));
        cx.notify();
    }

    fn receive_caret_actions(
        &mut self,
        mode: Mode,
        target: Target,
        mut actions: Vec<Action>,
        cx: &mut Context<Self>,
    ) {
        crate::state::move_symbol::retain_eligible_actions(&mut actions, || {
            self.move_symbol_eligible(&target)
        });
        if let Mode::Family(family) = mode {
            let mut choices = family.choices(actions);
            match choices.len() {
                0 => {
                    self.close_intentions(cx);
                    self.refactor_unavailable(family, cx);
                }
                1 if family == crate::state::refactor_menu::Family::Move
                    && !crate::move_symbol::needs_target(&choices[0]) =>
                {
                    self.adopt_intentions(choices, cx);
                }
                1 => self.deliver_intention_for_apply(target, choices.remove(0), cx),
                _ => {
                    let popup = self.intentions.as_mut().unwrap();
                    popup.list = ActionList::new(
                        cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
                        true,
                    );
                    self.adopt_intentions(choices, cx);
                }
            }
            return;
        }
        if mode == Mode::Refactor {
            actions.retain(crate::state::refactor_menu::is_refactoring);
        }
        self.adopt_intentions(actions, cx);
    }

    pub(crate) fn adopt_intentions(&mut self, actions: Vec<Action>, cx: &mut Context<Self>) {
        let popup = self.intentions.as_mut().unwrap();
        popup.list.replace(actions, &popup.input.text());
        self.preview_intention(cx);
    }

    /// Check before moving or applying old rows and again when replies arrive.
    fn ensure_current_intentions(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(current) = self.ensure_current_stylelint_intentions(cx) {
            return current;
        }
        if let Some(current) = self.ensure_current_npm_intentions(cx) {
            return current;
        }
        if let Some(current) = self.ensure_current_ruff_intentions(cx) {
            return current;
        }
        let Some(previous) = self
            .intentions
            .as_ref()
            .and_then(|popup| popup.target.as_ref())
        else {
            return self.intentions.is_some();
        };
        let Some(current) = self.intentions_target() else {
            self.close_intentions(cx);
            return false;
        };
        if current.document != previous.document || current.key != previous.key {
            self.close_intentions(cx);
            return false;
        }
        if current != *previous {
            self.intentions_eslint.cancel();
            self.intentions.as_mut().unwrap().at_bulb = false;
            self.sync_language_server(cx);
            if self.web_action_server_kind(current.document).is_some() {
                self.sync_web_document_for_action(current.document, cx);
            }
            self.request_intentions(current, cx);
            return false;
        }
        self.eslint_intentions_allowed(current.document) || !self.clear_intentions_eslint(cx)
    }

    fn preview_intention(&mut self, cx: &mut Context<Self>) {
        let popup = self.intentions.as_mut().unwrap();
        popup.delivery = None;
        popup.accept_after_preview = false;
        popup.reveal_selection();
        popup.preview = PreviewState::Empty;
        cx.notify();
        let Some(entry) = popup.list.selected() else {
            return;
        };
        if let Some(action) = &entry.eslint {
            if popup.fetch.is_none()
                && let Some(target) = popup.target.clone()
            {
                let action = action.clone();
                self.preview_eslint(target, action, cx);
            }
            return;
        }
        if entry.choices.is_empty() {
            return;
        }
        if entry.choices.len() > 1 {
            popup.preview = PreviewState::Scope;
            return;
        }
        if crate::move_symbol::needs_target(&entry.choices[0]) {
            popup.preview = PreviewState::Hint(crate::state::move_symbol::HINT);
            return;
        }
        let Some(target) = popup.target.clone() else {
            return;
        };
        if popup.fetch.is_some() {
            return;
        }
        let action = entry.choices[0].clone();
        let listing_versions = popup.versions.clone();
        popup.preview = PreviewState::Loading;
        popup.delivery = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            let Some((incoming, versions)) = this
                .update(cx, |this, cx| {
                    if !this.ensure_current_intentions(cx) {
                        return None;
                    }
                    let versions = listing_versions
                        .filter(|_| uses_listing_versions(&action))
                        .unwrap_or_else(|| {
                            Rc::new(this.intentions_sources(target.document).versions())
                        });
                    let incoming = this.intentions_request(
                        &target,
                        Query::Deliver {
                            action: action.clone(),
                            purpose: Purpose::Preview,
                        },
                    )?;
                    Some((incoming, versions))
                })
                .ok()
                .flatten()
            else {
                return;
            };
            let answer = incoming.await;
            let preview = match answer {
                Ok(Ok(Answer::Delivered(delivered))) => {
                    let delivered = if action.kind.as_deref() == Some("refactor.move.newFile") {
                        crate::state::move_symbol::prepare_delivery(delivered)
                    } else {
                        delivered
                    };
                    let task = this
                        .update(cx, |this, cx| {
                            if !this.ensure_current_intentions(cx) {
                                return None;
                            }
                            this.resolve_intention(delivered, &target, &action.title, &versions, cx)
                        })
                        .ok()
                        .flatten();
                    match task {
                        Some(task) => match task.await {
                            Ok(prepared) => PreviewState::Ready(Rc::new(prepared)),
                            Err(error) => PreviewState::Error(error),
                        },
                        None => PreviewState::Unavailable,
                    }
                }
                Ok(Err(error)) => PreviewState::Error(error.to_string()),
                _ => PreviewState::Unavailable,
            };
            let _ = this.update(cx, |this, cx| {
                this.finish_intention_preview(&target, preview, cx);
            });
        }));
    }

    fn preview_eslint(&mut self, target: Target, action: EslintAction, cx: &mut Context<Self>) {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let sources = Sources::capture(&self.documents, |_| None);
        let edit_target = target.clone();
        let task = cx.background_executor().spawn(async move {
            let mut plan = resolve_bytes(
                &edit_target.key,
                Some(edit_target.version),
                vec![Change::new(action.fix.range, action.fix.text)],
                &sources,
                &root,
            )?;
            plan.label = action.title;
            Ok::<_, crate::state::refactor::PlanError>(Prepared::new(plan))
        });
        let popup = self.intentions.as_mut().unwrap();
        popup.preview = PreviewState::Loading;
        popup.delivery = Some(cx.spawn(async move |this, cx| {
            let preview = match task.await {
                Ok(prepared) => PreviewState::Ready(Rc::new(prepared)),
                Err(error) => PreviewState::Error(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.finish_intention_preview(&target, preview, cx);
            });
        }));
    }

    fn finish_intention_preview(
        &mut self,
        target: &Target,
        preview: PreviewState,
        cx: &mut Context<Self>,
    ) {
        if self.ensure_current_intentions(cx)
            && self
                .intentions
                .as_ref()
                .and_then(|popup| popup.target.as_ref())
                == Some(target)
        {
            let popup = self.intentions.as_mut().unwrap();
            popup.preview = preview;
            if popup.accept_after_preview && popup.input.composition().is_none() {
                self.accept_intention(false, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn resolve_intention(
        &self,
        delivered: Delivered,
        target: &Target,
        label: &str,
        versions: &SourceVersions,
        cx: &Context<Self>,
    ) -> Option<Task<Result<Prepared, String>>> {
        let (edit, source, rename, followup, client_followup) = match delivered {
            Delivered::Edit {
                edit,
                source,
                rename,
                client_followup,
            } => (
                edit,
                source,
                rename,
                None,
                client_followup.map(|command| (target.clone(), command)),
            ),
            Delivered::EditThenCommand {
                edit,
                source,
                command,
            } => (edit, source, None, Some((target.clone(), command)), None),
            _ => return None,
        };
        let connection = self.intentions_connection(target)?.connection;
        let root = self.canonical_file_operation_root.clone()?;
        let encoding = match source {
            EditSource::TsserverRequest => Encoding::Utf16,
            _ => connection.encoding,
        };
        if self.intentions_target().as_ref() != Some(target) {
            return None;
        }
        let sources = self
            .intentions_sources(target.document)
            .at_request(versions, None);
        let web = self.web_action_server_kind(target.document).is_some();
        let label = label.to_owned();
        let target = target.clone();
        Some(cx.background_executor().spawn(async move {
            let mut plan =
                resolve_with_source(&edit, encoding, &sources, &root, source).map_err(|error| {
                    if web {
                        let relative = |path: std::path::PathBuf| {
                            path.strip_prefix(&root).unwrap_or(&path).to_owned()
                        };
                        return match error {
                            PlanError::Stale(path) => PlanError::Stale(relative(path)),
                            PlanError::InvalidRange(path) => {
                                PlanError::InvalidRange(relative(path))
                            }
                            PlanError::Overlap(path) => PlanError::Overlap(relative(path)),
                            error => error,
                        }
                        .to_string();
                    }
                    error.to_string()
                })?;
            if followup.is_some() && !plan.ops.is_empty() {
                return Err("A follow-up command for resource changes is unsupported".into());
            }
            plan.label = label;
            let rename = rename.and_then(|position| ExtractRename::new(target, position, &plan));
            let mut prepared = Prepared::new(plan);
            prepared.rename = rename;
            prepared.followup = followup;
            prepared.client_followup = client_followup;
            Ok(prepared)
        }))
    }

    fn accept_intention(&mut self, open_dock: bool, cx: &mut Context<Self>) {
        self.sync_intentions(cx);
        if !self.ensure_current_intentions(cx) {
            return;
        }
        let popup = self.intentions.as_ref().unwrap();
        if popup.fetch.is_some() || popup.input.composition().is_some() {
            return;
        }
        if self.accept_stylelint_intention(cx) {
            return;
        }
        if self.accept_npm_intention(cx) {
            return;
        }
        if self.accept_ruff_intention(cx) {
            return;
        }
        let popup = self.intentions.as_mut().unwrap();
        let Some(entry) = popup.list.selected() else {
            return;
        };
        if entry.section == Section::MoreRefactorings {
            let action = entry.local;
            self.close_intentions(cx);
            self.popup_action = action;
            return;
        }
        if entry.section == Section::Rename {
            let byte = popup.anchor;
            self.close_intentions(cx);
            self.begin_symbol_rename(byte, None, cx);
            return;
        }
        match &popup.preview {
            PreviewState::Loading => popup.accept_after_preview = true,
            PreviewState::Scope => {
                let choices = entry.choices.clone();
                let mut list = ActionList::new(
                    cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
                    true,
                );
                list.replace(choices, "");
                popup.parent = Some((
                    std::mem::take(&mut popup.input),
                    std::mem::replace(&mut popup.list, list),
                ));
                self.preview_intention(cx);
            }
            PreviewState::Ready(prepared) => {
                let plan = prepared.plan.clone();
                let origin = prepared.origin(open_dock);
                self.close_intentions(cx);
                self.start_refactor(plan, origin, cx);
            }
            PreviewState::Unavailable | PreviewState::Empty => {
                if let Some(target) = popup.target.clone()
                    && let Some(action) = entry.choices.first().cloned()
                {
                    self.deliver_intention_for_apply(target, action, cx);
                }
            }
            PreviewState::Error(error) => {
                let error = error.clone();
                self.close_intentions(cx);
                self.intention_failed(error, cx);
            }
            PreviewState::Hint(_) => {
                if let Some(target) = popup.target.clone()
                    && let Some(action) = entry.choices.first().cloned()
                {
                    self.deliver_intention_for_apply(target, action, cx);
                }
            }
        }
    }

    fn deliver_intention_for_apply(
        &mut self,
        target: Target,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        if crate::state::move_symbol::is_move(&action) && !self.move_symbol_eligible(&target) {
            self.close_intentions(cx);
            self.refactor_unavailable(crate::state::refactor_menu::Family::Move, cx);
            return;
        }
        if crate::move_symbol::needs_target(&action) {
            let window = self.intentions.as_ref().and_then(|popup| popup.window);
            self.close_intentions(cx);
            if let Some(window) = window {
                let owner = cx.entity().downgrade();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if this.intentions_target().as_ref() == Some(&target) {
                                this.open_move_symbol(target, action, window, cx);
                            }
                        });
                    });
                });
            }
            return;
        }
        let versions = self
            .intentions
            .as_ref()
            .and_then(|popup| popup.versions.clone())
            .filter(|_| uses_listing_versions(&action))
            .unwrap_or_else(|| Rc::new(self.intentions_sources(target.document).versions()));
        self.close_intentions(cx);
        let title = action.title.clone();
        self.start_intention_delivery(
            target,
            versions,
            title,
            Query::Deliver {
                action,
                purpose: Purpose::Apply,
            },
            None,
            cx,
        );
    }

    pub(crate) fn run_intention_followup(
        &mut self,
        mut target: Target,
        command: tempest_lsp::command::Command,
        revision: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if !self.action_document_is_live(&target) {
            self.intention_failed(
                "The follow-up command's document is no longer open".into(),
                cx,
            );
            return;
        }
        target.version = self.documents.get(target.document).unwrap().version;
        let versions = Rc::new(self.refactor_sources().versions());
        let title = command.title.clone();
        self.start_intention_delivery(
            target,
            versions,
            title,
            Query::Followup {
                command,
                owner_id: 0,
            },
            revision,
            cx,
        );
    }

    pub(crate) fn run_client_intention_followup(
        &mut self,
        target: &Target,
        command: ClientFollowup,
        from_preview: bool,
        cx: &mut Context<Self>,
    ) {
        if self.documents.active != Some(target.document)
            || self.intentions_connection(target).is_none()
        {
            return;
        }
        if from_preview
            && !self.dock.maximized()
            && self.tool_window_focused(crate::state::dock::ToolWindowId::RefactorPreview)
        {
            self.focus.set(FocusRegion::Editor);
        }
        if !self.editor_focused() {
            return;
        }
        match command {
            ClientFollowup::Rename => {
                let doc = self.documents.active().unwrap();
                if let Some(selection) = doc.selections.selections.first() {
                    self.begin_symbol_rename(selection.head, None, cx);
                }
            }
            ClientFollowup::SignatureHelp => {
                self.show_signature_help(cx);
            }
        }
    }

    pub(crate) fn start_intention_delivery(
        &mut self,
        target: Target,
        versions: Rc<SourceVersions>,
        title: String,
        query: Query,
        continue_history: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if self.refactor.pending_action.is_some() {
            self.intention_failed(REFACTOR_PREVIEW_WAITING.into(), cx);
            return;
        }
        if self.file_operation || self.save_batch.is_some() {
            self.refactor_busy_notice(cx);
            return;
        }
        self.refactor.cancel_pending_preview();
        let id = self.refactor.request_id;
        let query = match query {
            Query::Deliver { action, .. } => Query::ApplyAction {
                action,
                owner_id: id,
            },
            Query::Followup { command, .. } => Query::Followup {
                command,
                owner_id: id,
            },
            _ => unreachable!("expected a code action request"),
        };
        let Some(incoming) = self.intentions_request(&target, query) else {
            return;
        };
        let target = Rc::new(target);
        let request_target = target.clone();
        let request_versions = versions.clone();
        let task = cx.spawn(async move |this, cx| {
            let target = request_target;
            let result = incoming.await;
            let task = this
                .update(cx, |this, cx| {
                    if !this.is_current_intention_delivery(&target) {
                        return None;
                    }
                    let task = match result {
                        Ok(Ok(Answer::Delivered(delivered))) => this.resolve_intention(
                            delivered,
                            &target,
                            &title,
                            &request_versions,
                            cx,
                        ),
                        Ok(Err(error)) => {
                            this.intention_failed(error.to_string(), cx);
                            None
                        }
                        _ => None,
                    };
                    if task.is_none() {
                        this.finish_intention_delivery();
                    }
                    task
                })
                .ok()
                .flatten();
            if let Some(task) = task {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    if !this.is_current_intention_delivery(&target) {
                        return;
                    }
                    this.finish_intention_delivery();
                    if this.intentions_target().as_ref() == Some(target.as_ref()) {
                        match result {
                            Ok(prepared) => {
                                let origin = prepared.origin(false);
                                this.start_refactor(prepared.plan, origin, cx);
                            }
                            Err(error) => this.intention_failed(error, cx),
                        }
                    }
                });
            }
        });
        self.refactor.pending_action = Some(PendingAction {
            id,
            target,
            versions,
            continue_history,
            task,
        });
    }

    fn is_current_intention_delivery(&self, target: &Rc<Target>) -> bool {
        self.refactor
            .pending_action
            .as_ref()
            .is_some_and(|pending| Rc::ptr_eq(&pending.target, target))
    }

    fn finish_intention_delivery(&mut self) {
        if let Some(pending) = self.refactor.pending_action.take() {
            pending.task.detach();
        }
        self.invalidate_held_preview();
    }

    fn intention_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.replace_dialog(Some(Dialog::notice(
            "Context action failed".into(),
            message,
        )));
        cx.notify();
    }

    pub(crate) fn intentions_input_focused(&self) -> bool {
        self.intentions_focused()
            && self
                .intentions
                .as_ref()
                .is_some_and(IntentionsPopup::filter_visible)
    }

    fn intentions_focused(&self) -> bool {
        self.intentions.is_some()
            && self.focus.owns(FocusRegion::Editor)
            && self.dialog.is_none()
            && self.clone_dialog.is_none()
            && self.run_dialog.is_none()
            && self.menu.is_none()
            && self.line_input.is_none()
            && !self.quit_started
    }

    pub(crate) fn sync_intentions(&mut self, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.intentions else {
            return;
        };
        if self.documents.active != Some(popup.document) || !self.intentions_focused() {
            self.close_intentions(cx);
            return;
        }
        let popup = self.intentions.as_ref().unwrap();
        if popup.npm.is_some() && !self.ensure_current_intentions(cx) {
            return;
        }
        let popup = self.intentions.as_ref().unwrap();
        if popup.ruff.is_some() && !self.ensure_current_intentions(cx) {
            return;
        }
        let popup = self.intentions.as_ref().unwrap();
        if (popup.stylelint_target.is_some()
            || popup.list.has_eslint()
            || popup
                .parent
                .as_ref()
                .is_some_and(|(_, list)| list.has_eslint()))
            && !self.ensure_current_intentions(cx)
        {
            return;
        }
        let popup = self.intentions.as_mut().unwrap();
        let query = popup.input.text();
        if let Some(selection_changed) = popup.list.filter(&query) {
            popup.accept_after_preview = false;
            if selection_changed {
                self.preview_intention(cx);
            } else {
                popup.reveal_selection();
            }
        }
    }

    pub(crate) fn close_intentions(&mut self, cx: &mut Context<Self>) {
        if let Some(popup) = self.intentions.take() {
            self.intentions_eslint.cancel();
            if popup.input.composition().is_some() {
                self.input.composition_generation += 1;
            }
            self.input.line_bounds = None;
            self.reset_caret(cx);
        }
    }

    pub(crate) fn dismiss_intentions_at(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if let Some(popup) = &self.intentions {
            let x = event.position.x.into();
            let y = event.position.y.into();
            if !popup.bounds.get().contains(x, y) && !popup.preview_bounds.get().contains(x, y) {
                self.close_intentions(cx);
            }
        }
    }

    pub(crate) fn intentions_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.intentions_focused() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let composing = self
            .intentions
            .as_ref()
            .unwrap()
            .input
            .composition()
            .is_some();
        if composing && matches!(key, "enter" | "escape" | "tab") {
            self.intentions.as_mut().unwrap().accept_after_preview = false;
            match key {
                "enter" => self.commit_composition(),
                "escape" => self.clear_composition(),
                _ => (),
            }
            self.reset_caret(cx);
        } else {
            match key {
                "enter" if event.keystroke.modifiers == Modifiers::default() => {
                    self.accept_picker(window, cx);
                }
                "enter" => (),
                "escape" => {
                    let popup = self.intentions.as_mut().unwrap();
                    if let Some((input, list)) = popup.parent.take() {
                        popup.input = input;
                        popup.list = list;
                        self.preview_intention(cx);
                    } else {
                        self.close_intentions(cx);
                    }
                }
                "up" | "down" | "pageup" | "pagedown" => {
                    self.sync_intentions(cx);
                    if self.ensure_current_intentions(cx)
                        && self.intentions.as_mut().unwrap().list.move_selection(key)
                    {
                        self.preview_intention(cx);
                    }
                }
                "tab" => (),
                _ if event.keystroke.modifiers == Modifiers::default()
                    && !composing
                    && matches!(key, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
                    && self.intentions.as_ref().is_some_and(|p| {
                        p.mode == Mode::Refactor
                            && !p.list.is_scope()
                            && p.input.buffer.len_bytes() == 0
                    }) =>
                {
                    self.accept_refactor_number(usize::from(key.as_bytes()[0] - b'1'), window, cx);
                }
                _ if !self.intentions.as_ref().unwrap().filter_visible() => (),
                _ if !self.line_input_key(event, cx) => return false,
                _ => (),
            }
        }
        window.notify_text_input_changed(&self.focus_handle);
        true
    }
}

impl Foundation {
    fn accept_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project_copy = self
            .intentions
            .as_ref()
            .and_then(|popup| popup.list.selected())
            .filter(|entry| matches!(entry.section, crate::state::intentions::Section::Project))
            .map(|entry| entry.title == crate::state::refactor_menu::COPY_FILE_TITLE);
        if let Some(copy) = project_copy {
            if self.ensure_current_intentions(cx)
                && let Some(popup) = self.intentions.as_ref()
                && popup.fetch.is_none()
                && popup.input.composition().is_none()
                && let Some(doc) = self.documents.active()
            {
                let source = doc.path.clone();
                self.close_intentions(cx);
                if copy {
                    self.open_copy_dialog(source, window, cx);
                } else {
                    self.open_move_dialog(source, window, cx);
                }
            }
        } else {
            self.accept_intention(false, cx);
        }
    }

    fn accept_refactor_number(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_intentions(cx);
        if !self.ensure_current_intentions(cx) {
            return;
        }
        let popup = self.intentions.as_mut().unwrap();
        if popup.fetch.is_some() || !popup.numbered() || popup.input.composition().is_some() {
            return;
        }
        if let Some(entry) = popup.list.get(index) {
            if popup.list.select(index, &entry.identity()) {
                self.preview_intention(cx);
            }
            self.accept_picker(window, cx);
        }
    }

    pub(crate) fn render_intentions(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<CaretOverlays> {
        let popup = self.intentions.as_ref()?;
        let (anchor, area) = if popup.at_bulb {
            self.intention_bulb_bounds(a, window, cx)?
        } else {
            self.caret_anchor_rect(popup.anchor, window, cx)?
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let count = popup.list.rows.len();
        let rows = count.max(1).min(s.metric.picker_max_rows as usize);
        let filter = div()
            .relative()
            .flex_shrink_0()
            .h(length(s.metric.picker_input_height))
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .debug_selector(|| "intentions-filter".into())
            .child(filter_input(cx.entity()));
        let list = surface(a)
            .id("intentions-popup")
            .debug_selector(|| "intentions-popup".into())
            .w(length(s.metric.intentions_width))
            .when(popup.mode != Mode::Context, |el| {
                el.child(
                    div()
                        .px(length(s.metric.menu_row_padding_x))
                        .py(length(s.space.step_1))
                        .text_color(color(c.text_secondary))
                        .child(match popup.mode {
                            Mode::Refactor if !popup.list.is_scope() => "Refactor This",
                            Mode::Family(family) if !popup.list.is_scope() => {
                                family.id().spec().title
                            }
                            _ => "Choose Scope",
                        })
                        .debug_selector(|| "refactor-picker-heading".into()),
                )
            })
            .when(popup.filter_visible(), |el| el.child(filter))
            .child(
                div()
                    .min_h(length(s.space.step_0))
                    .h(length(rows as f32 * s.metric.picker_row_height))
                    .when(count > 0, |el| {
                        el.child(
                            uniform_list(
                                "intentions-list",
                                count,
                                cx.processor(|this, range: Range<usize>, _, cx| {
                                    range
                                        .map(|row| this.render_intention_row(row, cx))
                                        .collect()
                                }),
                            )
                            .size_full()
                            .track_scroll(&popup.scroll)
                            .when(
                                crate::measurement::refactor_measurement_active(),
                                |list| {
                                    list.with_decoration(
                                        crate::measurement::RefactorListPaint::actions(
                                            popup.input.revision,
                                        ),
                                    )
                                },
                            ),
                        )
                    })
                    .when(count == 0, |el| {
                        el.child(self.intention_status(
                            match (
                                popup.mode,
                                popup.fetch.is_some(),
                                popup.input.text().is_empty(),
                            ) {
                                (Mode::Context, true, _) => "Looking for context actions…",
                                (_, true, _) => "Looking for refactorings…",
                                (Mode::Context, false, true) => "No context actions",
                                (_, false, true) => "No refactorings at the caret",
                                (_, false, false) => "No matching actions",
                            },
                            a,
                        ))
                    }),
            );
        Some(CaretOverlays {
            signature: None,
            completion: Some(AnchoredLayer {
                anchor,
                area,
                prefer: Side::Below,
                gap: s.metric.anchored_gap,
                margin: s.space.step_2,
                bounds: popup.bounds.clone(),
                child: list.into_any_element(),
            }),
            documentation: self.render_intention_preview(popup, a, cx),
            documentation_bounds: popup.preview_bounds.clone(),
            panel_gap: s.space.step_0,
        })
    }

    fn render_intention_row(&self, row: usize, cx: &Context<Self>) -> AnyElement {
        let popup = self.intentions.as_ref().unwrap();
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let element = div()
            .h(length(s.metric.picker_row_height))
            .w_full()
            .flex()
            .items_center()
            .px(length(s.metric.menu_row_padding_x));
        match popup.list.rows[row] {
            Row::Section(section) => element
                .debug_selector(move || format!("intentions-section-{row}"))
                .text_color(color(c.text_muted))
                .text_size(length(s.typography.ui_xs.size))
                .child(if section == Section::Eslint && popup.list.eslint_loading {
                    "ESLint…"
                } else {
                    section.title()
                })
                .into_any_element(),
            Row::Action(index) => {
                let identity = popup.list.entry(index).identity();
                element
                    .id(("intentions-action", row))
                    .debug_selector(move || format!("intentions-action-{index}"))
                    .cursor_pointer()
                    .hover(|el| el.bg(color(c.fill_hover)))
                    .when(popup.list.selected_index() == Some(index), |el| {
                        el.bg(color(c.fill_selected))
                    })
                    .child(div().min_w(length(s.space.step_0)).truncate().child(
                        if popup.numbered() {
                            format!("{}. {}", index + 1, popup.list.entry(index).title)
                        } else {
                            popup.list.entry(index).title.clone()
                        },
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.ensure_current_intentions(cx)
                            && this
                                .intentions
                                .as_mut()
                                .unwrap()
                                .list
                                .select(index, &identity)
                        {
                            this.preview_intention(cx);
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    fn intention_status(&self, message: impl Into<gpui::SharedString>, a: &ThemeAdapter) -> Div {
        div()
            .px(length(a.scales.metric.menu_row_padding_x))
            .py(length(a.scales.space.step_1))
            .text_color(color(a.theme.color.text_muted))
            .child(message.into())
    }

    fn render_intention_preview(
        &self,
        popup: &IntentionsPopup,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let s = &a.scales;
        let c = &a.theme.color;
        let pane = surface(a)
            .id("intentions-preview")
            .debug_selector(|| "intentions-preview".into())
            .w(length(s.metric.intentions_preview_width));
        let pane = match &popup.preview {
            PreviewState::Empty => return None,
            PreviewState::Scope => {
                pane.child(self.intention_status("Choose a scope to preview the changes", a))
            }
            PreviewState::Loading => {
                pane.child(self.intention_status("Loading change preview…", a))
            }
            PreviewState::Unavailable => pane.child(
                self.intention_status(UNAVAILABLE, a)
                    .debug_selector(|| "intentions-preview-unavailable".into()),
            ),
            PreviewState::Error(error) => pane.child(self.intention_status(error.clone(), a)),
            PreviewState::Hint(message) => pane.child(self.intention_status(*message, a)),
            PreviewState::Ready(prepared) if prepared.needs_dock() => {
                let clicked = prepared.clone();
                let count = prepared.affected_files;
                let label = if count > 1 {
                    format!("{count} files — Preview…")
                } else {
                    "Review changes…".into()
                };
                pane.child(
                    div()
                        .id("intentions-open-preview")
                        .debug_selector(|| "intentions-open-preview".into())
                        .p(length(s.space.step_2))
                        .text_color(color(c.accent_fg))
                        .cursor_pointer()
                        .hover(|el| el.bg(color(c.fill_hover)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.intentions.as_ref().is_some_and(|popup| {
                                matches!(&popup.preview, PreviewState::Ready(current)
                                    if Rc::ptr_eq(current, &clicked))
                            }) {
                                this.accept_intention(true, cx);
                            }
                        })),
                )
            }
            PreviewState::Ready(prepared) if prepared.diff_rows > 0 => {
                let file = &prepared.plan.files[0];
                let path = file.key.path();
                let path = self
                    .project_root
                    .as_ref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned();
                let prepared = prepared.clone();
                let row_count = prepared.diff_rows;
                let visible = row_count.min(s.metric.picker_max_rows as usize);
                let lines = prepared
                    .model
                    .as_ref()
                    .unwrap()
                    .borrow_mut()
                    .diff(0)
                    .and_then(|diff| diff.hunks.last())
                    .map_or(0, |hunk| {
                        (hunk.old_start + hunk.old_lines).max(hunk.new_start + hunk.new_lines)
                            as usize
                    });
                let style = RowStyle::new(lines, a, cx);
                pane.child(
                    div()
                        .flex_shrink_0()
                        .px(length(s.metric.menu_row_padding_x))
                        .py(length(s.space.step_1))
                        .truncate()
                        .text_color(color(c.text_secondary))
                        .child(path),
                )
                .child(
                    uniform_list("intentions-diff", row_count, move |range, _, _| {
                        let mut model = prepared.model.as_ref().unwrap().borrow_mut();
                        let diff = model.diff(0).unwrap();
                        range
                            .map(|index| {
                                let hunk =
                                    prepared.offsets.partition_point(|offset| *offset <= index) - 1;
                                let within = index - prepared.offsets[hunk];
                                if within == 0 {
                                    let hunk = &diff.hunks[hunk];
                                    style.hunk_header(
                                        index,
                                        format!(
                                            "@@ -{},{} +{},{} @@",
                                            hunk.old_start,
                                            hunk.old_lines,
                                            hunk.new_start,
                                            hunk.new_lines
                                        ),
                                        None,
                                    )
                                } else {
                                    let line = &diff.rows[hunk][within - 1];
                                    style.preview_row(
                                        index,
                                        line.row,
                                        String::from_utf8_lossy(&line.text)
                                            .trim_end_matches(['\r', '\n']),
                                        None,
                                    )
                                }
                            })
                            .collect()
                    })
                    .h(length(visible as f32 * s.typography.code_md.line))
                    .w_full()
                    .font_family(a.code_family())
                    .text_size(length(s.typography.code_md.size)),
                )
            }
            PreviewState::Ready(_) => pane.child(self.intention_status("No text changes", a)),
        };
        Some(pane.into_any_element())
    }
}

fn surface(a: &ThemeAdapter) -> Stateful<Div> {
    div()
        .id("intentions-surface")
        .occlude()
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .max_w_full()
        .max_h_full()
        .overflow_hidden()
        .flex()
        .flex_col()
        .rounded(length(a.scales.radius.md))
        .bg(color(a.theme.color.surface_raised))
        .border(length(a.theme.shadow.popover.ring.width))
        .border_color(color(a.theme.shadow.popover.ring.color))
        .shadow(shadow(a.theme.shadow.popover))
}

fn filter_input(owner: Entity<Foundation>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx: &mut App| {
            let Some((focus, text_bounds)) = owner.update(cx, |view, cx| {
                let popup = view.intentions.as_ref()?;
                let bounds = paint_query(
                    view,
                    QueryPaint {
                        input: &popup.input,
                        placeholder: if popup.parent.is_some() {
                            "Filter scopes"
                        } else if popup.mode == Mode::Refactor {
                            "Filter refactorings"
                        } else {
                            "Filter context actions"
                        },
                        scroll: &popup.query_scroll,
                        target: measurement::Target::LineInput {
                            session: view.popup_generation,
                            revision: popup.input.revision,
                            generation: view.input.composition_generation,
                        },
                    },
                    bounds,
                    window,
                    cx,
                );
                view.input.line_bounds = Some(bounds);
                Some((view.focus_handle.clone(), bounds))
            }) else {
                return;
            };
            window.handle_input(
                &focus,
                ElementInputHandler::new(text_bounds, owner.clone()),
                cx,
            );
        },
    )
    .absolute()
    .size_full()
}

// An inline or resolved edit may carry offsets calculated when the action was listed.
fn uses_listing_versions(action: &Action) -> bool {
    action.edit.is_some() || action.command.is_none() || !action.raw["data"].is_null()
}

#[path = "stylelint_actions.rs"]
pub(crate) mod stylelint_actions;

#[path = "npm_intentions.rs"]
mod npm_intentions;

#[path = "python_ruff_intentions.rs"]
mod python_ruff_intentions;
