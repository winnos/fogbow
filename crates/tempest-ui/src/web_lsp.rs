//! Owns the web language sessions and their editor-side document state.
use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        lsp::{Command, Environment, Event, Session, Status},
        web_lsp::primary,
    },
};
use gpui::{Context, Task};
use std::{collections::HashMap, path::PathBuf};
use tempest_lsp::{
    lifecycle::{ServerId, State},
    web::ServerKind,
};
use tempest_project::DocumentKey;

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
}

struct WebSession {
    session: Session,
    status: Status,
    attached: HashMap<DocumentId, DocumentKey>,
    versions: HashMap<DocumentKey, (u64, i32)>,
    published: HashMap<DocumentKey, u64>,
    events: Task<()>,
}

impl WebSession {
    fn start(
        kind: ServerKind,
        root: PathBuf,
        trusted: bool,
        environment: Environment,
        cx: &mut Context<Foundation>,
    ) -> Self {
        let (session, mut incoming) = Session::start_web(kind, root, trusted, environment);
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
            events,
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

impl Foundation {
    pub(crate) fn sync_web_language_servers(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.sync_tailwind_detection(cx);
        if self.web_language_restart_running() || self.project_switch_waiting {
            return;
        }
        let Some(root) = &self.project_root else {
            return;
        };
        let canonical_root = self.canonical_file_operation_root.as_deref();
        let tailwind = self.web_lsp.sessions.contains_key(&ServerKind::Tailwind);
        let eligible = |doc: &Document, kind| {
            if kind == ServerKind::Tailwind {
                (trusted
                    && doc.key().is_some_and(|key| {
                        canonical_root.is_some_and(|root| key.path().starts_with(root))
                    }))
                .then(|| crate::state::tailwind::language(&doc.path))
                .flatten()
            } else {
                primary(&doc.path)
                    .filter(|(primary, _)| *primary == kind)
                    .map(|(_, language)| language)
            }
        };
        for (&kind, web) in &mut self.web_lsp.sessions {
            web.attached.retain(|&id, key| {
                if let Some(doc) = self.documents.get_mut(id) {
                    if doc.web_edits.is_some()
                        && doc.key() == Some(key)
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
                false
            });
        }

        for doc in &mut self.documents.tabs {
            let Some(key) = doc.key().cloned() else {
                doc.web_edits = None;
                continue;
            };
            if !doc.mode.language_features_enabled() || !doc.valid_utf8 || doc.buffer.is_none() {
                doc.web_edits = None;
                continue;
            }
            let kinds = primary(&doc.path)
                .map(|(kind, _)| kind)
                .into_iter()
                .chain(tailwind.then_some(ServerKind::Tailwind));
            let mut attached = false;
            for kind in kinds {
                let Some(language) = eligible(doc, kind) else {
                    continue;
                };
                let web = self.web_lsp.sessions.entry(kind).or_insert_with(|| {
                    WebSession::start(
                        kind,
                        root.clone(),
                        trusted,
                        self.lsp_environment.clone(),
                        cx,
                    )
                });
                if web.attached.contains_key(&doc.id) {
                    if !self.rename.holds(doc.id)
                        && let Some(pending) = &doc.web_edits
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
        self.sync_tailwind_unknown_classes(cx);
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
                WebSession::start(kind, root, true, self.lsp_environment.clone(), cx)
            });
        }
    }

    pub(crate) fn notify_tailwind_watched_files(&mut self, changes: Vec<serde_json::Value>) {
        self.invalidate_tailwind_unknown_classes();
        if let Some(tailwind) = self.web_lsp.sessions.get(&ServerKind::Tailwind) {
            tailwind.session.send(Command::WatchedFiles(changes));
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
        let Some(web) = self.web_lsp.sessions.get_mut(&kind) else {
            return;
        };
        web.status.update(&event);
        match event {
            Event::State { server, state, .. } => {
                if !matches!(state, State::Ready { .. }) {
                    web.versions.clear();
                    web.published.clear();
                    for doc in &mut self.documents.tabs {
                        remove_diagnostics(doc, server);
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
            Event::Error(error) => eprintln!("tempest-web-lsp-failed ({kind:?}): {error}"),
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
        &tempest_lsp::lifecycle::Connection,
        &DocumentKey,
        ServerId,
    )> {
        let (kind, _) = primary(&self.documents.get(id)?.path)?;
        self.web_document_server_for(id, kind)
    }

    pub(crate) fn web_document_server_for(
        &self,
        id: DocumentId,
        kind: ServerKind,
    ) -> Option<(
        &Session,
        &tempest_lsp::lifecycle::Connection,
        &DocumentKey,
        ServerId,
    )> {
        if kind == ServerKind::Tailwind && self.server_trust() != Some(true) {
            return None;
        }
        let doc = self.documents.get(id)?;
        let web = self.web_lsp.sessions.get(&kind)?;
        let key = doc
            .key()
            .filter(|key| web.attached.get(&id) == Some(*key))?;
        (doc.web_edits.is_some() && doc.valid_utf8 && doc.mode.language_features_enabled())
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
    ) -> Option<(&tempest_lsp::lifecycle::Connection, &DocumentKey, ServerId)> {
        let (_, connection, key, server) = self.tailwind_document_server(doc.id)?;
        let web = self.web_lsp.sessions.get(&ServerKind::Tailwind)?;
        (matches!(web.status.state, Some(State::Ready { .. }))
            && web
                .versions
                .get(key)
                .is_some_and(|&(local, _)| local == doc.version))
        .then_some((connection, key, server))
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
            context.can_web_hover = self.web_hover_available(id);
        }
    }

    pub(crate) fn web_feature_identity(&self, id: DocumentId) -> Option<(u64, u64)> {
        if self.web_lsp.seeded_features {
            return Some((0, SCENE_GENERATION));
        }
        let (_, connection, _, server) = self
            .web_document_server(id)
            .or_else(|| self.tailwind_document_server(id))?;
        Some((server.0, connection.generation))
    }
}
