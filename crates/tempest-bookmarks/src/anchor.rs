use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{cell::OnceCell, cmp::Reverse, ops::RangeInclusive};

type LineHash = [u8; 16];
const SEARCH_RADIUS: usize = 200;

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Context {
    line: LineHash,
    previous: Option<LineHash>,
    next: Option<LineHash>,
}

impl Context {
    pub(crate) fn matches_line(self, text: &str) -> bool {
        self.line == line_hash(text)
    }
}

fn line_hash(text: &str) -> LineHash {
    let digest = Sha256::digest(text.trim().as_bytes());
    let mut hash = [0; 16];
    hash.copy_from_slice(&digest[..16]);
    hash
}

pub(crate) struct Lines<'a>(Vec<(&'a str, OnceCell<LineHash>)>);

impl<'a> Lines<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        // As in tempest-text, a final LF starts an empty row.
        Self(
            text.split('\n')
                .map(|line| (line, OnceCell::new()))
                .collect(),
        )
    }

    pub(crate) fn last(&self) -> usize {
        self.0.len() - 1
    }

    pub(crate) fn end_columns(&self) -> Vec<usize> {
        self.0
            .iter()
            .enumerate()
            .map(|(row, (text, _))| {
                // Buffer normalizes CRLF to LF.
                if row < self.last() {
                    text.strip_suffix('\r').unwrap_or(text).len()
                } else {
                    text.len()
                }
            })
            .collect()
    }

    fn hash(&self, line: usize) -> Option<LineHash> {
        let (text, hash) = self.0.get(line)?;
        Some(*hash.get_or_init(|| line_hash(text)))
    }

    pub(crate) fn context(&self, line: usize) -> Option<Context> {
        Some(Context {
            line: self.hash(line)?,
            previous: line.checked_sub(1).and_then(|row| self.hash(row)),
            next: self.hash(line + 1),
        })
    }

    pub(crate) fn locate(&self, stored: usize, context: Context) -> Option<usize> {
        let present = u8::from(context.previous.is_some()) + u8::from(context.next.is_some());
        if self.hash(stored) == Some(context.line)
            && self.neighbour_matches(stored, context) == present
        {
            return Some(stored);
        }

        let nearby = stored.saturating_sub(SEARCH_RADIUS)
            ..=stored.saturating_add(SEARCH_RADIUS).min(self.last());
        self.best_match(nearby, stored, context)
            .or_else(|| self.best_match(0..=self.last(), stored, context))
    }

    fn best_match(
        &self,
        range: RangeInclusive<usize>,
        stored: usize,
        context: Context,
    ) -> Option<usize> {
        range
            .filter(|&line| self.hash(line) == Some(context.line))
            .min_by_key(|&line| {
                (
                    Reverse(self.neighbour_matches(line, context)),
                    line.abs_diff(stored),
                    line,
                )
            })
    }

    fn neighbour_matches(&self, line: usize, context: Context) -> u8 {
        let previous = context
            .previous
            .is_some_and(|hash| line.checked_sub(1).and_then(|row| self.hash(row)) == Some(hash));
        let next = context
            .next
            .is_some_and(|hash| self.hash(line + 1) == Some(hash));
        u8::from(previous) + u8::from(next)
    }
}
