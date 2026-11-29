//! Caret timing takes an elapsed clock supplied by its caller.
use std::time::Duration;

#[derive(Default)]
pub struct CaretBlink {
    last_input: Duration,
}
impl CaretBlink {
    pub fn reset(&mut self, now: Duration) {
        self.last_input = now;
    }
    pub fn visible(&self, now: Duration, pause: Duration, period: Duration) -> bool {
        let elapsed = now.saturating_sub(self.last_input);
        elapsed < pause
            || ((elapsed - pause).as_millis() / (period.as_millis() / 2).max(1)) % 2 == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caret_is_solid_while_typing_and_blinks_after_the_pause() {
        let mut blink = CaretBlink::default();
        let pause = Duration::from_millis(500);
        let period = Duration::from_millis(1060);
        let visible =
            |blink: &CaretBlink, ms| blink.visible(Duration::from_millis(ms), pause, period);
        assert!(visible(&blink, 499));
        assert!(!visible(&blink, 500));
        assert!(visible(&blink, 1030));
        blink.reset(Duration::from_millis(1100));
        assert!(visible(&blink, 1599));
        assert!(!visible(&blink, 1600));
    }
}

/// Provisional text belongs to the view. Its preview uses a disposable rope
/// snapshot; document history, syntax and servers never receive those edits.
#[derive(Clone)]
pub struct Composition {
    pub identity: InputIdentity,
    pub version: u64,
    pub before: tempest_text::SelectionSet,
    pub range: std::ops::Range<usize>,
    pub text: String,
    pub selected: std::ops::Range<usize>,
    replacement_utf16: std::ops::Range<i128>,
    replaces_selections: bool,
    replacement_has_newline: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputIdentity {
    Document(super::documents::DocumentId),
    LineInput,
}
impl Composition {
    pub fn matches(
        &self,
        identity: InputIdentity,
        version: u64,
        selections: &tempest_text::SelectionSet,
    ) -> bool {
        self.identity == identity && self.version == version && &self.before == selections
    }
    pub fn preview(
        &self,
        buffer: &tempest_text::Buffer,
    ) -> (tempest_text::Buffer, tempest_text::SelectionSet) {
        let mut buffer = buffer.snapshot();
        let mut selections = self.before.clone();
        self.transaction()
            .apply(&mut buffer, &mut selections)
            .expect("validated composition preview");
        (buffer, selections)
    }
    pub fn transaction(&self) -> tempest_text::Transaction {
        self.transaction_at(vec![(0, self.range.clone())], false)
    }
    pub fn paint_transaction(
        &self,
        buffer: &tempest_text::Buffer,
        all_carets: bool,
    ) -> tempest_text::Transaction {
        if all_carets {
            self.committed_transaction(buffer, false)
        } else {
            self.transaction()
        }
    }
    /// Commit at all selections. Explicit replacement ranges are UTF-16 deltas
    /// from the primary head; composition over a selection replaces each own range.
    pub fn committed_transaction(
        &self,
        buffer: &tempest_text::Buffer,
        explicit_range: bool,
    ) -> tempest_text::Transaction {
        let own_ranges = !explicit_range && self.replaces_selections;
        let candidates: Vec<_> = self
            .before
            .selections
            .iter()
            .enumerate()
            .map(|(index, selection)| {
                if index == 0 {
                    return Some(self.range.clone());
                }
                let (start, end) = if own_ranges {
                    let primary = self.before.selections[0].range();
                    let own = selection.range();
                    let prefix = buffer.byte_to_utf16_offset(primary.start)
                        - buffer.byte_to_utf16_offset(self.range.start);
                    let suffix = buffer.byte_to_utf16_offset(self.range.end)
                        - buffer.byte_to_utf16_offset(primary.end);
                    let own_start = buffer.byte_to_utf16_offset(own.start);
                    let own_end = buffer.byte_to_utf16_offset(own.end);
                    let document_end = buffer.byte_to_utf16_offset(buffer.len_bytes());
                    if selection.is_empty()
                        && (prefix > own_start || own_end.saturating_add(suffix) > document_end)
                    {
                        return None;
                    }
                    (
                        own_start.saturating_sub(prefix),
                        own_end.saturating_add(suffix).min(document_end),
                    )
                } else {
                    let head = buffer.byte_to_utf16_offset(selection.head) as i128;
                    (
                        usize::try_from(head + self.replacement_utf16.start).ok()?,
                        usize::try_from(head + self.replacement_utf16.end).ok()?,
                    )
                };
                let range = buffer.utf16_offset_to_byte(start)..buffer.utf16_offset_to_byte(end);
                if buffer.byte_to_utf16_offset(range.start) != start
                    || buffer.byte_to_utf16_offset(range.end) != end
                    || !grapheme_boundary(buffer, range.start)
                    || !grapheme_boundary(buffer, range.end)
                {
                    return (own_ranges && !selection.is_empty()).then(|| selection.range());
                }
                if !self.replacement_has_newline
                    && buffer
                        .slice(range.clone())
                        .ok()?
                        .chunks()
                        .any(|chunk| chunk.contains('\n'))
                {
                    return (own_ranges && !selection.is_empty()).then(|| selection.range());
                }
                Some(range)
            })
            .collect();
        let conflicts = mirrored_range_conflicts(&candidates, &self.before);
        let targets: Vec<_> = candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                let range = candidate.as_ref()?;
                if index != 0 && conflicts[index] {
                    let selection = self.before.selections[index];
                    return (own_ranges && !selection.is_empty())
                        .then(|| (index, selection.range()));
                }
                Some((index, range.clone()))
            })
            .collect();
        if own_ranges {
            // Only participating carets may own a coalesced replacement. Map
            // skipped carets afterwards so an adjacent no-op cannot win it.
            let replacements: Vec<_> = targets
                .iter()
                .map(|(_, range)| tempest_text::Replacement {
                    range: range.clone(),
                    text: self.text.clone(),
                    selection_in_text: tempest_text::Selection {
                        anchor: self.selected.start,
                        head: self.selected.end,
                    },
                })
                .collect();
            if targets.len() == self.before.selections.len() {
                return tempest_text::replace_each(buffer, &self.before, &replacements)
                    .expect("validated input replacements");
            }
            let mut participating = vec![false; self.before.selections.len()];
            let before = tempest_text::SelectionSet {
                selections: targets
                    .into_iter()
                    .map(|(index, _)| {
                        participating[index] = true;
                        self.before.selections[index]
                    })
                    .collect(),
            };
            let mut transaction = tempest_text::replace_each(buffer, &before, &replacements)
                .expect("validated input replacements");
            let mut changes = transaction.changes.iter().peekable();
            let mut delta = 0isize;
            // Skipped secondaries are empty and already in document order.
            for (index, selection) in self.before.selections.iter().enumerate() {
                if participating[index] {
                    continue;
                }
                while changes.peek().is_some_and(|change| {
                    change.range.end <= selection.head && change.range.start < selection.head
                }) {
                    let change = changes.next().unwrap();
                    delta += change.text().len() as isize - change.range.len() as isize;
                }
                let byte = changes
                    .peek()
                    .filter(|change| change.range.contains(&selection.head))
                    .map_or(selection.head, |change| change.range.start);
                transaction
                    .selections_after
                    .selections
                    .push(tempest_text::Selection::caret(
                        byte.checked_add_signed(delta)
                            .expect("mapped skipped caret"),
                    ));
            }
            transaction.selections_before = self.before.clone();
            transaction.selections_after.normalize();
            return transaction;
        }
        self.transaction_at(targets, true)
    }
    fn transaction_at(
        &self,
        mut targets: Vec<(usize, std::ops::Range<usize>)>,
        normalize: bool,
    ) -> tempest_text::Transaction {
        use tempest_text::{Change, Selection, Transaction};
        targets.sort_by_key(|(_, range)| (range.start, range.end));
        let mut after = self.before.clone();
        for (index, selection) in after.selections.iter_mut().enumerate() {
            let mut delta = 0isize;
            let mut edited = None;
            for (target, range) in &targets {
                if *target == index {
                    let start = range
                        .start
                        .checked_add_signed(delta)
                        .expect("ordered replacement offset");
                    edited = Some(Selection {
                        anchor: start + self.selected.start,
                        head: start + self.selected.end,
                    });
                    break;
                }
                delta += self.text.len() as isize - range.len() as isize;
            }
            *selection = edited.unwrap_or_else(|| Selection {
                anchor: map_offset(selection.anchor, &targets, self.text.len()),
                head: map_offset(selection.head, &targets, self.text.len()),
            });
        }
        if normalize {
            after.normalize();
        }
        Transaction::new(
            targets
                .into_iter()
                .map(|(_, range)| Change::new(range, &self.text))
                .collect(),
            self.before.clone(),
            after,
        )
    }
    pub fn replace(
        buffer: &tempest_text::Buffer,
        selections: &tempest_text::SelectionSet,
        identity: (InputIdentity, u64),
        previous: Option<&Self>,
        range_utf16: Option<std::ops::Range<usize>>,
        text: &str,
        selected_utf16: Option<std::ops::Range<usize>>,
    ) -> Self {
        let (visible, _) = previous
            .map(|p| p.preview(buffer))
            .unwrap_or_else(|| (buffer.snapshot(), selections.clone()));
        let replaced = range_utf16
            .map(|r| visible.utf16_offset_to_byte(r.start)..visible.utf16_offset_to_byte(r.end))
            .unwrap_or_else(|| {
                previous
                    .map(|p| p.range.start..p.range.start + p.text.len())
                    .unwrap_or_else(|| selections.selections[0].range())
            });
        let replaced = replaced.start.min(replaced.end)..replaced.end.max(replaced.start);
        // Keep each original selection's extent when composition began over it.
        let replaces_selections = previous.map_or_else(
            || replaced == selections.selections[0].range(),
            |old| old.replaces_selections,
        );
        let (range, prefix, suffix) = if let Some(old) = previous {
            let mark = old.range.start..old.range.start + old.text.len();
            let union = mark.start.min(replaced.start)..mark.end.max(replaced.end);
            (
                union.start..union.end - mark.end + old.range.end,
                visible
                    .slice(union.start..replaced.start)
                    .unwrap()
                    .to_string(),
                visible.slice(replaced.end..union.end).unwrap().to_string(),
            )
        } else {
            (replaced, String::new(), String::new())
        };
        // The union is in original-document coordinates, even when the IME
        // widens its replacement beyond the previous provisional mark.
        let head = buffer.byte_to_utf16_offset(selections.selections[0].head) as i128;
        let replacement_utf16 = buffer.byte_to_utf16_offset(range.start) as i128 - head
            ..buffer.byte_to_utf16_offset(range.end) as i128 - head;
        let replacement_has_newline = buffer
            .slice(range.clone())
            .is_ok_and(|text| text.chunks().any(|chunk| chunk.contains('\n')));
        let change = tempest_text::Change::new(0..0, text);
        let text = change.text();
        let local = tempest_text::Buffer::new(text);
        let selected = selected_utf16
            .map(|r| local.utf16_offset_to_byte(r.start)..local.utf16_offset_to_byte(r.end))
            .unwrap_or(text.len()..text.len());
        let selected = prefix.len() + selected.start..prefix.len() + selected.end;
        Self {
            identity: identity.0,
            version: identity.1,
            before: selections.clone(),
            range,
            text: format!("{prefix}{text}{suffix}"),
            selected,
            replacement_utf16,
            replaces_selections,
            replacement_has_newline,
        }
    }
}

#[cfg(test)]
fn ranges_overlap(a: &std::ops::Range<usize>, b: &std::ops::Range<usize>) -> bool {
    #[cfg(test)]
    OVERLAP_CHECKS.with(|checks| checks.set(checks.get() + 1));
    if a.is_empty() && b.is_empty() {
        a.start == b.start
    } else if a.is_empty() {
        b.start < a.start && a.start < b.end
    } else if b.is_empty() {
        a.start < b.start && b.start < a.end
    } else {
        a.start < b.end && b.start < a.end
    }
}
fn map_offset(byte: usize, targets: &[(usize, std::ops::Range<usize>)], inserted: usize) -> usize {
    let mut delta = 0isize;
    for (_, range) in targets {
        if byte <= range.start {
            break;
        }
        if byte < range.end {
            return range
                .start
                .checked_add_signed(delta)
                .expect("mapped replacement start");
        }
        delta += inserted as isize - range.len() as isize;
    }
    byte.checked_add_signed(delta)
        .expect("mapped selection offset")
}
/// The caret position a navigation jump to `byte` lands on: a character, then a grapheme start.
pub(crate) fn landing(buffer: &tempest_text::Buffer, byte: usize) -> usize {
    let mut byte = buffer.utf8_position_to_byte(buffer.byte_to_utf8_position(byte));
    while !grapheme_boundary(buffer, byte) {
        byte -= 1;
    }
    byte
}
pub(crate) fn grapheme_boundary(buffer: &tempest_text::Buffer, byte: usize) -> bool {
    use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
    if byte == 0 || byte == buffer.len_bytes() {
        return true;
    }
    if !buffer.is_char_boundary(byte) {
        return false;
    }
    // A cursor normally needs only neighbouring characters. Supply bounded
    // windows and request earlier context only for a cluster that needs it
    // (for example a regional-indicator run spanning several rope chunks).
    let window = |end: usize| {
        let mut start = end.saturating_sub(128);
        while !buffer.is_char_boundary(start) {
            start += 1;
        }
        let text = buffer.slice(start..end).unwrap().to_string();
        #[cfg(test)]
        GRAPHEME_BYTES.with(|bytes| bytes.set(bytes.get() + text.len()));
        (text, start)
    };
    let mut end = (byte + 4).min(buffer.len_bytes());
    while !buffer.is_char_boundary(end) {
        end -= 1;
    }
    let (text, start) = window(end);
    let mut cursor = GraphemeCursor::new(byte, buffer.len_bytes(), true);
    loop {
        match cursor.is_boundary(&text, start) {
            Ok(boundary) => return boundary,
            Err(GraphemeIncomplete::PreContext(end)) => {
                let (context, start) = window(end);
                cursor.provide_context(&context, start);
            }
            Err(_) => return false,
        }
    }
}

fn mirrored_range_conflicts(
    candidates: &[Option<std::ops::Range<usize>>],
    selections: &tempest_text::SelectionSet,
) -> Vec<bool> {
    // Closed doubled coordinates preserve the overlap rule for empty ranges:
    // a caret overlaps a range's interior, but neither of its endpoints.
    let bounds = |range: &std::ops::Range<usize>| {
        if range.is_empty() {
            (range.start as u128 * 2, range.start as u128 * 2)
        } else {
            (range.start as u128 * 2 + 1, range.end as u128 * 2 - 1)
        }
    };
    let mut intervals = Vec::with_capacity(candidates.len() * 2);
    let mut queries = Vec::with_capacity(candidates.len());
    for (index, candidate) in candidates.iter().enumerate() {
        if let Some(range) = candidate {
            let (start, end) = bounds(range);
            intervals.push((start, end, index));
            queries.push((start, end, index));
        }
        // A skipped empty caret does not compete with any fitting mirror.
        if candidate.is_none() && selections.selections[index].is_empty() {
            continue;
        }
        let (start, end) = bounds(&selections.selections[index].range());
        intervals.push((start, end, index));
    }
    intervals.sort_unstable_by_key(|&(start, _, _)| start);
    queries.sort_unstable_by_key(|&(_, end, _)| end);
    let mut next = 0;
    let mut first: Option<(u128, usize)> = None;
    let mut second: Option<(u128, usize)> = None;
    let mut conflicts = vec![false; candidates.len()];
    for (start, end, index) in queries {
        // Sweep starts up to this query's end, retaining the two furthest
        // endpoints with distinct owners so a query can exclude itself.
        while next < intervals.len() && intervals[next].0 <= end {
            let (_, upper, owner) = intervals[next];
            #[cfg(test)]
            OVERLAP_CHECKS.with(|checks| checks.set(checks.get() + 1));
            if let Some((old, _)) = first.filter(|&(_, i)| i == owner) {
                first = Some((old.max(upper), owner));
            } else {
                if let Some((old, _)) = second.filter(|&(_, i)| i == owner) {
                    second = Some((old.max(upper), owner));
                } else if second.is_none_or(|(old, _)| upper > old) {
                    second = Some((upper, owner));
                }
                if second.is_some_and(|(upper, _)| first.is_none_or(|(old, _)| upper > old)) {
                    std::mem::swap(&mut first, &mut second);
                }
            }
            next += 1;
        }
        #[cfg(test)]
        OVERLAP_CHECKS.with(|checks| checks.set(checks.get() + 1));
        conflicts[index] = first
            .filter(|&(_, owner)| owner != index)
            .or(second.filter(|&(_, owner)| owner != index))
            .is_some_and(|(upper, _)| upper >= start);
    }
    conflicts
}

#[cfg(test)]
thread_local! {
    static GRAPHEME_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static OVERLAP_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod composition_tests {
    use super::*;
    use tempest_text::{Buffer, Selection, SelectionSet};

    fn many_caret_commit(count: usize, line_bytes: usize) -> (usize, usize) {
        let mut buffer = Buffer::new(&"a ".repeat(line_bytes / 2));
        let step = line_bytes / count;
        let mut selections = SelectionSet {
            selections: (0..count)
                .map(|index| Selection::caret(index * step + 1))
                .collect(),
        };
        selections.selections.swap(0, count / 2);
        selections.normalize();
        let before = selections.clone();
        let head = selections.selections[0].head;
        let composition = Composition::replace(
            &buffer,
            &selections,
            (InputIdentity::Document(1), 0),
            None,
            Some(head - 1..head),
            "z",
            None,
        );
        GRAPHEME_BYTES.with(|bytes| bytes.set(0));
        OVERLAP_CHECKS.with(|checks| checks.set(0));
        let tx = composition.committed_transaction(&buffer, true);
        let work = (
            GRAPHEME_BYTES.with(std::cell::Cell::get),
            OVERLAP_CHECKS.with(std::cell::Cell::get),
        );
        tx.apply(&mut buffer, &mut selections).unwrap();
        assert_eq!(buffer.to_string().matches('z').count(), count);
        assert_eq!(selections, before);
        eprintln!(
            "{count} carets, {line_bytes} byte line: {} grapheme bytes, {} overlap checks",
            work.0, work.1
        );
        work
    }

    #[test]
    fn mirrored_commit_segments_local_context_on_a_long_line_with_many_carets() {
        let (bytes, _) = many_caret_commit(100, 200_000);
        assert!(bytes <= 100 * 512, "segmented {bytes} bytes for 100 carets");
    }

    #[test]
    fn mirrored_commit_overlap_work_is_not_quadratic_in_carets() {
        let (_, checks) = many_caret_commit(1000, 4000);
        assert!(
            checks <= 1000 * 12,
            "performed {checks} overlap checks for 1000 carets"
        );
    }

    #[test]
    fn overlap_sweep_matches_the_range_rules_for_carets_and_selections() {
        let ranges: Vec<_> = (0..=5)
            .flat_map(|start| (start..=5).map(move |end| start..end))
            .collect();
        for a in &ranges {
            for b in &ranges {
                for c in &ranges {
                    let selections = SelectionSet {
                        selections: vec![
                            Selection::caret(0),
                            Selection {
                                anchor: b.start,
                                head: b.end,
                            },
                            Selection::caret(5),
                        ],
                    };
                    let candidates = vec![Some(a.clone()), Some(b.clone()), Some(c.clone())];
                    let conflicts = mirrored_range_conflicts(&candidates, &selections);
                    for (index, range) in candidates.iter().enumerate() {
                        let expected = candidates.iter().enumerate().any(|(other, candidate)| {
                            other != index
                                && (ranges_overlap(
                                    range.as_ref().unwrap(),
                                    candidate.as_ref().unwrap(),
                                ) || ranges_overlap(
                                    range.as_ref().unwrap(),
                                    &selections.selections[other].range(),
                                ))
                        });
                        assert_eq!(
                            conflicts[index], expected,
                            "{a:?} {b:?} {c:?}, owner {index}"
                        );
                    }
                }
            }
        }
        let selections = SelectionSet {
            selections: vec![Selection::caret(3), Selection::caret(1)],
        };
        assert_eq!(
            mirrored_range_conflicts(&[Some(0..4), None], &selections),
            [false, false]
        );
    }

    #[test]
    fn bounded_grapheme_context_handles_clusters_across_window_edges() {
        use unicode_segmentation::UnicodeSegmentation;
        for text in [
            format!("{}e\u{301}👩🏽‍💻🇻🇳क्‍षz", "x".repeat(127)),
            format!("{}z", "🇻🇳".repeat(80)),
        ] {
            let buffer = Buffer::new(&text);
            let expected: std::collections::HashSet<_> = text
                .grapheme_indices(true)
                .map(|(byte, _)| byte)
                .chain([text.len()])
                .collect();
            for (byte, _) in text.char_indices() {
                assert_eq!(
                    grapheme_boundary(&buffer, byte),
                    expected.contains(&byte),
                    "byte {byte}"
                );
            }
        }
    }
}
