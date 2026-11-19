//! Background syntax jobs and versioned viewport caches, independent of the toolkit.
use std::{ops::Range, sync::Arc};
use tempest_syntax::{Highlighter, LanguageConfig, Span, SyntaxState, shift_spans};
use tempest_text::{AppliedTransaction, Buffer};

struct Worker {
    #[cfg(test)]
    lifetime: Arc<()>,
    state: SyntaxState,
    highlighter: Highlighter,
}

#[derive(Default)]
pub struct DocumentSyntax {
    worker: Option<Worker>,
    busy: bool,
    pending: Vec<AppliedTransaction>,
    desired: Vec<Range<usize>>,
    completed: Option<(u64, Vec<Range<usize>>)>,
    pub spans: Arc<Vec<Span>>,
    pub generation: u64,
    pub error: Option<String>,
}

pub struct SyntaxJob {
    language: &'static LanguageConfig,
    buffer: Buffer,
    version: u64,
    ranges: Vec<Range<usize>>,
    edits: Vec<AppliedTransaction>,
    worker: Option<Worker>,
}
pub struct SyntaxResult {
    worker: Worker,
    version: u64,
    ranges: Vec<Range<usize>>,
    spans: Vec<Span>,
}

impl DocumentSyntax {
    #[cfg(test)]
    pub(crate) fn worker_lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.worker.as_ref().expect("completed parser").lifetime)
    }

    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        for record in records.iter().filter(|record| !record.edits.is_empty()) {
            shift_spans(Arc::make_mut(&mut self.spans), record);
            self.pending.push(record.clone());
            self.generation += 1;
        }
    }

    pub fn desired(&self) -> Vec<Range<usize>> {
        self.desired.clone()
    }

    pub fn ready(&self, version: u64, ranges: &[Range<usize>]) -> bool {
        self.completed
            .as_ref()
            .is_some_and(|(v, r)| *v == version && r == ranges)
    }

    pub fn request(
        &mut self,
        language: &'static LanguageConfig,
        buffer: Buffer,
        version: u64,
        ranges: Vec<Range<usize>>,
    ) -> Option<SyntaxJob> {
        self.desired = ranges;
        if self.busy || self.error.is_some() || self.ready(version, &self.desired) {
            return None;
        }
        self.busy = true;
        Some(SyntaxJob {
            language,
            buffer,
            version,
            ranges: self.desired.clone(),
            edits: std::mem::take(&mut self.pending),
            worker: self.worker.take(),
        })
    }

    /// A stale result still returns its parser for the next incremental job,
    /// but must never overwrite shifted spans for newer text or another viewport.
    pub fn finish(&mut self, result: Result<SyntaxResult, String>, version: u64) {
        self.busy = false;
        match result {
            Ok(result) => {
                self.worker = Some(result.worker);
                if result.version == version && result.ranges == self.desired {
                    self.completed = Some((version, result.ranges));
                    self.spans = Arc::new(result.spans);
                    self.generation += 1;
                }
            }
            Err(error) => self.error = Some(error),
        }
    }
}

impl SyntaxJob {
    /// This is the only parse/query path; callers move the job to an executor.
    pub fn run(self) -> Result<SyntaxResult, String> {
        let mut worker = match self.worker {
            Some(mut worker) => {
                if !self.edits.is_empty() {
                    for record in &self.edits {
                        worker.state.apply(record);
                    }
                    worker.state.reparse(&self.buffer);
                }
                worker
            }
            None => Worker {
                #[cfg(test)]
                lifetime: Arc::new(()),
                state: SyntaxState::new(self.language, &self.buffer).map_err(|e| e.to_string())?,
                highlighter: Highlighter::new(self.language).map_err(|e| e.to_string())?,
            },
        };
        let spans = self
            .ranges
            .iter()
            .flat_map(|range| {
                worker
                    .highlighter
                    .spans(worker.state.tree(), &self.buffer, range.clone())
            })
            .collect();
        Ok(SyntaxResult {
            worker,
            version: self.version,
            ranges: self.ranges,
            spans,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_syntax::{Token, language_for_path};
    use tempest_text::{Change, SelectionSet, Transaction};

    #[test]
    fn background_syntax_rejects_stale_results_and_keeps_all_edits() {
        let language = language_for_path("a.ts").unwrap();
        let mut buffer = Buffer::new("const message = 'tiếng';");
        let mut syntax = DocumentSyntax::default();
        let range = vec![0..buffer.len_bytes()];
        let first = syntax
            .request(language, buffer.snapshot(), 0, range.clone())
            .unwrap();
        let main = std::thread::current().id();
        let (worker, result) =
            std::thread::spawn(move || (std::thread::current().id(), first.run()))
                .join()
                .unwrap();
        assert_ne!(main, worker);
        syntax.finish(result, 0);
        assert!(syntax.ready(0, &range));
        assert!(syntax.spans.iter().any(|s| s.token == Token::String));
        let mut selections = SelectionSet::caret(0);
        let record = Transaction::new(
            vec![Change::new(0..0, "/*")],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        syntax.edited(&[record]);
        assert_eq!(
            syntax.spans[0].range.start, 2,
            "old colours shift immediately"
        );
        let stale_range = vec![0..buffer.len_bytes()];
        let stale = syntax
            .request(language, buffer.snapshot(), 1, stale_range.clone())
            .unwrap();
        let record = Transaction::new(
            vec![Change::new(
                buffer.len_bytes()..buffer.len_bytes(),
                "*/\nconst fresh = 1;",
            )],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        syntax.edited(&[record]);
        let shifted = syntax.spans.clone();
        let current_range = vec![0..buffer.len_bytes()];
        assert!(
            syntax
                .request(language, buffer.snapshot(), 2, current_range.clone())
                .is_none()
        );
        syntax.finish(stale.run(), 2);
        assert_eq!(
            syntax.spans, shifted,
            "a stale parse must not repaint old bytes"
        );
        assert!(!syntax.ready(2, &current_range));
        let current = syntax
            .request(language, buffer.snapshot(), 2, current_range.clone())
            .unwrap();
        syntax.finish(current.run(), 2);
        assert!(syntax.ready(2, &current_range));
        assert!(syntax.spans.iter().any(|s| s.token == Token::Comment));
        assert!(
            syntax
                .spans
                .iter()
                .any(|s| s.token == Token::Keyword && s.range.start > 20)
        );
        let pending = syntax
            .request(language, buffer.snapshot(), 2, vec![0..2])
            .unwrap();
        assert!(
            syntax
                .request(language, buffer.snapshot(), 2, current_range.clone())
                .is_none()
        );
        let previous = syntax.spans.clone();
        syntax.finish(pending.run(), 2);
        assert_eq!(
            syntax.spans, previous,
            "a stale viewport must not replace the current one"
        );
    }
}
