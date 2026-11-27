use gpui::Context;
use tempest_text::{EditKind, Transaction, UndoGroupToken};

use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        input::InputIdentity,
        quality_edit::{ComputedEdit, EditVersion, StepFailure},
    },
};

impl Foundation {
    pub(crate) fn quality_edit_version(&self, id: DocumentId) -> Option<EditVersion> {
        Some(EditVersion {
            document: self.documents.get(id)?.version,
            composition: self.input.composition_generation,
        })
    }

    pub(crate) fn apply_quality_edit(
        &mut self,
        id: DocumentId,
        edit: ComputedEdit,
        cx: &mut Context<Self>,
    ) -> Result<bool, StepFailure> {
        self.apply_quality_edit_with(id, edit, |_, transaction| Ok(transaction), cx)
    }

    pub(crate) fn apply_quality_edit_with(
        &mut self,
        id: DocumentId,
        edit: ComputedEdit,
        prepare: impl FnOnce(&Document, Transaction) -> Result<Transaction, StepFailure>,
        cx: &mut Context<Self>,
    ) -> Result<bool, StepFailure> {
        let now = self.input_now();
        if !self.quality_edit_is_current(id, edit.version) {
            return Err(StepFailure::Stale);
        }
        if edit.changes.is_empty() {
            return Ok(false);
        }
        let doc = self.documents.get_mut(id).ok_or(StepFailure::Stale)?;
        let transaction = prepare(doc, edit.transaction(doc.selections.clone()))?;
        doc.apply(&transaction, EditKind::Isolated, now)
            .map_err(StepFailure::Failed)?;
        self.finish_quality_edit(id, cx);
        Ok(true)
    }

    pub(crate) fn quality_edit_is_current(&self, id: DocumentId, version: EditVersion) -> bool {
        self.quality_edit_version(id) == Some(version)
            && !self
                .input
                .composition
                .as_ref()
                .is_some_and(|composition| composition.identity == InputIdentity::Document(id))
    }

    pub(crate) fn apply_joined_quality_edit(
        &mut self,
        id: DocumentId,
        edit: ComputedEdit,
        group: Option<UndoGroupToken>,
        cx: &mut Context<Self>,
    ) -> Result<Option<UndoGroupToken>, StepFailure> {
        if !self.quality_edit_is_current(id, edit.version) {
            return Err(StepFailure::Stale);
        }
        if edit.changes.is_empty() {
            return Ok(group);
        }
        let doc = self.documents.get_mut(id).ok_or(StepFailure::Stale)?;
        let transaction = edit.transaction(doc.selections.clone());
        let group = doc
            .apply_joined(&transaction, group)
            .map_err(StepFailure::Failed)?;
        self.finish_quality_edit(id, cx);
        Ok(group)
    }

    fn finish_quality_edit(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        self.request_syntax(id, Vec::new(), cx);
        self.sync_language_server(cx);
        if self.documents.active == Some(id) {
            self.reset_caret(cx);
        }
        cx.notify();
    }
}
