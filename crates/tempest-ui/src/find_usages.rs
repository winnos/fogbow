//! Reference requests live and cancel with their Find tab.
use crate::{
    actions,
    find_window::Focus,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        completion::{WebOrigin, identifier_grapheme, word_start},
        documents::DocumentId,
        find_results::{FileNode, GroupKind, SessionId, Source, Summary},
        find_usages::{
            AliasUsageSpellings, Scope, UsageFile, UsageQuery, classify, classify_with_spellings,
            groups,
        },
        lsp::{Answer, Query},
        scopes::{Dynamic, Registry, rename, resolve},
    },
    web_completion::Target,
};
use gpui::{Context, Div, Stateful, Task, Window, prelude::*};
use std::{
    collections::HashSet,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};
use tempest_lsp::rpc::Error;
use tempest_scopes::{Membership, ScopeRef};
use tempest_text::{Buffer, Movement, Selection, move_selection};

fn stale_message(cx: &gpui::App) -> String {
    let keymap = actions::effective_keymap(cx);
    let key = keymap
        .effective_shortcut(ActionId::RerunFind)
        .map(|binding| binding.text())
        .or_else(|| {
            crate::state::keymap::CONTEXT_DEFAULTS
                .iter()
                .find_map(|(id, key, _)| (*id == ActionId::RerunFind).then(|| key.text()))
        });
    key.map_or_else(
        || "The file changed. Rerun the search.".into(),
        |key| format!("The file changed — press {key} to search again"),
    )
}

pub(crate) const UNSUPPORTED: &str = "Find usages is not supported by this server";
const SYMBOL_MOVED: &str = "The symbol moved — press ⌥F7 on it again";

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::FindUsages.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::FindUsages, window, cx| {
            this.find_usages(window, cx);
        }))
    })
}

#[derive(Clone, Copy)]
pub(crate) struct UsageRequest {
    document: DocumentId,
    version: u64,
    origin: UsageOrigin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UsageOrigin {
    TypeScript { generation: u64, epoch: u64 },
    Web(WebOrigin),
}

impl UsageOrigin {
    fn new(target: &Target<'_>, epoch: u64) -> Self {
        match target.origin {
            Some(origin) => Self::Web(origin),
            None => Self::TypeScript {
                generation: target.connection.generation,
                epoch,
            },
        }
    }
}

impl UsageRequest {
    pub(crate) fn is_current(&self, view: &Foundation) -> bool {
        view.documents
            .get(self.document)
            .is_some_and(|doc| doc.version == self.version)
            && view
                .language_action_target(self.document)
                .is_some_and(|target| self.origin == UsageOrigin::new(&target, view.lsp_epoch))
    }
}

pub(crate) struct ClassifiedUsages {
    pub files: Arc<[UsageFile]>,
    pub capped: bool,
    pub(crate) timing: Option<(Instant, Instant)>,
}

pub(crate) struct UsageDelivery {
    pub request: Option<UsageRequest>,
    pub result: Result<UsageResult, String>,
}

pub(crate) enum UsageResult {
    Classified(ClassifiedUsages),
    Grouped(Vec<(GroupKind, FileNode)>, Summary),
}

impl UsageDelivery {
    pub fn into_result(self, view: &Foundation, cx: &gpui::App) -> Result<UsageResult, String> {
        if self
            .request
            .is_some_and(|request| !request.is_current(view))
        {
            return Err(stale_message(cx));
        }
        self.result
    }
}

pub(crate) fn grouped_usages(
    files: &[UsageFile],
    membership: Option<&Membership>,
    capped: bool,
) -> (Vec<(GroupKind, FileNode)>, Summary) {
    let groups = groups(files, membership);
    let summary = Summary {
        matches: groups.iter().map(|(_, node)| node.occurrences.len()).sum(),
        capped,
        ..Summary::default()
    };
    (groups, summary)
}

pub(crate) fn refresh_usage_scope(
    scope: &mut Scope,
    registry: &Registry,
    renames: &[(String, String)],
    affected: &HashSet<String>,
) -> bool {
    let Scope::Named(selection) = scope else {
        return false;
    };
    rename(selection, renames);
    if !matches!(selection, ScopeRef::User(name) if affected.contains(name)) {
        return false;
    }
    if resolve(registry, selection, &Dynamic::default()).is_err() {
        *scope = Scope::PROJECT_FILES;
    }
    true
}

impl Foundation {
    pub(crate) fn usage_membership(&self, scope: &mut Scope) -> Option<Membership> {
        match scope {
            Scope::AllPlaces => None,
            Scope::Named(selection) => match self.scope_membership(selection) {
                Ok(membership) => Some(membership),
                Err(_) => {
                    *scope = Scope::PROJECT_FILES;
                    Some(Membership::All)
                }
            },
        }
    }

    pub(crate) fn set_find_usage_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let Some(session) = self.find_window.window.active_mut() else {
            return;
        };
        if session.pinned || session.usage_answer.is_none() {
            return;
        }
        let Source::Usages(query) = &mut session.source else {
            return;
        };
        if query.scope != scope {
            query.scope = scope;
            let id = session.id;
            self.regroup_find_usages(id, None, cx);
        }
    }

    pub(crate) fn find_usage_scopes_changed(
        &mut self,
        renames: &[(String, String)],
        affected: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let dirty: Vec<_> = self
            .find_window
            .window
            .sessions
            .iter_mut()
            .filter_map(|session| {
                let Source::Usages(query) = &mut session.source else {
                    return None;
                };
                refresh_usage_scope(&mut query.scope, &self.scopes, renames, affected)
                    .then_some(session.id)
            })
            .collect();
        for id in dirty {
            self.regroup_find_usages(id, None, cx);
        }
    }

    pub(crate) fn regroup_find_usages(
        &mut self,
        id: SessionId,
        request: Option<UsageRequest>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .find_window
            .window
            .sessions
            .iter()
            .find(|session| session.id == id)
        else {
            return;
        };
        let (Source::Usages(query), Some((files, capped))) =
            (&session.source, &session.usage_answer)
        else {
            return;
        };
        let mut query = query.clone();
        let membership = self.usage_membership(&mut query.scope);
        let (files, capped) = (files.clone(), *capped);
        self.find_window.window.session_mut(id).unwrap().source = Source::Usages(query);
        let (inbox, _) = self.attach_usage_drain(id, cx);
        let task = cx.background_executor().spawn(async move {
            let (groups, summary) = grouped_usages(&files, membership.as_ref(), capped);
            inbox.lock().unwrap().usages = Some(UsageDelivery {
                request,
                result: Ok(UsageResult::Grouped(groups, summary)),
            });
        });
        self.find_window.set_usage_task(id, task);
        cx.notify();
    }

    pub(crate) fn find_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::FindUsages
            .spec()
            .enabled(&self.action_context(), true)
            || self.menu.is_some()
        {
            return;
        }
        self.commit_composition();
        self.flush_pending_command(cx);
        self.break_edit_run();
        if self.defer_starting_rust_window_action(window, cx, Self::find_usages) {
            return;
        }
        self.sync_navigation_history();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let (Some(key), Some(buffer)) = (doc.key(), doc.buffer.as_ref()) else {
            return;
        };
        let byte = doc.selections.selections[0].head;
        let Some(symbol) = symbol_at(buffer, byte) else {
            return;
        };
        self.tooltips.hide_on_input();
        self.begin_find_session(
            Source::Usages(UsageQuery {
                symbol,
                origin: key.clone(),
                byte,
                scope: Scope::AllPlaces,
            }),
            Focus::Tree,
            window,
            cx,
        );
        self.start_find_usages(cx);
    }

    pub(crate) fn start_find_usages(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        let Some(Source::Usages(query)) = self.find_window.window.active().map(|tab| &tab.source)
        else {
            return;
        };
        let query = query.clone();
        let session = self.find_window.window.active_mut().unwrap();
        session.usage_answer = None;
        let id = session.id;
        let (inbox, cancelled) = self.attach_usage_drain(id, cx);
        let request = self.request_usages(&query, cancelled, cx);
        let (request, task) = match request {
            Ok(request) => request,
            Err(error) => {
                inbox.lock().unwrap().usages = Some(UsageDelivery {
                    request: None,
                    result: Err(error),
                });
                cx.notify();
                return;
            }
        };
        let task = cx.background_executor().spawn(async move {
            inbox.lock().unwrap().usages = Some(UsageDelivery {
                request: Some(request),
                result: task.await.map(UsageResult::Classified),
            });
        });
        self.find_window.set_usage_task(id, task);
        cx.notify();
    }

    pub(crate) fn request_usages(
        &mut self,
        query: &UsageQuery,
        cancelled: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> Result<(UsageRequest, Task<Result<ClassifiedUsages, String>>), String> {
        self.sync_language_server(cx);
        let root = self
            .canonical_file_operation_root
            .clone()
            .ok_or_else(|| stale_message(cx))?;
        let id = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.key() == Some(&query.origin))
            .filter(|doc| {
                doc.buffer
                    .as_ref()
                    .and_then(|buffer| symbol_at(buffer, query.byte))
                    .as_ref()
                    == Some(&query.symbol)
            })
            .map(|doc| doc.id)
            .ok_or_else(|| SYMBOL_MOVED.to_owned())?;
        if self.web_action_server_kind(id).is_some() {
            self.sync_web_document_for_action(id, cx);
        }
        let doc = self
            .documents
            .get(id)
            .ok_or_else(|| SYMBOL_MOVED.to_owned())?;
        let target = self
            .language_action_target(id)
            .ok_or_else(|| UNSUPPORTED.to_owned())?;
        if !target.connection.capabilities.references {
            return Err(UNSUPPORTED.into());
        }
        let request = UsageRequest {
            document: id,
            version: doc.version,
            origin: UsageOrigin::new(&target, self.lsp_epoch),
        };
        let open = self
            .documents
            .tabs
            .iter()
            .filter(|doc| doc.view.is_none() && doc.valid_utf8)
            .filter_map(|doc| Some((doc.key()?.clone(), doc.buffer.as_ref()?.snapshot())))
            .collect();
        let started = Instant::now();
        let incoming = target.send(doc.version, Query::References { byte: query.byte });
        let stale = stale_message(cx);
        let symbol = query.symbol.clone();
        let alias_lookup = if target.origin.is_none() {
            self.alias_project()
                .map(|project| (project, query.clone(), target.connection.encoding))
        } else {
            None
        };
        let task = cx.background_executor().spawn(async move {
            match incoming.await {
                Ok(Ok(Answer::References {
                    mut targets,
                    capped,
                    answered,
                })) => {
                    let mut alias_capped = false;
                    let mut spellings = AliasUsageSpellings::new();
                    if let Some((project, query, encoding)) = alias_lookup {
                        alias_capped = project.extend_usage_targets(
                            &query,
                            &open,
                            encoding,
                            &cancelled,
                            &mut targets,
                            Some(&mut spellings),
                        );
                    }
                    Ok(ClassifiedUsages {
                        files: classify_with_spellings(
                            targets, &symbol, &open, &root, &cancelled, &spellings,
                        )
                        .into(),
                        capped: capped || alias_capped,
                        timing: Some((started, answered)),
                    })
                }
                Ok(Ok(Answer::Stale)) => Err(stale),
                Ok(Err(Error::Unsupported)) => Err(UNSUPPORTED.into()),
                Ok(Err(Error::Remote(error))) if error.code == -32601 => Err(UNSUPPORTED.into()),
                Ok(Err(Error::Remote(error))) => Err(error.message),
                Ok(Err(Error::Protocol(error))) => Err(error),
                Ok(Err(error)) => Err(error.to_string()),
                _ => Err("Find usages request closed".into()),
            }
        });
        Ok((request, task))
    }

    pub(crate) fn arrange_usages_answer(
        &mut self,
        query: UsageQuery,
        targets: Vec<crate::state::lsp::UsageTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let symbol = query.symbol.clone();
        self.begin_find_session(Source::Usages(query), Focus::Tree, window, cx);
        let id = self.find_window.window.active().unwrap().id;
        let (inbox, cancelled) = self.attach_usage_drain(id, cx);
        let task = cx.background_executor().spawn(async move {
            let answer = ClassifiedUsages {
                files: classify(targets, &symbol, &Default::default(), &root, &cancelled).into(),
                capped: false,
                timing: None,
            };
            inbox.lock().unwrap().usages = Some(UsageDelivery {
                request: None,
                result: Ok(UsageResult::Classified(answer)),
            });
        });
        self.find_window.set_usage_task(id, task);
    }
}

pub(crate) fn symbol_at(buffer: &Buffer, byte: usize) -> Option<String> {
    let start = word_start(buffer, byte)?;
    let mut end = byte;
    while end < buffer.len_bytes() {
        let next = move_selection(buffer, Selection::caret(end), Movement::Right, false, None)
            .ok()?
            .selection
            .head;
        if !identifier_grapheme(&buffer.slice(end..next).ok()?.to_string()) {
            break;
        }
        if next <= end || next - start > 256 {
            return None;
        }
        end = next;
    }
    (end > start).then(|| buffer.slice(start..end).unwrap().to_string())
}
