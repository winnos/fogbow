//! Signature decisions are made once per committed document/selection change.
use super::requests::{Current, Slot, Ticket};
use std::sync::Arc;
use tempest_lsp::signature::{Help, Trigger};

pub struct Request {
    pub ticket: Ticket,
    pub byte: usize,
    pub trigger: Trigger,
    pub active: Option<Arc<Help>>,
    pub invoked: bool,
}
#[derive(Clone)]
pub struct Showing {
    pub ticket: Ticket,
    pub help: Arc<Help>,
    pub parameter: super::markdown::Document,
    pub documentation: super::markdown::Document,
    pub label: Label,
}
#[derive(Clone, Default)]
pub struct Label {
    pub active: std::ops::Range<usize>,
    pub edges: Vec<usize>,
}
pub fn label_layout(help: &Help) -> Label {
    use unicode_segmentation::UnicodeSegmentation;
    #[cfg(test)]
    LABEL_LAYOUTS.with(|n| n.set(n.get() + 1));
    let signature = &help.signatures[help.active_signature];
    let active = active_range(help);
    let mut edges = vec![0, signature.label.len(), active.start, active.end];
    edges.extend(
        signature
            .parameters
            .iter()
            .flat_map(|p| [p.label.start, p.label.end]),
    );
    let boundaries = signature
        .label
        .grapheme_indices(true)
        .map(|(at, _)| at)
        .chain(std::iter::once(signature.label.len()))
        .collect::<Vec<_>>();
    edges.retain(|edge| boundaries.binary_search(edge).is_ok());
    edges.sort_unstable();
    edges.dedup();
    Label { active, edges }
}
#[derive(Default)]
pub struct Signature {
    pub slot: Slot,
    pub showing: Option<Showing>,
    pub queued: Option<Request>,
    pub seen: Option<Current>,
    pub committed: Option<(char, usize)>,
    pub manual: bool,
}
impl Signature {
    /// A commit triggers only while the caret stays at the end of its text.
    pub fn note(&mut self, text: &str, caret: usize) {
        #[cfg(test)]
        NOTE_CALLS.with(|count| count.set(count.get() + 1));
        self.committed = text.chars().next_back().map(|c| (c, caret));
    }
    pub fn close(&mut self) {
        self.slot.cancel();
        self.showing = None;
        self.queued = None;
        self.committed = None;
        self.manual = false;
    }
    pub fn changed(&self, current: &Current) -> bool {
        self.seen.as_ref().is_none_or(|seen| {
            seen.session != current.session
                || seen.generation != current.generation
                || seen.document != current.document
                || seen.version != current.version
                || seen.anchor != current.anchor
        })
    }
    pub fn decide(
        &mut self,
        current: Current,
        trigger: &[char],
        retrigger: &[char],
        automatic: bool,
        byte: usize,
    ) {
        if !self.changed(&current) {
            return;
        }
        let character = self
            .committed
            .take()
            .filter(|(_, caret)| *caret == byte)
            .map(|(c, _)| c);
        self.seen = Some(current.clone());
        let open = self.showing.is_some();
        let character_trigger =
            character.filter(|c| trigger.contains(c) || (open && retrigger.contains(c)));
        if open || (automatic && character_trigger.is_some()) {
            self.queue(
                &current,
                byte,
                character_trigger.map_or(Trigger::ContentChange, Trigger::Character),
                false,
            );
        }
    }
    pub fn queue(&mut self, current: &Current, byte: usize, trigger: Trigger, invoked: bool) {
        self.manual |= invoked;
        self.queued = Some(Request {
            ticket: self.slot.begin(current),
            byte,
            trigger,
            active: self.showing.as_ref().map(|s| s.help.clone()),
            invoked,
        });
        self.seen = Some(current.clone());
    }
}

#[cfg(test)]
thread_local! { pub(crate) static NOTE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
thread_local! { pub(crate) static LABEL_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Emphasis edges cover whole graphemes, even when a server splits a combining sequence.
pub fn active_range(help: &Help) -> std::ops::Range<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    let signature = &help.signatures[help.active_signature];
    let Some(parameter) = signature
        .active_parameter
        .or(help.active_parameter)
        .and_then(|index| signature.parameters.get(index))
    else {
        return 0..0;
    };
    if parameter.label.is_empty() {
        return 0..0;
    }
    let mut start = 0;
    let mut end = signature.label.len();
    for (at, _) in signature.label.grapheme_indices(true) {
        if at <= parameter.label.start {
            start = at;
        }
        if at >= parameter.label.end {
            end = at;
            break;
        }
    }
    start..end
}

pub fn counter(help: &Help) -> Option<String> {
    (help.signatures.len() > 1)
        .then(|| format!("{} of {}", help.active_signature + 1, help.signatures.len()))
}
