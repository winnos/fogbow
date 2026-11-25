//! Case-sensitive occurrence sessions search rope chunks without flattening text.
use std::ops::Range;
use tempest_text::{Buffer, Selection, SelectionSet, word_range_at_offset};

#[cfg(test)]
thread_local! {
    pub(crate) static OCCURRENCE_SEARCH_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone)]
pub struct Session {
    pub highlight: bool,
    query: String,
    whole_word: bool,
    newest_first: Vec<Selection>,
}
#[derive(Clone, Copy)]
pub enum Command {
    Next,
    All,
    Skip,
    Unselect,
}
impl Session {
    pub fn start(buffer: &Buffer, selections: &mut SelectionSet) -> Option<Self> {
        let primary = selections.selections[0];
        let whole_word = primary.is_empty();
        let range = if whole_word {
            word_range_at_offset(buffer, primary.head).ok()?
        } else {
            primary.range()
        };
        if range.is_empty() {
            return None;
        }
        let query = buffer.slice(range.clone()).ok()?.to_string();
        if whole_word && !query.chars().any(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        selections.selections[0] = Selection {
            anchor: range.start,
            head: range.end,
        };
        selections.normalize();
        Some(Self {
            highlight: false,
            query,
            whole_word,
            newest_first: selections.selections.clone(),
        })
    }
    pub fn matches<'a>(
        &'a self,
        buffer: &'a Buffer,
        bytes: Range<usize>,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let query = self.query.as_bytes();
        let mut prefix = vec![0; query.len()];
        for i in 1..query.len() {
            let mut j = prefix[i - 1];
            while j > 0 && query[i] != query[j] {
                j = prefix[j - 1];
            }
            if query[i] == query[j] {
                j += 1;
            }
            prefix[i] = j;
        }
        let offset = bytes.start;
        let mut matched = 0;
        let mut previous_end = bytes.start;
        buffer
            .chunks(bytes)
            .expect("valid search range")
            .flat_map(str::bytes)
            .enumerate()
            .filter_map(move |(i, byte)| {
                while matched > 0 && byte != query[matched] {
                    matched = prefix[matched - 1];
                }
                if byte == query[matched] {
                    matched += 1;
                }
                if matched != query.len() {
                    return None;
                }
                let end = offset + i + 1;
                let range = end - query.len()..end;
                matched = prefix[matched - 1];
                if range.start < previous_end
                    || (self.whole_word
                        && word_range_at_offset(buffer, range.start).ok().as_ref() != Some(&range))
                {
                    return None;
                }
                previous_end = range.end;
                Some(range)
            })
    }
    pub fn visible_matches(
        &self,
        buffer: &Buffer,
        bytes: Range<usize>,
        selections: &SelectionSet,
    ) -> Vec<Range<usize>> {
        let (lower, upper) = if self.query.contains('\n') {
            (0, buffer.len_bytes())
        } else {
            // A single-line query needs no context beyond these rows.
            let first = buffer.byte_to_line(bytes.start);
            let last = buffer.byte_to_line(bytes.end.saturating_sub(1));
            (buffer.line_to_byte(first), buffer.line_to_byte(last + 1))
        };
        let mut start = bytes.start.saturating_sub(self.query.len()).max(lower);
        while !buffer.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = bytes.end.saturating_add(self.query.len()).min(upper);
        while !buffer.is_char_boundary(end) {
            end += 1;
        }
        #[cfg(test)]
        OCCURRENCE_SEARCH_BYTES.with(|visits| visits.set(visits.get() + end - start));
        self.matches(buffer, start..end)
            .filter(|range| {
                range.start < bytes.end && range.end > bytes.start && !overlaps(selections, range)
            })
            .collect()
    }
    pub fn run(
        &mut self,
        buffer: &Buffer,
        selections: &mut SelectionSet,
        command: Command,
    ) -> bool {
        if matches!(command, Command::Unselect) {
            if self.newest_first.len() > 1 {
                self.newest_first.remove(0);
                self.restore(selections);
            }
            return false;
        }
        let next = |from| {
            self.matches(buffer, from..buffer.len_bytes())
                .chain(self.matches(buffer, 0..from))
                .find(|range| !overlaps(selections, range))
        };
        if matches!(command, Command::All) {
            let mut capped = false;
            let matches: Vec<_> = self
                .matches(buffer, 0..buffer.len_bytes())
                .filter(|range| !overlaps(selections, range))
                .take(SelectionSet::MAX + 1)
                .collect();
            for range in matches {
                if selections.selections.len() == SelectionSet::MAX {
                    capped = true;
                    break;
                }
                let selection = Selection {
                    anchor: range.start,
                    head: range.end,
                };
                selections.add_primary(selection);
                self.newest_first.insert(0, selection);
            }
            return capped;
        }
        let from = selections.selections[0].range().end;
        if let Some(range) = next(from) {
            let selection = Selection {
                anchor: range.start,
                head: range.end,
            };
            if matches!(command, Command::Skip) {
                self.newest_first[0] = selection;
                self.restore(selections);
            } else {
                if !selections.add_primary(selection) {
                    return true;
                }
                self.newest_first.insert(0, selection);
            }
        }
        false
    }
    fn restore(&self, selections: &mut SelectionSet) {
        selections.selections = self.newest_first.clone();
        selections.normalize();
    }
}
fn overlaps(selections: &SelectionSet, range: &Range<usize>) -> bool {
    selections.selections.iter().any(|s| {
        let selected = s.range();
        selected.start < range.end && selected.end > range.start
    })
}
