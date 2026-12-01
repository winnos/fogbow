//! Sticky header selection in display-row coordinates.

use super::editor_groups::shift_anchor;
use tempest_text::AppliedTransaction;

#[derive(Clone, Debug, Default)]
pub(crate) struct Headers {
    pub language: Option<&'static str>,
    pub bytes: Vec<usize>,
    /// Leave a clicked header visible at the top until the viewport moves.
    pub jump: Option<usize>,
}

impl Headers {
    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        for edit in records.iter().flat_map(|record| &record.edits) {
            for byte in &mut self.bytes {
                *byte = shift_anchor(*byte, edit);
            }
            self.jump = self.jump.map(|byte| shift_anchor(byte, edit));
        }
    }
}

pub fn stack(
    scopes_for_row: &mut dyn FnMut(usize) -> Vec<(usize, usize)>,
    top_row: usize,
    max: usize,
) -> Vec<usize> {
    if max == 0 {
        return Vec::new();
    }
    let mut pinned = 0;
    loop {
        let under = top_row + pinned;
        let mut next = Vec::new();
        for (header, end) in scopes_for_row(under) {
            if next.len() == max {
                break;
            }
            if header < under && under <= end && next.last() != Some(&header) {
                next.push(header);
            }
        }
        if next.len() <= pinned {
            // Going back to a row that just lost a scope would re-add it.
            let keep = next
                .iter()
                .enumerate()
                .take_while(|&(depth, header)| *header < top_row + depth)
                .count();
            next.truncate(keep);
            return next;
        }
        pinned = next.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stack_settles_iteratively() {
        let mut scopes = |_| vec![(0, 8), (2, 7), (3, 6)];
        assert_eq!(stack(&mut scopes, 2, 5), [0, 2, 3]);
    }

    #[test]
    fn the_stack_is_cut_to_the_maximum() {
        let mut scopes = |_| vec![(0, 8), (1, 8), (1, 7), (2, 6)];
        assert_eq!(stack(&mut scopes, 3, 2), [0, 1]);
    }

    #[test]
    fn a_scope_ending_under_the_stack_leaves_it() {
        let mut scopes = |_| vec![(0, 8), (2, 4)];
        assert_eq!(stack(&mut scopes, 4, 5), [0]);
    }
}
