//! The UI owns only a command sender and cheap snapshots; the session owns the server.
use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        lsp::{Command, Event, Mark, Session},
    },
    web_completion::Target,
};
use fogbow_lsp::web::ServerKind;
use fogbow_project::DocumentKey;
use gpui::{prelude::*, *};
use std::collections::HashMap;

pub(crate) fn server_language(doc: &Document) -> Option<&'static str> {
    let language = fogbow_syntax::language_for_path(&doc.path)?;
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
    pub(crate) fn typescript_serves_active_document(&self) -> bool {
        self.documents.active().is_some_and(|doc| {
            server_language(doc).is_some()
                || (self.web_lsp.vue_bridge.plugin_loaded && self.wants_vue_guest(doc))
        })
    }

    pub(crate) fn web_action_server_kind(&self, id: DocumentId) -> Option<ServerKind> {
        let (kind, _) = crate::state::web_lsp::primary(&self.documents.get(id)?.path)?;
        matches!(kind, ServerKind::Rust).then_some(kind)
    }

    pub(crate) fn language_action_target(&self, id: DocumentId) -> Option<Target<'_>> {
        let doc = self.documents.get(id)?;
        if server_language(doc).is_some() {
            let key = doc.key()?;
            if self.lsp_attached.get(&id) != Some(key) || doc.server_snapshot().is_none() {
                return None;
            }
            return Some(Target::new(
                self.lsp_session.as_ref()?,
                self.lsp_status.connection.as_ref()?,
                key,
                None,
            ));
        }
        let kind = self.web_action_server_kind(id)?;
        let (session, connection, key, server) = self.web_document_server_for(id, kind)?;
        Some(Target::new(
            session,
            connection,
            key,
            Some((server, connection.generation)),
        ))
    }

    pub(crate) fn sync_language_server(&mut self, cx: &mut Context<Self>) {
        if !self.typescript_serves_active_document() {
            self.clear_typescript_widget_overlays(cx);
        }
        self.validate_symbol_rename(cx);
        self.invalidate_held_preview();
        if self.lsp_shutdown_started {
            return;
        }
        self.sync_python_interpreters(false, cx);
        self.sync_python_language_server(cx);
        let Some(trusted) = self.server_trust() else {
            return;
        };
        self.sync_web_language_servers(trusted, cx);
        if self.lsp_session.is_none() {
            if !self.documents.tabs.iter().any(|doc| {
                (server_language(doc).is_some() && doc.server_snapshot().is_some())
                    || self.wants_vue_guest(doc)
            }) {
                return;
            }
            let Some(root) = self.project_root.clone() else {
                return;
            };
            let environment = self.session_environment();
            let limit_mb = environment.memory_mb;
            self.server_memory.running_limit_mb = Some(limit_mb);
            let (session, mut events) = Session::start_with_tsdk(
                root,
                trusted,
                environment,
                crate::state::typescript::expand_tsdk(&self.settings.typescript_tsdk),
            );
            crate::measurement::record(|m| m.lsp_memory_limit_mb = Some(limit_mb));
            self.lsp_epoch = self.lsp_epoch.wrapping_add(1);
            let epoch = self.lsp_epoch;
            self.lsp_session = Some(session);
            self.lsp_status.state = Some(fogbow_lsp::lifecycle::State::Starting);
            cx.spawn(async move |this, cx| {
                while let Some(event) = events.recv().await {
                    if this
                        .update(cx, |this, cx| {
                            this.receive_language_event(epoch, event, cx);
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
            let attached = self.lsp_attached.get(&doc.id);
            if attached != Some(&key) {
                let Some(buffer) = doc.server_snapshot() else {
                    continue;
                };
                if let Some(old) = attached {
                    session.send(Command::Close(old.clone()));
                    self.lsp_versions.retain(|(_, key), _| key != old);
                }
                session.send(Command::Open {
                    key: key.clone(),
                    language: language.into(),
                    buffer,
                    version: doc.version,
                });
                self.code_style
                    .opened_on_server(session, doc, &key, &self.settings);
                doc.lsp_edits = Some(Vec::new());
            } else if self.rename.holds(doc.id) {
                // The rename request reads the acknowledged base until the linked edits are reverted.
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
        self.sync_vue_typescript_guests(None);
    }
    pub(crate) fn receive_language_event(
        &mut self,
        epoch: u64,
        event: Event,
        cx: &mut Context<Self>,
    ) {
        if self.lsp_epoch != epoch {
            return;
        }
        if let Event::Memory {
            server,
            generation,
            readout,
        } = event
        {
            self.receive_server_memory(server, generation, readout, cx);
            return;
        }
        self.lsp_status.update(&event);
        self.invalidate_held_preview();
        match event {
            Event::Synced {
                server,
                key,
                local,
                protocol,
            } => {
                if self
                    .web_lsp
                    .vue_bridge
                    .guests
                    .values()
                    .any(|guest| guest == &key)
                {
                    self.lsp_versions
                        .insert((server, key.clone()), (local, protocol));
                }
                if self.lsp_attached.values().any(|attached| attached == &key) {
                    self.lsp_versions.insert((server, key), (local, protocol));
                }
            }
            Event::Diagnostics { ref key, .. }
                if self.power_save()
                    && self
                        .web_lsp
                        .vue_bridge
                        .guests
                        .values()
                        .any(|guest| guest == key) => {}
            Event::Diagnostics {
                batch,
                key,
                local,
                buffer,
                encoding,
            } => self.receive_diagnostics(key, batch, local, buffer, encoding),
            Event::State { server, state, .. }
                if !matches!(state, fogbow_lsp::lifecycle::State::Ready { .. }) =>
            {
                for doc in &mut self.documents.tabs {
                    doc.diagnostics.remove_server(server);
                    doc.held.remove_server(server);
                    doc.typescript_published = None;
                }
                self.validate_diagnostic_hover();
                self.stop_hover_documentation();
                self.close_signature();
                self.drain_pending_accept(cx);
                self.close_completion();
                self.stop_usages();
                self.stop_symbols(cx);
                self.validate_symbol_rename(cx);
            }
            Event::Error(error) => eprintln!("fogbow-lsp-failed: {error}"),
            Event::Progress(progress) if !progress.done => {
                crate::measurement::record(|m| {
                    m.lsp_progress.push((
                        crate::measurement::now(),
                        progress.title.clone(),
                        progress.percentage,
                    ))
                });
            }
            Event::ApplyEdit { .. } | Event::HeldApplyEdit { .. } => {
                self.receive_apply_edit(event, cx)
            }
            Event::InlayHintRefresh { generation, .. } => {
                self.inlay_refresh_requested(generation, cx)
            }
            Event::OutOfMemory { server, limit_mb } => {
                self.receive_server_out_of_memory(server, limit_mb, cx);
            }
            Event::VueTypeScriptPlugin(loaded) => {
                self.web_lsp.vue_bridge.open_epoch(epoch);
                self.web_lsp.vue_bridge.plugin_loaded = loaded;
                self.sync_vue_typescript_guests(None);
            }
            _ => (),
        }
        self.restart_for_pending_tsdk(cx);
        self.flush_vue_bridge(cx);
        cx.notify();
    }

    pub(crate) fn restart_for_pending_tsdk(&mut self, cx: &mut Context<Self>) {
        use fogbow_lsp::lifecycle::State;
        if self.lsp_tsdk_restart_pending
            && (self.lsp_session.is_none()
                || matches!(
                    self.lsp_status.state,
                    Some(State::Ready { .. } | State::NotFound(_) | State::Stopped(_))
                ) && self.restart_language_server(cx))
        {
            self.lsp_tsdk_restart_pending = false;
        }
    }
    pub(crate) fn language_server_saved(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        self.tailwind_unknown_input_saved(id, cx);
        self.sync_language_server(cx);
        self.sync_web_document_on_save(id, cx);
        if let Some(key) = self.lsp_attached.get(&id)
            && let Some(session) = &self.lsp_session
        {
            session.send(Command::Save(key.clone()));
        }
        self.notify_web_document_saved(id);
        if let Some(key) = self.web_lsp.vue_bridge.guests.get(&id)
            && let Some(session) = &self.lsp_session
        {
            session.send(Command::Save(key.clone()));
        }
        self.file_watchers_saved(id);
        self.refresh_npm_hints(id, cx);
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
    /// True when the server is ready and has acknowledged the current version
    /// of every open document, so no didOpen or replay is in flight.
    pub fn language_server_documents_synced(&self) -> bool {
        self.language_server_ready()
            && self.lsp_status.server.is_some_and(|server| {
                self.documents.tabs.iter().all(|doc| {
                    self.lsp_attached.get(&doc.id).is_some_and(|key| {
                        self.lsp_versions
                            .get(&(server, key.clone()))
                            .is_some_and(|&(local, _)| local == doc.version)
                    })
                })
            })
    }
    pub fn language_server_settled(&self) -> bool {
        self.language_server_ready()
            && self.lsp_status.presentation(self.server_trust()).0 == Mark::Ready
    }
    pub fn language_server_not_found(&self) -> bool {
        matches!(
            self.lsp_status.state,
            Some(fogbow_lsp::lifecycle::State::NotFound(_))
        )
    }
    pub fn language_server_progress_seen(&self) -> bool {
        crate::measurement::record(|m| !m.lsp_progress.is_empty()).unwrap_or(false)
    }
    pub fn language_server_process_id(&self) -> Option<u32> {
        self.lsp_status.connection.as_ref().map(|c| c.process_id)
    }
    pub(crate) fn server_status(&self, a: &crate::theme_adapter::ThemeAdapter) -> AnyElement {
        if self.is_projectless_workbench() || !self.typescript_serves_active_document() {
            return div().into_any_element();
        }
        if let Some(notice) = self.out_of_memory_status(a) {
            return notice;
        }
        use crate::theme_adapter::{color, length};
        let (mark, text) = self.lsp_status.presentation(self.server_trust());
        let tint = match mark {
            Mark::Busy => a.theme.color.status_busy,
            Mark::Ready => a.theme.color.status_ready,
            Mark::Off => a.theme.color.status_off,
            Mark::None => a.theme.color.text_secondary,
        };
        let tooltip = self.typescript_status_tooltip();
        let version = self.lsp_status.typescript.as_ref().map(|(version, _)| {
            div()
                .id("status-typescript-version")
                .debug_selector(|| "status-typescript-version".into())
                .child(format!("TypeScript {version}"))
        });
        let widget = div()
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
            .when(
                self.lsp_status.typescript.is_none() || mark == Mark::Busy,
                |el| el.child(text),
            )
            .children(version)
            .children(self.server_memory_status(a));
        let widget = self.typescript_widget_click(widget, a);
        if let Some(tooltip) = tooltip {
            self.tooltips
                .anchor(
                    "language-server-status",
                    crate::state::tooltip::Content::Text(tooltip),
                    widget,
                    a,
                )
                .into_any_element()
        } else {
            widget.into_any_element()
        }
    }

    pub(crate) fn typescript_status_tooltip(&self) -> Option<String> {
        let source = self
            .lsp_status
            .typescript
            .as_ref()
            .map(|(_, source)| format!("TypeScript source: {source}"));
        let warning = self.lsp_status.tsdk_warning.as_deref().or_else(|| {
            let tsdk = crate::state::typescript::expand_tsdk(&self.settings.typescript_tsdk)?;
            (self.server_trust() == Some(false)
                && (tsdk.is_relative()
                    || self
                        .project_root
                        .as_ref()
                        .is_some_and(|root| tsdk.starts_with(root))
                    || self
                        .canonical_file_operation_root
                        .as_ref()
                        .is_some_and(|root| tsdk.starts_with(root))))
            .then_some("Project-local TypeScript requires a trusted folder")
        });
        let status = match (source, warning) {
            (Some(source), Some(warning)) => Some(format!("{source} · {warning}")),
            (source, None) => source,
            (None, Some(warning)) => Some(warning.into()),
        };
        self.server_memory_tooltip(status)
    }
}

#[cfg(test)]
mod tests;
