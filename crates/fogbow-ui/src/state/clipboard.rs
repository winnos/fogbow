//! Clipboard text rules, independent of the platform clipboard.
use super::smart_paste::{Landing, PasteAdjustment};
use fogbow_text::{
    Buffer, Change, Replacement, Selection, SelectionSet, TextError, Transaction, replace_each,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::ops::RangeInclusive;

#[derive(Serialize, Deserialize)]
#[serde(try_from = "LineMetadataKeys")]
pub(super) struct LineMetadata {
    pub(super) fogbow_lines: usize,
    pub(super) text: String,
}

#[derive(Deserialize)]
struct LineMetadataKeys {
    #[serde(default, deserialize_with = "present_line_count")]
    fogbow_lines: Option<serde_json::Value>,
    #[serde(rename = "tempest_lines")] // Clipboard key under the former name.
    legacy_lines: Option<serde_json::Value>,
    text: String,
}

fn present_line_count<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

impl TryFrom<LineMetadataKeys> for LineMetadata {
    type Error = serde_json::Error;

    fn try_from(keys: LineMetadataKeys) -> Result<Self, Self::Error> {
        let count = keys.fogbow_lines.or(keys.legacy_lines).ok_or_else(|| {
            <serde_json::Error as serde::de::Error>::missing_field("fogbow_lines")
        })?;
        Ok(Self {
            fogbow_lines: usize::deserialize(count)?,
            text: keys.text,
        })
    }
}

pub fn copy(
    buffer: &Buffer,
    selections: &SelectionSet,
) -> Result<(String, Option<String>, Transaction), TextError> {
    copy_with(buffer, selections, None)
}

pub(crate) fn copy_with(
    buffer: &Buffer,
    selections: &SelectionSet,
    unit: Option<&dyn Fn(usize) -> RangeInclusive<usize>>,
) -> Result<(String, Option<String>, Transaction), TextError> {
    if selections.selections.iter().all(|s| s.is_empty()) {
        let rows: std::collections::BTreeSet<_> = selections
            .selections
            .iter()
            .map(|s| {
                let row = buffer.byte_to_line(s.head);
                let unit = unit.map_or(row..=row, |unit| unit(row));
                (*unit.start(), *unit.end())
            })
            .collect();
        let mut text = String::new();
        let mut changes: Vec<Change> = Vec::new();
        let mut physical_lines = 0;
        for (first, last) in rows {
            physical_lines += last - first + 1;
            let start = buffer.line_to_byte(first);
            let end = buffer.line_to_byte(last + 1);
            let line = buffer.slice(start..end)?.to_string();
            text.push_str(&line);
            if !line.ends_with('\n') {
                text.push('\n');
            }
            if start != end {
                if let Some(previous) = changes.last_mut()
                    && previous.range.end == start
                {
                    previous.range.end = end;
                } else {
                    changes.push(Change::new(start..end, ""));
                }
                if end == buffer.len_bytes() && !line.ends_with('\n') {
                    let block = changes.last_mut().unwrap();
                    block.range.start = block.range.start.saturating_sub(1);
                }
            }
        }
        let metadata = serde_json::to_string(&LineMetadata {
            fogbow_lines: physical_lines,
            text: text.clone(),
        })
        .unwrap();
        let tx = mapped_transaction(buffer, selections, changes)?;
        Ok((text, Some(metadata), tx))
    } else {
        let text = selections
            .in_document_order()
            .filter(|(_, s)| !s.is_empty())
            .map(|(_, s)| buffer.slice(s.range()).map(|s| s.to_string()))
            .collect::<Result<Vec<_>, _>>()?
            .join("\n");
        let tx =
            fogbow_text::edit_selections(buffer, selections, fogbow_text::EditCommand::Insert(""))?;
        Ok((text, None, tx))
    }
}

pub fn paste(
    buffer: &Buffer,
    selections: &SelectionSet,
    text: &str,
    metadata: Option<&str>,
) -> Result<Transaction, TextError> {
    paste_with(buffer, selections, text, metadata, None)
}

pub(crate) type PasteAdjuster<'a> =
    dyn for<'text> Fn(Landing, &'text str) -> PasteAdjustment<'text> + 'a;

pub(crate) fn paste_with(
    buffer: &Buffer,
    selections: &SelectionSet,
    text: &str,
    metadata: Option<&str>,
    adjust: Option<&PasteAdjuster<'_>>,
) -> Result<Transaction, TextError> {
    let text = Buffer::new(text).to_string();
    let adjusted = |at, linewise, text| {
        adjust.map_or(
            PasteAdjustment {
                text: Cow::Borrowed(text),
                blank_indent: None,
            },
            |adjust| adjust(Landing { at, linewise }, text),
        )
    };
    let linewise = metadata
        .and_then(|m| serde_json::from_str::<LineMetadata>(m).ok())
        .filter(|m| {
            m.text == text
                && m.fogbow_lines == text.split_inclusive('\n').count()
                && text.ends_with('\n')
        });
    if let Some(linewise) = linewise {
        let lines: Vec<_> = text.split_inclusive('\n').collect();
        let distribute = linewise.fogbow_lines == selections.selections.len();
        let changes = selections
            .in_document_order()
            .enumerate()
            .map(|(order, (_, s))| {
                let start = buffer.line_to_byte(buffer.byte_to_line(s.head));
                let text = if distribute { lines[order] } else { &text };
                Change::new(start..start, adjusted(start, true, text).text)
            })
            .collect();
        mapped_transaction(buffer, selections, changes)
    } else {
        let lines: Vec<_> = text.split_terminator('\n').collect();
        let distribute =
            selections.selections.len() > 1 && lines.len() == selections.selections.len();
        let mut replacements = vec![
            Replacement {
                range: 0..0,
                text: String::new(),
                selection_in_text: Selection::caret(0)
            };
            selections.selections.len()
        ];
        let mut ordered = selections.in_document_order().enumerate().peekable();
        let mut replaced_blank_indent = false;
        let mut previous_end = 0;
        while let Some((order, (index, selection))) = ordered.next() {
            let text = if distribute { lines[order] } else { &text };
            let mut range = selection.range();
            let PasteAdjustment { text, blank_indent } = adjusted(range.start, false, text);
            let mut text = text.into_owned();
            let caret = text.len();
            if let Some(indent) = blank_indent {
                // Partition the row's whitespace among the pastes in document order.
                let next = ordered.peek().map(|(_, (_, next))| next.range().start);
                range.start = indent.start.max(previous_end).min(range.start);
                range.end = range
                    .end
                    .max(next.map_or(indent.end, |at| at.min(indent.end)));
                if next.is_some_and(|at| at <= indent.end) && !text.ends_with('\n') {
                    text.push('\n');
                }
                replaced_blank_indent = true;
            }
            previous_end = range.end;
            replacements[index] = Replacement {
                range,
                selection_in_text: Selection::caret(caret),
                text,
            };
        }
        if replaced_blank_indent {
            replace_blank_indents(buffer, selections, &replacements)
        } else {
            replace_each(buffer, selections, &replacements)
        }
    }
}

fn replace_blank_indents(
    buffer: &Buffer,
    selections: &SelectionSet,
    replacements: &[Replacement],
) -> Result<Transaction, TextError> {
    // A caret at the end of the indent can produce an insertion touching the
    // previous replacement. Keep both changes so each caret pastes its block.
    let mut after = selections.clone();
    let mut changes = Vec::with_capacity(replacements.len());
    let (mut old_cursor, mut new_cursor) = (0, 0);
    for (index, selection) in selections.in_document_order() {
        let replacement = &replacements[index];
        buffer.slice(selection.range())?;
        buffer.slice(replacement.range.clone())?;
        if replacement.range.start < old_cursor {
            return replace_each(buffer, selections, replacements);
        }
        let change = Change::new(replacement.range.clone(), &replacement.text);
        let start = new_cursor + (change.range.start - old_cursor);
        let separator_len = replacement.text.len() - replacement.selection_in_text.head;
        old_cursor = change.range.end;
        new_cursor = start + change.text().len();
        after.selections[index] = Selection::caret(new_cursor - separator_len);
        if !change.range.is_empty() || !change.text().is_empty() {
            changes.push(change);
        }
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

fn mapped_transaction(
    buffer: &Buffer,
    selections: &SelectionSet,
    changes: Vec<Change>,
) -> Result<Transaction, TextError> {
    let mut after = selections.clone();
    for selection in &mut after.selections {
        for byte in [&mut selection.anchor, &mut selection.head] {
            buffer.slice(*byte..*byte)?;
            let original = *byte;
            let mut delta = 0isize;
            for change in &changes {
                if original < change.range.start {
                    break;
                }
                if original < change.range.end {
                    *byte = (change.range.start as isize + delta) as usize;
                    break;
                }
                delta += change.text().len() as isize - change.range.len() as isize;
                *byte = (original as isize + delta) as usize;
            }
        }
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{documents::Indentation, smart_paste};

    fn pasted(text: &str, metadata: Option<&str>, smart: bool) -> String {
        let mut buffer = Buffer::new("  first\n    second\n");
        let mut selections = SelectionSet {
            selections: vec![Selection::caret(12), Selection::caret(2)],
        };
        let style = Indentation {
            size: 4,
            tab_width: 4,
            insert_spaces: true,
        };
        let blank_search = smart_paste::BlankLineSearch::default();
        let adjust: &PasteAdjuster<'_> = &|landing, text| {
            smart_paste::adjust_with_search(
                &buffer,
                landing,
                text,
                &style,
                smart_paste::MAX_INDENT_GROWTH,
                &blank_search,
            )
        };
        let tx = paste_with(
            &buffer,
            &selections,
            text,
            metadata,
            smart.then_some(adjust),
        )
        .unwrap();
        tx.apply(&mut buffer, &mut selections).unwrap();
        buffer.to_string()
    }

    fn assert_text(actual: String, expected: &str) {
        assert!(
            actual == expected,
            "unexpected text after clipboard transaction"
        );
    }

    #[test]
    fn paste_with_adjusts_each_caret_against_its_own_line() {
        assert_text(
            pasted("one\r\n  two\r\n    three", None, true),
            "  one\n  two\n    threefirst\n    one\n    two\n      threesecond\n",
        );
    }

    #[test]
    fn distributed_lines_stay_verbatim_and_linewise_distribution_is_adjusted() {
        assert_text(
            pasted(" one\n\ttwo", None, true),
            "   onefirst\n    \ttwosecond\n",
        );
        let (text, metadata, _) = copy(
            &Buffer::new(" one\n\t two\n"),
            &SelectionSet {
                selections: vec![Selection::caret(0), Selection::caret(5)],
            },
        )
        .unwrap();
        assert_text(
            pasted(&text, metadata.as_deref(), true),
            "  one\n  first\n    two\n    second\n",
        );
    }

    #[test]
    fn paste_without_an_adjuster_is_verbatim() {
        assert_text(
            pasted("one\n  two\n    three", None, false),
            "  one\n  two\n    threefirst\n    one\n  two\n    threesecond\n",
        );
    }
}
