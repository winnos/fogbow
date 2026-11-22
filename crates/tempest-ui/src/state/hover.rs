//! Documentation identity and freshness. Timing belongs to diagnostics::Hover.
use super::{
    documents::DocumentId,
    markdown::Document,
    requests::{Anchor, Current, Slot, Ticket},
};
use std::{ops::Range, sync::Arc};
use tempest_text::SelectionSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordKey {
    pub document: DocumentId,
    pub version: u64,
    pub range: Range<usize>,
    pub selections: SelectionSet,
}
impl WordKey {
    pub fn current(&self, session: u64, generation: Option<u64>) -> Current {
        Current {
            session,
            generation,
            document: Some(self.document),
            version: self.version,
            anchor: Anchor::Range(self.range.clone()),
        }
    }
}
pub struct Documentation {
    pub key: WordKey,
    pub ticket: Ticket,
    pub model: Arc<Document>,
}
#[derive(Default)]
pub struct Hover {
    pub slot: Slot,
    pub requested: Option<WordKey>,
    pub documentation: Option<Documentation>,
}
impl Hover {
    pub fn clear(&mut self) {
        self.slot.cancel();
        self.requested = None;
        self.documentation = None;
    }
    pub fn accepts(
        &self,
        ticket: &Ticket,
        key: &WordKey,
        current: &Current,
        word: Option<&WordKey>,
    ) -> bool {
        word == Some(key) && self.slot.accepts(ticket, current)
    }
}
