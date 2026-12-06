use std::path::Path;

use tempest_syntax::rust_symbols::{self, TestItem};

use crate::{Modifier, NodeKind, TestNode};

pub(crate) fn list_tests(path: &Path, source: &str) -> Vec<TestNode> {
    rust_symbols::test_items(path, source)
        .into_iter()
        .map(test_node)
        .collect()
}

fn test_node(item: TestItem) -> TestNode {
    TestNode {
        name: Some(item.name),
        kind: if item.children.is_empty() {
            NodeKind::Test
        } else {
            NodeKind::Suite
        },
        modifier: item.ignored.then_some(Modifier::Skip),
        dynamic: false,
        line: item.line,
        children: item.children.into_iter().map(test_node).collect(),
    }
}
