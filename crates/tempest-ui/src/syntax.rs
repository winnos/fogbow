use crate::{foundation::Foundation, state::documents::DocumentId};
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
        let Some(buffer) = doc.syntax_snapshot() else {
            return;
        };
        let Some(language) = tempest_syntax::language_for_path(&doc.path) else {
            return;
        };
        let Some(job) = doc.syntax.request(language, buffer, doc.version, ranges) else {
            return;
        };
        let task = cx.background_executor().spawn(async move {
            let _profile = crate::measurement::WorkSpan::new("syntax.job");
            job.run()
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Err(error) = &result {
                eprintln!("tempest-syntax-failed: {error}");
            }
            let _ = this.update(cx, |this, cx| {
                let Some(doc) = this.documents.get_mut(id) else {
                    return;
                };
                let generation = doc.syntax.generation;
                doc.syntax.finish(result, doc.version);
                let changed = generation != doc.syntax.generation;
                let ranges = doc.syntax.desired();
                this.request_syntax(id, ranges, cx);
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn active_syntax_ready(&self) -> bool {
        self.documents.active().is_none_or(|doc| {
            !doc.mode.language_features_enabled()
                || tempest_syntax::language_for_path(&doc.path).is_none()
                || doc.syntax.ready(doc.version, &doc.syntax.desired())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::TestAppContext;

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
