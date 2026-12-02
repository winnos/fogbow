//! Workloads for the refactoring and code generation lane.
use gpui::{Context, Window};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

use crate::{foundation::Foundation, refactor_gen::script_language, state::syntax::SyntaxJob};

impl Foundation {
    pub fn seed_perf_postfix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.documents.active().expect("postfix fixture document");
        let end = doc
            .buffer
            .as_ref()
            .expect("postfix fixture buffer")
            .len_bytes();
        let probe = "\n({ log: 1, lower: 2 }).lo";
        let caret = end + probe.len();
        let tx = Transaction::new(
            vec![Change::new(end..end, format!("{probe};\n"))],
            doc.selections.clone(),
            SelectionSet::caret(caret),
        );
        self.settings.completion_auto = false;
        self.focus_editor(window, cx);
        self.apply_editor_transaction(tx, EditKind::Isolated, cx);
    }

    pub fn request_perf_postfix(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Option<SyntaxJob> {
        self.close_completion();
        self.settings.postfix_enabled = enabled;
        self.settings.postfix_disabled.clear();
        let doc = self.documents.get_mut(self.documents.active?)?;
        let language = script_language(&doc.path)?;
        let buffer = doc.buffer.as_ref()?.snapshot();
        doc.syntax = Default::default();
        // Keep the normal parse unpublished in both phases. Completion still
        // receives the server answer and schedules its own fallback as usual.
        let held = doc
            .syntax
            .request(language, buffer, doc.version, Vec::new())?;
        self.trigger_completion(cx).then_some(held)
    }
}
