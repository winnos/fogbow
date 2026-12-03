//! Versioned document-symbol requests. The UI retains the last answer while
//! a debounced refresh is pending.
use crate::{
    foundation::Foundation,
    state::{
        analysis::Passive,
        dock::ToolWindowId,
        documents::DocumentId,
        lsp::{Answer, Command, Query},
        outline::{Outline, OutlineData, Outlines, Status},
    },
};
use gpui::{Context, Task, Window};
use std::{
    collections::HashMap,
    ops::Range,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tempest_lsp::lifecycle::State;
use tempest_project::{DocumentKey, FileState};

const QUIET: Duration = Duration::from_millis(300);

type Generation = (u64, u64);
type Shift = (Range<usize>, Range<usize>);

#[derive(Default)]
pub(crate) struct Host {
    generation: Option<Generation>,
    last_sync: (Option<DocumentId>, bool),
    entries: HashMap<DocumentKey, Entry>,
    cache: Outlines,
    measurement: Option<MeasurementOutline>,
    pub(crate) web: crate::web_outline::WebOutlines,
}

struct MeasurementOutline {
    document: DocumentId,
    key: DocumentKey,
    outline: Outline,
}

struct Entry {
    document: DocumentId,
    version: u64,
    attempted: Option<u64>,
    quiet: Option<Task<()>>,
    request: Option<Task<()>>,
    code_vision_request: bool,
    shifts: Vec<Shift>,
    disk_mtime: Option<SystemTime>,
    saved_version: Option<u64>,
}

impl Host {
    pub(crate) fn edited(&mut self, key: &DocumentKey, old: &Range<usize>, new: &Range<usize>) {
        self.web.edited(key, old, new);
        if let Some(owned) = &mut self.measurement
            && &owned.key == key
        {
            owned.outline.shifts.push((old.clone(), new.clone()));
            return;
        }
        if let Some(entry) = self.entries.get_mut(key) {
            if let Some(outline) = self.cache.get_mut(entry.document) {
                outline.shifts.push((old.clone(), new.clone()));
            }
            if entry.request.is_some() {
                entry.shifts.push((old.clone(), new.clone()));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, document: DocumentId) -> bool {
        self.cache.get(document).is_some()
            || self
                .entries
                .values()
                .any(|entry| entry.document == document)
    }

    #[cfg(test)]
    pub(crate) fn request_pending(&self, document: DocumentId) -> bool {
        self.entries
            .values()
            .any(|entry| entry.document == document && entry.request.is_some())
    }
}

impl Foundation {
    fn outline_ui_wanted(&self) -> bool {
        self.dock.showing(ToolWindowId::Structure)
            || self.breadcrumbs_visible()
            || self.navigation_bar_needs_outline()
    }

    pub(crate) fn outline_wanted(&self) -> bool {
        self.outline_ui_wanted()
            || self
                .documents
                .active()
                .is_some_and(|doc| self.code_vision_needs_outline(doc))
    }

    pub(crate) fn cancel_code_vision_outline_requests(&mut self) {
        let ui_document = self.documents.active.filter(|_| self.outline_ui_wanted());
        for entry in self.outline.entries.values_mut() {
            if entry.code_vision_request
                && Some(entry.document) != ui_document
                && entry.request.take().is_some()
            {
                entry.attempted = None;
                entry.shifts.clear();
            }
        }
    }

    fn outline_generation(&self) -> Option<Generation> {
        self.lsp_status
            .connection
            .as_ref()
            .map(|connection| (self.lsp_epoch, connection.generation))
    }

    pub(crate) fn sync_outline(&mut self, cx: &mut Context<Self>) {
        let generation = self.outline_generation();
        if self.outline.generation != generation {
            self.outline = Host {
                generation,
                measurement: self.outline.measurement.take(),
                web: std::mem::take(&mut self.outline.web),
                ..Host::default()
            };
        }
        self.outline.entries.retain(|key, entry| {
            let keep = self.documents.get(entry.document).and_then(|doc| doc.key()) == Some(key);
            if !keep {
                self.outline.cache.remove(entry.document);
            }
            keep
        });
        let wanted = self.outline_wanted();
        let active = self.documents.active;
        let (previous_document, was_wanted) =
            std::mem::replace(&mut self.outline.last_sync, (active, wanted));
        let web = wanted && self.sync_web_outline(cx);
        let Some(generation) = generation else {
            return;
        };
        if wanted
            && !web
            && let Some(document) = active
        {
            self.sync_document_outline(
                document,
                generation,
                active != previous_document || !was_wanted,
                cx,
            );
        }
        for document in self.code_vision_visible_documents() {
            if Some(document) != active
                && self
                    .documents
                    .get(document)
                    .is_some_and(|doc| self.code_vision_needs_outline(doc))
            {
                self.sync_document_outline(document, generation, false, cx);
            }
        }
    }

    fn sync_document_outline(
        &mut self,
        document: DocumentId,
        generation: Generation,
        retry: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.lsp_session.as_ref() else {
            return;
        };
        let Some(doc) = self.documents.get(document) else {
            return;
        };
        if self.outline.measurement_owns(doc.id) {
            return;
        }
        let document = doc.id;
        let version = doc.version;
        if retry
            && let Some(entry) = doc.key().and_then(|key| self.outline.entries.get_mut(key))
            && entry.request.is_none()
            && entry.attempted == Some(version)
            && self
                .outline
                .cache
                .get(document)
                .is_none_or(|outline| outline.version != version)
        {
            entry.attempted = None;
        }
        let Some(key) = self
            .lsp_attached
            .get(&doc.id)
            .filter(|key| Some(*key) == doc.key())
        else {
            return;
        };
        if !self
            .lsp_status
            .connection
            .as_ref()
            .is_some_and(|c| c.capabilities.document_symbol)
            || self.rename.holds(doc.id)
        {
            return;
        }

        let outline_on_edit = self.analysis_allows(Passive::OutlineOnEdit, doc);
        let outline_ui = self.documents.active == Some(document) && self.outline_ui_wanted();
        let has_outline = self.outline.cache.get(document).is_some();
        let disk_mtime = doc.file.as_ref().map(FileState::known_mtime);
        let entry = self
            .outline
            .entries
            .entry(key.clone())
            .or_insert_with(|| Entry {
                document,
                version,
                attempted: None,
                quiet: None,
                request: None,
                code_vision_request: false,
                shifts: Vec::new(),
                disk_mtime,
                saved_version: (!doc.dirty).then_some(version),
            });
        if outline_ui {
            entry.code_vision_request = false;
        }
        // Undo can make the buffer clean without saving a new outline version.
        if disk_mtime.is_some() && entry.disk_mtime != disk_mtime {
            entry.disk_mtime = disk_mtime;
            entry.saved_version = (!doc.dirty).then_some(version);
        }
        if !outline_on_edit && has_outline && entry.saved_version != Some(version) {
            entry.quiet = None;
            if entry.request.take().is_some() {
                entry.attempted = None;
                entry.shifts.clear();
            }
            return;
        }
        if entry.version != version {
            entry.version = version;
            let key = key.clone();
            entry.quiet = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(QUIET).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(entry) = this.outline.entries.get_mut(&key)
                        && entry.document == document
                        && entry.version == version
                    {
                        entry.quiet = None;
                        cx.notify();
                    }
                });
            }));
        }
        if entry.quiet.is_some() || entry.request.is_some() || entry.attempted == Some(version) {
            return;
        }

        let (reply, incoming) = tokio::sync::oneshot::channel();
        session.send(Command::Request {
            key: Some(key.clone()),
            generation: generation.1,
            version,
            query: Query::DocumentSymbols,
            reply,
        });
        entry.attempted = Some(version);
        entry.code_vision_request = !outline_ui;
        let key = key.clone();
        entry.request = Some(cx.spawn(async move |this, cx| {
            let data = match incoming.await {
                Ok(Ok(Answer::DocumentSymbols { nodes, truncated })) => Some(
                    cx.background_executor()
                        .spawn(async move { Arc::new(OutlineData::new(nodes, truncated)) })
                        .await,
                ),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                if this.outline_generation() != Some(generation)
                    || this.documents.get(document).and_then(|doc| doc.key()) != Some(&key)
                {
                    return;
                }
                // The reply may arrive before the next render drains edits.
                this.sync_navigation_history();
                let Some(entry) = this.outline.entries.get_mut(&key) else {
                    return;
                };
                entry.request = None;
                let shifts = std::mem::take(&mut entry.shifts);
                if let Some(data) = data {
                    this.outline.cache.insert(
                        document,
                        Outline {
                            version,
                            generation: generation.1,
                            data,
                            shifts,
                        },
                    );
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn active_outline(&self) -> (Status, Option<&Outline>) {
        let Some(doc) = self.documents.active() else {
            return (Status::NoLanguage, None);
        };
        if let Some(owned) = &self.outline.measurement
            && owned.document == doc.id
            && Some(&owned.key) == doc.key()
        {
            return (Status::Ready, Some(&owned.outline));
        }
        if let Some(web) = self.active_web_outline(doc) {
            return web;
        }
        let Some(key) = doc.key().filter(|_| {
            crate::lsp::server_language(doc).is_some()
                && doc.mode.language_features_enabled()
                && doc.valid_utf8
        }) else {
            return (Status::NoLanguage, None);
        };

        let Some(connection) = self.lsp_status.connection.as_ref() else {
            let status = if matches!(self.lsp_status.state, Some(State::Starting)) {
                Status::Waiting
            } else {
                Status::NotRunning
            };
            return (status, None);
        };
        if !connection.capabilities.document_symbol {
            return (Status::Unavailable, None);
        }
        if let Some(outline) = self.outline_for(key) {
            return (Status::Ready, Some(outline));
        }
        let failed = self
            .outline
            .entries
            .get(key)
            .is_some_and(|entry| entry.attempted.is_some() && entry.request.is_none());
        (
            if failed {
                Status::Unavailable
            } else {
                Status::Waiting
            },
            None,
        )
    }

    pub(crate) fn outline_for(&self, key: &DocumentKey) -> Option<&Outline> {
        let generation = self.outline_generation()?;
        if self.outline.generation != Some(generation) {
            return None;
        }
        let entry = self.outline.entries.get(key)?;
        let doc = self.documents.get(entry.document)?;
        (doc.key() == Some(key))
            .then(|| self.outline.cache.get(entry.document))
            .flatten()
    }

    pub(crate) fn navigate_outline_byte(
        &mut self,
        byte: usize,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return;
        };
        let id = doc.id;
        let byte = crate::state::input::landing(buffer, byte);
        self.sync_navigation_history();
        if let Some(origin) = crate::state::navigation::Location::active(&self.documents)
            && origin.byte != byte
        {
            self.history.jumped(
                origin.clone(),
                crate::state::navigation::Location {
                    key: origin.key,
                    byte,
                },
            );
        }
        if focus_editor {
            self.focus_editor(window, cx);
        }
        self.place_navigation(id, byte, cx);
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.close_signature();
        self.notify_selection_changed(cx);
    }
}

impl Host {
    pub(crate) fn measurement_owns(&self, document: DocumentId) -> bool {
        self.measurement
            .as_ref()
            .is_some_and(|owned| owned.document == document)
    }

    pub(crate) fn use_measurement_outline(
        &mut self,
        document: DocumentId,
        key: DocumentKey,
        outline: Outline,
    ) {
        self.measurement = Some(MeasurementOutline {
            document,
            key,
            outline,
        });
    }
}
