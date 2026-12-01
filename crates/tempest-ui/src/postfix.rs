//! Reply-scoped postfix preparation and checked edits for the completion popup.
use std::ops::Range;

use gpui::*;
use tempest_syntax::{
    LanguageConfig, SyntaxState, TreeSnapshot,
    postfix::{Candidate, context},
};
use tempest_text::{Buffer, Change, EditKind, Selection, SelectionSet, Transaction};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    refactor_gen::{List as PickerList, script_language},
    state::{
        completion::{self, List, Requesting},
        completion_accept::{AcceptItem, map_selection},
        documents::{Document, DocumentId, Indentation},
        lsp::{CompletionAnswer, ItemAnswer, edits_conflict},
        popup::{Effect, Item, Popup},
        postfix::{self, Template},
        snippet::{self, SnippetSession},
    },
    theme_adapter::ThemeAdapter,
};

pub(crate) struct Input {
    buffer: Buffer,
    language: &'static LanguageConfig,
    dot: usize,
}

impl Input {
    pub(crate) fn capture(doc: &Document, request: &Requesting) -> Option<Self> {
        let language = script_language(&doc.path)?;
        let buffer = doc.buffer.as_ref()?;
        let dot = dot_before(buffer, request.word_start)?;
        Some(Self {
            buffer: buffer.snapshot(),
            language,
            dot,
        })
    }

    pub(crate) fn merge(
        self,
        tree: Option<TreeSnapshot>,
        original: List,
        request: &Requesting,
        disabled: &str,
    ) -> Option<List> {
        let tree = tree.or_else(|| parse(self.language, &self.buffer))?;
        let context = context(&tree, &self.buffer, self.dot)?;
        let extra = postfix::rows(
            &context,
            true,
            disabled,
            self.language.id != "javascript",
            request.origin_caret,
            request.ticket.version,
        );
        if extra.is_empty() {
            return None;
        }
        let items = original
            .payload
            .iter()
            .cloned()
            .zip(original.ranges.iter().cloned())
            .map(|(payload, ranges)| ItemAnswer { payload, ranges })
            .chain(extra)
            .collect();
        let mut merged = List::prepare(
            original.id,
            request,
            CompletionAnswer {
                version: original.request_version,
                items,
                incomplete: original.incomplete,
                truncated: original.truncated,
            },
        );
        merged.postfix_start = Some(original.payload.len());
        Some(merged)
    }
}

fn dot_before(buffer: &Buffer, word_start: usize) -> Option<usize> {
    let dot = word_start.checked_sub(1)?;
    (buffer.slice(dot..word_start).ok()?.to_string() == ".").then_some(dot)
}

fn has_property_suffix(buffer: &Buffer, caret: usize) -> bool {
    buffer
        .chunks(caret..buffer.len_bytes())
        .ok()
        .and_then(|mut chunks| chunks.next())
        .and_then(|chunk| chunk.chars().next())
        .is_some_and(|ch| completion::identifier_grapheme(ch.encode_utf8(&mut [0; 4])))
}

fn parse(language: &LanguageConfig, buffer: &Buffer) -> Option<TreeSnapshot> {
    Some(SyntaxState::new(language, buffer).ok()?.snapshot())
}

pub(crate) struct Prepared {
    list: u64,
    document: DocumentId,
    disabled: String,
    merged: Option<List>,
}

impl Foundation {
    pub(crate) fn stage_postfix(
        &mut self,
        input: Option<Input>,
        request: Requesting,
        answer: &mut Option<List>,
        cx: &mut Context<Self>,
    ) {
        let (Some(input), Some(original)) = (input, answer.as_mut()) else {
            return;
        };
        let Some(doc) = self.documents.active().filter(|doc| {
            request.ticket.document == Some(doc.id)
                && doc
                    .completion
                    .requesting
                    .as_ref()
                    .is_some_and(|live| live.ticket.epoch == request.ticket.epoch)
        }) else {
            return;
        };
        if !self.settings.postfix_enabled {
            return;
        }
        let document = doc.id;
        let tree = doc.syntax.tree(request.ticket.version).cloned();
        let disabled = self.settings.postfix_disabled.clone();
        original.postfix_pending = true;
        let list = original.id;
        let original = original.clone();
        self.refactor_gen.postfix_task = Some(cx.spawn(async move |this, cx| {
            let job_disabled = disabled.clone();
            let merged = cx
                .background_executor()
                .spawn(async move { input.merge(tree, original, &request, &job_disabled) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.refactor_gen.postfix_ready = Some(Prepared {
                    list,
                    document,
                    disabled,
                    merged,
                });
                cx.notify();
            });
        }));
    }

    pub(crate) fn sync_postfix_completion(&mut self, ranked: Option<(u64, u64)>) {
        let Some(ready) = self.refactor_gen.postfix_ready.as_ref() else {
            return;
        };
        let list = self
            .documents
            .get_mut(ready.document)
            .filter(|doc| doc.completion.requesting.is_none())
            .and_then(|doc| doc.completion.showing.as_mut())
            .filter(|list| list.id == ready.list);
        if list.as_ref().is_some_and(|list| {
            ready.merged.is_some()
                && !list.displaced
                && ranked != Some((list.id, list.query_revision))
        }) {
            return;
        }
        let ready = self.refactor_gen.postfix_ready.take().unwrap();
        self.refactor_gen.postfix_task = None;
        let Some(list) = list else { return };
        list.postfix_pending = false;
        if !list.displaced
            && self.settings.postfix_enabled
            && self.settings.postfix_disabled == ready.disabled
            && let Some(merged) = ready.merged
        {
            list.payload = merged.payload;
            list.ranges = merged.ranges;
            list.prepared = merged.prepared;
            list.postfix_start = merged.postfix_start;
            list.query_revision = list.query_revision.wrapping_add(1);
            crate::measurement::record(|m| {
                m.completion_postfix_merged(list.id, list.query_revision)
            });
        } else if list.payload.is_empty() && !list.manual {
            self.documents
                .get_mut(ready.document)
                .unwrap()
                .completion
                .showing = None;
        }
    }

    pub(crate) fn cancel_postfix_completion(&mut self) {
        self.refactor_gen.postfix_task = None;
        self.refactor_gen.postfix_ready = None;
        self.refactor_gen.postfix_scene_list = None;
    }

    pub(crate) fn postfix_composition_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.keystroke.modifiers == Modifiers::default()
            && matches!(event.keystroke.key.as_str(), "tab" | "enter")
            && self
                .documents
                .active()
                .and_then(|doc| doc.completion.showing.as_ref())
                .is_some_and(|list| list.postfix_pending || list.postfix_start.is_some())
        {
            self.commit_composition();
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        false
    }

    pub(crate) fn accept_postfix(
        &mut self,
        item: &AcceptItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(template) = postfix::template(&item.payload) else {
            return false;
        };
        let Some(session) = self.postfix_session(template) else {
            return false;
        };
        if session.choices.len() > 1 {
            self.open_postfix_expression(session, window, cx);
            true
        } else {
            self.apply_postfix(&session, 0, window, cx)
        }
    }

    fn postfix_session(&self, template: &'static Template) -> Option<Session> {
        let doc = self.documents.active()?;
        if doc.read_only_reason.is_some()
            || !self.settings.postfix_enabled
            || postfix::disabled(&self.settings.postfix_disabled).contains(template.key)
        {
            return None;
        }
        let language = script_language(&doc.path)?;
        let typescript = language.id != "javascript";
        let buffer = doc.buffer.as_ref()?;
        let selection = *doc.selections.selections.first()?;
        if !selection.is_empty() {
            return None;
        }
        let word = completion::word_start(buffer, selection.head)?;
        let query = completion::query(buffer, word, selection.head)?;
        if !template.key.starts_with(&query) {
            return None;
        }
        // Do not rewrite half of an existing property name.
        if has_property_suffix(buffer, selection.head) {
            return None;
        }
        let dot = dot_before(buffer, word)?;
        let tree = doc
            .syntax
            .tree(doc.version)
            .cloned()
            .or_else(|| parse(language, buffer))?;
        let context = context(&tree, buffer, dot)?;
        let choices: Vec<_> = template.applicable(&context, typescript).cloned().collect();
        (!choices.is_empty()).then_some(Session {
            document: doc.id,
            version: doc.version,
            selections: doc.selections.clone(),
            tree,
            template,
            typescript,
            choices,
            dot,
        })
    }

    fn apply_postfix(
        &mut self,
        session: &Session,
        choice: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.documents.active().filter(|doc| {
            doc.id == session.document
                && doc.version == session.version
                && doc.selections == session.selections
                && doc.read_only_reason.is_none()
        }) else {
            return false;
        };
        let Some(expansion) = session.expand(
            doc.buffer.as_ref().unwrap(),
            choice,
            &doc.indentation(&self.settings),
        ) else {
            return false;
        };
        self.close_completion();
        self.apply_editor_transaction(expansion.transaction, EditKind::Isolated, cx);
        if let Some(doc) = self.documents.get_mut(session.document)
            && doc.version != session.version
        {
            doc.snippet = SnippetSession::start(expansion.stops, &doc.selections);
        }
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    fn open_postfix_expression(
        &mut self,
        session: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let buffer = self.documents.active().unwrap().buffer.as_ref().unwrap();
        let labels = session
            .choices
            .iter()
            .map(|candidate| Item {
                text: buffer
                    .slice(candidate.range.clone())
                    .unwrap()
                    .to_string()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                enabled: true,
            })
            .collect();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(
            Owned::PostfixExpression,
            Popup::list_only(labels, max),
            window,
            cx,
        );
        self.refactor_gen.postfix_expression = Some(session);
    }

    pub(crate) fn postfix_expression_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let popup = self.popup.as_mut().unwrap();
        match popup
            .state
            .key(if key.key == "tab" { "enter" } else { &key.key })
        {
            Effect::Move => {
                popup
                    .scroll
                    .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
                cx.notify();
            }
            Effect::Accept(index) => self.accept_postfix_expression(index, window, cx),
            Effect::Close => self.close_popup(window, cx),
            Effect::None => return !key.modifiers.platform && !key.modifiers.control,
        }
        true
    }

    pub(crate) fn clear_postfix_expression(&mut self) {
        self.refactor_gen.postfix_expression = None;
    }

    fn accept_postfix_expression(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.owned_popup() != Some(&Owned::PostfixExpression) {
            return;
        }
        let Some(session) = self.refactor_gen.postfix_expression.take() else {
            return;
        };
        self.close_popup(window, cx);
        self.apply_postfix(&session, index, window, cx);
    }

    pub(crate) fn postfix_expression_highlight(&self, doc: &Document) -> Option<Range<usize>> {
        if self.owned_popup() != Some(&Owned::PostfixExpression) {
            return None;
        }
        let session = self.refactor_gen.postfix_expression.as_ref()?;
        if doc.id != session.document || doc.version != session.version {
            return None;
        }
        let state = &self.popup.as_ref()?.state;
        let index = state.filtered.get(state.selected?)?.index;
        Some(session.choices.get(index)?.range.clone())
    }

    pub(crate) fn render_postfix_expression(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.refactor_gen.postfix_expression.as_ref()?;
        self.render_refactor_gen_list(
            PickerList {
                id: "postfix-expression-popup",
                anchor: session.selections.selections[0].head,
                placeholder: "",
                mnemonic: |_| None,
                accept: Self::accept_postfix_expression,
            },
            a,
            window,
            cx,
        )
    }
}

pub(crate) struct Session {
    document: DocumentId,
    version: u64,
    selections: SelectionSet,
    tree: TreeSnapshot,
    template: &'static Template,
    typescript: bool,
    choices: Vec<Candidate>,
    dot: usize,
}

struct Expansion {
    transaction: Transaction,
    stops: Vec<Vec<Range<usize>>>,
}

impl Session {
    fn expand(&self, buffer: &Buffer, choice: usize, indent: &Indentation) -> Option<Expansion> {
        let primary = self.choices.get(choice)?;
        let primary_head = self.selections.selections[0].head;
        let prefix = buffer
            .slice(primary.range.start..primary_head)
            .ok()?
            .to_string();
        let distance_to_dot = primary_head - self.dot;
        let mut sites = Vec::new();

        for (index, selection) in self.selections.selections.iter().copied().enumerate() {
            if !selection.is_empty() || has_property_suffix(buffer, selection.head) {
                continue;
            }
            let Some(start) = selection.head.checked_sub(prefix.len()) else {
                continue;
            };
            let range = start..selection.head;
            if !buffer
                .slice(range.clone())
                .is_ok_and(|text| text.to_string() == prefix)
            {
                continue;
            }
            let secondary;
            let candidate = if index == 0 {
                primary
            } else {
                let Some(found) = selection
                    .head
                    .checked_sub(distance_to_dot)
                    .and_then(|dot| context(&self.tree, buffer, dot))
                else {
                    continue;
                };
                secondary = found;
                let Some(candidate) = self
                    .template
                    .applicable(&secondary, self.typescript)
                    .nth(choice)
                    .filter(|candidate| candidate.range.start == start)
                else {
                    continue;
                };
                candidate
            };
            let mut range = range;
            if self.template.statement()
                && buffer
                    .slice(range.end..range.end + 1)
                    .is_ok_and(|text| text.to_string() == ";")
            {
                range.end += 1;
            }
            if sites
                .iter()
                .any(|(_, other, _)| edits_conflict(&range, other))
            {
                continue;
            }
            let line = buffer.line(buffer.byte_to_line(start))?.to_string();
            let base = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
            let expression = buffer.slice(candidate.range.clone()).ok()?.to_string();
            let raw = postfix::body(self.template, &expression, candidate.primary, base, indent);
            sites.push((index, range, snippet::parse(&raw)));
        }
        sites.sort_by_key(|(_, range, _)| range.start);

        let primary_snippet = &sites.iter().find(|(index, _, _)| *index == 0)?.2;
        let stop_count = primary_snippet.stops.len();
        let linked = sites.len() == self.selections.selections.len()
            && stop_count > 1
            && primary_snippet
                .stops
                .iter()
                .all(|stop| stop.ranges.len() * sites.len() <= SelectionSet::MAX);
        let mut stops = vec![Vec::new(); if linked { stop_count } else { 1 }];
        let mut changes = Vec::new();
        let mut edited = vec![false; self.selections.selections.len()];
        let (mut old_end, mut new_end) = (0, 0);
        for (index, range, expansion) in sites {
            let start = new_end + (range.start - old_end);
            if linked {
                for (positions, stop) in stops.iter_mut().zip(&expansion.stops) {
                    positions.extend(
                        stop.ranges
                            .iter()
                            .map(|range| (index, start + range.start..start + range.end)),
                    );
                }
            } else {
                let caret = start
                    + expansion
                        .stops
                        .last()
                        .and_then(|stop| stop.ranges.first())
                        .map_or(expansion.text.len(), |range| range.start);
                stops[0].push((index, caret..caret));
            }
            old_end = range.end;
            new_end = start + expansion.text.len();
            edited[index] = true;
            changes.push(Change::new(range, expansion.text));
        }

        let mut stops: Vec<_> = stops
            .into_iter()
            .map(|mut group| {
                group.sort_by_key(|(index, _)| *index);
                group
                    .into_iter()
                    .map(|(_, range)| range)
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut after = SelectionSet {
            selections: stops[0]
                .iter()
                .map(|range| Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect(),
        };
        for (index, selection) in self.selections.in_document_order() {
            if !edited[index] {
                after
                    .selections
                    .push(map_selection(selection, &changes, true)?);
            }
        }
        after.normalize();
        if !linked {
            stops.clear();
        }
        Some(Expansion {
            transaction: Transaction::new(changes, self.selections.clone(), after),
            stops,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        refactor_test_support::Workbench, state::postfix::TEMPLATES, theme_adapter::length,
    };
    use gpui::{TestAppContext, size};

    #[gpui::test]
    fn chooser_flips_at_the_bottom_edge(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(root.path(), cx);
        work.visual
            .simulate_resize(size(length(850.), length(570.)));
        let source = "read();\n".repeat(60) + "a.b + c.d.not";
        let file = work.write("sample.ts", &source);
        work.open(&file);
        work.update(|view, _, cx| view.select_at(source.len(), false, false, cx));
        work.settle();
        work.update(|view, window, cx| {
            let template = TEMPLATES
                .iter()
                .find(|template| template.key == "not")
                .unwrap();
            let session = view.postfix_session(template).unwrap();
            view.open_postfix_expression(session, window, cx);
        });
        work.settle();
        let panel = work.bounds("postfix-expression-popup").unwrap();
        let (anchor, area) = work
            .update(|view, window, cx| view.caret_anchor_rect(source.len(), window, cx).unwrap());
        assert!(anchor.y + anchor.height > area.y + area.height - f32::from(panel.size.height));
        assert!(
            f32::from(panel.bottom()) <= anchor.y,
            "{panel:?}, {anchor:?}"
        );
    }
}
