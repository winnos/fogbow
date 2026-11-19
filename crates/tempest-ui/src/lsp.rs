//! The UI owns only a command sender and cheap snapshots; the session owns the server.
use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        lsp::{Command, Event, Mark, Session},
    },
};
use gpui::{prelude::*, *};
use std::collections::HashMap;
use tempest_project::DocumentKey;

pub(crate) fn server_language(doc: &Document) -> Option<&'static str> {
    let language = tempest_syntax::language_for_path(&doc.path)?;
    let server = language.servers.first()?;
    // Convert the language record to the supported stdio server.
    if server.id != "typescript-language-server"
        || server.command != "typescript-language-server"
        || server.args != ["--stdio"]
    {
        return None;
    }
    Some(language.lsp_language_id)
}
impl Foundation {
    pub(crate) fn sync_language_server(&mut self, cx: &mut Context<Self>) {
        if self.lsp_shutdown_started {
            return;
        }
        let Some(trusted) = self.server_trust() else {
            return;
        };
        if self.lsp_session.is_none() {
            if !self
                .documents
                .tabs
                .iter()
                .any(|doc| server_language(doc).is_some() && doc.server_snapshot().is_some())
            {
                return;
            }
            let Some(root) = self.project_root.clone() else {
                return;
            };
            let (session, mut events) = Session::start(root, trusted, self.lsp_environment.clone());
            crate::measurement::record(|m| {
                m.lsp_memory_limit_mb = Some(self.lsp_environment.memory_mb)
            });
            self.lsp_session = Some(session);
            self.lsp_status.state = Some(tempest_lsp::lifecycle::State::Starting);
            cx.spawn(async move |this, cx| {
                while let Some(event) = events.recv().await {
                    if this
                        .update(cx, |this, cx| {
                            this.lsp_status.update(&event);
                            match event {
                                Event::Synced {
                                    server,
                                    key,
                                    local,
                                    protocol,
                                } => {
                                    if this.lsp_attached.values().any(|attached| attached == &key) {
                                        this.lsp_versions.insert((server, key), (local, protocol));
                                    }
                                }
                                Event::Diagnostics {
                                    batch,
                                    key,
                                    local,
                                    buffer,
                                    encoding,
                                } => this.receive_diagnostics(key, batch, local, buffer, encoding),
                                Event::State { server, state, .. }
                                    if !matches!(
                                        state,
                                        tempest_lsp::lifecycle::State::Ready { .. }
                                    ) =>
                                {
                                    for doc in &mut this.documents.tabs {
                                        std::sync::Arc::make_mut(&mut doc.diagnostics.entries)
                                            .retain(|d| d.server != server);
                                    }
                                    this.validate_diagnostic_hover();
                                }
                                Event::Error(error) => eprintln!("tempest-lsp-failed: {error}"),
                                Event::Progress(progress) if !progress.done => {
                                    crate::measurement::record(|m| {
                                        m.lsp_progress.push((
                                            crate::measurement::now(),
                                            progress.title.clone(),
                                            progress.percentage,
                                        ))
                                    });
                                }
                                _ => (),
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let session = self.lsp_session.as_ref().unwrap();
        let mut current = HashMap::<DocumentId, DocumentKey>::new();
        for doc in &mut self.documents.tabs {
            let Some(language) = server_language(doc) else {
                continue;
            };
            let Some(key) = doc.key().cloned() else {
                continue;
            };
            if !self.lsp_attached.contains_key(&doc.id) {
                let Some(buffer) = doc.server_snapshot() else {
                    continue;
                };
                session.send(Command::Open {
                    key: key.clone(),
                    language: language.into(),
                    buffer,
                    version: doc.version,
                });
                doc.lsp_edits = Some(Vec::new());
            } else if let Some(pending) = &mut doc.lsp_edits
                && !pending.is_empty()
            {
                session.send(Command::Change {
                    key: key.clone(),
                    records: std::mem::take(pending),
                    version: doc.version,
                });
            }
            current.insert(doc.id, key);
        }
        for (id, key) in &self.lsp_attached {
            if !current.contains_key(id) {
                session.send(Command::Close(key.clone()));
                self.lsp_versions.retain(|(_, old), _| old != key);
            }
        }
        self.lsp_attached = current;
    }
    pub(crate) fn language_server_saved(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        self.sync_language_server(cx);
        if let Some(key) = self.lsp_attached.get(&id)
            && let Some(session) = &self.lsp_session
        {
            session.send(Command::Save(key.clone()));
        }
    }
    /// Stop accepting sync work before the quit path awaits graceful shutdown.
    pub fn take_language_server_for_shutdown(&mut self) -> Option<Session> {
        self.lsp_shutdown_started = true;
        self.lsp_status.connection = None;
        for doc in &mut self.documents.tabs {
            doc.lsp_edits = None;
        }
        self.lsp_session.take()
    }
    pub fn language_server_ready(&self) -> bool {
        self.lsp_status.connection.is_some()
    }
    pub fn language_server_settled(&self) -> bool {
        self.language_server_ready()
            && self.lsp_status.presentation(self.server_trust()).0 == Mark::Ready
    }
    pub fn language_server_not_found(&self) -> bool {
        matches!(
            self.lsp_status.state,
            Some(tempest_lsp::lifecycle::State::NotFound(_))
        )
    }
    pub fn language_server_progress_seen(&self) -> bool {
        crate::measurement::record(|m| !m.lsp_progress.is_empty()).unwrap_or(false)
    }
    pub fn language_server_process_id(&self) -> Option<u32> {
        self.lsp_status.connection.as_ref().map(|c| c.process_id)
    }
    pub(crate) fn server_status(&self, a: &crate::theme_adapter::ThemeAdapter) -> AnyElement {
        use crate::theme_adapter::{color, length};
        let (mark, text) = self.lsp_status.presentation(self.server_trust());
        let tint = match mark {
            Mark::Busy => a.theme.color.status_busy,
            Mark::Ready => a.theme.color.status_ready,
            Mark::Off => a.theme.color.status_off,
            Mark::None => a.theme.color.text_secondary,
        };
        div()
            .id("language-server-status")
            .debug_selector(|| "language-server-status".into())
            .pl(length(a.scales.space.step_1_5))
            .flex()
            .items_center()
            .gap(length(a.scales.space.step_2))
            .text_color(color(tint))
            .when(mark == Mark::Ready, |el| {
                el.child(
                    div()
                        .debug_selector(|| "status-ready-dot".into())
                        .size(length(a.scales.metric.status_dot))
                        .rounded(length(a.scales.radius.full))
                        .bg(color(tint)),
                )
            })
            .when(mark == Mark::Off, |el| {
                el.child(
                    svg()
                        .path("icons/server-off.svg")
                        .text_color(color(tint))
                        .size(length(a.scales.metric.icon_sm)),
                )
            })
            .when(mark == Mark::Busy, |el| {
                el.child(
                    svg()
                        .path("icons/loader-circle.svg")
                        .text_color(color(tint))
                        .size(length(a.scales.metric.icon_sm))
                        .with_animation(
                            "language-server-spinner",
                            Animation::new(std::time::Duration::from_secs_f32(
                                a.scales.motion.spinner_period_ms / 1000.,
                            ))
                            .repeat(),
                            |icon, delta| {
                                icon.with_transformation(Transformation::rotate(radians(
                                    delta * std::f32::consts::TAU,
                                )))
                            },
                        ),
                )
            })
            .child(text)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
