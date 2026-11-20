//! Structural queries expose byte ranges, keeping parser types out of callers.
use std::ops::Range;

use crate::TreeSnapshot;

pub fn ancestor_ranges(tree: &TreeSnapshot, range: Range<usize>) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end);
    while let Some(current) = node {
        let bytes = current.byte_range();
        if result.last() != Some(&bytes) {
            result.push(bytes);
        }
        node = current.parent();
    }
    result
}
