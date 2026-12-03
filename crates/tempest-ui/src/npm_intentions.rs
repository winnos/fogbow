use gpui::{Context, Window};
use tempest_lsp::code_action::Action;
use tempest_project::DocumentKey;

use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        npm_hints::Fix,
        quality_edit::{ComputedEdit, EditVersion},
    },
    theme_adapter::ThemeAdapter,
};

use super::IntentionsPopup;

pub(crate) struct Intention {
    document: DocumentId,
    key: DocumentKey,
    version: EditVersion,
    byte: usize,
    fixes: Vec<Fix>,
}

impl Foundation {
    pub(super) fn open_npm_intentions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.read_only_reason.is_none())
        else {
            return false;
        };
        let (Some(key), Some(version), Some(caret)) = (
            doc.key(),
            self.quality_edit_version(doc.id),
            doc.selections.selections.first(),
        ) else {
            return false;
        };
        let byte = caret.head;
        let document = doc.id;
        let Some(work) = self.npm_fixes(document, byte, cx) else {
            return false;
        };
        let target = Intention {
            document,
            key: key.clone(),
            version,
            byte,
            fixes: Vec::new(),
        };
        self.close_completion();
        self.close_signature();
        let mut popup = IntentionsPopup::new(
            document,
            byte,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        popup.window = Some(window.window_handle());
        popup.npm = Some(target);
        popup.fetch = Some(cx.spawn(async move |this, cx| {
            let fixes = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.ensure_current_npm_intentions(cx) != Some(true) {
                    return;
                }
                if fixes.is_empty() {
                    this.close_intentions(cx);
                    return;
                }
                let rows = fixes
                    .iter()
                    .map(|fix| Action {
                        title: fix.label.clone(),
                        kind: Some("quickfix.npm".into()),
                        preferred: false,
                        edit: None,
                        command: None,
                        raw: serde_json::Value::Null.into(),
                    })
                    .collect();
                let popup = this.intentions.as_mut().unwrap();
                popup.fetch.take().unwrap().detach();
                popup.npm.as_mut().unwrap().fixes = fixes;
                this.adopt_intentions(rows, cx);
            });
        }));
        self.intentions = Some(popup);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    pub(super) fn ensure_current_npm_intentions(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        let target = self.intentions.as_ref()?.npm.as_ref()?;
        let current = self.documents.active().is_some_and(|doc| {
            doc.id == target.document
                && doc.key() == Some(&target.key)
                && doc.read_only_reason.is_none()
                && self.quality_edit_version(doc.id) == Some(target.version)
                && doc
                    .selections
                    .selections
                    .first()
                    .is_some_and(|caret| caret.head == target.byte)
        });
        if !current {
            self.close_intentions(cx);
        }
        Some(current)
    }

    pub(super) fn accept_npm_intention(&mut self, cx: &mut Context<Self>) -> bool {
        let popup = self.intentions.as_ref().unwrap();
        let Some(target) = &popup.npm else {
            return false;
        };
        if let Some(fix) = popup
            .list
            .selected()
            .and_then(|entry| target.fixes.iter().find(|fix| fix.label == entry.title))
        {
            let document = target.document;
            let edit = ComputedEdit::new(target.version, vec![fix.change.clone()]);
            self.close_intentions(cx);
            self.break_edit_run();
            let _ = self.apply_quality_edit(document, edit, cx);
        }
        true
    }
}
