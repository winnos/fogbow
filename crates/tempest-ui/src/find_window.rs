//! The dock's Find panel and its background text-search bridge.
use crate::{
    actions,
    find_usages::{UsageDelivery, UsageResult},
    foundation::Foundation,
    scope_picker::{Site, scope_name},
    state::{
        actions::{ActionContext, ActionId},
        dock::{Side, ToolWindowId},
        documents::DocumentId,
        find_masks,
        find_results::{
            Anchor, FileNode, FindSession, FindWindow, GroupKind, Header, Occurrence,
            OccurrenceKey, Row, RowKey, SessionId, Source, Status, Summary, TextQuery,
            UsageValidity,
        },
        find_usages::{Scope, usage_matches},
        line_input::LineInput,
        measurement::Target,
        scopes::{PickerChoice, rename},
        tooltip::Content,
        tree::{FileTint, file_glyph},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempest_project::{FileMatches, SearchRequest, SearchSummary, search_project_within};
use tempest_scopes::{BuiltIn, Membership, ScopeRef};
use tempest_text::{Buffer, EditKind, Selection, SelectionSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Focus {
    Query,
    Replace,
    Masks,
    Directory,
    #[default]
    Tree,
    Preview,
    ReplaceSelected,
    ReplaceAll,
    ConfirmReplace,
    CancelReplace,
}

impl Focus {
    fn field(self, header: &Header) -> Option<&LineInput> {
        match self {
            Self::Query => Some(&header.query),
            Self::Masks => Some(&header.masks),
            Self::Directory if header.directory_shown => Some(&header.directory),
            Self::Replace if header.replace_shown => Some(&header.replace),
            _ => None,
        }
    }

    fn field_mut(self, header: &mut Header) -> Option<&mut LineInput> {
        match self {
            Self::Query => Some(&mut header.query),
            Self::Masks => Some(&mut header.masks),
            Self::Directory if header.directory_shown => Some(&mut header.directory),
            Self::Replace if header.replace_shown => Some(&mut header.replace),
            _ => None,
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Query => "find-query",
            Self::Replace => "find-replacement",
            Self::Masks => "find-masks",
            Self::Directory => "find-directory",
            Self::Tree => "find-results-list",
            Self::Preview => "find-preview",
            Self::ReplaceSelected => "find-replace",
            Self::ReplaceAll => "find-replace-all",
            Self::ConfirmReplace => "find-confirm-replace",
            Self::CancelReplace => "find-cancel-replace",
        }
    }
}

#[derive(Default)]
struct FieldLayout {
    scroll: Cell<f32>,
    bounds: Cell<Option<Bounds<Pixels>>>,
}

#[derive(Default)]
pub(crate) struct Host {
    pub window: FindWindow,
    pub focus: Focus,
    pub(crate) root: Option<PathBuf>,
    wanted: HashMap<SessionId, TextQuery>,
    pending: Option<Task<()>>,
    live: HashMap<SessionId, Live>,
    pub scroll: UniformListScrollHandle,
    tab_scroll: ScrollHandle,
    saved_scroll: HashMap<SessionId, UniformListScrollHandle>,
    pub(crate) menu_target: Option<SessionId>,
    pub(crate) preview: crate::find_preview::Host,
    pub(crate) replace: crate::find_replace::Host,
    fields: [FieldLayout; 4],
    pub(crate) scope_button_bounds: Rc<Cell<Bounds<Pixels>>>,
    #[cfg(test)]
    pub built_rows: Cell<usize>,
}

impl Host {
    fn field_layout(&self, focus: Focus) -> &FieldLayout {
        &self.fields[focus as usize]
    }

    fn restore_scroll(&mut self) {
        self.scroll = self
            .window
            .active()
            .and_then(|session| self.saved_scroll.remove(&session.id))
            .unwrap_or_default();
        self.fields = Default::default();
        self.scope_button_bounds.set(Bounds::default());
    }

    fn save_scroll(&mut self) {
        if let Some(session) = self.window.active() {
            self.saved_scroll.insert(session.id, self.scroll.clone());
        }
    }

    fn reveal_active_tab(&self) {
        self.tab_scroll.scroll_to_item(self.window.active);
    }

    pub(crate) fn text_query(&self) -> Option<(SessionId, TextQuery)> {
        let session = self.window.active()?;
        let Source::Text(query) = &session.source else {
            return None;
        };
        let header = &session.header;
        Some((
            session.id,
            TextQuery {
                pattern: header.query.text(),
                options: query.options,
                masks: header.masks.text(),
                directory: header.directory_shown.then(|| header.directory.text()),
                scope: header.scope.clone(),
                replace: header.replace_shown.then(|| header.replace.text()),
            },
        ))
    }

    fn replacing(&self, id: SessionId) -> bool {
        self.replace
            .running
            .as_ref()
            .is_some_and(|(running, _)| id == *running)
    }

    pub(crate) fn text_query_current(&self) -> bool {
        self.pending.is_none()
            && self
                .text_query()
                .is_some_and(|(id, query)| self.wanted.get(&id) == Some(&query))
    }
}

type OverlayVersions = HashMap<PathBuf, (DocumentId, u64)>;

#[derive(Default)]
pub(crate) struct Inbox {
    pub files: Vec<FileMatches>,
    pub finished: Option<Result<SearchSummary, String>>,
    pub usages: Option<UsageDelivery>,
}

struct Live {
    epoch: u64,
    cancel: Arc<AtomicBool>,
    inbox: Arc<Mutex<Inbox>>,
    overlay_versions: OverlayVersions,
    unavailable: HashMap<PathBuf, DocumentId>,
    replace_only: bool,
    request: Option<Task<()>>,
    _drain: Task<()>,
}

impl Host {
    pub(crate) fn set_usage_task(&mut self, id: SessionId, task: Task<()>) {
        self.live.get_mut(&id).unwrap().request = Some(task);
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn register(
    mut element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    if ActionId::FindToolWindow.spec().enabled(context, true) {
        element = element.on_action(cx.listener(
            |this, _: &actions::FindToolWindow, window, cx| {
                this.commit_composition();
                this.toggle_tool_window(ToolWindowId::Find, window, cx);
            },
        ));
    }
    if ActionId::FindInFiles.spec().enabled(context, true) {
        element = element.on_action(cx.listener(|this, _: &actions::FindInFiles, window, cx| {
            this.open_find_in_files(window, cx);
        }));
    }
    if ActionId::ReplaceInFiles.spec().enabled(context, true) {
        element = element.on_action(cx.listener(
            |this, _: &actions::ReplaceInFiles, window, cx| {
                this.open_text_find(true, window, cx);
            },
        ));
    }
    macro_rules! result_action {
        ($action:ident, $view:ident, $window:ident, $cx:ident, $body:expr) => {
            if ActionId::$action.spec().enabled(context, true) {
                element = element
                    .on_action(cx.listener(|$view, _: &actions::$action, $window, $cx| $body));
            }
        };
    }
    result_action!(
        ExpandAllResults,
        view,
        _window,
        cx,
        view.expand_find_results(true, cx)
    );
    result_action!(
        CollapseAllResults,
        view,
        _window,
        cx,
        view.expand_find_results(false, cx)
    );
    result_action!(
        NextOccurrence,
        view,
        window,
        cx,
        view.step_find_occurrence(true, window, cx)
    );
    result_action!(
        PreviousOccurrence,
        view,
        window,
        cx,
        view.step_find_occurrence(false, window, cx)
    );
    result_action!(RerunFind, view, window, cx, view.rerun_find(window, cx));
    result_action!(
        NextFindTab,
        view,
        window,
        cx,
        view.step_find_tab(true, window, cx)
    );
    result_action!(
        PreviousFindTab,
        view,
        window,
        cx,
        view.step_find_tab(false, window, cx)
    );
    result_action!(CloseFindTab, view, window, cx, {
        let id = view.find_tab_action_target(cx);
        if let Some(id) = id {
            view.close_find_tab(id, window, cx);
        }
    });
    result_action!(PinFindTab, view, window, cx, {
        let id = view.find_tab_action_target(cx);
        if let Some(id) = id {
            view.toggle_find_pin(id, window, cx);
        }
    });
    result_action!(
        ReplaceSelectedInFiles,
        view,
        window,
        cx,
        view.request_find_replace(false, window, cx)
    );
    result_action!(
        ReplaceAllInFiles,
        view,
        window,
        cx,
        view.request_find_replace(true, window, cx)
    );
    element
}

impl Foundation {
    pub(crate) fn find_window_focused(&self) -> bool {
        self.tool_window_focused(ToolWindowId::Find)
    }

    pub(crate) fn find_window_text(&self) -> Option<&LineInput> {
        let session = self.find_window.window.active()?;
        if !self.find_window_focused()
            || session.pinned
            || self.find_window.replacing(session.id)
            || !matches!(session.source, Source::Text(_))
        {
            return None;
        }
        self.find_window.focus.field(&session.header)
    }

    pub(crate) fn find_window_text_mut(&mut self) -> Option<&mut LineInput> {
        if !self.find_window_focused() {
            return None;
        }
        let host = &mut self.find_window;
        let id = host.window.active()?.id;
        if host.replacing(id) {
            return None;
        }
        let session = host.window.active_mut()?;
        if session.pinned || !matches!(session.source, Source::Text(_)) {
            return None;
        }
        host.focus.field_mut(&mut session.header)
    }

    pub(crate) fn find_window_action_context(&self, context: &mut ActionContext) {
        context.has_project = self.canonical_file_operation_root.is_some();
        context.find_sessions = self.find_window.window.active().is_some();
        context.multiple_find_tabs = self.find_window.window.sessions.len() > 1;
        context.find_results_focus = self.find_window_focused();
        let unconfirmed = self.find_window.replace.confirmation.is_none();
        context.find_replace_ready = unconfirmed && self.find_replace_all_ready();
        context.find_replace_selected = unconfirmed
            && self.find_replace_ready()
            && self
                .find_window
                .window
                .active()
                .is_some_and(FindSession::can_replace_selected);
    }

    pub(crate) fn commit_find_field_mark(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.find_window.window.active() else {
            return;
        };
        let focus = self.find_window.focus;
        let id = session.id;
        let Some(input) = focus.field(&session.header) else {
            return;
        };
        if input.composition().is_none() {
            return;
        }
        let owner = cx.weak_entity();
        let generation = self.input.composition_generation;
        window.on_next_frame(move |window, cx| {
            let _ = owner.update(cx, |view, cx| {
                if generation != view.input.composition_generation {
                    return;
                }
                let now = view.input_now();
                let Some(input) = view
                    .find_window
                    .window
                    .session_mut(id)
                    .and_then(|session| focus.field_mut(&mut session.header))
                else {
                    return;
                };
                if let Some(transaction) = input.composition().map(|mark| mark.transaction()) {
                    input.composition = None;
                    input.apply(&transaction, EditKind::Isolated, now);
                    view.input.composition_generation += 1;
                    window.notify_text_input_changed(&view.focus_handle);
                    cx.notify();
                }
            });
        });
    }

    pub(crate) fn open_find_in_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_text_find(false, window, cx);
    }

    fn open_text_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.canonical_file_operation_root.is_none() {
            return;
        }
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let mut query = self
            .find_window
            .text_query()
            .map_or_else(TextQuery::default, |(_, query)| query);
        query.replace = replace.then(|| query.replace.take().unwrap_or_default());
        if let Some(seed) = self.documents.active().and_then(|doc| {
            let buffer = doc.buffer.as_ref()?;
            let selection = doc.selections.selections[0];
            let range = if selection.is_empty() {
                tempest_text::word_range_at_offset(buffer, selection.head).ok()?
            } else {
                selection.range()
            };
            let text = buffer.slice(range).ok()?.to_string();
            (!text.is_empty() && !text.contains(['\r', '\n'])).then_some(text)
        }) {
            query.pattern = if query.options.regex {
                tempest_text::escape(&seed)
            } else {
                seed
            };
        }
        self.begin_text_find(query, window, cx);
        if let Some(input) = self.find_window_text_mut() {
            input.selections = SelectionSet {
                selections: vec![Selection {
                    anchor: 0,
                    head: input.buffer.len_bytes(),
                }],
            };
        }
    }

    pub(crate) fn begin_text_find(
        &mut self,
        query: TextQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_find_session(Source::Text(query), Focus::Query, window, cx);
    }

    pub(crate) fn begin_find_session(
        &mut self,
        source: Source,
        focus: Focus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = &mut self.find_window;
        host.pending.take();
        host.replace.confirmation = None;
        host.root.clone_from(&self.canonical_file_operation_root);
        host.save_scroll();
        host.window.begin(source);
        host.live
            .retain(|id, _| host.window.sessions.iter().any(|session| session.id == *id));
        host.wanted
            .retain(|id, _| host.window.sessions.iter().any(|session| session.id == *id));
        host.saved_scroll
            .retain(|id, _| host.window.sessions.iter().any(|session| session.id == *id));
        host.restore_scroll();
        host.reveal_active_tab();
        self.show_tool_window(ToolWindowId::Find, window, cx);
        let a = cx.global::<ThemeAdapter>();
        if self.dock.side_of(ToolWindowId::Find) == Side::Bottom {
            let previous = self.dock.extent(Side::Bottom);
            self.resize_dock(
                self.dock
                    .extent(Side::Bottom)
                    .max(a.scales.metric.dock_height_default),
                a,
                window,
            );
            if self.dock.extent(Side::Bottom) != previous {
                self.mark_dock_layout_dirty(cx);
            }
        }
        self.focus_find_window(focus, window, cx);
    }

    pub(crate) fn select_find_tab(
        &mut self,
        id: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .find_window
            .window
            .sessions
            .iter()
            .position(|tab| tab.id == id)
        else {
            return;
        };
        self.commit_composition();
        if index != self.find_window.window.active {
            self.find_window.replace.confirmation = None;
            if self.find_window.pending.is_some()
                || self
                    .find_window
                    .text_query()
                    .is_some_and(|(id, query)| self.find_window.wanted.get(&id) != Some(&query))
            {
                self.start_text_find(cx);
            }
            self.find_window.save_scroll();
            self.find_window.window.active = index;
            self.find_window.restore_scroll();
        }
        self.find_window.reveal_active_tab();
        self.focus_find_window(Focus::Tree, window, cx);
    }

    fn step_find_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let host = &self.find_window.window;
        let count = host.sessions.len();
        if count < 2 {
            return;
        }
        let step = if forward { 1 } else { count - 1 };
        let id = host.sessions[(host.active + step) % count].id;
        self.select_find_tab(id, window, cx);
    }

    fn find_tab_action_target(&mut self, cx: &mut Context<Self>) -> Option<SessionId> {
        if let Some(id) = self.find_window.menu_target.take() {
            self.clear_menu(cx);
            return Some(id);
        }
        self.find_window.window.active().map(|tab| tab.id)
    }

    fn rerun_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.find_window.window.active() else {
            return;
        };
        let usages = matches!(session.source, Source::Usages(_));
        self.commit_composition();
        if usages {
            self.start_find_usages(cx);
        } else {
            self.start_text_find(cx);
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn toggle_find_pin(
        &mut self,
        id: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self
            .find_window
            .window
            .active()
            .is_some_and(|tab| tab.id == id);
        if active {
            self.commit_composition();
        }
        let Some(session) = self.find_window.window.session_mut(id) else {
            return;
        };
        session.pinned = !session.pinned;
        if active && session.pinned && self.find_window_focused() {
            self.focus_find_window(Focus::Tree, window, cx);
        }
        cx.notify();
    }

    fn close_find_tab(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let active = self
            .find_window
            .window
            .active()
            .is_some_and(|tab| tab.id == id);
        let host = &mut self.find_window;
        host.live.remove(&id);
        host.wanted.remove(&id);
        host.saved_scroll.remove(&id);
        host.window.close(id);
        if active {
            host.pending.take();
            host.replace.confirmation = None;
            host.restore_scroll();
            host.focus = Focus::Tree;
            self.input.line_bounds = None;
            window.notify_text_input_changed(&self.focus_handle);
        }
        self.find_window.reveal_active_tab();
        cx.notify();
    }

    pub(crate) fn focus_find_window(
        &mut self,
        focus: Focus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_window.focus != focus {
            if self.find_window_text().is_some() {
                self.commit_composition();
            }
            self.input.line_bounds = None;
            self.find_window.focus = focus;
        }
        self.focus_tool_window(ToolWindowId::Find, window, cx);
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn sync_find_window(&mut self, cx: &mut Context<Self>) {
        if self.find_window.root != self.canonical_file_operation_root {
            self.find_window = Host {
                root: self.canonical_file_operation_root.clone(),
                ..Host::default()
            };
        }
        let Some(wanted) = self.find_window.text_query() else {
            return;
        };
        let (id, query) = wanted;
        if self.find_window.replacing(id) || self.find_window.wanted.get(&id) == Some(&query) {
            return;
        }
        self.find_window.replace.confirmation = None;
        if matches!(
            self.find_window.focus,
            Focus::ConfirmReplace | Focus::CancelReplace
        ) {
            self.find_window.focus = Focus::Tree;
        }
        self.find_window.wanted.insert(id, query);
        self.find_window.live.remove(&id);
        if let Some(session) = self.find_window.window.session_mut(id) {
            session.cancel();
            session.header.error = None;
        }
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .find_window_search_delay_ms;
        self.find_window.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(milliseconds(delay)).await;
            let _ = this.update(cx, |this, cx| this.start_text_find(cx));
        }));
    }

    pub(crate) fn find_scopes_changed(
        &mut self,
        renames: &[(String, String)],
        affected: &HashSet<String>,
    ) {
        let host = &mut self.find_window;
        for session in &mut host.window.sessions {
            let Source::Text(query) = &mut session.source else {
                continue;
            };
            if let Some(scope) = &mut query.scope {
                rename(scope, renames);
            }
            if let Some(scope) = host
                .wanted
                .get_mut(&session.id)
                .and_then(|query| query.scope.as_mut())
            {
                rename(scope, renames);
            }
            if let Some(scope) = &mut session.header.scope {
                rename(scope, renames);
                if matches!(scope, ScopeRef::User(name) if affected.contains(name)) {
                    host.wanted.remove(&session.id);
                    host.live.remove(&session.id);
                    session.cancel();
                }
            }
        }
    }

    pub(crate) fn set_find_scope(
        &mut self,
        scope: Option<ScopeRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = &mut self.find_window;
        let Some(session) = host.window.active() else {
            return;
        };
        if session.pinned
            || host.replacing(session.id)
            || !matches!(session.source, Source::Text(_))
        {
            return;
        }
        let session = host.window.active_mut().unwrap();
        let directory = scope.is_none();
        session.header.directory_shown = directory;
        session.header.scope = scope;
        self.focus_find_window(
            if directory {
                Focus::Directory
            } else {
                Focus::Query
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub(crate) fn start_text_find(&mut self, cx: &mut Context<Self>) {
        let Some((id, query)) = self.find_window.text_query() else {
            return;
        };
        if self.find_window.replacing(id) {
            return;
        }
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let membership = match &query.scope {
            Some(scope) => self.scope_membership(scope),
            None => Ok(Membership::All),
        };
        let host = &mut self.find_window;
        host.pending.take();
        host.replace.confirmation = None;
        if matches!(host.focus, Focus::ConfirmReplace | Focus::CancelReplace) {
            host.focus = Focus::Tree;
        }
        host.live.remove(&id);
        host.wanted.insert(id, query.clone());
        let session = host.window.active_mut().unwrap();
        let replace_only = matches!(&session.source, Source::Text(previous)
            if query.changed_only_replacement(previous));
        session.source = Source::Text(query.clone());
        let epoch = session.restart();
        let membership = match membership {
            Ok(membership) => membership,
            Err(error) => {
                let error = error.to_string();
                session.header.error = Some(error.clone());
                session.run.status = Status::Failed(error);
                cx.notify();
                return;
            }
        };
        let masks =
            match find_masks::scoped(find_masks::parse(&query.masks), query.directory.as_deref()) {
                Ok(masks) => masks,
                Err(error) => {
                    session.header.error = Some(error.into());
                    session.run.status = Status::Failed(error.into());
                    cx.notify();
                    return;
                }
            };
        if query.pattern.is_empty() {
            session.finish(Summary::default());
            session.run.status = Status::Idle;
            cx.notify();
            return;
        }
        let request = SearchRequest {
            root: root.clone(),
            pattern: query.pattern,
            options: query.options,
            include: masks.include,
            exclude: masks.exclude,
            include_node_modules: false,
            replace_with: query.replace,
        };
        let mut overlays = HashMap::new();
        let mut versions = HashMap::new();
        let mut unavailable = HashMap::new();
        for doc in &self.documents.tabs {
            let Some(path) = doc
                .key()
                .and_then(|key| key.path().strip_prefix(&root).ok())
            else {
                continue;
            };
            if doc.valid_utf8
                && doc.mode == crate::state::file_policy::FileMode::Normal
                && doc.view.is_none()
                && let Some(buffer) = &doc.buffer
            {
                overlays.insert(path.to_owned(), buffer.snapshot());
                versions.insert(path.to_owned(), (doc.id, doc.version));
            } else if !doc.is_diff() {
                unavailable.insert(path.to_owned(), doc.id);
            }
        }
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        self.attach_find_drain(id, epoch, inbox.clone(), cancel.clone(), versions, cx);
        let live = self.find_window.live.get_mut(&id).unwrap();
        live.replace_only = replace_only;
        live.unavailable = unavailable;
        cx.background_executor()
            .spawn(async move {
                let finished = search_project_within(
                    &request,
                    masks.directory.as_deref(),
                    &|path| membership.contains(path),
                    &|path| overlays.get(path).map(Buffer::snapshot),
                    &cancel,
                    &|file| {
                        if !cancel.load(Ordering::Relaxed) {
                            inbox.lock().unwrap().files.push(file);
                        }
                    },
                )
                .map_err(|error| error.to_string());
                inbox.lock().unwrap().finished = Some(finished);
            })
            .detach();
        cx.notify();
    }

    pub(crate) fn attach_find_drain(
        &mut self,
        id: SessionId,
        epoch: u64,
        inbox: Arc<Mutex<Inbox>>,
        cancel: Arc<AtomicBool>,
        overlay_versions: OverlayVersions,
        cx: &mut Context<Self>,
    ) {
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .find_window_drain_ms;
        let drain = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(milliseconds(delay)).await;
                if this
                    .update(cx, |this, cx| this.drain_find_run(id, epoch, cx))
                    .unwrap_or(true)
                {
                    break;
                }
            }
        });
        self.find_window.live.insert(
            id,
            Live {
                epoch,
                cancel,
                inbox,
                overlay_versions,
                unavailable: HashMap::new(),
                replace_only: false,
                request: None,
                _drain: drain,
            },
        );
    }

    pub(crate) fn attach_usage_drain(
        &mut self,
        id: SessionId,
        cx: &mut Context<Self>,
    ) -> (Arc<Mutex<Inbox>>, Arc<AtomicBool>) {
        let session = self.find_window.window.session_mut(id).unwrap();
        let epoch = session.restart();
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        self.attach_find_drain(id, epoch, inbox.clone(), cancel.clone(), HashMap::new(), cx);
        (inbox, cancel)
    }

    pub(crate) fn hold_find_scene(&mut self, file: FileNode, cx: &mut Context<Self>) {
        let host = &mut self.find_window;
        host.pending.take();
        if let Some((id, query)) = host.text_query() {
            host.wanted.insert(id, query);
        }
        let session = host.window.active_mut().unwrap();
        session.restart();
        session.receive(vec![(GroupKind::All, file)]);
        cx.notify();
    }

    fn drain_find_run(&mut self, id: SessionId, epoch: u64, cx: &mut Context<Self>) -> bool {
        let host = &mut self.find_window;
        let Some(live) = host.live.get(&id).filter(|live| live.epoch == epoch) else {
            return true;
        };
        let Some(session) = host
            .window
            .session_mut(id)
            .filter(|session| session.accepts(epoch))
        else {
            host.live.remove(&id);
            return true;
        };
        let Inbox {
            files,
            finished,
            usages,
        } = {
            let mut inbox = live.inbox.lock().unwrap();
            if live.replace_only && inbox.finished.is_none() {
                return false;
            }
            std::mem::take(&mut *inbox)
        };
        if let Some(delivery) = usages {
            let request = delivery.request;
            let generation = self
                .lsp_status
                .connection
                .as_ref()
                .map(|connection| connection.generation);
            match delivery.into_result(&self.documents, generation, self.lsp_epoch, cx) {
                Ok(UsageResult::Classified(answer)) => {
                    let timing = answer.timing;
                    session.usage_answer = Some((answer.files, answer.capped));
                    host.live.remove(&id);
                    self.regroup_find_usages(id, request, cx);
                    if let Some((started, answered)) = timing {
                        let epoch = self.find_window.window.session_mut(id).unwrap().run.epoch;
                        crate::measurement::record(|m| {
                            if let Some(search) = m.search.as_mut() {
                                search.usage_answer(
                                    (id, epoch),
                                    crate::measurement::at(started),
                                    crate::measurement::at(answered),
                                );
                            }
                        });
                    }
                    return true;
                }
                Ok(UsageResult::Grouped(files, summary)) => {
                    session.receive(files);
                    session.finish(summary);
                }
                Err(error) => {
                    session.usage_answer = None;
                    session.header.error = Some(error.clone());
                    session.run.status = Status::Failed(error);
                }
            }
            host.live.remove(&id);
            cx.notify();
            return true;
        }
        if files.is_empty() && finished.is_none() {
            return false;
        }
        if !files.is_empty() || (live.replace_only && matches!(finished, Some(Ok(_)))) {
            let files = files
                .into_iter()
                .map(|file| {
                    let version = live.overlay_versions.get(&file.path).copied();
                    let unavailable = live.unavailable.get(&file.path).copied();
                    let mut node = result_file(file, version);
                    node.unavailable_open = unavailable;
                    (GroupKind::All, node)
                })
                .collect();
            if live.replace_only {
                session.receive_replacement_previews(files);
            } else {
                session.receive(files);
            }
        }
        let done = finished.is_some();
        if let Some(result) = finished {
            match result {
                Ok(summary) if summary.cancelled => session.cancel(),
                Ok(summary) => session.finish(Summary {
                    files: 0,
                    matches: summary.matches,
                    capped: summary.capped,
                    skipped: summary.skipped_binary
                        + summary.skipped_too_large
                        + summary.skipped_unreadable,
                }),
                Err(error) => {
                    session.clear_replacement_previews();
                    session.header.error = Some(error.clone());
                    session.run.status = Status::Failed(error);
                }
            }
            host.live.remove(&id);
        }
        cx.notify();
        done
    }

    pub(crate) fn find_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.find_window_focused() || self.find_window.window.active().is_none() {
            return false;
        }
        let key = &event.keystroke;
        let field = self.find_window_text();
        let composing = field.is_some_and(|input| input.composition().is_some());
        if composing && matches!(key.key.as_str(), "enter" | "tab" | "escape") {
            if key.key == "escape" {
                self.clear_composition();
            } else {
                self.commit_composition();
            }
            self.reset_caret(cx);
        } else if key.key == "tab"
            && !key.modifiers.platform
            && !key.modifiers.alt
            && !key.modifiers.control
        {
            let session = self.find_window.window.active().unwrap();
            let order: Vec<_> = [
                Focus::Query,
                Focus::Replace,
                Focus::Masks,
                Focus::Directory,
                Focus::Tree,
                Focus::Preview,
                Focus::ReplaceSelected,
                Focus::ReplaceAll,
                Focus::ConfirmReplace,
                Focus::CancelReplace,
            ]
            .into_iter()
            .filter(|focus| match focus {
                Focus::Tree => true,
                Focus::Preview => self.find_window.preview.target.is_some(),
                Focus::ReplaceSelected => {
                    self.find_window.replace.confirmation.is_none()
                        && self.find_replace_ready()
                        && session.can_replace_selected()
                }
                Focus::ReplaceAll => {
                    self.find_window.replace.confirmation.is_none() && self.find_replace_all_ready()
                }
                Focus::ConfirmReplace | Focus::CancelReplace => {
                    self.find_window.replace.confirmation.is_some()
                }
                _ => {
                    !session.pinned
                        && matches!(session.source, Source::Text(_))
                        && !self.find_window.replacing(session.id)
                        && focus.field(&session.header).is_some()
                }
            })
            .collect();
            let index = order
                .iter()
                .position(|focus| *focus == self.find_window.focus)
                .unwrap_or(0);
            self.focus_find_window(
                order[(index
                    + if key.modifiers.shift {
                        order.len() - 1
                    } else {
                        1
                    })
                    % order.len()],
                window,
                cx,
            );
        } else if key.modifiers == Modifiers::default()
            && key.key == "escape"
            && self.find_window.replace.confirmation.is_some()
        {
            self.cancel_find_replace(window, cx);
        } else if key.modifiers == Modifiers::default()
            && key.key == "enter"
            && matches!(
                self.find_window.focus,
                Focus::ReplaceSelected
                    | Focus::ReplaceAll
                    | Focus::ConfirmReplace
                    | Focus::CancelReplace
            )
        {
            match self.find_window.focus {
                Focus::ReplaceSelected => self.request_find_replace(false, window, cx),
                Focus::ReplaceAll => self.request_find_replace(true, window, cx),
                Focus::ConfirmReplace => self.confirm_find_replace(window, cx),
                Focus::CancelReplace => self.cancel_find_replace(window, cx),
                _ => unreachable!(),
            }
        } else if field.is_some() {
            if key.modifiers == Modifiers::default() && matches!(key.key.as_str(), "down" | "enter")
            {
                let enter = key.key == "enter";
                if enter {
                    self.start_text_find(cx);
                }
                self.focus_find_window(Focus::Tree, window, cx);
                self.select_find_row(0, cx);
            } else if key.key == "escape" || !self.line_input_key(event, cx) {
                return false;
            }
        } else if key.modifiers == Modifiers::default() && self.find_window.focus == Focus::Preview
        {
            match key.key.as_str() {
                "up" | "down" | "pageup" | "pagedown" => {
                    self.scroll_find_preview(key.key.as_str(), cx);
                }
                "enter" | "f4" => self.open_selected_occurrence(window, cx),
                _ => return false,
            }
        } else if key.modifiers == Modifiers::default() {
            match key.key.as_str() {
                "up" | "down" | "pageup" | "pagedown" | "home" | "end" => {
                    self.move_find_row(key.key.as_str(), cx);
                }
                "left" | "right" => self.expand_find_row(key.key == "right", cx),
                "backspace" | "delete" => {
                    let session = self.find_window.window.active_mut().unwrap();
                    if self.find_window.replace.running.is_none()
                        && matches!(session.source, Source::Text(_))
                        && let Some(key) = session.selected.clone()
                    {
                        session.toggle_excluded(&key);
                        cx.notify();
                    }
                }
                "enter" | "f4" => self.open_selected_occurrence(window, cx),
                _ => return false,
            }
        } else {
            return false;
        }
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    fn find_page_rows(&self, cx: &App) -> usize {
        let height = self
            .find_window
            .scroll
            .0
            .borrow()
            .base_handle
            .bounds()
            .size
            .height;
        let row_height = cx.global::<ThemeAdapter>().scales.metric.tree_row_height;
        ((f32::from(height) / row_height).floor() as usize).max(1)
    }

    fn move_find_row(&mut self, key: &str, cx: &mut Context<Self>) {
        let session = self.find_window.window.active().unwrap();
        let index = session
            .selected
            .as_ref()
            .and_then(|key| session.tree.index_of(key));
        let page = self.find_page_rows(cx);
        let index = match (key, index) {
            ("up", Some(index)) => index.saturating_sub(1),
            ("down", Some(index)) => index.saturating_add(1),
            ("pageup", Some(index)) => index.saturating_sub(page),
            ("pagedown", Some(index)) => index.saturating_add(page),
            ("pagedown", None) => page,
            ("end", _) => session.tree.len().saturating_sub(1),
            _ => 0,
        };
        self.select_find_row(index, cx);
    }

    fn expand_find_row(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(session) = self.find_window.window.active_mut() else {
            return;
        };
        let Some(key) = session.selected.clone() else {
            return;
        };
        match (expand, session.tree.expanded(&key)) {
            (true, Some(false)) => session.tree.set_expanded(&key, true),
            (true, Some(true)) => {
                if let Some(index) = session.tree.index_of(&key) {
                    session.selected = session
                        .tree
                        .row(index + 1)
                        .and_then(|row| {
                            let child = row.key();
                            (session.tree.parent(&child).as_ref() == Some(&key)).then_some(child)
                        })
                        .or(Some(key));
                }
            }
            (false, Some(true)) => session.tree.set_expanded(&key, false),
            (false, _) => {
                if let Some(parent) = session.tree.parent(&key) {
                    session.selected = Some(parent);
                }
            }
            _ => return,
        }
        self.reveal_find_selection(cx);
    }

    fn expand_find_results(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(session) = self.find_window.window.active_mut() else {
            return;
        };
        if expand {
            session.tree.expand_all();
        } else {
            session.tree.collapse_all();
        }
        session.reconcile_selection();
        self.reveal_find_selection(cx);
    }

    fn step_find_occurrence(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let in_find = self.find_window_focused();
        let Some(session) = self.find_window.window.active_mut() else {
            return;
        };
        let Some(key) = session
            .tree
            .step_occurrence(session.selected.as_ref(), forward)
        else {
            return;
        };
        session.selected = Some(key);
        self.reveal_find_selection(cx);
        if in_find {
            let focus = if self.find_window.focus == Focus::Preview {
                Focus::Preview
            } else {
                Focus::Tree
            };
            self.focus_find_window(focus, window, cx);
        } else {
            self.open_selected_occurrence(window, cx);
        }
    }

    fn reveal_find_selection(&self, cx: &mut Context<Self>) {
        if let Some(session) = self.find_window.window.active()
            && let Some(index) = session
                .selected
                .as_ref()
                .and_then(|key| session.tree.index_of(key))
        {
            self.find_window
                .scroll
                .scroll_to_item(index, ScrollStrategy::Top);
        }
        cx.notify();
    }

    pub(crate) fn select_find_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(session) = self
            .find_window
            .window
            .active_mut()
            .filter(|s| !s.tree.is_empty())
        else {
            return;
        };
        let index = index.min(session.tree.len() - 1);
        session.selected = session.tree.row(index).map(|row| row.key());
        self.find_window
            .scroll
            .scroll_to_item(index, ScrollStrategy::Top);
        cx.notify();
    }

    fn open_selected_occurrence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.find_window.window.active() else {
            return;
        };
        let Some(row) = session
            .selected
            .as_ref()
            .and_then(|key| session.tree.index_of(key))
            .and_then(|index| session.tree.row(index))
        else {
            return;
        };
        let (file, occurrence) = match row {
            Row::Occurrence(file, occurrence) => (file, occurrence),
            Row::File(_, file) => {
                let Some(occurrence) = file.occurrences.first() else {
                    return;
                };
                (file, occurrence)
            }
            Row::Group(_, _) => return,
        };
        let Some(root) = &self.find_window.root else {
            return;
        };
        let (position, matched) = match &session.source {
            Source::Usages(query) => (
                OccurrencePosition::Usage {
                    row: Some((session.id, session.run.epoch, file.key(occurrence))),
                    stale: occurrence.usage_validity != UsageValidity::Current,
                },
                crate::state::find_usages::usage_expected_spelling(
                    occurrence,
                    Arc::from(query.symbol.as_str()),
                ),
            ),
            Source::Text(_) => (
                OccurrencePosition::Bytes(occurrence.line, occurrence.column),
                occurrence.matched.clone(),
            ),
        };
        self.open_occurrence(
            root.join(file.path.as_ref()),
            occurrence.range.clone(),
            position,
            matched,
            window,
            cx,
        );
    }

    pub(crate) fn open_occurrence(
        &mut self,
        path: PathBuf,
        range: Range<usize>,
        position: OccurrencePosition,
        matched: Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let OccurrencePosition::Usage { row, stale: true } = position {
            self.show_stale_usage(row, cx);
            return;
        }
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        self.focus_editor(window, cx);
        let request = self.navigation.checkpoint(&self.documents, 0);
        if let Some(key) = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.view.is_none() && doc.matches_file_path(&path))
            .and_then(|doc| doc.key())
            .cloned()
            && let Some(id) = self.activate_configured_navigation(&key, None)
        {
            self.place_find_occurrence(id, range, position, &matched, cx);
            return;
        }
        let root = self.project_root.clone();
        let current_root = root.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::document_view::read_document(path, root) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.project_root != current_root
                    || !this.navigation.origin_current(&request, &this.documents)
                {
                    return;
                }
                match result {
                    Ok(configured) => {
                        let key = configured.0.disk.key().clone();
                        if let Some(id) =
                            this.activate_configured_navigation(&key, Some(configured))
                        {
                            this.place_find_occurrence(id, range, position, &matched, cx);
                        }
                    }
                    Err(error) => {
                        if let OccurrencePosition::Usage { row, .. } = position {
                            this.show_stale_usage(row, cx);
                        } else {
                            this.replace_dialog(Some(crate::state::dialog::Dialog::notice(
                                "Could not open search result".into(),
                                error.to_string(),
                            )));
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn place_find_occurrence(
        &mut self,
        id: DocumentId,
        range: Range<usize>,
        position: OccurrencePosition,
        matched: &str,
        cx: &mut Context<Self>,
    ) {
        let doc = self.documents.get(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let valid = match position {
            OccurrencePosition::Usage { .. } => {
                doc.valid_utf8 && usage_matches(buffer, range.clone(), matched)
            }
            OccurrencePosition::Bytes(..) => buffer.slice(range.clone()).is_ok_and(|text| {
                let text = text.to_string();
                text == matched || (range.len() > matched.len() && text.starts_with(matched))
            }),
        };
        let byte = match position {
            _ if valid => range.start,
            OccurrencePosition::Bytes(row, column) => {
                let line = row.min(buffer.line_count() - 1);
                let start = buffer.line_to_byte(line);
                start + column.min(buffer.line(line).map_or(0, |text| text.len_bytes()))
            }
            OccurrencePosition::Usage { row, .. } => {
                self.show_stale_usage(row, cx);
                return;
            }
        };
        self.place_navigation(id, byte, cx);
        if valid {
            let doc = self.documents.get_mut(id).unwrap();
            doc.selections = SelectionSet {
                selections: vec![Selection {
                    anchor: range.start,
                    head: range.end,
                }],
            };
        }
    }

    fn show_stale_usage(
        &mut self,
        row: Option<(SessionId, u64, OccurrenceKey)>,
        cx: &mut Context<Self>,
    ) {
        if let Some((id, epoch, key)) = row
            && let Some(session) = self.find_window.window.session_mut(id)
            && session.run.epoch == epoch
        {
            session.stale_usages.insert(key);
        }
        self.replace_dialog(Some(crate::state::dialog::Dialog::notice(
            "Usage is stale".into(),
            "The source changed or could not be read. Rerun the usage search to locate it again."
                .into(),
        )));
        cx.notify();
    }
}

pub(crate) enum OccurrencePosition {
    Bytes(usize, usize),
    Usage {
        row: Option<(SessionId, u64, OccurrenceKey)>,
        stale: bool,
    },
}

fn milliseconds(value: f32) -> Duration {
    Duration::from_millis(value as u64)
}

pub(crate) fn result_file(file: FileMatches, version: Option<(DocumentId, u64)>) -> FileNode {
    let mut line = None;
    let mut ordinal = 0;
    FileNode {
        label: Arc::from(file.path.to_string_lossy().as_ref()),
        path: Arc::from(file.path),
        expanded: true,
        read_only: file.read_only,
        fingerprint: version.is_none().then_some(file.fingerprint),
        overlay_version: version,
        unavailable_open: None,
        occurrences: file
            .matches
            .into_iter()
            .map(|mut item| {
                if line == Some(item.line) {
                    ordinal += 1;
                } else {
                    line = Some(item.line);
                    ordinal = 0;
                }
                if item.replacement_truncated
                    && let Some(replacement) = &mut item.replacement
                {
                    replacement.push('…');
                }
                Occurrence {
                    usage_validity: UsageValidity::Current,
                    range: item.range,
                    line: item.line,
                    column: item.column,
                    preview: Arc::from(item.preview),
                    preview_match: item.preview_match,
                    matched: Arc::from(item.matched),
                    replacement: item.replacement.map(Arc::from),
                    truncated: item.truncated,
                    kind: None,
                    anchor: Anchor {
                        line_hash: item.line_hash,
                        ordinal,
                    },
                }
            })
            .collect(),
    }
}

impl Foundation {
    pub(crate) fn find_window_view(
        &self,
        panel_height: f32,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.find_window.window.active() else {
            return crate::dock_panels::empty_panel(ToolWindowId::Find, a);
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let show_status = panel_height
            >= s.metric.find_row_height
                + if session.header.replace_shown {
                    s.metric.find_row_height
                } else {
                    0.
                }
                + s.metric.find_window_session_height
                + 2. * s.metric.tree_row_height;
        let mut panel = div()
            .id("find-window")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .bg(color(c.surface_chrome));
        panel = panel.child(self.find_session_row(session, show_status, a, cx));
        match &session.source {
            Source::Text(query) => {
                panel = panel.child(self.find_window_header(session, query, a, cx));
            }
            Source::Usages(query) => {
                panel = panel.child(
                    div()
                        .id("find-usages-header")
                        .debug_selector(|| "find-usages-header".into())
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .h(length(s.metric.find_row_height))
                        .px(length(s.space.step_2))
                        .gap(length(s.space.step_2))
                        .border_b(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .text_size(length(s.typography.ui_sm.size))
                        .text_color(color(c.text_secondary))
                        .child(self.find_usage_scope_button(session, &query.scope, a, cx))
                        .when(!show_status, |el| el.child(status_text(session, false))),
                );
            }
        }
        if session.header.replace_shown {
            panel = panel.child(self.find_replace_row(session, a, cx));
        }
        let count = session.tree.len();
        let mut list = div()
            .id("find-results-list")
            .debug_selector(|| "find-results-list".into())
            .relative()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden();
        list = if count == 0 {
            let pending = self.find_window.pending.is_some();
            let no_matches = matches!(&session.run.status, Status::Done(summary) if summary.matches == 0)
                && !pending
                && session.header.error.is_none()
                && session.replace_outcome.is_none();
            list.when(
                matches!(session.source, Source::Text(_)) && (!show_status || no_matches),
                |el| {
                    let empty = status_text(session, pending);
                    el.child(
                        div()
                            .debug_selector(|| format!("find-empty-{empty}"))
                            .px(length(s.space.step_2))
                            .text_color(color(c.text_muted))
                            .child(empty),
                    )
                },
            )
        } else {
            list.child(
                uniform_list(
                    "find-results",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        let a = cx.global::<ThemeAdapter>();
                        #[cfg(test)]
                        this.find_window
                            .built_rows
                            .set(this.find_window.built_rows.get() + range.len());
                        range
                            .filter_map(|index| this.find_result_row(index, a, cx))
                            .collect()
                    }),
                )
                .size_full()
                .track_scroll(&self.find_window.scroll),
            )
        };
        if crate::measurement::record(|m| m.search.is_some()).unwrap_or(false) {
            let usages_run = matches!(session.source, Source::Usages(_))
                .then_some((session.id, session.run.epoch));
            let done = match &session.run.status {
                Status::Done(summary) if show_status || usages_run.is_some() => {
                    Some((summary.matches, summary.files))
                }
                _ => None,
            };
            let replace_epoch = (done.is_some()
                && session.header.replace_shown
                && self.find_window.text_query_current())
            .then_some(session.run.epoch);
            let scroll = self.find_window.scroll.clone();
            list = list.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, _, _| {
                        let rows = if bounds.size.height > Pixels::ZERO {
                            count
                        } else {
                            0
                        };
                        let y = scroll.0.borrow().base_handle.offset().y.into();
                        crate::measurement::record(|m| {
                            if let Some(search) = m.search.as_mut() {
                                search.paint(crate::state::measurement::FindTreePaint {
                                    at: crate::measurement::now(),
                                    y,
                                    rows,
                                    done,
                                    replace_epoch,
                                    usages_run,
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        let split = self.find_window.preview.visible;
        let body = div()
            .flex()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .child(list.when(split, |el| {
                el.flex_none().w(length(s.metric.find_window_tree_width))
            }))
            .when(split, |el| el.child(self.find_preview_view(a, cx)));
        panel.child(body).into_any_element()
    }

    fn find_usage_scope_button(
        &self,
        session: &FindSession,
        scope: &Scope,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let bounds = Rc::new(Cell::<Bounds<Pixels>>::default());
        let anchor = bounds.clone();
        let s = &a.scales;
        let c = &a.theme.color;
        let editable = !session.pinned && session.usage_answer.is_some();
        let selected = match scope {
            Scope::AllPlaces => PickerChoice::Extra(()),
            Scope::Named(scope) => PickerChoice::Scope(scope.clone()),
        };
        div()
            .id("find-usages-scope")
            .debug_selector(|| "find-usages-scope".into())
            .flex_shrink_0()
            .flex()
            .items_center()
            .h(length(s.metric.find_field_height))
            .px(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(c.border_default))
            .child(
                div()
                    .max_w(length(s.metric.breadcrumbs_crumb_max_width))
                    .truncate()
                    .child(scope.label().to_owned()),
            )
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .top(length(s.space.step_0))
                    .left(length(s.space.step_0))
                    .size_full(),
            )
            .when(editable, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(color(c.fill_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_scope_picker(
                            Site::Usages,
                            anchor.get(),
                            selected.clone(),
                            window,
                            cx,
                        );
                    }))
            })
    }

    fn find_session_row(
        &self,
        session: &FindSession,
        show_status: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let active = session.id;
        let tabs = self
            .find_window
            .window
            .sessions
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let id = tab.id;
                let title = match &tab.source {
                    Source::Text(_) => {
                        let query = crate::state::label::single_line(&tab.header.query.text());
                        if query.is_empty() {
                            "Find in Files".into()
                        } else {
                            format!("“{query}”")
                        }
                    }
                    Source::Usages(query) => format!("Usages of {}", query.symbol),
                };
                let selected = id == active;
                div()
                    .id(("find-session-tab", i))
                    .debug_selector(move || format!("find-session-tab-{i}"))
                    .h_full()
                    .max_w(length(s.metric.find_window_tab_max_width))
                    .px(length(s.space.step_2))
                    .gap(length(s.space.step_1))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .border_r(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .text_color(color(if selected {
                        c.text_primary
                    } else {
                        c.text_secondary
                    }))
                    .bg(color(if selected {
                        c.fill_selected
                    } else {
                        c.surface_chrome
                    }))
                    .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
                    .cursor_pointer()
                    .when(tab.pinned, |el| {
                        el.child(
                            svg()
                                .path("icons/lock.svg")
                                .size(length(s.metric.icon_sm))
                                .flex_shrink_0(),
                        )
                    })
                    .child(
                        div()
                            .min_w(length(s.space.step_0))
                            .text_ellipsis()
                            .child(title),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if !event.modifiers().control {
                            this.select_find_tab(id, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.request_find_tab_menu(id, event.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if event.modifiers.control {
                                this.request_find_tab_menu(id, event.position, cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
            });
        let control = |id, title, icon| {
            crate::dock_panels::header_control(id, title, icon, true, a)
                .when(!show_status, |el| el.h_full())
        };
        div()
            .id("find-sessions")
            .h(length(if show_status {
                s.metric.find_window_session_height
            } else {
                s.typography.ui_sm.line + s.space.step_1
            }))
            .flex()
            .items_center()
            .flex_shrink_0()
            .overflow_hidden()
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .text_size(length(s.typography.ui_sm.size))
            .child(
                div()
                    .id("find-session-tabs")
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .h_full()
                    .flex()
                    .overflow_x_scroll()
                    .track_scroll(&self.find_window.tab_scroll)
                    .children(tabs),
            )
            .child(
                control("find-rerun", "Rerun", "icons/refresh-cw.svg")
                    .on_click(cx.listener(|this, _, window, cx| this.rerun_find(window, cx))),
            )
            .child(
                control(
                    "find-pin",
                    if session.pinned { "Pinned" } else { "Pin" },
                    "icons/lock.svg",
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.toggle_find_pin(active, window, cx)
                    }),
                ),
            )
            .child(control("find-close", "Close", "icons/x.svg").on_click(
                cx.listener(move |this, _, window, cx| this.close_find_tab(active, window, cx)),
            ))
            .when(show_status || session.dropped_exclusions > 0, |el| {
                el.child(
                    div()
                        .id("find-status")
                        .debug_selector(|| "find-status".into())
                        .px(length(s.space.step_2))
                        .min_w(length(s.space.step_0))
                        .text_ellipsis()
                        .text_color(color(if session.header.error.is_some() {
                            c.diag_error
                        } else {
                            c.text_muted
                        }))
                        .child(if self.find_window.replacing(active) {
                            "Replacing…".into()
                        } else if !show_status {
                            dropped_exclusions_text(session.dropped_exclusions)
                        } else {
                            status_text(session, self.find_window.pending.is_some())
                        }),
                )
            })
    }

    fn find_window_header(
        &self,
        session: &FindSession,
        query: &TextQuery,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let editable = !session.pinned && !self.find_window.replacing(session.id);
        let mut header = div()
            .id("find-header")
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(length(s.metric.find_row_height))
            .px(length(s.space.step_2))
            .gap(length(s.space.step_1))
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .child(
                self.find_header_field(Focus::Query, "Find in Files", session, a, cx)
                    .flex_1(),
            );
        for (icon, label, selected) in [
            ("case", "Match Case", query.options.case_sensitive),
            ("word", "Words", query.options.whole_word),
            ("regex", "Regex", query.options.regex),
        ] {
            let toggle = crate::find::find_toggle(icon, selected, editable, a).on_click(
                cx.listener(move |this, _, _, cx| {
                    if editable
                        && let Some(session) = this.find_window.window.active_mut()
                        && !session.pinned
                        && let Source::Text(query) = &mut session.source
                    {
                        match icon {
                            "case" => query.options.case_sensitive ^= true,
                            "word" => query.options.whole_word ^= true,
                            "regex" => query.options.regex ^= true,
                            _ => unreachable!(),
                        }
                        cx.notify();
                    }
                }),
            );
            header = header.child(self.tooltips.anchor(
                &format!("find-window-{icon}"),
                Content::Text(label.to_owned()),
                toggle,
                a,
            ));
        }
        let bounds = self.find_window.scope_button_bounds.clone();
        let anchor = bounds.clone();
        let scope_label = if session.header.directory_shown {
            "Directory"
        } else {
            session.header.scope.as_ref().map_or("Project", scope_name)
        };
        let scope = div()
            .id("find-scope")
            .debug_selector(|| "find-scope".into())
            .flex_shrink_0()
            .flex()
            .items_center()
            .h(length(s.metric.find_field_height))
            .px(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(c.border_default))
            .text_color(color(c.text_secondary))
            .when(editable, |el| {
                el.cursor_pointer().hover(|el| el.bg(color(c.fill_hover)))
            })
            .child(
                div()
                    .max_w(length(s.metric.breadcrumbs_crumb_max_width))
                    .truncate()
                    .child(scope_label.to_owned()),
            )
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .top(length(s.space.step_0))
                    .left(length(s.space.step_0))
                    .size_full(),
            )
            .when(editable, |el| {
                el.on_click(cx.listener(move |this, _, window, cx| {
                    this.commit_composition();
                    let session = this.find_window.window.active().unwrap();
                    let selected = if session.header.directory_shown {
                        PickerChoice::Extra(())
                    } else {
                        PickerChoice::Scope(
                            session
                                .header
                                .scope
                                .clone()
                                .unwrap_or(ScopeRef::BuiltIn(BuiltIn::ProjectFiles)),
                        )
                    };
                    this.open_scope_picker(Site::Find, anchor.get(), selected, window, cx);
                }))
            });
        header
            .child(
                self.find_header_field(Focus::Masks, "File masks", session, a, cx)
                    .w(length(s.metric.find_window_mask_width)),
            )
            .child(scope)
            .when(session.header.directory_shown, |el| {
                el.child(
                    self.find_header_field(
                        Focus::Directory,
                        "Project-relative directory",
                        session,
                        a,
                        cx,
                    )
                    .w(length(s.metric.find_window_mask_width)),
                )
            })
    }

    fn find_header_field(
        &self,
        focus: Focus,
        placeholder: &'static str,
        session: &FindSession,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let owner = cx.entity();
        let s = &a.scales;
        let c = &a.theme.color;
        let editable = !session.pinned && !self.find_window.replacing(session.id);
        let focused = self.find_window_focused() && self.find_window.focus == focus && editable;
        let invalid =
            session.header.error.is_some() && (focus == Focus::Query || focus == Focus::Replace);
        let id = focus.selector();
        div()
            .id(id)
            .debug_selector(move || id.into())
            .relative()
            .min_w(length(s.space.step_0))
            .h(length(s.metric.find_field_height))
            .rounded(length(s.radius.sm))
            .overflow_hidden()
            .border(length(if focused {
                s.border.focus
            } else {
                s.border.hairline
            }))
            .border_color(color(if invalid {
                c.diag_error
            } else if focused {
                c.focus_ring
            } else {
                c.border_default
            }))
            .bg(color(c.surface_editor))
            .when(editable, |el| {
                el.cursor(CursorStyle::IBeam).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        this.focus_find_window(focus, window, cx);
                        this.commit_composition();
                        this.input.line_bounds = this.find_window.field_layout(focus).bounds.get();
                        if let Some(offset) =
                            this.character_index_for_point(event.position, window, cx)
                            && let Some(input) = this.find_window_text_mut()
                        {
                            input.select_pointer(
                                input.buffer.utf16_offset_to_byte(offset),
                                event.modifiers.shift,
                                event.click_count,
                            );
                        }
                        this.reset_caret(cx);
                        window.notify_text_input_changed(&this.focus_handle);
                        cx.stop_propagation();
                    }),
                )
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let registration = owner.update(cx, |view, cx| {
                            let header = &view.find_window.window.active()?.header;
                            let input = focus.field(header)?;
                            let layout = view.find_window.field_layout(focus);
                            let text_bounds = crate::popup::paint_query(
                                view,
                                crate::popup::QueryPaint {
                                    input,
                                    placeholder,
                                    scroll: &layout.scroll,
                                    target: Target::FindField {
                                        replace: focus == Focus::Replace,
                                        revision: input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            layout.bounds.set(Some(text_bounds));
                            if view.find_window.focus == focus && view.find_window_text().is_some()
                            {
                                view.input.line_bounds = Some(text_bounds);
                                Some((view.focus_handle.clone(), text_bounds))
                            } else {
                                None
                            }
                        });
                        if let Some((focus, bounds)) = registration {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, owner),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
    }

    fn find_replace_row(
        &self,
        session: &FindSession,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let row = div()
            .id("find-replace-row")
            .debug_selector(|| "find-replace-row".into())
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(length(s.metric.find_row_height))
            .px(length(s.space.step_2))
            .gap(length(s.space.step_1))
            .border_b(length(s.border.hairline))
            .border_color(color(a.theme.color.border_subtle))
            .text_size(length(s.typography.ui_sm.size));
        let button = |focus: Focus, label, enabled| {
            crate::commit_panel::button(
                focus.selector(),
                label,
                enabled,
                self.find_window_focused() && self.find_window.focus == focus,
                a,
            )
            .flex_shrink_0()
        };
        if let Some(confirmation) = &self.find_window.replace.confirmation {
            return row
                .child(
                    div()
                        .id("find-replace-confirmation")
                        .debug_selector(|| "find-replace-confirmation".into())
                        .min_w(length(s.space.step_0))
                        .flex_1()
                        .line_clamp(2)
                        .text_color(color(a.theme.color.text_primary))
                        .child(confirmation.message()),
                )
                .child(button(Focus::ConfirmReplace, "Replace", true).on_click(
                    cx.listener(|this, _, window, cx| this.confirm_find_replace(window, cx)),
                ))
                .child(button(Focus::CancelReplace, "Cancel", true).on_click(
                    cx.listener(|this, _, window, cx| this.cancel_find_replace(window, cx)),
                ));
        }
        let ready = self.find_replace_ready();
        let all_ready = ready && !session.results_capped();
        let busy = self.find_window.replacing(session.id);
        row.child(
            self.find_header_field(Focus::Replace, "Replace with", session, a, cx)
                .flex_1(),
        )
        .child(
            button(
                Focus::ReplaceSelected,
                if busy { "Replacing…" } else { "Replace" },
                ready && session.can_replace_selected(),
            )
            .when(ready && session.can_replace_selected(), |el| {
                el.on_click(
                    cx.listener(|this, _, window, cx| this.request_find_replace(false, window, cx)),
                )
            }),
        )
        .child(
            button(
                Focus::ReplaceAll,
                if session.results_capped() {
                    "Narrow the search to replace multiple matches"
                } else {
                    "Replace All"
                },
                all_ready,
            )
            .when(all_ready, |el| {
                el.on_click(
                    cx.listener(|this, _, window, cx| this.request_find_replace(true, window, cx)),
                )
            }),
        )
        .when(
            !busy
                && session
                    .replace_outcome
                    .as_ref()
                    .is_some_and(|outcome| outcome.save_all),
            |el| {
                el.child(
                    crate::commit_panel::button(
                        "find-replace-save-all",
                        "Save All",
                        true,
                        false,
                        a,
                    )
                    .flex_shrink_0()
                    .on_click(cx.listener(|_, _, window, cx| {
                        window.dispatch_action(Box::new(actions::SaveAll), cx);
                    })),
                )
            },
        )
    }

    fn find_result_row(
        &self,
        index: usize,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let session = self.find_window.window.active()?;
        let row = session.tree.row(index)?;
        let key = row.key();
        let s = &a.scales;
        let c = &a.theme.color;
        let selected = session.selected.as_ref() == Some(&key);
        let stale = matches!(&key, RowKey::Occurrence(key) if session.stale_usages.contains(key));
        let excluded = match &row {
            Row::File(_, file) => session.file_excluded(file),
            Row::Occurrence(_, _) => match &key {
                RowKey::Occurrence(key) => session.excluded.contains(key),
                _ => false,
            },
            Row::Group(_, _) => false,
        };
        let tree_focused = self.find_window_focused() && self.find_window.focus == Focus::Tree;
        let id = ("find-result", index);
        let el = div()
            .id(id)
            .debug_selector(move || format!("find-result-{index}"))
            .h(length(s.metric.tree_row_height))
            .w_full()
            .flex()
            .items_center()
            .gap(length(s.space.step_1))
            .px(length(s.space.step_2))
            .overflow_hidden()
            .text_color(color(c.text_primary))
            .text_size(length(s.typography.ui_sm.size))
            .when(selected, |el| {
                el.bg(color(if tree_focused {
                    c.fill_selected
                } else {
                    c.fill_selected_inactive
                }))
            })
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus_find_window(Focus::Tree, window, cx);
                this.select_find_row(index, cx);
                if event.click_count() >= 2 {
                    this.open_selected_occurrence(window, cx);
                }
            }));
        Some(match row {
            Row::Group(kind, expanded) => {
                let (label, badge) = match kind {
                    GroupKind::All => ("All", None),
                    GroupKind::Read => ("Read", Some(("R", c.usage_read))),
                    GroupKind::Write => ("Write", Some(("W", c.usage_write))),
                    GroupKind::Import => ("Import", Some(("I", c.usage_import))),
                    GroupKind::Other => (GroupKind::OTHER_LABEL, None),
                    GroupKind::TextOccurrences => ("Text occurrences", None),
                };
                el.child(chevron(index, expanded, a, cx))
                    .when_some(badge, |el, (letter, ink)| {
                        el.child(div().text_color(color(ink)).child(letter))
                    })
                    .child(div().flex_1().child(label))
                    .child(
                        div()
                            .text_color(color(c.text_muted))
                            .child(session.tree.group_count(kind).to_string()),
                    )
            }
            Row::File(_, file) => {
                let (icon, tint) = file_glyph(&file.path);
                let ink = match tint {
                    FileTint::TypeScript => c.file_ts,
                    FileTint::Tsx => c.file_tsx,
                    FileTint::JavaScript => c.file_js,
                    FileTint::Json => c.file_json,
                    FileTint::Default => c.file_default,
                };
                el.child(chevron(index, file.expanded, a, cx))
                    .child(
                        svg()
                            .path(icon)
                            .size(length(s.metric.icon_sm))
                            .text_color(color(ink)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .text_ellipsis()
                            .child(result_label(&file.label, None, excluded, a)),
                    )
                    .child(
                        div()
                            .text_color(color(c.text_muted))
                            .child(file.occurrences.len().to_string()),
                    )
            }
            Row::Occurrence(_, occurrence) => el
                .pl(length(
                    s.space.step_2 + s.metric.tree_indent + s.metric.tree_chevron_box,
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.text_muted))
                        .child(format!("{}", occurrence.line.saturating_add(1))),
                )
                .when(
                    stale || occurrence.usage_validity != UsageValidity::Current,
                    |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .text_color(color(c.text_muted))
                                .child("Stale"),
                        )
                    },
                )
                .when(
                    matches!(session.source, Source::Usages(_)) && occurrence.kind.is_none(),
                    |el| {
                        el.child(
                            div()
                                .text_color(color(c.text_muted))
                                .child(GroupKind::OTHER_LABEL),
                        )
                    },
                )
                .child(
                    div()
                        .min_w(length(s.space.step_0))
                        .overflow_hidden()
                        .child(find_occurrence_label(occurrence, excluded, a)),
                ),
        })
    }
}

fn find_occurrence_label(occurrence: &Occurrence, excluded: bool, a: &ThemeAdapter) -> StyledText {
    if !excluded && let Some(replacement) = occurrence.replacement_label() {
        let old = crate::state::label::single_line(&occurrence.matched);
        let ellipsis = if occurrence.truncated { "…" } else { "" };
        let prefix = format!("{old}{ellipsis} → ");
        let c = &a.theme.color;
        let ink = |value| HighlightStyle {
            color: Some(color(value)),
            ..Default::default()
        };
        return StyledText::new(format!("{prefix}{replacement}")).with_highlights([
            (0..old.len() + ellipsis.len(), ink(c.git_deleted)),
            (
                prefix.len()..prefix.len() + replacement.len(),
                ink(c.git_added),
            ),
        ]);
    }
    result_label(
        &occurrence.preview,
        Some(occurrence.preview_match.clone()),
        excluded,
        a,
    )
}

pub(crate) fn result_label(
    text: &Arc<str>,
    matched: Option<Range<usize>>,
    excluded: bool,
    a: &ThemeAdapter,
) -> StyledText {
    let span = if excluded {
        Some(0..text.len())
    } else {
        matched
    };
    StyledText::new(SharedString::from(text))
        .with_highlights(span.map(|range| (range, result_highlight(excluded, a))))
}

fn result_highlight(excluded: bool, a: &ThemeAdapter) -> HighlightStyle {
    let c = &a.theme.color;
    let color = color(if excluded {
        c.text_muted
    } else {
        c.picker_match
    });
    HighlightStyle {
        color: Some(color),
        strikethrough: excluded.then_some(StrikethroughStyle {
            thickness: length(a.scales.border.hairline),
            color: Some(color),
        }),
        ..Default::default()
    }
}

fn chevron(
    index: usize,
    expanded: bool,
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    let s = &a.scales;
    div()
        .id(("find-chevron", index))
        .w(length(s.metric.tree_chevron_box))
        .h(length(s.metric.tree_row_height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(chevron_glyph(index, expanded, a))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus_find_window(Focus::Tree, window, cx);
            this.select_find_row(index, cx);
            let session = this.find_window.window.active_mut().unwrap();
            if let Some(key) = session.selected.clone() {
                session.tree.toggle(&key);
            }
            cx.stop_propagation();
            cx.notify();
        }))
}

fn chevron_glyph(index: usize, expanded: bool, a: &ThemeAdapter) -> Svg {
    let (path, state) = if expanded {
        ("icons/chevron-down.svg", "expanded")
    } else {
        ("icons/chevron-right.svg", "collapsed")
    };
    svg()
        .path(path)
        .size(length(a.scales.metric.icon_sm))
        .text_color(color(a.theme.color.text_muted))
        .debug_selector(move || format!("find-chevron-{state}-{index}"))
}

pub(crate) fn status_text(session: &FindSession, pending: bool) -> String {
    if let Some(error) = &session.header.error {
        return error.clone();
    }
    if pending || matches!(session.run.status, Status::Searching) {
        return "Searching…".into();
    }
    let Status::Done(summary) = &session.run.status else {
        return "Type to search the project".into();
    };
    if let Source::Usages(query) = &session.source {
        return if summary.capped {
            format!(
                "Showing the first {} usages",
                display_limit(crate::state::lsp::USAGE_LIMIT)
            )
        } else if summary.matches == 0 {
            format!("No usages of ‘{}’ found", query.symbol)
        } else {
            let usages = if summary.matches == 1 {
                "usage"
            } else {
                "usages"
            };
            let files = if summary.files == 1 { "file" } else { "files" };
            format!("{} {usages} in {} {files}", summary.matches, summary.files)
        };
    }
    let mut status = if let Some(outcome) = &session.replace_outcome {
        crate::find_replace::outcome_text(outcome)
    } else if summary.capped {
        format!(
            "Results capped at {}",
            display_limit(tempest_project::PROJECT_MATCH_LIMIT)
        )
    } else if summary.matches == 0 {
        "No matches".into()
    } else {
        let matches = if summary.matches == 1 {
            "match"
        } else {
            "matches"
        };
        let files = if summary.files == 1 { "file" } else { "files" };
        format!("{} {matches} in {} {files}", summary.matches, summary.files)
    };
    if summary.skipped > 0 {
        use std::fmt::Write as _;
        let noun = if summary.skipped == 1 {
            "file"
        } else {
            "files"
        };
        write!(status, " · {} {noun} skipped", summary.skipped).unwrap();
    }
    if session.dropped_exclusions > 0 {
        use std::fmt::Write as _;
        write!(
            status,
            " · {}",
            dropped_exclusions_text(session.dropped_exclusions)
        )
        .unwrap();
    }
    status
}

fn display_limit(limit: usize) -> String {
    let digits = limit.to_string();
    let mut text = String::new();
    for (index, digit) in digits.char_indices() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn dropped_exclusions_text(count: usize) -> String {
    let noun = if count == 1 {
        "exclusion"
    } else {
        "exclusions"
    };
    format!("{count} {noun} dropped because files changed")
}

#[cfg(test)]
#[path = "find_window_tests.rs"]
pub(crate) mod tests;
