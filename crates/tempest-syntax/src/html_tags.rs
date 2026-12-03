//! Structural HTML tag assists. Offsets refer to the supplied tree's buffer.
use std::ops::Range;
use tempest_text::{AppliedTransaction, Buffer};
use tree_sitter::Node;

use crate::{SyntaxState, TreeSnapshot, language_for_path};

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
    let tag = completed_start_tag(root, caret)?;
    let name = name_text(tag, buffer)?;
    if is_void(&name)
        || tag.parent().and_then(end_tag).is_some()
        || in_unterminated_comment(root, buffer, tag.start_byte())
    {
        return None;
    }
    Some(format!("</{name}>"))
}

fn completed_start_tag(root: Node<'_>, caret: usize) -> Option<Node<'_>> {
    let delimiter = root.descendant_for_byte_range(caret.checked_sub(1)?, caret)?;
    let tag = delimiter.parent()?;
    if delimiter.kind() != ">" || tag.kind() != "start_tag" || tag.has_error() {
        return None;
    }
    Some(tag)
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

pub(crate) fn is_void(name: &str) -> bool {
    // Include the legacy void names recognized by the registered HTML grammar.
    [
        "area", "base", "basefont", "bgsound", "br", "col", "command", "embed", "frame", "hr",
        "image", "img", "input", "isindex", "keygen", "link", "menuitem", "meta", "nextid",
        "param", "source", "track", "wbr",
    ]
    .iter()
    .any(|void| name.eq_ignore_ascii_case(void))
}

pub const TAG_WINDOW_BYTES: usize = 32 * 1024;

/// Map every affected span through the remaining edits. Keep deletion seams
/// and merge the portions overlapped by a later replacement into that edit.
pub fn edited_ranges<'a>(
    records: impl IntoIterator<Item = &'a AppliedTransaction>,
) -> Option<Vec<Range<usize>>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut changed = 0;
    for edit in records.into_iter().flat_map(|record| &record.edits) {
        changed += edit.old_range.len().max(edit.new_range.len());
        if ranges.len() == 64 || changed > TAG_WINDOW_BYTES {
            return None;
        }
        let old = &edit.old_range;
        let new = &edit.new_range;
        let shift = |byte| new.end + (byte - old.end);
        for range in &mut ranges {
            if range.end <= old.start {
                continue;
            }
            if range.start >= old.end {
                *range = shift(range.start)..shift(range.end);
            } else {
                range.start = range.start.min(new.start);
                range.end = if range.end > old.end {
                    shift(range.end)
                } else {
                    new.end
                };
            }
        }
        ranges.push(new.clone());
    }
    Some(ranges)
}

/// Record on the syntax worker whether unchanged subtrees can be reused as
/// context. In particular, a stray end tag is a regular grammar node, so
/// `has_error` alone cannot prove that a distant close won't match.
pub fn prepare_tag_context(tree: &TreeSnapshot, buffer: &Buffer) {
    if buffer.len_bytes() > TAG_WINDOW_BYTES
        && let Some(cache) = &tree.2
    {
        cache.get_or_init(|| stable_shape(tree.0.root_node(), buffer, None, true));
    }
}

fn stable_shape(root: Node<'_>, buffer: &Buffer, open: Option<Node<'_>>, eof: bool) -> bool {
    if root.has_error() {
        return false;
    }
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let kind = node.kind();
        // The scanner has a 1024-byte serialized tag stack. Bound both
        // halves of the combined context, even for names stored verbatim.
        if cursor.depth() > 12 || kind == "erroneous_end_tag" {
            return false;
        }
        if matches!(kind, "start_tag" | "self_closing_tag")
            && !tag_name(node).is_some_and(|name| name.byte_range().len() <= 32)
        {
            return false;
        }
        if kind == "element"
            && let Some(start) = node.child(0).filter(|child| child.kind() == "start_tag")
            && Some(node) != open
            && end_tag(node).is_none()
            && !name_text(start, buffer).is_some_and(|name| {
                is_void(&name)
                    || (eof && node.end_byte() == root.end_byte() && is_document_tag(&name))
            })
        {
            // Cutting at an implicit close can change which tag triggers it.
            return false;
        }

        if matches!(
            kind,
            "document" | "element" | "script_element" | "style_element"
        ) && cursor.goto_first_child()
        {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return true;
            }
        }
    }
}

/// A bounded parse for a stale published HTML tree. The outer `None` asks
/// the caller to use the exact full parse.
pub fn after_opening_tag_near(
    context: &TreeSnapshot,
    buffer: &Buffer,
    caret: usize,
    edits: &[Range<usize>],
    budget: usize,
) -> Option<Option<String>> {
    let touched =
        edits.iter().map(|edit| edit.start).min()?..edits.iter().map(|edit| edit.end).max()?;
    if touched.len() > budget
        || caret <= touched.start
        || caret > touched.end
        || touched.end > buffer.len_bytes()
    {
        return None;
    }
    let root = context.0.root_node();
    let at = root.descendant_for_byte_range(caret.checked_sub(1)?, caret)?;
    let mut ancestor = Some(at);
    while let Some(node) = ancestor {
        let delimiter = match node.kind() {
            "comment" => "-->",
            "raw_text"
                if node.parent().is_some_and(|parent| {
                    matches!(parent.kind(), "script_element" | "style_element")
                }) =>
            {
                "</"
            }
            _ => {
                ancestor = node.parent();
                continue;
            }
        };
        return (node.start_byte() < touched.start
            && touched.end < node.end_byte()
            && !root.has_error()
            && no_edited_delimiter(buffer, edits, delimiter))
        .then_some(None);
    }

    if root.has_error()
        && recovered_comment_before(root, buffer, touched.start)
        && no_edited_delimiter(buffer, edits, "-->")
    {
        return Some(None);
    }
    if context.2.as_ref()?.get() != Some(&true) {
        return None;
    }

    let mut parent = at;
    let parent_name = loop {
        match parent.kind() {
            "document" => break None,
            "element" => {
                let open = parent.child(0)?;
                let close = end_tag(parent);
                let end = close.map_or(parent.end_byte(), |close| close.start_byte());
                if open.kind() == "start_tag"
                    && open.end_byte() <= touched.start
                    && touched.end <= end
                {
                    if open.has_changes() || close.is_some_and(|close| close.has_changes()) {
                        return None;
                    }
                    let name = name_text(open, buffer)?;
                    if restricts_children(&name) || !name.is_ascii() {
                        return None;
                    }
                    if let Some(close) = close {
                        if !name.eq_ignore_ascii_case(&name_text(close, buffer)?) {
                            return None;
                        }
                    } else if parent.end_byte() != root.end_byte() {
                        return None;
                    }
                    break close.map(|_| name);
                }
            }
            "script_element" | "style_element" => return None,
            _ => {}
        }
        parent = parent.parent()?;
    };
    const OPEN: &str = "<gt-window>";
    const CLOSE: &str = "</gt-window>";
    let window = child_window(
        parent,
        buffer,
        touched,
        budget.checked_sub(OPEN.len() + CLOSE.len())?,
    )?;
    let local_caret = caret.checked_sub(window.start)? + OPEN.len();
    // A standalone unclosed ordinary element is an ERROR at EOF. A
    // synthetic parent gives it the same implicit close as a real parent
    // without supplying an explicit partner for the typed tag.
    let mut text = String::from(OPEN);
    text.push_str(&buffer.slice(window.clone()).ok()?.to_string());
    let local_end = text.len();
    text.push_str(CLOSE);
    let buffer = Buffer::new(&text);
    let tree = SyntaxState::new(language_for_path("window.html")?, &buffer)
        .ok()?
        .snapshot();
    let root = tree.0.root_node();
    let wrapper = root.named_child(0)?;
    if root.named_child_count() != 1 || end_tag(wrapper)?.start_byte() != local_end {
        return None;
    }
    let tag = completed_start_tag(root, local_caret);
    let candidate = tag
        .and_then(|tag| tag.parent())
        .filter(|node| node.kind() == "element" && *node != wrapper && end_tag(*node).is_none());
    if !stable_shape(root, &buffer, candidate, false) {
        return None;
    }
    let Some(tag) = tag else {
        return Some(None);
    };
    let name = name_text(tag, &buffer)?;
    if !name.is_ascii()
        || is_document_tag(&name)
        || is_raw(&name)
        || name.eq_ignore_ascii_case("gt-window")
    {
        return None;
    }
    let Some(close) = after_opening_tag(&tree, &buffer, local_caret) else {
        return Some(None);
    };
    let candidate = candidate?;
    if candidate.end_byte() < local_end {
        return Some(Some(close));
    }
    // The discarded suffix could interact with a restricting tag.
    if restricts_children(&name) {
        return None;
    }
    // Within the guarded suffix, every child closes independently. The
    // first close that can take the candidate is the parent's own end tag.
    if parent_name.is_some_and(|parent| parent.eq_ignore_ascii_case(&name)) {
        return Some(None);
    }
    Some(Some(close))
}

fn recovered_comment_before(mut node: Node<'_>, buffer: &Buffer, at: usize) -> bool {
    // Require the opener to be the first recovery. A preceding broken
    // attribute or start tag can otherwise swallow the apparent comment.
    while !node.is_error() {
        let mut cursor = node.walk();
        let Some(first_error) = node
            .children(&mut cursor)
            .take_while(|child| child.start_byte() < at)
            .find(Node::has_error)
        else {
            return false;
        };
        node = first_error;
    }
    let start = node.start_byte();
    node.child(0).is_some_and(|child| child.kind() == "<!")
        && start + 4 <= at
        && buffer
            .slice(start..start + 4)
            .is_ok_and(|text| text.to_string() == "<!--")
}

fn no_edited_delimiter(buffer: &Buffer, edits: &[Range<usize>], delimiter: &str) -> bool {
    edits.iter().all(|edit| {
        let mut start = edit.start.saturating_sub(8);
        let mut end = (edit.end + 8).min(buffer.len_bytes());
        while !buffer.is_char_boundary(start) {
            start -= 1;
        }
        while !buffer.is_char_boundary(end) {
            end += 1;
        }
        buffer
            .slice(start..end)
            .is_ok_and(|text| !text.to_string().contains(delimiter))
            && (delimiter != "</"
                || buffer.chunks(edit.end..end).is_ok_and(|mut suffix| {
                    // A run of overlapping partial raw-text sentinels can
                    // carry the scanner's state farther than the edit.
                    suffix.any(|chunk| {
                        chunk.bytes().any(|byte| {
                            byte.is_ascii() && !b"</SCRIPTYLE".contains(&byte.to_ascii_uppercase())
                        })
                    })
                }))
    })
}

fn child_window(
    parent: Node<'_>,
    buffer: &Buffer,
    touched: Range<usize>,
    budget: usize,
) -> Option<Range<usize>> {
    let content = |node: Node<'_>| !matches!(node.kind(), "start_tag" | "end_tag");
    let mut left = parent.walk();
    if left
        .goto_first_child_for_byte(touched.start.saturating_sub(1))
        .is_none()
    {
        return Some(touched);
    }
    match left.node().kind() {
        "start_tag" => {
            left.goto_next_sibling();
        }
        "end_tag" => {
            left.goto_previous_sibling();
        }
        _ => {}
    }
    let node = left.node();
    if !content(node) {
        return Some(touched);
    }

    let mut window = touched.clone();
    window.start = window.start.min(node.start_byte());
    window.end = window.end.max(node.end_byte());
    if window.len() > budget {
        if node.kind() != "text"
            || node.start_byte() > touched.start
            || touched.end > node.end_byte()
        {
            return None;
        }
        let start = buffer.line_to_byte(buffer.byte_to_line(touched.start));
        let end = buffer.line_to_byte(buffer.byte_to_line(touched.end) + 1);
        let cut = start.max(node.start_byte())..end.min(node.end_byte());
        return (cut.len() <= budget).then_some(cut);
    }

    let mut right = left.clone();
    let mut after = right.goto_next_sibling() && content(right.node());
    while after && right.node().start_byte() <= touched.end {
        window.end = window.end.max(right.node().end_byte());
        if window.len() > budget {
            return None;
        }
        after = right.goto_next_sibling() && content(right.node());
    }

    let mut before = left.goto_previous_sibling() && content(left.node());
    while before || after {
        if before {
            let start = left.node().start_byte();
            before = window.end - start <= budget;
            if before {
                window.start = start;
                before = left.goto_previous_sibling() && content(left.node());
            }
        }
        if after {
            let end = right.node().end_byte();
            after = end - window.start <= budget;
            if after {
                window.end = end;
                after = right.goto_next_sibling() && content(right.node());
            }
        }
    }
    Some(window)
}

fn is_document_tag(name: &str) -> bool {
    ["html", "head", "body"]
        .iter()
        .any(|tag| name.eq_ignore_ascii_case(tag))
}

fn restricts_children(name: &str) -> bool {
    [
        "li", "dt", "dd", "p", "colgroup", "rb", "rt", "rp", "optgroup", "tr", "td", "th",
    ]
    .iter()
    .any(|tag| name.eq_ignore_ascii_case(tag))
}
