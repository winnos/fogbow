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
                    (
                        buffer
                            .byte_to_utf16_offset(own.start)
                            .saturating_sub(prefix),
                        buffer
                            .byte_to_utf16_offset(own.end)
                            .saturating_add(suffix)
                            .min(buffer.byte_to_utf16_offset(buffer.len_bytes())),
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
                    return own_ranges.then(|| selection.range());
                }
                if !self.replacement_has_newline
                    && buffer
                        .slice(range.clone())
                        .ok()?
                        .chunks()
                        .any(|chunk| chunk.contains('\n'))
                {
                    return own_ranges.then(|| selection.range());
                }
                Some(range)
            })
            .collect();
        let targets: Vec<_> = candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                let range = candidate.as_ref()?;
                if index != 0
                    && candidates.iter().enumerate().any(|(other, candidate)| {
                        other != index
                            && (candidate
                                .as_ref()
                                .is_some_and(|other| ranges_overlap(range, other))
                                || ranges_overlap(range, &self.before.selections[other].range()))
                    })
                {
                    return own_ranges.then(|| (index, self.before.selections[index].range()));
                }
                Some((index, range.clone()))
            })
            .collect();
        if own_ranges {
            let replacements: Vec<_> = targets
                .into_iter()
                .map(|(_, range)| tempest_text::Replacement {
                    range,
                    text: self.text.clone(),
                    selection_in_text: tempest_text::Selection {
                        anchor: self.selected.start,
                        head: self.selected.end,
                    },
                })
                .collect();
            return tempest_text::replace_each(buffer, &self.before, &replacements)
                .expect("validated input replacements");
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

fn ranges_overlap(a: &std::ops::Range<usize>, b: &std::ops::Range<usize>) -> bool {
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
fn grapheme_boundary(buffer: &tempest_text::Buffer, byte: usize) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    if byte == buffer.len_bytes() {
        return true;
    }
    let row = buffer.byte_to_line(byte);
    let start = buffer.line_to_byte(row);
    buffer.line(row).is_some_and(|line| {
        line.to_string()
            .grapheme_indices(true)
            .any(|(offset, _)| start + offset == byte)
    })
}
