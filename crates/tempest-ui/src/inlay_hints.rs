use crate::{
    foundation::Foundation,
    state::{documents::Document, inlay_hints::Snapshot},
};
use tempest_text::AppliedTransaction;

impl Foundation {
    pub(crate) fn inlay_snapshot(
        &self,
        doc: &Document,
        preview: Option<&AppliedTransaction>,
    ) -> Snapshot {
        let snapshot = doc.inlay_hints.snapshot();
        match preview {
            Some(record) => snapshot.shifted(record),
            None => snapshot,
        }
    }
}
