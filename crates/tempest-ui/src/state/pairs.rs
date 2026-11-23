//! Text rules and per-caret ownership of automatically inserted delimiters.
use tempest_text::{
    AppliedTransaction, Buffer, EditCommand, Replacement, Selection, SelectionSet, Transaction,
    edit_transaction, replace_each,
};

#[derive(Default)]
pub struct Pairs {
    tracks: Vec<Vec<Track>>,
}
struct Track {
    index: usize,
    expected: Selection,
    open: usize,
    close: usize,
}
struct EditMap {
    old: std::ops::Range<usize>,
    shift: isize,
    collapsed: usize,
}
fn map_position(edits: &[EditMap], byte: usize) -> (usize, bool) {
    let index = edits.partition_point(|edit| {
        #[cfg(test)]
        TRACK_EDIT_CHECKS.with(|checks| checks.set(checks.get() + 1));
        edit.old.end <= byte
    });
    if let Some(edit) = edits.get(index) {
        #[cfg(test)]
        TRACK_EDIT_CHECKS.with(|checks| checks.set(checks.get() + 1));
        if edit.old.contains(&byte) {
            return (edit.collapsed, true);
        }
    }
    let shift = index.checked_sub(1).map_or(0, |index| edits[index].shift);
    (byte.checked_add_signed(shift).unwrap(), false)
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
    fn retain(&mut self, mut keep: impl FnMut(&mut Track) -> bool) {
        for tracks in &mut self.tracks {
            tracks.retain_mut(|track| {
                #[cfg(test)]
                TRACK_EDIT_CHECKS.with(|checks| checks.set(checks.get() + 1));
                keep(track)
            });
        }
    }
    pub fn observe(&mut self, selections: &SelectionSet) {
        self.retain(|t| selections.selections.get(t.index) == Some(&t.expected));
    }
    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        if self.tracks.iter().all(Vec::is_empty) {
            return;
        }
        for record in records {
            self.observe(&record.selections_before);
            // Applied edits use sequential coordinates. Index their original
            // ranges once so each track needs only bounded boundary lookups.
            let mut delta = 0isize;
            let mut edits = Vec::with_capacity(record.edits.len());
            for edit in &record.edits {
                let old = edit.old_range.start.checked_add_signed(-delta).unwrap()
                    ..edit.old_range.end.checked_add_signed(-delta).unwrap();
                delta += edit.new_range.len() as isize - edit.old_range.len() as isize;
                edits.push(EditMap {
                    old,
                    shift: delta,
                    collapsed: edit.new_range.start,
                });
            }
            // A deletion can collapse a selection onto the next adjacent edit.
            // Compute those destinations backwards, after their successors.
            for index in (0..edits.len()).rev() {
                if record.edits[index].new_range.is_empty() {
                    edits[index].collapsed = map_position(&edits, edits[index].old.end).0;
                }
            }
            self.retain(|t| {
                let (open, removed_open) = map_position(&edits, t.open);
                let (close, removed_close) = map_position(&edits, t.close);
                if removed_open || removed_close {
                    return false;
                }
                t.open = open;
                t.close = close;
                t.expected = Selection {
                    anchor: map_position(&edits, t.expected.anchor).0,
                    head: map_position(&edits, t.expected.head).0,
                };
                true
            });
            let owners: std::collections::HashMap<_, _> = record
                .selections_after
                .selections
                .iter()
                .enumerate()
                .map(|(index, s)| ((s.anchor, s.head), index))
                .collect();
            let mut remapped: Vec<Vec<Track>> = (0..record.selections_after.selections.len())
                .map(|_| Vec::new())
                .collect();
            for t in self.tracks.iter_mut().flat_map(|tracks| tracks.drain(..)) {
                let index = owners
                    .get(&(t.expected.anchor, t.expected.head))
                    .copied()
                    .or_else(|| {
                        (record.selections_before.selections.len()
                            == record.selections_after.selections.len())
                        .then_some(t.index)
                    });
                if let Some(index) = index {
                    remapped[index].push(Track {
                        index,
                        expected: record.selections_after.selections[index],
                        ..t
                    });
                }
            }
            self.tracks = remapped;
        }
    }
    fn tracked(&self, index: usize, selection: Selection) -> Option<&Track> {
        self.tracks.get(index)?.iter().rev().find(|t| {
            #[cfg(test)]
            TRACK_LOOKUPS.with(|lookups| lookups.set(lookups.get() + 1));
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
        let mut consumed = std::collections::HashSet::new();
        let mut wrapped = false;
        let replacements: Vec<_> = selections
            .selections
            .iter()
            .enumerate()
            .map(|(index, &s)| {
                if self.tracked(index, s).is_some() && next(buffer, s.head) == Some(ch) {
                    consumed.insert(index);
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
        self.retain(|t| !consumed.contains(&t.index) || t.close != t.expected.head);
        Some((tx, positions))
    }
    pub fn inserted(&mut self, selections: &SelectionSet, positions: Vec<usize>) {
        let positions: std::collections::HashSet<_> = positions.into_iter().collect();
        for (index, &expected) in selections.selections.iter().enumerate() {
            if !expected.is_empty() || !positions.contains(&expected.head) {
                continue;
            }
            if self.tracks.len() <= index {
                self.tracks.resize_with(index + 1, Vec::new);
            }
            self.tracks[index].push(Track {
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
        let skipped: std::collections::HashSet<_> = selections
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
        self.retain(|t| !skipped.contains(&t.index) || t.close != t.expected.head);
        after.normalize();
        Some(Transaction::new(changes, selections.clone(), after))
    }
}

#[cfg(test)]
thread_local! {
    static TRACK_EDIT_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TRACK_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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

    #[test]
    fn editing_nested_pairs_does_not_scan_every_track_for_every_edit() {
        for count in [1000, 100] {
            let mut buffer = Buffer::new(&"\n".repeat(count - 1));
            let mut selections = SelectionSet {
                selections: (0..count).map(Selection::caret).collect(),
            };
            let mut pairs = Pairs::default();
            for _ in 0..3 {
                let (tx, added) = pairs
                    .typed(&buffer, &selections, '(', true, true, true)
                    .unwrap();
                let record = tx.apply(&mut buffer, &mut selections).unwrap();
                pairs.edited(&[record]);
                pairs.inserted(&selections, added);
            }
            let tx = tempest_text::edit_selections(&buffer, &selections, EditCommand::Insert("x"))
                .unwrap();
            let record = tx.apply(&mut buffer, &mut selections).unwrap();
            TRACK_EDIT_CHECKS.with(|checks| checks.set(0));
            pairs.edited(&[record]);
            let checks = TRACK_EDIT_CHECKS.with(std::cell::Cell::get);
            eprintln!("{count} carets, three nested pairs: {checks} edit/track checks");
            assert!(checks <= count * 160, "{checks} edit/track checks");
            assert_eq!(pairs.tracks.iter().map(Vec::len).sum::<usize>(), count * 3);
            for _ in 0..3 {
                let (tx, _) = pairs
                    .typed(&buffer, &selections, ')', true, true, true)
                    .unwrap();
                assert!(
                    tx.changes.is_empty(),
                    "every nested closer must remain tracked"
                );
                let record = tx.apply(&mut buffer, &mut selections).unwrap();
                pairs.edited(&[record]);
            }
            assert_eq!(buffer.to_string(), vec!["(((x)))"; count].join("\n"));
        }
    }

    #[test]
    fn pair_lookup_only_visits_tracks_owned_by_the_caret() {
        let count = 1000;
        let mut buffer = Buffer::new(&"\n".repeat(count - 1));
        let mut selections = SelectionSet {
            selections: (0..count).map(Selection::caret).collect(),
        };
        let mut pairs = Pairs::default();
        for _ in 0..3 {
            let (tx, added) = pairs
                .typed(&buffer, &selections, '(', true, true, true)
                .unwrap();
            let record = tx.apply(&mut buffer, &mut selections).unwrap();
            pairs.edited(&[record]);
            pairs.inserted(&selections, added);
        }
        for operation in ["type-over", "backspace", "tab"] {
            TRACK_LOOKUPS.with(|lookups| lookups.set(0));
            let tx = match operation {
                "type-over" => {
                    pairs
                        .typed(&buffer, &selections, ')', true, true, true)
                        .unwrap()
                        .0
                }
                "backspace" => pairs.backspace(&buffer, &selections).unwrap(),
                "tab" => pairs.tab(&buffer, &selections, 4, true).unwrap(),
                _ => unreachable!(),
            };
            let lookups = TRACK_LOOKUPS.with(std::cell::Cell::get);
            eprintln!("{operation}, {count} carets: {lookups} track comparisons");
            assert!(
                lookups <= count * 3,
                "{operation}: {lookups} track comparisons"
            );
            if operation == "backspace" {
                assert_eq!(tx.changes.len(), count);
            } else {
                assert!(tx.changes.is_empty());
            }
            // Restore the consumed inner tracks before measuring the next operation.
            if operation != "backspace" {
                pairs.inserted(
                    &selections,
                    selections.selections.iter().map(|s| s.head).collect(),
                );
            }
        }
    }
}
