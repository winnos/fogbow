//! Clipboard text rules, independent of the platform clipboard.
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;
use tempest_text::{
    Buffer, Change, Replacement, Selection, SelectionSet, TextError, Transaction, replace_each,
};

#[derive(Serialize, Deserialize)]
struct LineMetadata {
    tempest_lines: usize,
    text: String,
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
            tempest_lines: physical_lines,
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
        let tx = tempest_text::edit_selections(
            buffer,
            selections,
            tempest_text::EditCommand::Insert(""),
        )?;
        Ok((text, None, tx))
    }
}

pub fn paste(
    buffer: &Buffer,
    selections: &SelectionSet,
    text: &str,
    metadata: Option<&str>,
) -> Result<Transaction, TextError> {
    let text = Buffer::new(text).to_string();
    let linewise = metadata
        .and_then(|m| serde_json::from_str::<LineMetadata>(m).ok())
        .filter(|m| {
            m.text == text
                && m.tempest_lines == text.split_inclusive('\n').count()
                && text.ends_with('\n')
        });
    if let Some(linewise) = linewise {
        let lines: Vec<_> = text.split_inclusive('\n').collect();
        let distribute = linewise.tempest_lines == selections.selections.len();
        let changes = selections
            .in_document_order()
            .enumerate()
            .map(|(order, (_, s))| {
                let start = buffer.line_to_byte(buffer.byte_to_line(s.head));
                Change::new(start..start, if distribute { lines[order] } else { &text })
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
        for (order, (index, selection)) in selections.in_document_order().enumerate() {
            let text = if distribute { lines[order] } else { &text };
            replacements[index] = Replacement {
                range: selection.range(),
                text: text.into(),
                selection_in_text: Selection::caret(text.len()),
            };
        }
        replace_each(buffer, selections, &replacements)
    }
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
