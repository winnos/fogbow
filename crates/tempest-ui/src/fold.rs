use crate::foundation::Foundation;
use gpui::Context;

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
