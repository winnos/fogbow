//! Enter and closing-delimiter indentation use bounded text rules.
use super::{brackets::SCAN_LIMIT, documents::Indentation, pairs::closer};
use tempest_text::{Buffer, Replacement, Selection, SelectionSet, Transaction, replace_each};

pub(super) fn leading(buffer: &Buffer, row: usize) -> String {
    buffer
        .line(row)
        .unwrap()
        .to_string()
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .collect()
}

pub(crate) fn newline_unit(indentation: &Indentation) -> String {
    if indentation.insert_spaces {
        " ".repeat(indentation.size)
    } else {
        "\t".into()
    }
}

pub(super) fn opening_delimiter(last: Option<char>) -> Option<char> {
    last.filter(|c| matches!(c, '(' | '[' | '{'))
}

pub fn newline(
    buffer: &Buffer,
    selections: &SelectionSet,
    indentation: &Indentation,
) -> Option<Transaction> {
    let unit = newline_unit(indentation);
    let replacements: Vec<_> = selections
        .selections
        .iter()
        .map(|s| {
            let range = s.range();
            let row = buffer.byte_to_line(range.start);
            let indent = leading(buffer, row);
            let prefix = buffer
                .slice(buffer.line_to_byte(row)..range.start)
                .unwrap()
                .to_string();
            let open = opening_delimiter(prefix.trim_end().chars().next_back());
            let extra = if open.is_some() { unit.as_str() } else { "" };
            let mut text = format!("\n{indent}{extra}");
            let caret = text.len();
            if open.is_some_and(|open| {
                buffer
                    .slice(range.end..buffer.len_bytes())
                    .unwrap()
                    .chunks()
                    .find_map(|s| s.chars().next())
                    == closer(open)
            }) {
                text.push('\n');
                text.push_str(&indent);
            }
            Replacement {
                range,
                text,
                selection_in_text: Selection::caret(caret),
            }
        })
        .collect();
    replace_each(buffer, selections, &replacements).ok()
}
fn opener_row(buffer: &Buffer, byte: usize, close: char) -> Option<usize> {
    let mut start = byte.saturating_sub(SCAN_LIMIT);
    while !buffer.is_char_boundary(start) {
        start += 1;
    }
    let text = buffer.slice(start..byte).ok()?.to_string();
    let mut stack = vec![close];
    for (offset, ch) in text.char_indices().rev() {
        if matches!(ch, ')' | ']' | '}') {
            stack.push(ch);
        } else if matches!(ch, '(' | '[' | '{') {
            if stack.pop() != closer(ch) {
                return None;
            }
            if stack.is_empty() {
                return Some(buffer.byte_to_line(start + offset));
            }
        }
    }
    None
}
/// Adjust only whitespace before a newly typed closer, retaining type-over.
pub fn closing(
    buffer: &Buffer,
    selections: &SelectionSet,
    ch: char,
    base: Transaction,
) -> Transaction {
    if !matches!(ch, ')' | ']' | '}') {
        return base;
    }
    let typed = ch.to_string();
    let mut adjusted = false;
    let replacements: Vec<_> = selections
        .selections
        .iter()
        .map(|s| {
            let mut range = s.range();
            let row_start = buffer.line_to_byte(buffer.byte_to_line(range.start));
            let prefix = buffer.slice(row_start..range.start).unwrap().to_string();
            let skip = s.is_empty()
                && !base
                    .changes
                    .iter()
                    .any(|c| c.range.start == s.head && c.text() == typed);
            if skip {
                range.end += 1;
            }
            let row_end = buffer.line_to_byte(buffer.byte_to_line(range.end) + 1);
            let blank_suffix = buffer
                .slice(range.end..row_end)
                .is_ok_and(|s| s.chunks().flat_map(str::chars).all(char::is_whitespace));
            let indent = if s.is_empty()
                && blank_suffix
                && prefix.chars().all(|c| matches!(c, ' ' | '\t'))
            {
                opener_row(buffer, s.head, ch).map(|row| leading(buffer, row))
            } else {
                None
            };
            let text = if let Some(indent) = indent {
                adjusted |= prefix != indent;
                range.start = row_start;
                format!("{indent}{ch}")
            } else {
                typed.clone()
            };
            let caret = text.len();
            Replacement {
                range,
                text,
                selection_in_text: Selection::caret(caret),
            }
        })
        .collect();
    if !adjusted {
        return base;
    }
    let Some(mut tx) = replace_each(buffer, selections, &replacements).ok() else {
        return base;
    };
    tx.changes.retain(|c| {
        !buffer
            .slice(c.range.clone())
            .is_ok_and(|s| s.chunks().flat_map(str::bytes).eq(c.text().bytes()))
    });
    tx
}
