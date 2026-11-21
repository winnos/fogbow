//! Search deliberately flattens a buffer snapshot once on the calling thread.

use std::{fmt, ops::Range};

use regex::{Captures, Regex, RegexBuilder};
use unicode_segmentation::GraphemeCursor;

use crate::{
    Buffer, Change, SelectionSet, TextError, Transaction,
    commands::{Class, classify},
};

/// Per-thread counts of full-buffer search operations for integration tests.
#[cfg(feature = "test-support")]
pub mod search_calls {
    use std::cell::Cell;
    thread_local! {
        static CALLS: Cell<usize> = const { Cell::new(0) };
        static REPLACEMENTS: Cell<usize> = const { Cell::new(0) };
    }
    pub(super) fn record() {
        CALLS.with(|calls| calls.set(calls.get() + 1));
    }
    pub fn count() -> usize {
        CALLS.with(Cell::get)
    }
    pub(super) fn record_replacement() {
        record();
        REPLACEMENTS.with(|calls| calls.set(calls.get() + 1));
    }
    pub fn replacements() -> usize {
        REPLACEMENTS.with(Cell::get)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchError {
    pub message: String,
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SearchError {}

#[derive(Clone, Debug)]
pub struct SearchQuery {
    regex: Regex,
    options: SearchOptions,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Matches {
    pub ranges: Vec<Range<usize>>,
    pub capped: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Seek {
    AtOrAfter,
    After,
    Before,
}

pub fn escape(text: &str) -> String {
    regex::escape(text)
}

impl SearchQuery {
    pub fn new(pattern: &str, options: SearchOptions) -> Result<Option<Self>, SearchError> {
        if pattern.is_empty() {
            return Ok(None);
        }
        let pattern = if options.regex {
            normalize_pattern(pattern)
        } else {
            escape(pattern)
        };
        let regex = RegexBuilder::new(&pattern)
            .multi_line(true)
            .case_insensitive(!options.case_sensitive)
            .build()
            .map_err(|error| {
                let message = error.to_string();
                SearchError {
                    message: if message.contains("look-around") {
                        "Look-around is not supported".into()
                    } else if message.contains("backreferences") {
                        "Backreferences are not supported".into()
                    } else {
                        message.lines().map(str::trim).collect::<Vec<_>>().join(" ")
                    },
                }
            })?;
        Ok(Some(Self { regex, options }))
    }

    pub fn find(
        &self,
        buffer: &Buffer,
        scope: &[Range<usize>],
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Matches> {
        #[cfg(feature = "test-support")]
        search_calls::record();
        if cancelled() {
            return None;
        }
        let text = buffer.to_string();
        if cancelled() {
            return None;
        }
        let mut scan = Scan::new(self, buffer, &text, scope);
        let mut ranges = Vec::new();
        loop {
            let range = scan.next(&mut || cancelled());
            match range {
                Err(()) => return None,
                Ok(None) => {
                    return Some(Matches {
                        ranges,
                        capped: false,
                    });
                }
                Ok(Some(_)) if ranges.len() == limit => {
                    return Some(Matches {
                        ranges,
                        capped: true,
                    });
                }
                Ok(Some(range)) => ranges.push(range),
            }
        }
    }

    pub fn seek(
        &self,
        buffer: &Buffer,
        scope: &[Range<usize>],
        from: usize,
        seek: Seek,
    ) -> Option<Range<usize>> {
        #[cfg(feature = "test-support")]
        search_calls::record();
        let text = buffer.to_string();
        let mut scan = Scan::new(self, buffer, &text, scope);
        let mut first = None;
        let mut last = None;
        let mut before = None;
        while let Some(range) = scan.next(&mut || false).unwrap() {
            first.get_or_insert_with(|| range.clone());
            match seek {
                Seek::AtOrAfter if range.start >= from => return Some(range),
                Seek::After if range.start > from => return Some(range),
                Seek::Before if range.start < from => before = Some(range.clone()),
                _ => {}
            }
            last = Some(range);
        }
        if seek == Seek::Before {
            before.or(last)
        } else {
            first
        }
    }

    pub fn replacement(
        &self,
        buffer: &Buffer,
        scope: &[Range<usize>],
        range: Range<usize>,
        template: &ReplaceTemplate,
    ) -> Option<String> {
        #[cfg(feature = "test-support")]
        search_calls::record_replacement();
        let text = buffer.to_string();
        let mut scan = Scan::new(self, buffer, &text, scope);
        while let Some(found) = scan.next(&mut || false).unwrap() {
            if found == range {
                return Some(template.expand(&self.regex.captures_at(&text, range.start)?));
            }
            if found.start > range.start {
                break;
            }
        }
        None
    }

    /// Expand a match already validated against this buffer's canonical sequence.
    /// One surrounding scalar on each side preserves assertions within the match.
    /// If truncating the suffix changes the winning alternative, use full context.
    pub fn replacement_for_match(
        &self,
        buffer: &Buffer,
        range: Range<usize>,
        template: &ReplaceTemplate,
    ) -> Option<String> {
        buffer.validate_range(&range).ok()?;
        let start_char = buffer.rope.byte_to_char(range.start).saturating_sub(1);
        let end_char = (buffer.rope.byte_to_char(range.end) + 1).min(buffer.rope.len_chars());
        let start = buffer.rope.char_to_byte(start_char);
        let end = buffer.rope.char_to_byte(end_char);
        let text = buffer.slice(start..end).ok()?.to_string();
        let local = range.start - start..range.end - start;
        if let Some(captures) = self.regex.captures_at(&text, local.start)
            && captures.get(0)?.range() == local
        {
            return Some(template.expand(&captures));
        }
        #[cfg(feature = "test-support")]
        search_calls::record();
        let text = buffer.to_string();
        let captures = self.regex.captures_at(&text, range.start)?;
        (captures.get(0)?.range() == range).then(|| template.expand(&captures))
    }

    pub fn replacements(
        &self,
        buffer: &Buffer,
        scope: &[Range<usize>],
        template: &ReplaceTemplate,
        limit: usize,
    ) -> Replacements {
        #[cfg(feature = "test-support")]
        search_calls::record();
        let text = buffer.to_string();
        let mut scan = Scan::new(self, buffer, &text, scope);
        let mut edits = Vec::new();
        while let Some(range) = scan.next(&mut || false).unwrap() {
            if edits.len() == limit {
                return Replacements {
                    edits,
                    capped: true,
                };
            }
            let captures = self.regex.captures_at(&text, range.start).unwrap();
            edits.push((range, template.expand(&captures)));
        }
        Replacements {
            edits,
            capped: false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Replacements {
    pub edits: Vec<(Range<usize>, String)>,
    pub capped: bool,
}

#[derive(Clone, Debug)]
pub struct ReplaceTemplate {
    parts: Vec<TemplatePart>,
}

#[derive(Clone, Debug)]
enum TemplatePart {
    Text(String),
    Group(usize),
    NextCase(bool),
    RunCase(bool),
    EndCase,
}

impl ReplaceTemplate {
    pub fn parse(text: &str, query: &SearchQuery) -> Result<Self, SearchError> {
        if !query.options.regex {
            return Ok(Self {
                parts: vec![TemplatePart::Text(text.into())],
            });
        }
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            let part = match ch {
                '$' if chars.peek() == Some(&'$') => {
                    chars.next();
                    literal.push('$');
                    continue;
                }
                '$' if chars.peek() == Some(&'{') => {
                    chars.next();
                    let mut name = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(ch) => name.push(ch),
                            None => {
                                return Err(SearchError {
                                    message: "Unterminated ${ in the replacement".into(),
                                });
                            }
                        }
                    }
                    let index = name
                        .parse::<usize>()
                        .ok()
                        .filter(|&index| index < query.regex.captures_len())
                        .or_else(|| {
                            query
                                .regex
                                .capture_names()
                                .position(|group| group == Some(name.as_str()))
                        })
                        .ok_or_else(|| unknown_group(&format!("${{{name}}}")))?;
                    TemplatePart::Group(index)
                }
                '$' if chars.peek().is_some_and(char::is_ascii_digit) => {
                    let first = chars.next().unwrap();
                    let mut index = first.to_digit(10).unwrap() as usize;
                    if let Some(second) = chars.peek().and_then(|ch| ch.to_digit(10)) {
                        let both = index * 10 + second as usize;
                        if both < query.regex.captures_len() {
                            index = both;
                            chars.next();
                        }
                    }
                    if index >= query.regex.captures_len() {
                        return Err(unknown_group(&format!("${first}")));
                    }
                    TemplatePart::Group(index)
                }
                '\\' => match chars.next() {
                    Some('u') => TemplatePart::NextCase(true),
                    Some('l') => TemplatePart::NextCase(false),
                    Some('U') => TemplatePart::RunCase(true),
                    Some('L') => TemplatePart::RunCase(false),
                    Some('E') => TemplatePart::EndCase,
                    Some('n') => {
                        literal.push('\n');
                        continue;
                    }
                    Some('t') => {
                        literal.push('\t');
                        continue;
                    }
                    Some('r') if chars.clone().take(2).eq(['\\', 'n']) => {
                        chars.next();
                        chars.next();
                        literal.push('\n');
                        continue;
                    }
                    Some(ch @ ('\\' | '$')) => {
                        literal.push(ch);
                        continue;
                    }
                    Some(ch) => {
                        literal.push('\\');
                        literal.push(ch);
                        continue;
                    }
                    None => {
                        literal.push('\\');
                        continue;
                    }
                },
                ch => {
                    literal.push(ch);
                    continue;
                }
            };
            if !literal.is_empty() {
                parts.push(TemplatePart::Text(std::mem::take(&mut literal)));
            }
            parts.push(part);
        }
        if !literal.is_empty() {
            parts.push(TemplatePart::Text(literal));
        }
        Ok(Self { parts })
    }

    fn expand(&self, captures: &Captures<'_>) -> String {
        let mut result = String::new();
        let mut next_case = None;
        let mut run_case = None;
        for part in &self.parts {
            let text = match part {
                TemplatePart::Text(text) => text.as_str(),
                TemplatePart::Group(index) => {
                    captures.get(*index).map_or("", |group| group.as_str())
                }
                TemplatePart::NextCase(upper) => {
                    next_case = Some(*upper);
                    continue;
                }
                TemplatePart::RunCase(upper) => {
                    run_case = Some(*upper);
                    continue;
                }
                TemplatePart::EndCase => {
                    run_case = None;
                    continue;
                }
            };
            for ch in text.chars() {
                match next_case.take().or(run_case) {
                    Some(true) => result.extend(ch.to_uppercase()),
                    Some(false) => result.extend(ch.to_lowercase()),
                    None => result.push(ch),
                }
            }
        }
        result
    }
}

fn unknown_group(reference: &str) -> SearchError {
    SearchError {
        message: format!("Unknown group {reference} in the replacement"),
    }
}

/// Map the old selections through ordered, disjoint replacements in one transaction.
pub fn replace_transaction(
    buffer: &Buffer,
    selections: &SelectionSet,
    edits: &[(Range<usize>, String)],
) -> Result<Transaction, TextError> {
    let mut changes: Vec<_> = edits
        .iter()
        .map(|(range, text)| Change::new(range.clone(), text))
        .collect();
    changes.sort_by_key(|change| (change.range.start, change.range.end));
    let mut ends = Vec::with_capacity(changes.len());
    let (mut old_cursor, mut new_cursor) = (0, 0);
    for change in &changes {
        buffer.validate_range(&change.range)?;
        if change.range.start < old_cursor {
            return Err(TextError::InvalidRange {
                start: change.range.start,
                end: old_cursor,
                len: buffer.len_bytes(),
            });
        }
        new_cursor += change.range.start - old_cursor + change.text().len();
        old_cursor = change.range.end;
        ends.push(new_cursor);
    }
    let map = |byte| {
        let index = changes.partition_point(|change| change.range.end <= byte);
        if index < changes.len() && byte >= changes[index].range.start {
            ends[index]
        } else if index > 0 {
            ends[index - 1] + byte - changes[index - 1].range.end
        } else {
            byte
        }
    };
    let mut after = selections.clone();
    for selection in &mut after.selections {
        buffer.validate_range(&selection.range())?;
        selection.anchor = map(selection.anchor);
        selection.head = map(selection.head);
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

// Process escape tokens so an escaped backslash cannot introduce a CRLF escape.
fn normalize_pattern(pattern: &str) -> String {
    let mut chars = pattern.chars().peekable();
    let mut result = String::new();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                if next == 'r' && chars.clone().take(2).eq(['\\', 'n']) {
                    chars.next();
                    chars.next();
                    result.push_str("\\n");
                } else {
                    result.push('\\');
                    result.push(next);
                }
                continue;
            }
        }
        result.push(ch);
    }
    result
}

struct Scan<'a> {
    query: &'a SearchQuery,
    buffer: &'a Buffer,
    text: &'a str,
    scope: &'a [Range<usize>],
    cursor: usize,
    candidates: usize,
}

impl<'a> Scan<'a> {
    fn new(
        query: &'a SearchQuery,
        buffer: &'a Buffer,
        text: &'a str,
        scope: &'a [Range<usize>],
    ) -> Self {
        Self {
            query,
            buffer,
            text,
            scope,
            cursor: 0,
            candidates: 0,
        }
    }

    fn next(&mut self, cancelled: &mut dyn FnMut() -> bool) -> Result<Option<Range<usize>>, ()> {
        while self.cursor <= self.text.len() {
            if self.candidates > 0 && self.candidates.is_multiple_of(1024) && cancelled() {
                return Err(());
            }
            let Some(found) = self.query.regex.find_at(self.text, self.cursor) else {
                return Ok(None);
            };
            self.candidates += 1;
            let range = found.range();
            let accepted = self.accepts(&range);
            // A rejected candidate must not hide a later overlapping candidate.
            self.cursor = if accepted && !range.is_empty() {
                range.end
            } else {
                range.start
                    + self.text[range.start..]
                        .chars()
                        .next()
                        .map_or(1, char::len_utf8)
            };
            if accepted {
                return Ok(Some(range));
            }
        }
        Ok(None)
    }

    fn accepts(&self, range: &Range<usize>) -> bool {
        if ![range.start, range.end].into_iter().all(|byte| {
            GraphemeCursor::new(byte, self.text.len(), true)
                .is_boundary(self.text, 0)
                .unwrap()
        }) {
            return false;
        }
        if !self.scope.is_empty()
            && !self
                .scope
                .iter()
                .any(|scope| scope.start <= range.start && range.end <= scope.end)
        {
            return false;
        }
        if !self.query.options.whole_word || range.is_empty() {
            return true;
        }
        let next = |byte| {
            GraphemeCursor::new(byte, self.text.len(), true)
                .next_boundary(self.text, 0)
                .unwrap()
        };
        let previous = |byte| {
            GraphemeCursor::new(byte, self.text.len(), true)
                .prev_boundary(self.text, 0)
                .unwrap()
        };
        let word = |range| classify(self.buffer, range) == Class::Word;
        !(word(range.start..next(range.start).unwrap())
            && previous(range.start).is_some_and(|byte| word(byte..range.start))
            || word(previous(range.end).unwrap()..range.end)
                && next(range.end).is_some_and(|byte| word(range.end..byte)))
    }
}
