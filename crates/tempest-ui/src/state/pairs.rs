//! Text rules and per-caret ownership of automatically inserted delimiters.
use tempest_text::{
    AppliedTransaction, Buffer, EditCommand, Replacement, Selection, SelectionSet, Transaction,
    edit_transaction, replace_each,
};

#[derive(Default)]
pub struct Pairs {
    tracks: Vec<Track>,
}
struct Track {
    index: usize,
    expected: Selection,
    open: usize,
    close: usize,
}
pub fn closer(ch: char) -> Option<char> {
    Some(match ch {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '\'' | '"' | '`' => ch,
        _ => return None,
    })
}
fn next(buffer: &Buffer, byte: usize) -> Option<char> {
    buffer
        .slice(byte..buffer.len_bytes())
        .ok()?
        .chunks()
        .find_map(|chunk| chunk.chars().next())
}
fn may_pair(buffer: &Buffer, byte: usize, ch: char) -> bool {
    if next(buffer, byte)
        .is_some_and(|c| !c.is_whitespace() && !matches!(c, ')' | ']' | '}' | ',' | ';'))
    {
        return false;
    }
    if !matches!(ch, '\'' | '"' | '`') {
        return true;
    }
    let start = buffer.line_to_byte(buffer.byte_to_line(byte));
    let prefix = buffer.slice(start..byte).unwrap().to_string();
    if prefix
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        return false;
    }
    let mut quote = None;
    let mut escaped = false;
    for c in prefix.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if Some(c) == quote {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
        }
    }
    quote.is_none()
}
impl Pairs {
    pub fn clear(&mut self) {
        self.tracks.clear();
    }
    pub fn observe(&mut self, selections: &SelectionSet) {
        self.tracks
            .retain(|t| selections.selections.get(t.index) == Some(&t.expected));
    }
    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        for record in records {
            self.observe(&record.selections_before);
            for edit in &record.edits {
                self.tracks.retain_mut(|t| {
                    if edit.old_range.contains(&t.open) || edit.old_range.contains(&t.close) {
                        return false;
                    }
                    let shift = |byte: usize| {
                        if byte >= edit.old_range.end {
                            edit.new_range.end + byte - edit.old_range.end
                        } else {
                            byte
                        }
                    };
                    t.open = shift(t.open);
                    t.close = shift(t.close);
                    true
                });
            }
            self.tracks.retain_mut(|t| {
                let Some(selection) = record.selections_after.selections.get(t.index) else {
                    return false;
                };
                t.expected = *selection;
                true
            });
        }
    }
    fn tracked(&self, index: usize, selection: Selection) -> Option<&Track> {
        self.tracks.iter().rev().find(|t| {
            t.index == index
                && t.expected == selection
                && selection.is_empty()
                && t.close == selection.head
        })
    }
    pub fn typed(
        &mut self,
        buffer: &Buffer,
        selections: &SelectionSet,
        ch: char,
        brackets: bool,
        quotes: bool,
        surround: bool,
    ) -> Option<(Transaction, Vec<usize>)> {
        self.observe(selections);
        if closer(ch).is_none() && !matches!(ch, ')' | ']' | '}') {
            return None;
        }
        let close = closer(ch).filter(|_| {
            if matches!(ch, '\'' | '"' | '`') {
                quotes
            } else {
                brackets
            }
        });
        let mut added = Vec::new();
        let mut consumed = Vec::new();
        let mut wrapped = false;
        let replacements: Vec<_> = selections
            .selections
            .iter()
            .enumerate()
            .map(|(index, &s)| {
                if self.tracked(index, s).is_some() && next(buffer, s.head) == Some(ch) {
                    consumed.push(index);
                    return Replacement {
                        range: s.head..s.head + ch.len_utf8(),
                        text: ch.to_string(),
                        selection_in_text: Selection::caret(ch.len_utf8()),
                    };
                }
                if surround
                    && !s.is_empty()
                    && let Some(close) = closer(ch)
                {
                    wrapped = true;
                    let range = s.range();
                    let source = buffer.slice(range.clone()).unwrap().to_string();
                    return Replacement {
                        range: range.clone(),
                        text: format!("{ch}{source}{close}"),
                        selection_in_text: Selection {
                            anchor: 1 + s.anchor - range.start,
                            head: 1 + s.head - range.start,
                        },
                    };
                }
                let pair = s.is_empty() && close.is_some() && may_pair(buffer, s.head, ch);
                if pair {
                    added.push(s.head);
                }
                Replacement {
                    range: s.range(),
                    text: if pair {
                        format!("{ch}{}", close.unwrap())
                    } else {
                        ch.to_string()
                    },
                    selection_in_text: Selection::caret(ch.len_utf8()),
                }
            })
            .collect();
        if added.is_empty() && consumed.is_empty() && !wrapped {
            return None;
        }
        let mut tx = replace_each(buffer, selections, &replacements).ok()?;
        // Replacement coalescing and normalization can change selection indices.
        // Carry the surviving pair positions across the document transaction.
        let added: std::collections::HashSet<_> = added.into_iter().collect();
        let pair_text = close.map(|close| format!("{ch}{close}"));
        let mut positions = Vec::new();
        let mut delta = 0isize;
        for change in &tx.changes {
            if added.contains(&change.range.start) && pair_text.as_deref() == Some(change.text()) {
                positions.push(change.range.start.checked_add_signed(delta)? + ch.len_utf8());
            }
            delta += change.text().len() as isize - change.range.len() as isize;
        }
        // Type-over changes selections only; it must not dirty the document.
        tx.changes.retain(|c| {
            !buffer
                .slice(c.range.clone())
                .is_ok_and(|s| s.chunks().flat_map(str::bytes).eq(c.text().bytes()))
        });
        self.tracks
            .retain(|t| !consumed.contains(&t.index) || t.close != t.expected.head);
        Some((tx, positions))
    }
    pub fn inserted(&mut self, selections: &SelectionSet, positions: Vec<usize>) {
        let positions: std::collections::HashSet<_> = positions.into_iter().collect();
        for (index, &expected) in selections.selections.iter().enumerate() {
            if !expected.is_empty() || !positions.contains(&expected.head) {
                continue;
            }
            self.tracks.push(Track {
                index,
                expected,
                open: expected.head - 1,
                close: expected.head,
            });
        }
    }
    pub fn backspace(&mut self, buffer: &Buffer, selections: &SelectionSet) -> Option<Transaction> {
        self.observe(selections);
        if !selections
            .selections
            .iter()
            .enumerate()
            .any(|(i, &s)| self.tracked(i, s).is_some_and(|t| t.open + 1 == t.close))
        {
            return None;
        }
        let replacements: Vec<_> = selections
            .selections
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                let range = if let Some(t) = self.tracked(i, s).filter(|t| t.open + 1 == t.close) {
                    t.open..t.close + 1
                } else {
                    edit_transaction(buffer, s, EditCommand::Backspace)
                        .unwrap()
                        .changes
                        .first()
                        .map(|c| c.range.clone())
                        .unwrap_or(s.range())
                };
                Replacement {
                    range,
                    text: String::new(),
                    selection_in_text: Selection::caret(0),
                }
            })
            .collect();
        replace_each(buffer, selections, &replacements).ok()
    }
    pub fn tab(
        &mut self,
        buffer: &Buffer,
        selections: &SelectionSet,
        size: usize,
        spaces: bool,
    ) -> Option<Transaction> {
        self.observe(selections);
        let skipped: Vec<_> = selections
            .selections
            .iter()
            .enumerate()
            .filter_map(|(i, &s)| self.tracked(i, s).map(|_| i))
            .collect();
        if skipped.is_empty() {
            return None;
        }
        let remaining: Vec<_> = selections
            .selections
            .iter()
            .enumerate()
            .filter_map(|(i, &s)| (!skipped.contains(&i)).then_some((i, s)))
            .collect();
        let mut after = selections.clone();
        let changes = if remaining.is_empty() {
            Vec::new()
        } else {
            let subset = SelectionSet {
                selections: remaining.iter().map(|(_, s)| *s).collect(),
            };
            let tx = tempest_text::lines::indent_transaction(buffer, &subset, size, spaces, false)
                .ok()?;
            for ((index, _), selection) in remaining.iter().zip(tx.selections_after.selections) {
                after.selections[*index] = selection;
            }
            tx.changes
        };
        for index in &skipped {
            let head = selections.selections[*index].head;
            let delta: isize = changes
                .iter()
                .filter(|c| c.range.end <= head)
                .map(|c| c.text().len() as isize - c.range.len() as isize)
                .sum();
            after.selections[*index] = Selection::caret(head.checked_add_signed(delta)? + 1);
        }
        self.tracks
            .retain(|t| !skipped.contains(&t.index) || t.close != t.expected.head);
        after.normalize();
        Some(Transaction::new(changes, selections.clone(), after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesced_insertions_keep_pairs_at_the_surviving_carets() {
        let mut buffer = Buffer::new("\n\n");
        let mut selections = SelectionSet {
            selections: vec![
                Selection::caret(2),
                Selection::caret(0),
                Selection::caret(2),
            ],
        };
        let mut pairs = Pairs::default();
        let (tx, added) = pairs
            .typed(&buffer, &selections, '(', true, true, true)
            .unwrap();
        tx.apply(&mut buffer, &mut selections).unwrap();
        pairs.inserted(&selections, added);
        assert_eq!(buffer.to_string(), "()\n\n()");
        assert_eq!(
            selections.selections,
            vec![Selection::caret(5), Selection::caret(1)]
        );
        let (tx, _) = pairs
            .typed(&buffer, &selections, ')', true, true, true)
            .unwrap();
        assert!(tx.changes.is_empty());
        tx.apply(&mut buffer, &mut selections).unwrap();
        assert_eq!(
            selections.selections,
            vec![Selection::caret(6), Selection::caret(2)]
        );
    }
}
