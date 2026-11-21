//! Search deliberately flattens a buffer snapshot once on the calling thread.

use std::{fmt, ops::Range};

use regex::{Regex, RegexBuilder};
use unicode_segmentation::GraphemeCursor;

use crate::{
    Buffer,
    commands::{Class, classify},
};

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
