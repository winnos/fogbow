//! Owns the web language sessions and their editor-side document state.
use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        lsp::{Answer, Command, Event, Session, Status},
        web_lsp::primary,
    },
};
use fogbow_lsp::{
    lifecycle::{ServerId, State},
    rpc::Error,
    web::ServerKind,
};
use fogbow_project::DocumentKey;
use gpui::{BackgroundExecutor, Context, Task};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use tokio::sync::oneshot;

type Reply = Result<Result<Answer, Error>, oneshot::error::RecvError>;
pub(crate) type Incoming = oneshot::Receiver<Result<Answer, Error>>;
type RustAction = Box<dyn FnOnce(&mut Foundation, &mut Context<Foundation>)>;

pub(crate) async fn receive_with_tailwind<A>(
    [primary, tailwind]: [Option<Incoming>; 2],
    executor: &BackgroundExecutor,
    decode: impl Fn(Reply) -> Option<A>,
    has_primary_content: impl Fn(&A) -> bool,
) -> (Option<A>, Option<A>) {
    use futures::future::{Either, select};
    let primary = match primary {
        Some(incoming) => decode(incoming.await),
        None => None,
    };
    let tailwind = match tailwind {
        Some(incoming) if primary.as_ref().is_some_and(has_primary_content) => {
            let deadline = executor.timer(std::time::Duration::from_millis(250));
            match select(incoming, deadline).await {
                Either::Left((reply, _)) => decode(reply),
                Either::Right(_) => None,
            }
        }
        Some(incoming) => decode(incoming.await),
        None => None,
    };
    (primary, tailwind)
}

#[derive(Default)]
pub(crate) struct Host {
    sessions: HashMap<ServerKind, WebSession>,
    restarting: Vec<ServerKind>,
    pub(crate) widget: crate::web_status::Widget,
    pub(crate) scene_status: Option<(ServerKind, State)>,
    pub(crate) seeded_features: bool,
    pub(crate) tailwind: crate::tailwind::Detection,
    pub(crate) unknown_classes: crate::tailwind_unknown::Host,
    pub(crate) settings_scroll: gpui::ScrollHandle,
    pub(crate) vue_bridge: crate::state::vue_bridge::Bridge,
    pub(crate) angular: crate::state::framework_detect::Detection,
    pub(crate) angular_scan: Option<Task<()>>,
}

impl Host {
    pub(crate) fn diagnostic_servers(&self) -> Vec<ServerId> {
        self.sessions
            .values()
            .filter_map(|web| web.status.server)
            .chain(std::iter::once(crate::state::tailwind_unknown::SERVER))
            .collect()
    }
}

struct WebSession {
    session: Session,
    status: Status,
    attached: HashMap<DocumentId, DocumentKey>,
    versions: HashMap<DocumentKey, (u64, i32)>,
    published: HashMap<DocumentKey, u64>,
    resync: HashSet<DocumentId>,
    events: Task<()>,
    start_waiters: Vec<oneshot::Sender<()>>,
    rust_linked_projects: crate::rust_lsp::LinkedProjects,
    rust_flycheck_pending: bool,
    rust_starting_action: Option<(crate::state::navigation::Request, RustAction)>,
}

impl WebSession {
    fn new(
        kind: ServerKind,
        (session, mut incoming): (Session, tokio::sync::mpsc::UnboundedReceiver<Event>),
        cx: &mut Context<Foundation>,
    ) -> Self {
        let events = cx.spawn(async move |this, cx| {
            while let Some(event) = incoming.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.receive_web_language_event(kind, event, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut status = Status::default();
        status.state = Some(State::Starting);
        Self {
            session,
            status,
            attached: HashMap::new(),
            versions: HashMap::new(),
            published: HashMap::new(),
            resync: HashSet::new(),
            events,
            start_waiters: Vec::new(),
            rust_linked_projects: Default::default(),
            rust_flycheck_pending: false,
            rust_starting_action: None,
        }
    }

    fn run_pending_rust_flycheck(&mut self) {
        if self.rust_flycheck_pending
            && self.resync.is_empty()
            && let Some(connection) = &self.status.connection
        {
            crate::rust_lsp::run_flycheck(&self.session, connection.generation);
            self.rust_flycheck_pending = false;
        }
    }
}

#[cfg(test)]
#[path = "web_lsp_tests.rs"]
mod web_lsp_tests;

fn remove_diagnostics(doc: &mut Document, server: ServerId) {
    for store in [&mut doc.diagnostics, &mut doc.held] {
        if store.entries.iter().any(|entry| entry.server == server) {
            store.remove_server(server);
        }
    }
}

fn web_language(
    doc: &Document,
    kind: ServerKind,
    trusted: bool,
    canonical_root: Option<&Path>,
) -> Option<&'static str> {
    if kind == ServerKind::Ruff {
        return primary(&doc.path)
            .filter(|(kind, _)| *kind == ServerKind::Python)
            .map(|(_, language)| language);
    }
    if kind == ServerKind::Angular {
        return crate::angular::language(&doc.path);
    }
    if kind == ServerKind::Tailwind {
        let key = doc.key()?;
        if !trusted || !canonical_root.is_some_and(|root| key.path().starts_with(root)) {
            return None;
        }
        crate::state::tailwind::language(&doc.path)
    } else {
        primary(&doc.path)
            .filter(|(primary, _)| *primary == kind)
            .map(|(_, language)| language)
    }
}

impl Foundation {
    pub(crate) fn sync_web_language_servers(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.sync_tailwind_detection(cx);
        self.sync_angular_detection(cx);
        self.sync_web_documents(trusted, None, cx);
        self.sync_tailwind_unknown_classes(cx);
    }

    pub(crate) fn sync_web_document_for_action(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.power_save()
            && !self.lsp_shutdown_started
            && let Some(trusted) = self.server_trust()
        {
            self.sync_web_documents(trusted, Some(id), cx);
            self.sync_vue_typescript_guests(Some(id));
        }
    }

    pub(crate) fn sync_web_document_on_save(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.web_action_server_kind(id) != Some(ServerKind::Rust)
            || self.web_lsp.sessions.contains_key(&ServerKind::Rust)
        {
            self.sync_web_document_for_action(id, cx);
        }
    }

    pub(crate) fn rust_lsp_can_start(&self) -> bool {
        self.power_save()
            && self.server_trust() == Some(true)
            && !self.web_lsp.sessions.contains_key(&ServerKind::Rust)
            && !self.lsp_shutdown_started
            && !self.web_language_restart_running()
            && !self.project_switch_waiting
            && crate::framework_lsp::setting(&self.settings, ServerKind::Rust)
            && self.documents.active().is_some_and(|doc| {
                self.web_action_server_kind(doc.id) == Some(ServerKind::Rust)
                    && doc.key().is_some()
                    && doc.mode.language_features_enabled()
                    && doc.valid_utf8
                    && doc.buffer.is_some()
            })
    }

    pub(crate) fn defer_starting_rust_action(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) -> bool {
        if !self.rust_lsp_can_start() {
            return false;
        }
        let id = self.documents.active.unwrap();
        self.sync_web_document_for_action(id, cx);
        let Some(web) = self
            .web_lsp
            .sessions
            .get_mut(&ServerKind::Rust)
            .filter(|web| {
                matches!(web.status.state, Some(State::Starting)) && web.attached.contains_key(&id)
            })
        else {
            return false;
        };
        let origin = self.navigation.checkpoint(&self.documents, 0);
        web.rust_starting_action = Some((origin, Box::new(action)));
        cx.notify();
        true
    }

    pub(crate) fn defer_starting_rust_window_action(
        &mut self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
        action: fn(&mut Self, &mut gpui::Window, &mut Context<Self>),
    ) -> bool {
        let window = window.window_handle();
        self.defer_starting_rust_action(cx, move |_, cx| {
            let owner = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| action(this, window, cx));
                });
            });
        })
    }

    fn sync_web_documents(
        &mut self,
        trusted: bool,
        requested: Option<DocumentId>,
        cx: &mut Context<Self>,
    ) {
        if self.web_language_restart_running() || self.project_switch_waiting {
            return;
        }
        let Some(root) = &self.project_root else {
            return;
        };
        let canonical_root = self.canonical_file_operation_root.as_deref();
        let power_save = self.power_save();
        let tailwind = self.web_lsp.sessions.contains_key(&ServerKind::Tailwind);
        let eligible = |doc: &Document, kind| web_language(doc, kind, trusted, canonical_root);
        let detection = &self.web_lsp.angular;
        for (&kind, web) in &mut self.web_lsp.sessions {
            web.attached.retain(|&id, key| {
                if let Some(doc) = self.documents.get_mut(id) {
                    if doc.web_edits.is_some()
                        && doc.key() == Some(key)
                        && (kind != ServerKind::Angular || detection.angular(&doc.path))
                        && eligible(doc, kind).is_some()
                        && doc.mode.language_features_enabled()
                        && doc.valid_utf8
                    {
                        return true;
                    }
                    if let Some(server) = web.status.server {
                        remove_diagnostics(doc, server);
                    }
                }
                web.session.send(Command::Close(key.clone()));
                web.versions.remove(key);
                web.published.remove(key);
                web.resync.remove(&id);
                false
            });
        }

        let settings = &self.settings;
        for doc in &mut self.documents.tabs {
            if power_save && requested != Some(doc.id) {
                continue;
            }
            let Some(key) = doc.key().cloned() else {
                doc.web_edits = None;
                continue;
            };
            if !doc.mode.language_features_enabled() || !doc.valid_utf8 || doc.buffer.is_none() {
                doc.web_edits = None;
                continue;
            }
            let angular = detection.angular(&doc.path);
            let kinds = primary(&doc.path)
                .map(|(kind, _)| kind)
                .into_iter()
                .chain(tailwind.then_some(ServerKind::Tailwind))
                .chain(angular.then_some(ServerKind::Angular));
            let python = primary(&doc.path).is_some_and(|(kind, _)| kind == ServerKind::Python);
            let kinds = kinds.chain(python.then_some(ServerKind::Ruff));
            let mut attached = false;
            for kind in kinds {
                if kind == ServerKind::Ruff
                    && (self.python.server_trust != Some(trusted)
                        || (trusted && !self.python.trusted_detection_ready()))
                {
                    continue;
                }
                if kind == ServerKind::Python && trusted && self.lsp_environment.python.is_none() {
                    continue;
                }
                if !crate::framework_lsp::setting(settings, kind) {
                    continue;
                }
                let Some(language) = eligible(doc, kind) else {
                    continue;
                };
                let web = match self.web_lsp.sessions.entry(kind) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(_)
                        if power_save && (kind != ServerKind::Rust || !trusted) =>
                    {
                        continue;
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let environment = self.lsp_environment.clone();
                        let session = if kind == ServerKind::Rust {
                            let login_path = trusted.then(|| {
                                crate::run_environment::path(
                                    self.run_environment.as_ref(),
                                    &mut self.runs.path_probe,
                                    cx,
                                )
                            });
                            crate::rust_lsp::start(
                                root.clone(),
                                trusted,
                                environment,
                                login_path,
                                crate::state::rust_settings::analyzer(settings),
                                !power_save,
                            )
                        } else {
                            Session::start_web(kind, root.clone(), trusted, environment)
                        };
                        entry.insert(WebSession::new(kind, session, cx))
                    }
                };
                if web.attached.contains_key(&doc.id) && !self.rename.holds(doc.id) {
                    if !power_save
                        && web.resync.remove(&doc.id)
                        && let Some(buffer) = doc.server_snapshot()
                    {
                        web.session.send(Command::Resync {
                            key: key.clone(),
                            buffer,
                            version: doc.version,
                        });
                    } else if let Some(pending) = &doc.web_edits
                        && !pending.is_empty()
                    {
                        web.session.send(Command::Change {
                            key: key.clone(),
                            records: pending.clone(),
                            version: doc.version,
                        });
                    }
                } else if !self.rename.holds(doc.id)
                    && let Some(buffer) = doc.server_snapshot()
                {
                    if kind == ServerKind::Rust
                        && trusted
                        && let Some(root) = canonical_root
                        && web.rust_linked_projects.attach(root, key.path())
                    {
                        web.rust_linked_projects.configure(
                            &web.session,
                            Some(root),
                            settings,
                            !power_save,
                        );
                    }
                    web.session.send(Command::Open {
                        key: key.clone(),
                        language: language.into(),
                        buffer,
                        version: doc.version,
                    });
                    web.attached.insert(doc.id, key.clone());
                }
                attached = true;
            }
            if attached {
                if !self.rename.holds(doc.id) {
                    doc.web_edits.get_or_insert_with(Vec::new).clear();
                }
            } else {
                doc.web_edits = None;
            }
        }
        // Queue flycheck after all full-text document updates.
        if !power_save && let Some(web) = self.web_lsp.sessions.get_mut(&ServerKind::Rust) {
            web.run_pending_rust_flycheck();
        }
    }

    pub(crate) fn set_web_validation_power_save(&mut self, on: bool) {
        self.set_vue_guest_power_save(on);
        for (&kind, web) in &mut self.web_lsp.sessions {
            if kind == ServerKind::Rust {
                web.rust_linked_projects.configure(
                    &web.session,
                    self.canonical_file_operation_root.as_deref(),
                    &self.settings,
                    !on,
                );
                web.rust_flycheck_pending = !on;
                if on && let Some(connection) = &web.status.connection {
                    crate::rust_lsp::pause_flycheck(&web.session, connection.generation);
                }
            } else {
                web.session
                    .send(Command::ConfigureWeb(fogbow_lsp::web::validation_settings(
                        kind, !on,
                    )));
            }
            web.published.clear();
            if !on {
                web.resync.extend(web.attached.keys().copied());
            }
            if on && let Some(server) = web.status.server {
                for doc in &mut self.documents.tabs {
                    remove_diagnostics(doc, server);
                }
            }
        }
        if on {
            self.validate_diagnostic_hover();
            self.sync_problems_window();
        }
    }

    pub(crate) fn configure_rust_language_server(&self) {
        if let Some(web) = self.web_lsp.sessions.get(&ServerKind::Rust) {
            web.rust_linked_projects.configure(
                &web.session,
                self.canonical_file_operation_root.as_deref(),
                &self.settings,
                !self.power_save(),
            );
        }
    }

    pub(crate) fn start_detected_tailwind(&mut self, cx: &mut Context<Self>) {
        let kind = ServerKind::Tailwind;
        if !self.web_lsp.tailwind.detected
            || self.server_trust() != Some(true)
            || self.power_save()
            || self.web_language_restart_running()
        {
            return;
        }
        if let Some(root) = self.project_root.clone() {
            self.web_lsp.sessions.entry(kind).or_insert_with(|| {
                WebSession::new(
                    kind,
                    Session::start_web(kind, root, true, self.lsp_environment.clone()),
                    cx,
                )
            });
        }
    }

    pub(crate) fn notify_tailwind_watched_files(&mut self, changes: Vec<serde_json::Value>) {
        self.invalidate_tailwind_unknown_classes();
        if let Some(tailwind) = self.web_lsp.sessions.get(&ServerKind::Tailwind) {
            tailwind.session.send(Command::WatchedFiles(changes));
        }
    }

    pub(crate) fn notify_web_document_saved(&self, id: DocumentId) {
        for web in self.web_lsp.sessions.values() {
            if let Some(key) = web.attached.get(&id) {
                web.session.send(Command::Save(key.clone()));
            }
        }
    }

    pub(crate) fn retire_web_language_server(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        let Some(web) = self.web_lsp.sessions.remove(&kind) else {
            return;
        };
        if kind == ServerKind::Tailwind {
            self.invalidate_tailwind_unknown_classes();
        }
        self.web_lsp.restarting.push(kind);
        if kind == ServerKind::Vue {
            self.web_lsp.vue_bridge.pending.clear();
        }

        if let Some(server) = web.status.server {
            for doc in &mut self.documents.tabs {
                remove_diagnostics(doc, server);
            }
        }
        self.close_completion();
        self.stop_hover_documentation();
        drop(web.events);
        let exit = crate::project_switch::track_shutdown(web.session, cx);
        self.sync_problems_window();
        cx.spawn(async move |this, cx| {
            exit.await;
            let _ = this.update(cx, |this, cx| {
                this.web_lsp.restarting.retain(|entry| *entry != kind);
                if this.pending_project.is_none()
                    && !this.project_switch_waiting
                    && !this.quit_started
                {
                    this.sync_language_server(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn receive_web_language_event(
        &mut self,
        kind: ServerKind,
        event: Event,
        cx: &mut Context<Self>,
    ) {
        if kind == ServerKind::Tailwind
            && matches!(&event, Event::State { .. })
            && self
                .documents
                .active()
                .is_some_and(|doc| crate::state::tailwind::language(&doc.path).is_some())
        {
            if !matches!(
                &event,
                Event::State {
                    state: State::Ready { .. },
                    ..
                }
            ) {
                self.close_completion();
            }
            self.stop_hover_documentation();
        }
        let python_status_changed =
            kind == ServerKind::Python && matches!(&event, Event::State { .. });
        let python_status_changed = python_status_changed
            || (kind == ServerKind::Ruff && matches!(&event, Event::State { .. }));
        let power_save = self.power_save();
        let Some(web) = self.web_lsp.sessions.get_mut(&kind) else {
            return;
        };
        web.status.update(&event);
        match event {
            Event::State { server, state, .. } => {
                if !matches!(state, State::Starting) {
                    for waiter in web.start_waiters.drain(..) {
                        let _ = waiter.send(());
                    }
                }
                if !matches!(state, State::Ready { .. }) {
                    web.versions.clear();
                    web.published.clear();
                    for doc in &mut self.documents.tabs {
                        remove_diagnostics(doc, server);
                    }
                } else if kind == ServerKind::Rust {
                    if !power_save {
                        web.run_pending_rust_flycheck();
                    } else if let Some(connection) = &web.status.connection {
                        crate::rust_lsp::pause_flycheck(&web.session, connection.generation);
                    }
                }
                if kind == ServerKind::Rust && !matches!(state, State::Starting) {
                    let pending = web.rust_starting_action.take();
                    if matches!(state, State::Ready { .. })
                        && let Some((origin, action)) = pending
                        && self.navigation.origin_current(&origin, &self.documents)
                    {
                        action(self, cx);
                    }
                }
            }
            Event::Synced {
                key,
                local,
                protocol,
                ..
            } if web.attached.values().any(|attached| attached == &key) => {
                web.versions.insert(key, (local, protocol));
            }
            Event::Diagnostics {
                batch,
                key,
                local,
                buffer,
                encoding,
            } => {
                if power_save {
                    return;
                }
                let Some(doc) =
                    self.documents.tabs.iter().find(|doc| {
                        doc.key() == Some(&key) && web.attached.get(&doc.id) == Some(&key)
                    })
                else {
                    return;
                };
                if batch.version.is_some() && local != doc.version {
                    return;
                }
                web.published.insert(key.clone(), doc.version);
                if kind == ServerKind::Tailwind {
                    self.tailwind_unknown_project_published(doc.id);
                }
                self.receive_diagnostics(key, batch, local, buffer, encoding);
            }
            Event::Error(error) => eprintln!("fogbow-web-lsp-failed ({kind:?}): {error}"),
            Event::ServerNotification {
                server,
                generation,
                method,
                params,
            } if kind == ServerKind::Vue && method == crate::state::vue_bridge::REQUEST => {
                self.receive_vue_request(
                    crate::state::vue_bridge::Peer { server, generation },
                    params,
                    cx,
                );
            }
            Event::Progress(progress) if web.status.server == Some(progress.server) => {
                cx.notify();
                return;
            }
            Event::InlayHintRefresh { server, generation } if kind == ServerKind::Rust => {
                self.inlay_refresh_for_server(server, generation, cx);
            }
            _ => return,
        }
        if kind == ServerKind::Tailwind {
            if self
                .web_server_state(kind)
                .is_some_and(|state| !matches!(state, State::Ready { .. }))
            {
                self.invalidate_tailwind_unknown_classes();
            }
            self.sync_tailwind_unknown_classes(cx);
        }
        if python_status_changed {
            self.refresh_python_interpreter_menu(cx);
        }
        cx.notify();
    }

    /// The active web document has diagnostics for its snapshot and no outstanding UI request.
    pub fn web_lsp_settled(&self) -> bool {
        self.completion_requests_settled()
            && self.hover_request.is_none()
            && self.documents.active().is_some_and(|doc| {
                primary(&doc.path)
                    .and_then(|(kind, _)| self.web_lsp.sessions.get(&kind))
                    .is_some_and(|web| {
                        web.status.connection.is_some()
                            && web.attached.get(&doc.id).is_some_and(|key| {
                                web.versions
                                    .get(key)
                                    .is_some_and(|&(local, _)| local == doc.version)
                                    && web.published.get(key) == Some(&doc.version)
                            })
                    })
            })
    }

    pub(crate) fn take_web_language_servers_for_shutdown(&mut self) -> Vec<Session> {
        self.web_lsp.vue_bridge.pending.clear();
        self.invalidate_tailwind_unknown_classes();
        self.web_lsp
            .sessions
            .drain()
            .map(|(_, web)| {
                drop(web.events);
                web.session
            })
            .collect()
    }
}

impl Foundation {
    pub(crate) fn web_ready_session(
        &self,
        kind: ServerKind,
    ) -> Option<(&Session, &fogbow_lsp::lifecycle::Connection, ServerId)> {
        let web = self.web_lsp.sessions.get(&kind)?;
        Some((
            &web.session,
            web.status.connection.as_ref()?,
            web.status.server?,
        ))
    }

    pub(crate) fn web_server_state(&self, kind: ServerKind) -> Option<&State> {
        if let Some((scene_kind, state)) = &self.web_lsp.scene_status
            && *scene_kind == kind
        {
            return Some(state);
        }
        if self.web_lsp.restarting.contains(&kind) {
            static STARTING: State = State::Starting;
            return Some(&STARTING);
        }
        self.web_lsp.sessions.get(&kind)?.status.state.as_ref()
    }

    pub(crate) fn web_server_progress(
        &self,
        kind: ServerKind,
    ) -> &[fogbow_lsp::progress::Progress] {
        self.web_lsp
            .sessions
            .get(&kind)
            .map_or(&[], |web| web.status.progress())
    }

    pub(crate) fn web_language_restart_running(&self) -> bool {
        !self.web_lsp.restarting.is_empty()
    }

    pub(crate) fn web_servers_restartable(&self) -> bool {
        !self.lsp_shutdown_started
            && !self.quit_started
            && self.pending_project.is_none()
            && !self.project_switch_waiting
            && self.server_trust().is_some()
            && !self.web_lsp.sessions.is_empty()
    }

    pub(crate) fn restart_web_language_servers(&mut self, cx: &mut Context<Self>) {
        if !self.web_servers_restartable() {
            return;
        }
        self.commit_composition();
        self.web_lsp.restarting = self.web_lsp.sessions.keys().copied().collect();
        for doc in &mut self.documents.tabs {
            for server in self
                .web_lsp
                .sessions
                .values()
                .filter_map(|web| web.status.server)
            {
                remove_diagnostics(doc, server);
            }
            doc.web_edits = None;
        }
        let exits = self
            .take_web_language_servers_for_shutdown()
            .into_iter()
            .map(|session| crate::project_switch::track_shutdown(session, cx))
            .collect::<Vec<_>>();
        self.sync_problems_window();
        cx.spawn(async move |this, cx| {
            futures::future::join_all(exits).await;
            let _ = this.update(cx, |this, cx| {
                this.web_lsp.restarting.clear();
                if this.pending_project.is_none()
                    && !this.project_switch_waiting
                    && !this.quit_started
                {
                    this.sync_language_server(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Foundation {
    pub(crate) fn web_document_server(
        &self,
        id: DocumentId,
    ) -> Option<(
        &Session,
        &fogbow_lsp::lifecycle::Connection,
        &DocumentKey,
        ServerId,
    )> {
        let (kind, _) = primary(&self.documents.get(id)?.path)?;
        self.web_document_server_for(id, kind)
    }

    pub(crate) fn web_document_version_for(
        &self,
        kind: ServerKind,
        key: &DocumentKey,
    ) -> Option<(u64, i32)> {
        self.web_lsp.sessions.get(&kind)?.versions.get(key).copied()
    }

    pub(crate) fn web_document_server_for(
        &self,
        id: DocumentId,
        kind: ServerKind,
    ) -> Option<(
        &Session,
        &fogbow_lsp::lifecycle::Connection,
        &DocumentKey,
        ServerId,
    )> {
        if kind == ServerKind::Ruff
            && (!self.settings.ruff_enabled || self.python_trust().is_none())
        {
            return None;
        }
        if self.lsp_shutdown_started
            || (kind == ServerKind::Tailwind && self.server_trust() != Some(true))
            || (kind == ServerKind::Python
                && (self.python_trust() != Some(true)
                    || !self.settings.python_language_server_enabled))
        {
            return None;
        }
        let doc = self.documents.get(id)?;
        let web = self.web_lsp.sessions.get(&kind)?;
        let key = doc.key()?;
        let attached = doc.web_edits.is_some() && web.attached.get(&id) == Some(key);
        let available_on_request = self.power_save()
            && doc.buffer.is_some()
            && web_language(
                doc,
                kind,
                self.server_trust() == Some(true),
                self.canonical_file_operation_root.as_deref(),
            )
            .is_some();
        ((attached || available_on_request)
            && doc.valid_utf8
            && doc.mode.language_features_enabled())
        .then_some((
            &web.session,
            web.status.connection.as_ref()?,
            key,
            web.status.server?,
        ))
    }

    pub(crate) fn synced_tailwind_document(
        &self,
        doc: &Document,
    ) -> Option<(&fogbow_lsp::lifecycle::Connection, &DocumentKey, ServerId)> {
        let (_, connection, key, server) = self.tailwind_document_server(doc.id)?;
        let web = self.web_lsp.sessions.get(&ServerKind::Tailwind)?;
        (matches!(web.status.state, Some(State::Ready { .. }))
            && web
                .versions
                .get(key)
                .is_some_and(|&(local, _)| local == doc.version))
        .then_some((connection, key, server))
    }

    pub(crate) fn web_document_version(
        &self,
        kind: ServerKind,
        key: &DocumentKey,
    ) -> Option<(u64, i32)> {
        self.web_lsp.sessions.get(&kind)?.versions.get(key).copied()
    }

    pub(crate) fn record_web_document_version(
        &mut self,
        kind: ServerKind,
        key: DocumentKey,
        version: (u64, i32),
    ) {
        if let Some(web) = self.web_lsp.sessions.get_mut(&kind) {
            web.versions.insert(key, version);
        }
    }
}

pub(crate) const SCENE_GENERATION: u64 = u64::MAX;

impl Foundation {
    pub(crate) fn web_language_action_context(
        &self,
        context: &mut crate::state::actions::ActionContext,
    ) {
        if let Some(id) = self.documents.active {
            context.can_web_complete = !context.symbol_rename_active
                && (self.web_document_server(id).is_some()
                    || self.tailwind_document_server(id).is_some())
                && self.completion_options(id).is_some();
            if !context.symbol_rename_active && self.vue_guest_target(id).is_some() {
                context.can_web_complete |= self.completion_options(id).is_some();
            }
            if !context.symbol_rename_active && self.angular_target(id).is_some() {
                context.can_web_complete |= self.completion_options(id).is_some();
            }
            context.can_web_hover = self.web_hover_available(id);
        }
    }

    pub(crate) fn web_feature_identity(&self, id: DocumentId) -> Option<(u64, u64)> {
        if self.web_lsp.seeded_features {
            return Some((0, SCENE_GENERATION));
        }
        if let Some(doc) = self.documents.get(id)
            && crate::vue_bridge::is_vue(doc)
            && crate::vue_bridge::script_position(doc, doc.selections.selections[0].head)?
        {
            let (server, generation) = self.vue_guest_target(id)?.origin?;
            return Some((server.0, generation));
        }
        if self.web_document_server(id).is_none()
            && let Some((server, generation)) = self
                .external_angular_target(id)
                .and_then(|target| target.origin)
        {
            return Some((server.0, generation));
        }
        let (_, connection, _, server) = self
            .web_document_server(id)
            .or_else(|| self.tailwind_document_server(id))?;
        Some((server.0, connection.generation))
    }
}

impl Foundation {
    fn ruff_format_launch_trust(&self) -> Option<bool> {
        let trusted = self.python_trust()?;
        (self.settings.ruff_enabled
            && !self.web_lsp.seeded_features
            && !self.lsp_shutdown_started
            && !self.quit_started
            && !self.project_switch_waiting
            && !self.web_language_restart_running()
            && self.python.server_trust == Some(trusted)
            && (!trusted || self.python.trusted_detection_ready()))
        .then_some(trusted)
    }

    pub(crate) fn ruff_can_start_for_formatting(&self) -> bool {
        self.power_save()
            && self.web_server_state(ServerKind::Ruff).is_none()
            && self.ruff_format_launch_trust().is_some()
    }

    pub(crate) fn await_ruff_start_for_formatting(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<oneshot::Receiver<()>> {
        let trusted = self.ruff_format_launch_trust()?;
        let kind = ServerKind::Ruff;
        if !self.web_lsp.sessions.contains_key(&kind) {
            let root = self.project_root.clone()?;
            self.web_lsp.sessions.insert(
                kind,
                WebSession::new(
                    kind,
                    Session::start_web(kind, root, trusted, self.lsp_environment.clone()),
                    cx,
                ),
            );
        }
        let web = self.web_lsp.sessions.get_mut(&kind)?;
        if !matches!(web.status.state, Some(State::Starting)) {
            return None;
        }
        let (ready, incoming) = oneshot::channel();
        web.start_waiters.push(ready);
        Some(incoming)
    }
}
