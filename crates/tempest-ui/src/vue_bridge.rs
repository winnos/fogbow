use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        lsp::{Answer, Command, Query},
        vue_bridge::{EXECUTE, HOLD, Peer, RESPONSE, Request, RequestId, response_body},
    },
    web_completion::Target,
};
use gpui::Context;
use serde_json::{Value, json};
use tempest_lsp::web::ServerKind;
use tempest_syntax::sfc::Kind;
use tokio::sync::oneshot;

pub(crate) fn is_vue(doc: &Document) -> bool {
    crate::state::web_lsp::primary(&doc.path).is_some_and(|(kind, _)| kind == ServerKind::Vue)
}

pub(crate) fn script_position(doc: &Document, byte: usize) -> Option<bool> {
    Some(doc.syntax.blocks(doc.version)?.iter().any(|block| {
        block.kind == Kind::Script && (block.content.start..=block.content.end).contains(&byte)
    }))
}

impl Foundation {
    pub(crate) fn wants_vue_guest(&self, doc: &Document) -> bool {
        self.settings.vue_language_server
            && self.server_trust() == Some(true)
            && !self.power_save()
            && is_vue(doc)
            && doc.server_snapshot().is_some()
    }

    pub(crate) fn sync_vue_typescript_guests(&mut self, requested: Option<DocumentId>) {
        let enabled = self.settings.vue_language_server && self.server_trust() == Some(true);
        let paused = self.power_save();
        let bridge = &mut self.web_lsp.vue_bridge;
        bridge.open_epoch(self.lsp_epoch);
        let Some(session) = &self.lsp_session else {
            return;
        };
        bridge.guests.retain(|&id, key| {
            if let Some(doc) = self.documents.get_mut(id) {
                if enabled
                    && is_vue(doc)
                    && doc.key() == Some(key)
                    && doc.server_snapshot().is_some()
                {
                    return true;
                }
                doc.lsp_edits = None;
                if let Some(server) = self.lsp_status.server {
                    doc.diagnostics.remove_server(server);
                    doc.held.remove_server(server);
                }
            }
            session.send(Command::Close(key.clone()));
            bridge.resync.remove(&id);
            self.lsp_versions.retain(|(_, old), _| old != key);
            false
        });
        if !enabled || !bridge.plugin_loaded {
            return;
        }
        for doc in &mut self.documents.tabs {
            if !is_vue(doc) || self.rename.holds(doc.id) || paused && requested != Some(doc.id) {
                continue;
            }
            let Some(key) = doc.key().cloned() else {
                continue;
            };
            if bridge.guests.contains_key(&doc.id) {
                if !paused
                    && bridge.resync.remove(&doc.id)
                    && let Some(buffer) = doc.server_snapshot()
                {
                    session.send(Command::Resync {
                        key,
                        buffer,
                        version: doc.version,
                    });
                    doc.lsp_edits = Some(Vec::new());
                } else if let Some(edits) = &mut doc.lsp_edits
                    && !edits.is_empty()
                {
                    session.send(Command::Change {
                        key,
                        records: std::mem::take(edits),
                        version: doc.version,
                    });
                }
            } else if let Some(buffer) = doc.server_snapshot() {
                session.send(Command::Open {
                    key: key.clone(),
                    language: "vue".into(),
                    buffer,
                    version: doc.version,
                });
                bridge.guests.insert(doc.id, key);
                doc.lsp_edits = Some(Vec::new());
            }
        }
    }

    pub(crate) fn set_vue_guest_power_save(&mut self, on: bool) {
        let bridge = &mut self.web_lsp.vue_bridge;
        if on {
            if let Some(server) = self.lsp_status.server {
                for id in bridge.guests.keys() {
                    if let Some(doc) = self.documents.get_mut(*id) {
                        doc.diagnostics.remove_server(server);
                        doc.held.remove_server(server);
                        doc.typescript_published = None;
                    }
                }
            }
        } else {
            bridge.resync.extend(bridge.guests.keys().copied());
        }
    }

    pub(crate) fn vue_guest_target(&self, id: DocumentId) -> Option<Target<'_>> {
        let doc = self.documents.get(id)?;
        let bridge = &self.web_lsp.vue_bridge;
        let (connection, server) = self
            .lsp_status
            .connection
            .as_ref()
            .zip(self.lsp_status.server)?;
        let key = bridge.guests.get(&id)?;
        (bridge.epoch == self.lsp_epoch
            && self.settings.vue_language_server
            && self.server_trust() == Some(true)
            && doc.key() == Some(key)
            && doc.valid_utf8
            && doc.mode.language_features_enabled()
            && self.lsp_versions.contains_key(&(server, key.clone())))
        .then_some(Target::new(
            self.lsp_session.as_ref()?,
            connection,
            key,
            Some((server, connection.generation)),
        ))
    }

    pub(crate) fn receive_vue_request(&mut self, vue: Peer, params: Value, cx: &mut Context<Self>) {
        if self.vue_peer() != Some(vue) || self.server_trust() != Some(true) {
            return;
        }
        let Some((id, request)) = Request::parse(vue, params) else {
            return;
        };
        if self.web_lsp.vue_bridge.pending.contains_key(&id) {
            return;
        }
        if let Some(typescript) = self.ready_vue_peer(&request) {
            self.forward_vue_request(id, request, typescript, cx);
            return;
        }
        self.web_lsp.vue_bridge.pending.insert(id, request);
        let hold = cx.background_executor().timer(HOLD);
        cx.spawn(async move |this, cx| {
            hold.await;
            let _ = this.update(cx, |this, _| {
                if this.web_lsp.vue_bridge.pending.remove(&id).is_some() {
                    this.answer_vue(id, Value::Null);
                }
            });
        })
        .detach();
    }

    pub(crate) fn flush_vue_bridge(&mut self, cx: &mut Context<Self>) {
        let vue = self.vue_peer();
        let pending = &self.web_lsp.vue_bridge.pending;
        if pending.is_empty() {
            return;
        }
        let ready = pending
            .iter()
            .filter_map(|(&id, request)| {
                (vue == Some(id.vue))
                    .then(|| self.ready_vue_peer(request).map(|peer| (id, peer)))
                    .flatten()
            })
            .collect::<Vec<_>>();
        let pending = &mut self.web_lsp.vue_bridge.pending;
        pending.retain(|id, _| vue == Some(id.vue));
        for (id, typescript) in ready {
            if let Some(request) = self.web_lsp.vue_bridge.pending.remove(&id) {
                self.forward_vue_request(id, request, typescript, cx);
            }
        }
    }

    fn ready_vue_peer(&self, request: &Request) -> Option<Peer> {
        let peer = self.typescript_peer()?;
        let bridge = &self.web_lsp.vue_bridge;
        if bridge.epoch != self.lsp_epoch
            || !bridge.plugin_loaded
            || !self.settings.vue_language_server
        {
            return None;
        }
        let allowed = self
            .lsp_status
            .connection
            .as_ref()?
            .capabilities
            .execute_commands
            .iter()
            .any(|command| command == EXECUTE);
        let guest_open = bridge.guests.values().any(|key| {
            request.file().is_none_or(|file| file == key.path())
                && self.lsp_versions.contains_key(&(peer.server, key.clone()))
        });
        (allowed && guest_open).then_some(peer)
    }

    pub(crate) fn vue_peer(&self) -> Option<Peer> {
        let (_, connection, server) = self.web_ready_session(ServerKind::Vue)?;
        Some(Peer {
            server,
            generation: connection.generation,
        })
    }

    pub(crate) fn typescript_peer(&self) -> Option<Peer> {
        Some(Peer {
            server: self.lsp_status.server?,
            generation: self.lsp_status.connection.as_ref()?.generation,
        })
    }

    fn forward_vue_request(
        &mut self,
        id: RequestId,
        request: Request,
        typescript: Peer,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.lsp_session else {
            self.answer_vue(id, Value::Null);
            return;
        };
        let epoch = self.lsp_epoch;
        let (reply, incoming) = oneshot::channel();
        session.send(Command::Request {
            key: None,
            version: 0,
            generation: typescript.generation,
            query: Query::TsserverRequest {
                command: request.command,
                args: request.args,
            },
            reply,
        });
        cx.spawn(async move |this, cx| {
            let body = match incoming.await {
                Ok(Ok(Answer::Json(result))) => response_body(result),
                _ => Value::Null,
            };
            let _ = this.update(cx, |this, _| {
                let body = if this.lsp_epoch == epoch && this.typescript_peer() == Some(typescript)
                {
                    body
                } else {
                    Value::Null
                };
                this.answer_vue(id, body);
            });
        })
        .detach();
    }

    fn answer_vue(&self, id: RequestId, body: Value) {
        if self.vue_peer() == Some(id.vue)
            && let Some((session, _, _)) = self.web_ready_session(ServerKind::Vue)
        {
            session.send(Command::Notify {
                method: RESPONSE,
                params: json!([[id.id, body]]),
                generation: id.vue.generation,
            });
        }
    }
}

#[cfg(test)]
#[path = "vue_bridge_tests.rs"]
pub(crate) mod vue_bridge_tests;
