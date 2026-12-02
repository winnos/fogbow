//! Quit and Save All share the document save flow.
use crate::{
    foundation::Foundation,
    state::{
        dialog::{Choice, Dialog},
        documents::{QuitDecision, SaveBatch, SavePurpose},
    },
};
use gpui::Context;
impl Foundation {
    pub fn request_quit(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some()
            || self.run_dialog.is_some()
            || self.save_batch.is_some()
            || self.quit_started
        {
            return;
        }
        self.flush_pending_command(cx);
        self.break_edit_run();
        match self.documents.request_quit() {
            QuitDecision::Ready => self.finish_quit(cx),
            QuitDecision::Ask(count) => {
                self.dialog = Some(Dialog::unsaved(count));
                self.tooltips.hide_on_input();
                self.diagnostic_hover.hide();
                cx.notify();
            }
        }
    }
    pub fn save_all(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some()
            || self.run_dialog.is_some()
            || self.save_batch.is_some()
            || self.quit_started
        {
            return;
        }
        self.break_edit_run();
        self.begin_save_batch(SavePurpose::KeepOpen, cx);
    }
    fn begin_save_batch(&mut self, purpose: SavePurpose, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        let targets = match &purpose {
            SavePurpose::Close(targets) => targets.clone(),
            _ => self.documents.dirty_ids(),
        };
        self.save_batch = Some(SaveBatch {
            pending: targets.into(),
            purpose,
        });
        if let Some(dialog) = &mut self.dialog {
            dialog.busy = true;
        }
        self.advance_save_batch(cx);
    }
    pub(crate) fn advance_save_batch(&mut self, cx: &mut Context<Self>) {
        loop {
            let Some(batch) = &mut self.save_batch else {
                return;
            };
            if let Some(id) = batch.pending.pop_front() {
                self.flush_document_syntax(id, cx);
                if !self.documents.get(id).is_some_and(|d| d.dirty) {
                    continue;
                }
                if !self.start_save(id, false, false, cx) {
                    self.save_batch = None;
                    self.dialog = Some(Dialog::notice(
                        "Could not save file".into(),
                        format!(
                            "{}: The file is read-only or still loading or saving.",
                            self.documents
                                .get(id)
                                .map(|doc| {
                                    self.scratch_label(&doc.path)
                                        .unwrap_or_else(|| doc.path.display().to_string())
                                })
                                .unwrap_or_default()
                        ),
                    ));
                }
            } else {
                let batch = self.save_batch.take().unwrap();
                self.dialog = None;
                match batch.purpose {
                    SavePurpose::Quit => {
                        if matches!(self.documents.request_quit(), QuitDecision::Ready) {
                            self.finish_quit(cx);
                        } else {
                            self.request_quit(cx);
                        }
                    }
                    SavePurpose::Close(targets) => self.request_close_targets(targets, cx),
                    SavePurpose::KeepOpen | SavePurpose::CreateStash => (),
                }
            }
            cx.notify();
            return;
        }
    }
    pub(crate) fn respond_unsaved(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let purpose = self
            .close_targets
            .take()
            .map_or(SavePurpose::Quit, SavePurpose::Close);
        match choice {
            Choice::SaveAll => self.begin_save_batch(purpose, cx),
            Choice::DontSave => {
                self.dialog = None;
                match purpose {
                    SavePurpose::Close(targets) => self.finish_close_targets(targets, cx),
                    _ => self.finish_quit(cx),
                }
            }
            _ => self.dialog = None,
        }
        self.reset_caret(cx);
        cx.notify();
    }
    fn finish_quit(&mut self, cx: &mut Context<Self>) {
        if self.quit_started {
            return;
        }
        self.quit_started = true;
        self.child_exits = self.kill_child_processes(cx);
        let shutdown = self
            .take_language_server_for_shutdown()
            .map(|session| crate::project_switch::track_shutdown(session, cx));
        cx.spawn(async move |this, cx| {
            if let Some(shutdown) = shutdown {
                shutdown.await;
            }
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
        cx.notify();
    }
    pub fn quit_dialog_visible(&self) -> bool {
        self.dialog
            .as_ref()
            .is_some_and(|d| d.is_unsaved() && !d.busy)
    }
    pub fn arrange_quit(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.documents.tabs.get(1).map(|d| d.id) else {
            return;
        };
        let doc = self.documents.get_mut(id).unwrap();
        let end = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &tempest_text::Transaction::new(
                vec![tempest_text::Change::new(end..end, " ")],
                doc.selections.clone(),
                doc.selections.clone(),
            ),
            tempest_text::EditKind::Isolated,
            std::time::Duration::ZERO,
        )
        .expect("scene edit");
        self.request_quit(cx);
    }
}
