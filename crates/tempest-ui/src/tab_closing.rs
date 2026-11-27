//! Tab groups share the unsaved dialog and save batch; no tab closes before success.
use crate::{
    foundation::Foundation,
    state::{
        dialog::Dialog,
        documents::{CloseGroupDecision, DocumentId},
    },
};
use gpui::Context;
impl Foundation {
    pub(crate) fn close_tab_action(&mut self, cx: &mut Context<Self>) {
        let target = self.tab_menu_target.or(self.documents.active);
        self.clear_menu(cx);
        if let Some(id) = target {
            self.close_document(id, cx);
        }
    }
    pub(crate) fn close_group_action(&mut self, others: bool, cx: &mut Context<Self>) {
        if self.action_context().dialog_open {
            return;
        }
        let target = self.tab_menu_target.or(self.documents.active);
        self.clear_menu(cx);
        if others && target.is_none() {
            return;
        }
        self.break_edit_run();
        let targets = self
            .documents
            .close_targets(if others { target } else { None });
        self.request_close_targets(targets, cx);
    }
    pub(crate) fn request_close_targets(
        &mut self,
        targets: Vec<DocumentId>,
        cx: &mut Context<Self>,
    ) {
        if targets.iter().any(|id| self.refactor_document_busy(*id)) {
            self.refactor_busy_notice(cx);
            return;
        }
        if self
            .documents
            .active
            .is_some_and(|id| targets.contains(&id))
        {
            self.flush_pending_command(cx);
        }
        match self.documents.request_close_group(targets) {
            CloseGroupDecision::Close(targets) => self.finish_close_targets(targets, cx),
            CloseGroupDecision::Ask {
                targets,
                dirty_count,
            } => {
                self.close_targets = Some(targets);
                self.dialog = Some(Dialog::unsaved(dirty_count));
                self.tooltips.hide_on_input();
                self.diagnostic_hover.hide();
            }
        }
        cx.notify();
    }
    pub(crate) fn finish_close_targets(
        &mut self,
        targets: Vec<DocumentId>,
        cx: &mut Context<Self>,
    ) {
        if targets.iter().any(|id| self.refactor_document_busy(*id)) {
            self.refactor_busy_notice(cx);
            return;
        }
        for id in targets {
            self.documents.close(id);
        }
        self.sync_language_server(cx);
        self.ensure_active_tab_visible();
        self.reset_caret(cx);
    }
}
