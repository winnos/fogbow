//! In-memory clipboard entries, with bounded search keys and previews.

use std::{collections::VecDeque, sync::Arc};

use serde::{Deserialize, Serialize};

use super::fuzzy::fold_text;

pub const FILTER_PREFIX_BYTES: usize = 4 * 1024;
const ROW_PREVIEW_CHARS: usize = 80;

pub struct Entry {
    pub id: u64,
    pub text: Arc<str>,
    pub metadata: Option<String>,
    pub preview: String,
    pub lines: usize,
    folded: String,
}

pub struct Model {
    entries: VecDeque<Entry>,
    capacity: usize,
    next_id: u64,
}

impl Model {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: capacity.clamp(1, 2000),
            next_id: 0,
        }
    }

    pub fn push(&mut self, text: &str, metadata: Option<String>) -> bool {
        if text.is_empty() {
            return false;
        }
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.text.as_ref() == text)
        {
            let mut entry = self.entries.remove(index).unwrap();
            entry.metadata = metadata;
            self.entries.push_front(entry);
            return true;
        }
        let prefix = prefix(text);
        self.entries.push_front(Entry {
            id: self.next_id,
            text: Arc::from(text),
            metadata,
            preview: row_preview(prefix, prefix.len() < text.len()),
            lines: text.lines().count(),
            folded: fold_text(prefix).to_lowercase(),
        });
        self.next_id += 1;
        self.entries.truncate(self.capacity);
        true
    }

    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.clamp(1, 2000);
        self.entries.truncate(self.capacity);
    }

    pub fn remove(&mut self, ids: &[u64]) {
        self.entries.retain(|entry| !ids.contains(&entry.id));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> impl ExactSizeIterator<Item = &Entry> {
        self.entries.iter()
    }

    pub fn filter(&self, committed_query: &str) -> Vec<usize> {
        let query = fold_text(committed_query).to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.folded.contains(&query).then_some(index))
            .collect()
    }

    pub fn export(&self) -> Vec<(String, Option<String>)> {
        self.entries()
            .map(|entry| (entry.text.to_string(), entry.metadata.clone()))
            .collect()
    }

    pub(crate) fn restore_older(&mut self, entries: Vec<(String, Option<String>)>) {
        let restored = Self::restore(entries, self.capacity);
        for mut entry in restored.entries {
            if self.entries.len() == self.capacity {
                break;
            }
            if self
                .entries
                .iter()
                .any(|current| current.text == entry.text)
            {
                continue;
            }
            entry.id = self.next_id;
            self.next_id += 1;
            self.entries.push_back(entry);
        }
    }

    pub fn restore(entries: Vec<(String, Option<String>)>, capacity: usize) -> Self {
        let mut model = Self::new(capacity);
        for (text, metadata) in entries.into_iter().rev() {
            model.push(&text, metadata);
        }
        model
    }
}
fn prefix(text: &str) -> &str {
    let mut end = text.len().min(FILTER_PREFIX_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn row_preview(prefix: &str, truncated: bool) -> String {
    let mut chars = prefix
        .split_whitespace()
        .enumerate()
        .flat_map(|(index, word)| (index > 0).then_some(' ').into_iter().chain(word.chars()));
    let mut preview: String = chars.by_ref().take(ROW_PREVIEW_CHARS).collect();
    if chars.next().is_some() || truncated {
        if preview.chars().count() == ROW_PREVIEW_CHARS {
            preview.pop();
        }
        preview.push('…');
    }
    preview
}

// The serialized whole-line clipboard metadata accepted by editor paste.
#[derive(Deserialize, Serialize)]
struct LineMetadata {
    tempest_lines: usize,
    text: String,
}

fn is_linewise(entry: &Entry) -> bool {
    entry
        .metadata
        .as_deref()
        .and_then(|metadata| serde_json::from_str::<LineMetadata>(metadata).ok())
        .is_some_and(|metadata| {
            entry.text.ends_with('\n')
                && metadata.tempest_lines == entry.text.split_inclusive('\n').count()
                && metadata.text == entry.text.as_ref()
        })
}

fn linewise_metadata(text: &str) -> String {
    serde_json::to_string(&LineMetadata {
        tempest_lines: text.split_inclusive('\n').count(),
        text: text.into(),
    })
    .unwrap()
}

/// Join in pick order, preserving whole-line paste when every pick is whole-line.
pub fn join(entries: &[&Entry]) -> (String, Option<String>) {
    let mut text = String::new();
    for entry in entries {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&entry.text);
    }
    let metadata = match entries {
        [entry] => entry.metadata.clone(),
        [_, _, ..] if entries.iter().all(|entry| is_linewise(entry)) => {
            Some(linewise_metadata(&text))
        }
        _ => None,
    };
    (text, metadata)
}

/// Join bounded entry prefixes, stopping at the preview's line limit.
pub fn join_preview(entries: &[&Entry], max_lines: usize) -> String {
    let mut preview = String::new();
    let mut remaining_lines = max_lines;
    if remaining_lines == 0 {
        return preview;
    }
    for entry in entries {
        if !preview.is_empty() && !preview.ends_with('\n') {
            if remaining_lines <= 1 {
                break;
            }
            preview.push('\n');
            remaining_lines -= 1;
        }
        let prefix = prefix(&entry.text);
        for line in prefix.split_inclusive('\n') {
            if let Some(line) = line.strip_suffix('\n') {
                remaining_lines -= 1;
                if remaining_lines == 0 {
                    preview.push_str(line);
                    return preview;
                }
            }
            preview.push_str(line);
        }
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_equal_text_moves_to_the_top_and_keeps_the_newest_metadata() {
        let mut model = Model::new(3);
        model.push("first", None);
        let id = model.entries().next().unwrap().id;
        model.push("second", None);
        assert!(
            model.push("first", Some("line".into())),
            "duplicate was rejected"
        );

        assert_eq!(model.len(), 2);
        let first = model.entries().next().unwrap();
        assert_eq!(first.id, id);
        assert!(first.text.as_ref() == "first", "wrong entry moved first");
        assert!(
            first.metadata.as_deref() == Some("line"),
            "metadata was lost"
        );
    }

    #[test]
    fn capacity_drops_the_oldest_entries_and_shrinking_trims_at_once() {
        let mut model = Model::new(2);
        for text in ["first", "second", "third"] {
            model.push(text, None);
        }
        assert_eq!(model.len(), 2);
        assert!(
            model.entries().all(|entry| entry.text.as_ref() != "first"),
            "oldest entry survived eviction"
        );

        model.set_capacity(0);
        assert_eq!(model.len(), 1);
        assert!(
            model.entries().next().unwrap().text.as_ref() == "third",
            "newest entry was dropped"
        );

        model.set_capacity(usize::MAX);
        for i in 0..2000 {
            model.push(&i.to_string(), None);
        }
        assert_eq!(model.len(), 2000);
    }

    #[test]
    fn empty_text_is_not_recorded() {
        let mut model = Model::new(1);
        assert!(
            !model.push("", Some("line".into())),
            "empty text was accepted"
        );
        assert!(model.is_empty());
    }

    #[test]
    fn removing_entries_keeps_the_order_of_the_rest() {
        let mut model = Model::new(4);
        for text in ["first", "second", "third", "fourth"] {
            model.push(text, None);
        }
        let ids: Vec<_> = model.entries().map(|entry| entry.id).collect();
        model.remove(&[ids[1], ids[3], u64::MAX]);
        assert_eq!(
            model.entries().map(|entry| entry.id).collect::<Vec<_>>(),
            [ids[0], ids[2]]
        );
    }

    #[test]
    fn the_filter_ignores_case_and_vietnamese_marks_and_keeps_newest_first() {
        let mut model = Model::new(3);
        model.push("bản ĐỒ", None);
        model.push("unrelated", None);
        model.push("ba\u{309}n đo\u{302}\u{300} mới", None);
        assert_eq!(model.filter("BẢN đồ"), [0, 2]);
        assert_eq!(model.filter("an D"), [0, 2]);
        assert_eq!(model.filter(""), [0, 1, 2]);
    }

    #[test]
    fn the_filter_looks_only_at_a_bounded_prefix() {
        let mut model = Model::new(1);
        let text = "a".repeat(4094) + "zé outside";
        model.push(&text, None);
        assert_eq!(model.filter("z"), [0]);
        assert!(
            model.filter("outside").is_empty(),
            "matched outside the prefix"
        );
        assert!(
            model.filter("ze").is_empty(),
            "matched across a UTF-8 boundary"
        );
        assert_eq!(model.entries().next().unwrap().text.len(), text.len());
    }

    #[test]
    fn the_row_preview_collapses_whitespace_and_counts_lines() {
        let mut model = Model::new(2);
        model.push("  first\r\n\t second\n", None);
        model.push(&"é".repeat(120), None);

        let mut entries = model.entries();
        let long = entries.next().unwrap();
        assert!(long.preview.ends_with('…'));
        assert_eq!(long.preview.chars().count(), ROW_PREVIEW_CHARS);
        let short = entries.next().unwrap();
        assert!(
            short.preview == "first second",
            "row whitespace was not collapsed"
        );
        assert_eq!(short.lines, 2);
    }

    #[test]
    fn joined_entries_use_single_newlines_and_drop_metadata_for_mixed_picks() {
        let mut model = Model::new(3);
        model.push("third", None);
        model.push("second", None);
        let line = linewise_metadata("first\n");
        model.push("first\n", Some(line.clone()));
        let picks: Vec<_> = model.entries().collect();

        let (joined, metadata) = join(&picks);
        assert!(joined == "first\nsecond\nthird", "wrong join separators");
        assert!(metadata.is_none());
        let (single, metadata) = join(&picks[..1]);
        assert!(single == "first\n", "single entry text changed");
        assert!(
            metadata.as_deref() == Some(line.as_str()),
            "single entry metadata was lost"
        );

        let original_ids: Vec<_> = picks.iter().map(|entry| entry.id).collect();
        model.set_capacity(4);
        model.push(&joined, None);
        let mut entries = model.entries();
        assert!(entries.next().unwrap().text.as_ref() == joined);
        assert!(entries.map(|entry| entry.id).eq(original_ids));
    }

    #[test]
    fn the_joined_preview_stops_at_the_line_and_byte_limits() {
        let mut model = Model::new(3);
        model.push("third", None);
        model.push("second", None);
        model.push("first\n", None);
        let picks: Vec<_> = model.entries().collect();
        assert!(join_preview(&picks, 0).is_empty());
        assert!(
            join_preview(&picks, 2) == "first\nsecond",
            "preview line limit failed"
        );
        assert!(join_preview(&picks, 3) == join(&picks).0);

        let long = "a".repeat(4095) + "é";
        model.push(&long, None);
        let picks: Vec<_> = model.entries().collect();
        let preview = join_preview(&picks, 3);
        assert_eq!(preview.len(), 4095 + "\nfirst\nsecond".len());
        assert!(
            preview.ends_with("\nfirst\nsecond"),
            "later picks were missing"
        );
        assert!(join(&picks).0.starts_with(&long));
    }

    #[test]
    fn export_and_restore_round_trip_in_order() {
        let mut model = Model::new(3);
        model.push("older", Some("line".into()));
        model.push("newer", None);

        let saved = model.export();
        assert_eq!(saved.len(), 2);
        assert!(saved[0].0 == "newer", "newest entry was not exported first");
        assert!(saved[1].0 == "older", "oldest entry was not exported last");
        assert!(
            saved[1].1.as_deref() == Some("line"),
            "export lost metadata"
        );
        assert!(Model::restore(saved.clone(), 3).export() == saved);
        assert!(Model::restore(saved.clone(), 1).export() == saved[..1]);
    }
}
