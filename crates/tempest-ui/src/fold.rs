use crate::{foundation::Foundation, state::documents::DocumentId, theme_adapter::ThemeAdapter};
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
        let Some(language) = tempest_syntax::language_for_path(&doc.path) else {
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
        let language = tempest_syntax::language_for_path(&doc.path).map(|language| language.id);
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
        let Some(language) = tempest_syntax::language_for_path(&doc.path) else {
            return true;
        };
        let Some(buffer) = doc.syntax_snapshot() else {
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
