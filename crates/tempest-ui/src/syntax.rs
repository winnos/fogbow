use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        syntax::{SyntaxCommand, statement_language, syntax_language},
    },
};
use gpui::Context;
use std::ops::Range;

impl Foundation {
    pub(crate) fn request_syntax(
        &mut self,
        id: DocumentId,
        ranges: Vec<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        let buffer = doc.syntax_snapshot();
        let language = syntax_language(&doc.path, buffer.as_ref());
        if doc
            .syntax
            .sync_language(&mut doc.folds, language.map(|language| language.id))
        {
            cx.notify();
        }
        let Some(buffer) = buffer else {
            return;
        };
        let Some(language) = language else {
            return;
        };
        let Some(job) = doc.syntax.request(language, buffer, doc.version, ranges) else {
            return;
        };
        let job = job.with_fold_validation(&doc.folds);
        let task = cx.background_executor().spawn(async move {
            let _profile = crate::measurement::WorkSpan::new("syntax.job");
            job.run()
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(doc) = this.documents.get_mut(id) else {
                    return;
                };
                let buffer = doc
                    .buffer
                    .as_ref()
                    .filter(|_| doc.mode.language_features_enabled());
                if syntax_language(&doc.path, buffer).map(|current| current.id) != Some(language.id)
                {
                    let ranges = doc.syntax.desired();
                    this.request_syntax(id, ranges, cx);
                    return;
                }
                let generation = doc.syntax.generation;
                let fold_generation = doc.folds.generation;
                if !doc.syntax.finish(result, doc.version) {
                    return;
                }
                if let Some(error) = &doc.syntax.error {
                    eprintln!("tempest-syntax-failed: {error}");
                }
                if let Some(validation) = doc.syntax.take_validation() {
                    doc.folds.validate(&validation);
                }
                let changed =
                    generation != doc.syntax.generation || fold_generation != doc.folds.generation;
                let ranges = doc.syntax.desired();
                this.finish_syntax_errors(id, language.id, cx);
                this.finish_pending_syntax(id, cx);
                this.request_syntax(id, ranges, cx);
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Ordinary input flushes the slot before changing the document or selection.
    pub(crate) fn flush_pending_syntax(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            doc.syntax.expansion.clear();
        }
    }

    pub(crate) fn flush_pending_command(&mut self, cx: &mut Context<Self>) {
        self.drain_pending_accept(cx);
        let now = self.input_now();
        let pending = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .and_then(|doc| doc.syntax.take_pending(doc.version, now, true));
        if let Some(id) = pending {
            self.run_pending_syntax(id, cx);
        }
    }

    fn finish_pending_syntax(&mut self, document: DocumentId, cx: &mut Context<Self>) {
        if self.documents.active != Some(document) {
            self.flush_document_syntax(document, cx);
            return;
        }
        let now = self.input_now();
        let pending = self
            .documents
            .get_mut(document)
            .and_then(|doc| doc.syntax.take_pending(doc.version, now, false));
        if let Some(id) = pending {
            self.run_pending_syntax(id, cx);
        }
    }

    fn run_pending_syntax(&mut self, id: SyntaxCommand, cx: &mut Context<Self>) {
        self.run_editor_command(id.into(), cx);
        let focus = self.focus_handle.clone();
        cx.defer(move |cx| {
            use gpui::AppContext;
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, window, _| {
                    if focus.is_focused(window) {
                        window.notify_text_input_changed(&focus);
                    }
                });
            }
        });
    }

    pub(crate) fn defer_syntax_command(
        &mut self,
        id: crate::state::actions::ActionId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Ok(id) = SyntaxCommand::try_from(id) else {
            return false;
        };
        if !id.waits_for_tree() {
            return false;
        }
        let now = self.input_now();
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return false;
        };
        if doc.syntax.tree(doc.version).is_some()
            || doc.syntax.error.is_some()
            || doc.syntax_snapshot().is_none()
            || syntax_language(&doc.path, doc.buffer.as_ref()).is_none()
            || id == SyntaxCommand::CompleteStatement && statement_language(&doc.path).is_none()
        {
            return false;
        }
        let document = doc.id;
        let pending = crate::state::syntax::PendingCommand {
            id,
            version: doc.version,
            deadline: now + std::time::Duration::from_millis(100),
        };
        doc.syntax.command_context = crate::state::syntax::CommandContext {
            settings: self.settings.clone(),
            paths: self.config_comment_paths.clone(),
            epoch: self.input.epoch,
        };
        doc.syntax.statement_group = None;
        doc.syntax.pending_command = Some(pending);
        let ranges = doc.syntax.desired();
        self.request_syntax(document, ranges, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            let _ = this.update(cx, |this, cx| {
                let still_pending = this
                    .documents
                    .get_mut(document)
                    .is_some_and(|doc| doc.syntax.pending_command == Some(pending));
                if still_pending {
                    // Execute in its owning document, even if another tab is active.
                    if this.documents.active == Some(document) {
                        this.flush_pending_command(cx);
                    } else {
                        this.flush_document_syntax(document, cx);
                    }
                }
            });
        })
        .detach();
        true
    }

    pub fn active_syntax_ready(&self) -> bool {
        self.documents.active().is_none_or(|doc| {
            !doc.mode.language_features_enabled()
                || syntax_language(&doc.path, doc.buffer.as_ref()).is_none()
                || doc.syntax.ready(doc.version, &doc.syntax.desired())
        })
    }

    pub(crate) fn complete_statement_after_accept(
        &mut self,
        previous_tree: Option<tempest_syntax::TreeSnapshot>,
        edits: &[tempest_text::AppliedTransaction],
        undo_group: Option<tempest_text::UndoGroupToken>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return;
        };
        doc.snippet = None;
        // Typing can leave the tree behind the buffer. Wait for the tree of
        // the accepted text instead, and fall back as any deferred command does.
        if previous_tree.is_none() {
            let id = SyntaxCommand::CompleteStatement;
            let deferred = self.defer_syntax_command(id.into(), cx);
            if let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
            {
                doc.syntax.statement_group = undo_group;
            }
            if !deferred {
                self.run_pending_syntax(id, cx);
            }
            return;
        }
        // Input can drain the accept and then mutate the buffer in the same
        // event. Finish the statement before returning to that input.
        let tree = previous_tree.and_then(|tree| {
            tree.reparse_after_edits(statement_language(&doc.path)?, doc.buffer.as_ref()?, edits)
                .ok()
        });
        if let Some(tx) = doc.statement_transaction(tree.as_ref(), &self.settings)
            && doc.apply_joined(&tx, undo_group, None).is_ok()
        {
            doc.syntax.expansion.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::TestAppContext;

    const RENAME_FOLDS: &str = "function keeps() {\n  return true;\n}\n\
                                const assertion = <unknown>{\n  value: 1,\n};\n";

    fn open_folds_for_rename(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        gpui::Entity<Foundation>,
        gpui::VisualTestContext,
        DocumentId,
    ) {
        use crate::state::actions::ActionId;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.ts");
        std::fs::write(&path, RENAME_FOLDS).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(folder.path().into(), cx);
            view.open_document(path, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let id = visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                assert!(view.active_syntax_ready());
                view.focus_editor(window, cx);
                for prefix in ["function keeps", "const assertion"] {
                    view.select_at(RENAME_FOLDS.find(prefix).unwrap(), false, false, cx);
                    view.editor_command(ActionId::Fold, window, cx);
                }
                let doc = view.documents.active().unwrap();
                assert_eq!(doc.folds.len(), 2);
                doc.id
            })
        });
        (folder, owner, visual, id)
    }

    fn rename_open_folded_file(
        owner: &gpui::Entity<Foundation>,
        visual: &mut gpui::VisualTestContext,
        folder: &std::path::Path,
        name: &str,
    ) -> std::path::PathBuf {
        use crate::{state::actions::ActionId, tree::ContextMenuRequest};

        let before = folder.join("a.ts");
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                let tree = view.project.as_ref().unwrap().read(cx);
                let key = tree.state.key_for_path(&before).unwrap();
                view.start_tree_edit(
                    ActionId::Rename,
                    Some(ContextMenuRequest {
                        key,
                        path: before.clone(),
                        folder: false,
                        expanded: false,
                        pointer: Default::default(),
                        label: Default::default(),
                    }),
                    window,
                    cx,
                );
            })
        });
        visual.run_until_parked();
        visual.simulate_keystrokes("cmd-a");
        visual.simulate_input(name);
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        assert!(!before.exists());
        let after = folder.join(name).canonicalize().unwrap();
        assert_eq!(std::fs::read_to_string(&after).unwrap(), RENAME_FOLDS);
        after
    }

    #[gpui::test]
    fn real_rename_to_plain_text_clears_folds(cx: &mut TestAppContext) {
        let (folder, owner, mut visual, id) = open_folds_for_rename(cx);
        let path = rename_open_folded_file(&owner, &mut visual, folder.path(), "a.txt");
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!((doc.id, &doc.path, doc.version), (id, &path, 0));
            assert!(doc.syntax.tree(doc.version).is_none());
            assert!(
                doc.folds.is_empty(),
                "folds survived a rename without a grammar"
            );
            assert!(!doc.folds.map().is_hidden(1));
        });
    }

    #[gpui::test]
    fn real_rename_to_tsx_revalidates_folds(cx: &mut TestAppContext) {
        let (folder, owner, mut visual, id) = open_folds_for_rename(cx);
        let kept = owner.read_with(&visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .folds
                .header(0)
                .unwrap()
                .clone()
        });
        let path = rename_open_folded_file(&owner, &mut visual, folder.path(), "a.tsx");
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!((doc.id, &doc.path, doc.version), (id, &path, 0));
            assert!(view.active_syntax_ready());
            assert!(doc.syntax.tree(doc.version).is_some());
            assert_eq!(
                doc.folds.iter().collect::<Vec<_>>(),
                [&kept],
                "the TS-only type assertion must lose its fold after TSX parses it"
            );
        });
    }

    #[gpui::test]
    fn editor_viewport_requeries_after_document_transactions_and_undo(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "const n: number = 1;\nconst text = 'tiếng';").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert!(view.active_syntax_ready());
            assert!(
                view.documents
                    .active()
                    .unwrap()
                    .syntax
                    .spans
                    .iter()
                    .any(|span| span.token == tempest_syntax::Token::TypeBuiltin)
            );
        });
        owner.update(&mut visual, |view, cx| {
            let doc = view.documents.active().unwrap();
            let old = doc.syntax.spans.clone();
            view.edit(
                tempest_text::EditCommand::Insert("/*"),
                tempest_text::EditKind::Isolated,
                cx,
            );
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.syntax.spans[0].range.start, old[0].range.start + 2);
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert!(view.active_syntax_ready());
            assert!(
                doc.syntax
                    .spans
                    .iter()
                    .all(|span| span.token == tempest_syntax::Token::Comment)
            );
        });
        owner.update(&mut visual, |view, cx| {
            view.editor_action(crate::state::actions::ActionId::Undo, cx)
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert!(view.active_syntax_ready());
            assert!(
                view.documents
                    .active()
                    .unwrap()
                    .syntax
                    .spans
                    .iter()
                    .any(|span| span.token == tempest_syntax::Token::TypeBuiltin)
            );
        });
    }

    #[gpui::test]
    fn closing_tabs_drops_syntax_workers_caches_and_inflight_results(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "const text = 'tiếng';").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let owner = window.root(cx).unwrap();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        for inflight in [false, true] {
            owner.update(&mut visual, |view, cx| view.open_document(path.clone(), cx));
            visual.run_until_parked();
            let (worker, spans, viewport) = owner.update(&mut visual, |view, cx| {
                let doc = view.documents.active().unwrap();
                assert!(view.active_syntax_ready());
                assert!(!doc.syntax.spans.is_empty());
                let id = doc.id;
                let probes = (
                    doc.syntax.worker_lifetime(),
                    std::sync::Arc::downgrade(&doc.syntax.spans),
                    std::rc::Rc::downgrade(&doc.viewport),
                );
                if inflight {
                    // Move the existing parser into an outstanding viewport query.
                    view.request_syntax(id, vec![0..1], cx);
                    assert_eq!(probes.0.strong_count(), 1);
                }
                view.close_document(id, cx);
                assert!(view.documents.tabs.is_empty());
                probes
            });
            visual.run_until_parked();
            assert_eq!(
                worker.strong_count(),
                0,
                "closed tab's parser/tree/query survive (inflight={inflight})"
            );
            assert_eq!(
                spans.strong_count(),
                0,
                "closed tab's highlight cache survives"
            );
            assert_eq!(viewport.strong_count(), 0, "closed tab's viewport survives");
        }
    }

    #[gpui::test]
    fn large_file_document_requests_no_parse(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("large.ts");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(20_000_001)
            .unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view
        });
        cx.run_until_parked();
        let owner = window.root(cx).unwrap();
        owner.update(cx, |view, cx| {
            let id = view.documents.active.unwrap();
            let doc = view.documents.get_mut(id).unwrap();
            let len = doc.buffer.as_ref().unwrap().len_bytes();
            use tempest_text::{Change, EditKind, SelectionSet, Transaction};
            doc.apply(
                &Transaction::new(
                    vec![Change::new(0..len, "const small = 1;")],
                    SelectionSet::caret(0),
                    SelectionSet::caret(0),
                ),
                EditKind::Isolated,
                std::time::Duration::ZERO,
            )
            .unwrap();
            assert!(!doc.mode.language_features_enabled());
            view.request_syntax(id, vec![0..16], cx);
        });
        cx.run_until_parked();
        owner.read_with(cx, |view, _| {
            let syntax = &view.documents.active().unwrap().syntax;
            assert!(syntax.spans.is_empty());
            assert!(syntax.desired().is_empty());
            assert_eq!(syntax.generation, 0);
            assert!(syntax.error.is_none());
        });
    }
}
