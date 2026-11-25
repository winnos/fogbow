//! Each consumer owns a slot; identity and anchors are checked without UI state.
use super::documents::DocumentId;
use tempest_text::SelectionSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Anchor {
    Selections(SelectionSet),
    Range(std::ops::Range<usize>),
    Query(String),
    None,
}
#[derive(Clone, Debug)]
pub struct Ticket {
    pub session: u64,
    pub generation: u64,
    pub document: Option<DocumentId>,
    pub version: u64,
    pub anchor: Anchor,
    pub epoch: u64,
}
#[derive(Clone)]
pub struct Current {
    pub session: u64,
    pub generation: Option<u64>,
    pub document: Option<DocumentId>,
    pub version: u64,
    pub anchor: Anchor,
}
#[derive(Default)]
pub struct Slot {
    epoch: u64,
}
#[derive(Default)]
pub struct CompletionSlots {
    pub completion: Slot,
    pub resolve: Slot,
}
impl Slot {
    /// Completion may map an older version through its document edit log.
    pub fn accepts_origin(&self, ticket: &Ticket, current: &Current) -> bool {
        ticket.epoch == self.epoch
            && ticket.session == current.session
            && Some(ticket.generation) == current.generation
            && ticket.document == current.document
    }
    pub fn begin(&mut self, current: &Current) -> Ticket {
        self.cancel();
        Ticket {
            session: current.session,
            generation: current.generation.unwrap_or_default(),
            document: current.document,
            version: current.version,
            anchor: current.anchor.clone(),
            epoch: self.epoch,
        }
    }
    pub fn cancel(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn accepts(&self, ticket: &Ticket, current: &Current) -> bool {
        ticket.epoch == self.epoch
            && ticket.session == current.session
            && Some(ticket.generation) == current.generation
            && ticket.document == current.document
            && ticket.version == current.version
            && ticket.anchor == current.anchor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn current() -> Current {
        Current {
            session: 1,
            generation: Some(1),
            document: Some(2),
            version: 3,
            anchor: Anchor::Selections(SelectionSet::caret(4)),
        }
    }
    #[test]
    fn a_newer_ticket_makes_the_older_one_stale() {
        let mut slot = Slot::default();
        let current = current();
        let old = slot.begin(&current);
        let new = slot.begin(&current);
        assert!(!slot.accepts(&old, &current));
        assert!(slot.accepts(&new, &current));
        slot.cancel();
        assert!(!slot.accepts(&new, &current));
    }
    #[test]
    fn a_ticket_is_stale_after_a_version_change() {
        let mut slot = Slot::default();
        let mut current = current();
        let ticket = slot.begin(&current);
        current.version += 1;
        assert!(!slot.accepts(&ticket, &current));
    }
    #[test]
    fn a_ticket_is_stale_after_its_anchor_changes() {
        for anchor in [
            Anchor::Selections(SelectionSet::caret(5)),
            Anchor::Range(1..3),
            Anchor::Query("x".into()),
            Anchor::None,
        ] {
            let mut slot = Slot::default();
            let mut current = current();
            let ticket = slot.begin(&current);
            current.anchor = anchor;
            assert!(!slot.accepts(&ticket, &current));
        }
    }
    #[test]
    fn a_ticket_is_stale_for_another_session_or_generation() {
        let mut slot = Slot::default();
        let current = current();
        let ticket = slot.begin(&current);
        for changed in [
            Current {
                session: 2,
                ..current.clone()
            },
            Current {
                generation: Some(2),
                ..current.clone()
            },
            Current {
                generation: None,
                ..current.clone()
            },
            Current {
                document: Some(7),
                ..current.clone()
            },
        ] {
            assert!(!slot.accepts(&ticket, &changed));
        }
    }
}
