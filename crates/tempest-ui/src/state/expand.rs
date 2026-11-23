//! Selection history and expansion are independent of the window toolkit.
use tempest_syntax::{TreeSnapshot, structure::ancestor_ranges};
use tempest_text::{Buffer, Selection, SelectionSet, word_range_at_offset_with_humps};

#[derive(Default)]
pub struct Expansion {
    stack: Vec<SelectionSet>,
    expected: Option<(u64, SelectionSet)>,
}
impl Expansion {
    pub fn clear(&mut self) {
        self.stack.clear();
        self.expected = None;
    }
    fn synchronize(&mut self, version: u64, selections: &SelectionSet) {
        if self
            .expected
            .as_ref()
            .is_some_and(|(v, s)| *v != version || s != selections)
        {
            self.clear();
        }
    }
    pub fn expand(
        &mut self,
        buffer: &Buffer,
        selections: &mut SelectionSet,
        version: u64,
        tree: Option<&TreeSnapshot>,
        humps: bool,
    ) {
        self.synchronize(version, selections);
        let before = selections.clone();
        for selection in &mut selections.selections {
            let range = selection.range();
            let word = selection
                .is_empty()
                .then(|| word_range_at_offset_with_humps(buffer, selection.head, humps).ok())
                .flatten();
            let next = word.filter(|word| !word.is_empty()).or_else(|| {
                let candidates = if let Some(tree) = tree {
                    ancestor_ranges(tree, range.clone())
                } else {
                    let first = buffer.byte_to_line(range.start);
                    let last = buffer
                        .byte_to_line(range.end.saturating_sub(usize::from(!range.is_empty())));
                    vec![
                        buffer.line_to_byte(first)..buffer.line_to_byte(last + 1),
                        0..buffer.len_bytes(),
                    ]
                };
                candidates.into_iter().find(|step| {
                    step != &range && step.start <= range.start && step.end >= range.end
                })
            });
            if let Some(next) = next {
                *selection = Selection {
                    anchor: next.start,
                    head: next.end,
                };
            }
        }
        selections.normalize();
        if *selections != before {
            self.stack.push(before);
            self.expected = Some((version, selections.clone()));
        }
    }
    pub fn shrink(&mut self, selections: &mut SelectionSet, version: u64) {
        self.synchronize(version, selections);
        if let Some(previous) = self.stack.pop() {
            *selections = previous;
            self.expected = Some((version, selections.clone()));
        }
    }
}
