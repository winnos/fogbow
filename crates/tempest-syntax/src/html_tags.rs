//! Structural HTML tag assists. Offsets refer to the supplied tree's buffer.
use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::Node;

use crate::TreeSnapshot;

pub fn is_name_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '-' | ':')
}

/// The tag name at the selection, followed by its explicit matching name.
pub fn matching_names(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    selection: Range<usize>,
) -> Option<[Range<usize>; 2]> {
    let root = tree.0.root_node();
    // A caret at either end of a name belongs to the name.
    let name = [selection.start, selection.start.saturating_sub(1)]
        .into_iter()
        .filter_map(|byte| root.descendant_for_byte_range(byte, byte + 1))
        .find(|node| {
            node.kind() == "tag_name"
                && node.start_byte() <= selection.start
                && selection.end <= node.end_byte()
        })?;
    if in_unterminated_comment(root, buffer, name.start_byte()) {
        return None;
    }
    let tag = name.parent()?;
    let element = tag.parent()?;
    let partner = match tag.kind() {
        "start_tag" => end_tag(element)?,
        "end_tag" => element.child(0).filter(|node| node.kind() == "start_tag")?,
        _ => return None,
    };
    let partner = tag_name(partner)?;
    let original = buffer.slice(name.byte_range()).ok()?.to_string();
    let other = buffer.slice(partner.byte_range()).ok()?.to_string();
    (original.eq_ignore_ascii_case(&other) && !is_void(&original))
        .then(|| [name.byte_range(), partner.byte_range()])
}

/// A close to add after a freshly typed `>`, if it finished a start tag.
pub fn after_opening_tag(tree: &TreeSnapshot, buffer: &Buffer, caret: usize) -> Option<String> {
    let root = tree.0.root_node();
    let delimiter = root.descendant_for_byte_range(caret.checked_sub(1)?, caret)?;
    let tag = delimiter.parent()?;
    if delimiter.kind() != ">" || tag.kind() != "start_tag" || tag.has_error() {
        return None;
    }
    let name = name_text(tag, buffer)?;
    if is_void(&name)
        || tag.parent().and_then(end_tag).is_some()
        || in_unterminated_comment(root, buffer, tag.start_byte())
    {
        return None;
    }
    Some(format!("</{name}>"))
}

/// Complete a freshly typed `</` in HTML content. Recovery can flatten
/// unclosed start tags into siblings of the incomplete delimiter.
pub fn after_closing_slash(tree: &TreeSnapshot, buffer: &Buffer, caret: usize) -> Option<String> {
    let root = tree.0.root_node();
    let delimiter = root.descendant_for_byte_range(caret.checked_sub(2)?, caret)?;
    if delimiter.kind() != "</" || delimiter.end_byte() != caret {
        return None;
    }
    if in_unterminated_comment(root, buffer, delimiter.start_byte()) {
        return None;
    }
    let mut node = delimiter;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "ERROR" => {
                let mut previous = node.prev_sibling();
                while let Some(sibling) = previous {
                    if sibling.kind() == "start_tag"
                        && let Some(name) = name_text(sibling, buffer)
                        && !is_void(&name)
                    {
                        // Incomplete raw-text elements are also recovered here.
                        return (!is_raw(&name)).then(|| format!("{name}>"));
                    }
                    previous = sibling.prev_sibling();
                }
            }
            "element" => {
                let open = parent.child(0).filter(|node| node.kind() == "start_tag")?;
                if open.end_byte() > delimiter.start_byte() {
                    return None;
                }
                if let Some(close) = end_tag(parent)
                    && buffer
                        .slice(caret..close.start_byte())
                        .ok()
                        .is_some_and(|gap| {
                            gap.chunks()
                                .all(|part| part.chars().all(char::is_whitespace))
                        })
                {
                    return None;
                }
                let name = name_text(open, buffer)?;
                return (!is_void(&name)).then(|| format!("{name}>"));
            }
            "document" => break,
            _ => return None,
        }
        node = parent;
    }
    None
}

// The HTML scanner emits a comment node only once it sees the terminator.
// Look for an opener recovered as an error token before the queried tag.
fn in_unterminated_comment(root: Node<'_>, buffer: &Buffer, at: usize) -> bool {
    if !root.has_error() {
        return false;
    }
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        let mut cursor = node.walk();
        for child in node
            .children(&mut cursor)
            .take_while(|child| child.start_byte() < at)
        {
            let start = child.start_byte();
            if child.kind() == "<!"
                && buffer
                    .slice(start..start + 4)
                    .is_ok_and(|text| text.to_string() == "<!--")
            {
                return true;
            }
            if child.has_error() {
                pending.push(child);
            }
        }
    }
    false
}

fn end_tag(element: Node<'_>) -> Option<Node<'_>> {
    if !matches!(
        element.kind(),
        "element" | "script_element" | "style_element"
    ) {
        return None;
    }
    element
        .named_child(u32::try_from(element.named_child_count().checked_sub(1)?).ok()?)
        .filter(|node| node.kind() == "end_tag" && !node.has_error())
}

fn tag_name(tag: Node<'_>) -> Option<Node<'_>> {
    if tag.has_error() {
        return None;
    }
    let mut cursor = tag.walk();
    tag.named_children(&mut cursor)
        .find(|node| node.kind() == "tag_name")
}

fn name_text(tag: Node<'_>, buffer: &Buffer) -> Option<String> {
    Some(buffer.slice(tag_name(tag)?.byte_range()).ok()?.to_string())
}

fn is_raw(name: &str) -> bool {
    ["script", "style"]
        .iter()
        .any(|raw| name.eq_ignore_ascii_case(raw))
}

fn is_void(name: &str) -> bool {
    // Include the legacy void names recognized by the registered HTML grammar.
    [
        "area", "base", "basefont", "bgsound", "br", "col", "command", "embed", "frame", "hr",
        "image", "img", "input", "isindex", "keygen", "link", "menuitem", "meta", "nextid",
        "param", "source", "track", "wbr",
    ]
    .iter()
    .any(|void| name.eq_ignore_ascii_case(void))
}
