//! Read class declarations from a JavaScript or TypeScript syntax tree.
use crate::TreeSnapshot;
use tree_sitter::Node;

pub fn in_class_body(tree: &TreeSnapshot, byte: usize) -> bool {
    declaration_at(tree, byte).is_some_and(|node| {
        node.child_by_field_name("body")
            .is_some_and(|body| body.start_byte() < byte && byte < body.end_byte())
    })
}

fn declaration_at(tree: &TreeSnapshot, byte: usize) -> Option<Node<'_>> {
    let root = tree.0.root_node();
    let mut node = root.named_descendant_for_byte_range(byte, byte)?;
    loop {
        if matches!(
            node.kind(),
            "class" | "class_declaration" | "abstract_class_declaration"
        ) {
            return Some(node);
        }
        node = node.parent()?;
    }
}
