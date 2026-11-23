//! Commands and controls over the active document's diagnostics.
use crate::{
    foundation::Foundation,
    state::{actions::ActionId, problems},
};
use gpui::*;

impl Foundation {
    pub fn next_problem(&mut self, cx: &mut Context<Self>) -> bool {
        self.step_problem(false, cx)
    }
    pub fn previous_problem(&mut self, cx: &mut Context<Self>) -> bool {
        self.step_problem(true, cx)
    }
    fn step_problem(&mut self, previous: bool, cx: &mut Context<Self>) -> bool {
        let action = if previous {
            ActionId::PreviousProblem
        } else {
            ActionId::NextProblem
        };
        if !action.spec().enabled(&self.action_context(), true) || self.menu.is_some() {
            return false;
        }
        self.commit_composition();
        if self.line_input.is_some() {
            self.close_line_input(cx);
        }
        self.flush_pending_command(cx);
        let doc = self.documents.active().unwrap();
        let Some(diagnostic) = problems::step(
            &doc.diagnostics.entries,
            doc.selections.selections[0].head,
            previous,
        )
        .cloned() else {
            return false;
        };
        let document = doc.id;
        self.break_edit_run();
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.close_signature();
        self.place_navigation(document, diagnostic.range.start, cx);
        self.show_problem_hover(diagnostic, cx);
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.focus_editor(window, cx));
                });
            }
        });
        self.notify_selection_changed(cx);
        true
    }
}
