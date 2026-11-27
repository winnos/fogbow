use crate::{
    foundation::Foundation,
    state::{documents::DocumentId, syntax::syntax_language},
    theme_adapter::ThemeAdapter,
};
use gpui::Context;
use std::time::Duration;
use tempest_syntax::{FoldCandidate, LanguageConfig, SyntaxState, TreeSnapshot};
use tempest_text::Buffer;

#[derive(Clone, Copy)]
struct FoldAllRequest {
    document: DocumentId,
    version: u64,
    intent: u64,
    language: &'static LanguageConfig,
    retried: bool,
}

impl Foundation {
    pub(crate) fn record_fold_intent(&mut self) {
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            doc.folds.intent += 1;
        }
    }

    pub(crate) fn unfold_at_carets(&mut self, cx: &mut Context<Self>) {
        self.record_fold_intent();
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && let Some(buffer) = &doc.buffer
        {
            let mut headers = doc
                .selections
                .selections
                .iter()
                .map(|selection| {
                    let row = buffer.byte_to_line(selection.head);
                    doc.folds.outer_header(row).unwrap_or(row)
                })
                .collect::<Vec<_>>();
            headers.sort_unstable();
            headers.dedup();
            for row in headers {
                doc.folds.remove(row);
            }
        }
        cx.notify();
    }
}

impl Foundation {
    pub(crate) fn fold_all(&mut self, cx: &mut Context<Self>) {
        self.record_fold_intent();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = doc.syntax_snapshot() else {
            return;
        };
        let Some(language) = syntax_language(&doc.path, Some(&buffer)) else {
            return;
        };
        let request = FoldAllRequest {
            document: doc.id,
            version: doc.version,
            intent: doc.folds.intent,
            language,
            retried: false,
        };
        if let Some(tree) = doc.syntax.tree(doc.version).cloned() {
            self.start_fold_all(request, buffer, Some(tree), cx);
        } else {
            self.wait_for_fold_all(request, cx);
        }
    }

    fn start_fold_all(
        &self,
        request: FoldAllRequest,
        buffer: Buffer,
        tree: Option<TreeSnapshot>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(test)]
        let gate = {
            FOLD_WALKS.with(|walks| walks.set(walks.get() + 1));
            WALK_GATES.with(|gates| gates.borrow_mut().pop_front())
        };
        let task = cx.background_executor().spawn(async move {
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.started
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = gate.release.await;
            }
            let tree = match tree {
                Some(tree) => tree,
                None => SyntaxState::new(request.language, &buffer).ok()?.snapshot(),
            };
            Some(tempest_syntax::fold_candidates_all(
                &tree,
                &buffer,
                request.language.id,
            ))
        });
        cx.spawn(async move |this, cx| {
            if let Some(candidates) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.finish_fold_all(request, candidates, cx);
                });
            }
        })
        .detach();
    }

    fn fold_all_composing(&self, document: DocumentId) -> bool {
        self.documents.active == Some(document) && self.composition().is_some()
    }

    fn finish_fold_all(
        &mut self,
        request: FoldAllRequest,
        candidates: Vec<FoldCandidate>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.get(request.document) else {
            return;
        };
        if !doc.mode.language_features_enabled()
            || doc.folds.intent != request.intent
            || doc.completion.pending.is_some()
        {
            return;
        }
        let language = syntax_language(&doc.path, doc.buffer.as_ref()).map(|language| language.id);
        if doc.version == request.version
            && language == Some(request.language.id)
            && !self.fold_all_composing(request.document)
        {
            self.apply_fold_all(request.document, Some(candidates), cx);
        } else if !request.retried {
            self.wait_for_fold_all(
                FoldAllRequest {
                    retried: true,
                    ..request
                },
                cx,
            );
        }
    }

    fn wait_for_fold_all(&mut self, request: FoldAllRequest, cx: &mut Context<Self>) {
        if self.retry_fold_all(request, cx) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let settled = this.update(cx, |this, cx| this.retry_fold_all(request, cx));
                if settled.ok() != Some(false) {
                    break;
                }
            }
        })
        .detach();
    }

    // Take a new snapshot after the composition finishes and the
    // parser catches up. Every wait rechecks the original owner and intent.
    fn retry_fold_all(&mut self, request: FoldAllRequest, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.documents.get(request.document) else {
            return true;
        };
        if doc.folds.intent != request.intent || doc.completion.pending.is_some() {
            return true;
        }
        let Some(buffer) = doc.syntax_snapshot() else {
            return true;
        };
        let Some(language) = syntax_language(&doc.path, Some(&buffer)) else {
            return true;
        };
        if self.fold_all_composing(request.document) {
            return false;
        }
        let tree = if language.id != request.language.id {
            // A version alone cannot identify a tree after a language change.
            None
        } else if let Some(tree) = doc.syntax.tree(doc.version) {
            Some(tree.clone())
        } else {
            if doc.syntax.error.is_some() {
                return true;
            }
            self.request_syntax(request.document, doc.syntax.desired(), cx);
            return false;
        };
        self.start_fold_all(
            FoldAllRequest {
                version: doc.version,
                language,
                ..request
            },
            buffer,
            tree,
            cx,
        );
        true
    }

    pub(crate) fn unfold_all(&mut self, cx: &mut Context<Self>) {
        self.record_fold_intent();
        if let Some(document) = self.documents.active {
            self.apply_fold_all(document, None, cx);
        }
    }

    fn apply_fold_all(
        &mut self,
        document: DocumentId,
        candidates: Option<Vec<FoldCandidate>>,
        cx: &mut Context<Self>,
    ) {
        let active = self.documents.active == Some(document);
        let Some(doc) = self.documents.get_mut(document) else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        let row = buffer.byte_to_line(doc.selections.selections[0].head);
        let before = doc.folds.map().to_display(row);
        let mut relocated = false;
        if let Some(candidates) = candidates {
            doc.folds.replace_candidates(buffer, candidates);
            relocated = doc.folds.relocate_heads(buffer, &mut doc.selections);
        } else {
            doc.folds.clear();
        }
        if active {
            let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
            let head = doc.selections.selections[0].head;
            let map = doc.folds.map();
            let after = map.to_display(buffer.byte_to_line(head));
            let mut v = doc.viewport.borrow_mut();
            v.content_height = map.display_rows(buffer.line_count()) as f32 * line;
            let (x, y) = (v.x, v.y + (after as f32 - before as f32) * line);
            v.scroll_to(x, y);
            v.last_head = Some(head);
            v.reveal_caret = false;
        }
        if relocated {
            doc.history.break_group();
            doc.pairs.observe(&doc.selections);
            doc.syntax.expansion.clear();
            doc.sync_fold_snippet();
            if active {
                self.input.goal = None;
                self.input.drag = None;
                self.reset_caret(cx);
                self.notify_selection_changed(cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
pub(crate) struct WalkGate {
    started: std::sync::Arc<std::sync::atomic::AtomicBool>,
    release: futures::channel::oneshot::Receiver<()>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static FOLD_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static WALK_GATES: std::cell::RefCell<std::collections::VecDeque<WalkGate>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

#[cfg(test)]
pub(crate) fn hold_walk() -> (
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    futures::channel::oneshot::Sender<()>,
) {
    let (release, receiver) = futures::channel::oneshot::channel();
    let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    WALK_GATES.with(|gates| {
        gates.borrow_mut().push_back(WalkGate {
            started: started.clone(),
            release: receiver,
        })
    });
    (started, release)
}

impl Foundation {
    pub fn arrange_fold_scene(
        &mut self,
        kind: crate::state::scenes::FoldScene,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::{actions::ActionId, scenes::FoldScene::*};
        use gpui::EntityInputHandler;
        use tempest_text::{Selection, SelectionSet};

        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(buffer) = &doc.buffer else {
            return false;
        };
        if doc.syntax.tree(doc.version).is_none()
            || !self.active_syntax_ready()
            || self.input.bounds.is_none_or(|(id, _)| id != doc.id)
        {
            return false;
        }
        let diagnostic = if matches!(kind, ChevronsHover | Diagnostic) {
            let Some(diagnostic) = doc.diagnostics.entries.iter().find(|entry| {
                entry.code.as_deref() == Some("2322")
                    && entry.severity == crate::state::diagnostics::Severity::Error
            }) else {
                return false;
            };
            Some(diagnostic.range.start)
        } else {
            None
        };
        let headers: &[&str] = match kind {
            Collapsed | Zoom => &["function join", "const options", "if (items"],
            ChevronsHover => &[
                "import { readFile",
                "export interface StoreOptions",
                "evictExpired(",
            ],
            CloserOnBodyRow => &["function run"],
            Nested => &["function collect", "for (const entry"],
            JsxImportsComment => &["import {", "/**", "export const view"],
            Diagnostic => &["async load("],
            Selection | Telex | CaretPlaceholder => &["function openSession"],
        };
        let id = doc.id;
        let text = buffer
            .slice(0..buffer.len_bytes())
            .expect("scene buffer")
            .to_string();
        let offsets: Vec<_> = headers
            .iter()
            .map(|header| text.find(header).expect("fold scene header"))
            .collect();

        self.begin_perf_fold().expect("fold submission journal");
        self.focus_editor(window, cx);
        if kind == Zoom {
            let max = crate::state::settings::SETTINGS
                .iter()
                .find(|spec| spec.key == "editor.fontSize")
                .and_then(|spec| spec.range)
                .expect("editor font size range")
                .1;
            crate::theme_adapter::zoom_editor(Some(max as i32), cx);
        }
        for &offset in offsets.iter().rev() {
            self.select_at(offset, false, false, cx);
            self.editor_command(ActionId::Fold, window, cx);
        }
        let remaining = if kind == Nested {
            self.select_at(offsets[0], false, false, cx);
            self.editor_command(ActionId::Unfold, window, cx);
            &offsets[1..]
        } else {
            &offsets[..]
        };

        let doc = self.documents.get_mut(id).expect("active fold scene");
        let buffer = doc.buffer.as_ref().expect("scene buffer");
        assert_eq!(
            doc.folds
                .iter()
                .map(|fold| buffer.byte_to_line(fold.start))
                .collect::<Vec<_>>(),
            remaining
                .iter()
                .map(|&offset| buffer.byte_to_line(offset))
                .collect::<Vec<_>>(),
            "folded headers for {kind:?}"
        );
        match kind {
            Diagnostic | ChevronsHover => {
                let byte = diagnostic.expect("TypeScript fixture diagnostic");
                assert_eq!(
                    doc.folds.map().is_hidden(buffer.byte_to_line(byte)),
                    kind == Diagnostic,
                    "diagnostic visibility for {kind:?}"
                );
                if kind == ChevronsHover {
                    self.select_at(byte, false, false, cx);
                    assert!(self.show_hover(cx), "caret-anchored diagnostic");
                }
            }
            Selection => {
                let head = text.find("const caption = title;").expect("selection head")
                    + "const caption = title;".len();
                doc.selections = SelectionSet {
                    selections: vec![
                        Selection::caret(text.find("console.log").expect("primary caret row")),
                        Selection { anchor: 0, head },
                    ],
                };
                doc.viewport.borrow_mut().reveal_caret = true;
                self.reset_caret(cx);
            }
            Telex | CaretPlaceholder => {
                let end = doc.folds.iter().next().expect("folded header").start;
                self.select_at(end, false, false, cx);
                if kind == Telex {
                    self.replace_and_mark_text_in_range(None, "tiế", Some(3..3), window, cx);
                }
            }
            _ => {}
        }
        self.document_scene_ready = true;
        cx.notify();
        true
    }

    pub fn arrange_fold_hover_point(
        &self,
        kind: crate::state::scenes::FoldScene,
        window: &gpui::Window,
        cx: &gpui::App,
    ) -> Option<gpui::Point<gpui::Pixels>> {
        use crate::state::scenes::FoldScene::*;

        let header = match kind {
            ChevronsHover => "async load(",
            Nested => "function next",
            _ => return None,
        };
        let buffer = self.documents.active()?.buffer.as_ref()?;
        let text = buffer.slice(0..buffer.len_bytes()).ok()?.to_string();
        let row = buffer.byte_to_line(text.find(header)?);
        let start = buffer.byte_to_utf16_offset(buffer.line_to_byte(row));
        let (_, bounds) = self.input.bounds?;
        let row = self.input_range_bounds(start..start, bounds, window, cx)?;
        let gutter_pad_right = cx.global::<ThemeAdapter>().scales.metric.gutter_pad_right;
        Some(gpui::point(
            row.origin.x - crate::theme_adapter::length(gutter_pad_right / 2.),
            row.center().y,
        ))
    }

    pub fn arrange_fold_scene_revision(
        &self,
        kind: crate::state::scenes::FoldScene,
    ) -> Option<crate::state::measurement::FoldRevision> {
        use crate::state::{measurement::FoldRevision, scenes::FoldScene::*};

        let doc = self.documents.active()?;
        if doc.folds.is_empty()
            || doc.syntax.tree(doc.version).is_none()
            || (matches!(kind, ChevronsHover | Nested) && !doc.viewport.borrow().hovered)
            || (kind == ChevronsHover && !self.diagnostic_hover_visible())
        {
            return None;
        }
        let generation = if kind == Telex {
            let (_, _, preview) = self.editor_snapshot()?;
            // The scene's caret is visible and there is no find reveal.
            doc.fold_cache
                .previewed(
                    &doc.folds,
                    doc.version,
                    self.input.composition_generation,
                    &preview?,
                )
                .generation
        } else {
            doc.folds.generation
        };
        Some(FoldRevision {
            document: doc.id,
            version: doc.version,
            generation,
        })
    }
}
