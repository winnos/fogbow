//! Background syntax jobs and versioned viewport caches, independent of the toolkit.
use super::actions::ActionId;
use super::color_swatches::{ScanJob, SwatchState, Swatches, script};
use super::folds::{Fold, Folds};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tempest_syntax::{
    FoldCandidate, Highlighter, LanguageConfig, Span, SyntaxState, TreeSnapshot,
    html_tags::edited_ranges, shift_spans,
};
use tempest_text::{AppliedTransaction, Buffer};

macro_rules! syntax_commands {
    ($($id:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub enum SyntaxCommand { $($id),* }

        impl TryFrom<ActionId> for SyntaxCommand {
            type Error = ();
            fn try_from(id: ActionId) -> Result<Self, Self::Error> {
                match id {
                    $(ActionId::$id => Ok(Self::$id),)*
                    _ => Err(()),
                }
            }
        }
        impl From<SyntaxCommand> for ActionId {
            fn from(command: SyntaxCommand) -> Self {
                match command { $(SyntaxCommand::$id => Self::$id,)* }
            }
        }
    };
}
syntax_commands! {
    ReindentLines,
    ToggleComment,
    Fold,
    ToggleBlockComment,
    MoveToMatchingBracket,
    MoveToBlockStart,
    MoveToBlockEnd,
    ExpandSelection,
    ShrinkSelection,
    DuplicateLine,
    PreviousMember,
    NextMember,
    SelectToPreviousMember,
    SelectToNextMember,
    SelectToBlockStart,
    SelectToBlockEnd,
    CompleteStatement,
}
impl SyntaxCommand {
    pub(crate) fn waits_for_tree(self) -> bool {
        !matches!(self, Self::ShrinkSelection | Self::DuplicateLine)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingCommand {
    pub id: SyntaxCommand,
    pub version: u64,
    pub deadline: Duration,
}

pub(crate) struct CommandContext {
    pub settings: super::settings::Settings,
    pub paths: Option<tempest_syntax::CommentConfigPaths>,
    pub epoch: std::time::Instant,
}
impl Default for CommandContext {
    fn default() -> Self {
        Self {
            settings: Default::default(),
            paths: None,
            epoch: std::time::Instant::now(),
        }
    }
}

struct Worker {
    #[cfg(test)]
    lifetime: Arc<()>,
    state: SyntaxState,
    highlighter: Highlighter,
    sfc: Option<tempest_syntax::sfc::Blocks>,
}

#[derive(Default)]
pub struct DocumentSyntax {
    language: Option<&'static str>,
    language_revision: u64,
    worker: Option<Worker>,
    job: Option<u64>,
    pending: Vec<AppliedTransaction>,
    desired: Vec<Range<usize>>,
    header_windows: Vec<Range<usize>>,
    completed: Option<(u64, Vec<Range<usize>>)>,
    candidates_completed: Option<(u64, Vec<Range<usize>>)>,
    pub(crate) candidates: Arc<Vec<FoldCandidate>>,
    validation: Option<Vec<Fold>>,
    published: Option<(u64, TreeSnapshot)>,
    /// The last stable tag tree and its edits, retained across unstable publications.
    stable_tag_base: Option<(TreeSnapshot, Vec<AppliedTransaction>)>,
    /// Every record applied after the published tree's version, in order.
    unpublished: Vec<AppliedTransaction>,
    /// How many of `unpublished` the in-flight job covers.
    in_job: usize,
    pub pending_command: Option<PendingCommand>,
    pub(crate) command_context: CommandContext,
    pub expansion: super::expand::Expansion,
    pub spans: Arc<Vec<Span>>,
    pub generation: u64,
    pub error: Option<String>,
    /// The accept a deferred Complete Current Statement joins for one undo step.
    pub(crate) statement_group: Option<tempest_text::UndoGroupToken>,
    syntax_errors: Option<Vec<tempest_syntax::syntax_errors::SyntaxError>>,
    pub(crate) swatches: SwatchState,
    blocks: Option<(u64, Arc<[tempest_syntax::sfc::Block]>)>,
}

static NEXT_JOB: AtomicU64 = AtomicU64::new(0);

pub struct SyntaxJob {
    id: u64,
    language: &'static LanguageConfig,
    buffer: Buffer,
    version: u64,
    ranges: Vec<Range<usize>>,
    header_windows: Vec<Range<usize>>,
    suspect_windows: Vec<Range<usize>>,
    edits: Vec<AppliedTransaction>,
    worker: Option<Worker>,
    collect_errors: bool,
}
pub struct SyntaxResult {
    id: u64,
    result: Result<CompletedSyntax, String>,
}

struct CompletedSyntax {
    worker: Worker,
    version: u64,
    ranges: Vec<Range<usize>>,
    spans: Vec<Span>,
    header_windows: Vec<Range<usize>>,
    candidates: Vec<FoldCandidate>,
    validation: Option<Vec<Fold>>,
    syntax_errors: Option<Vec<tempest_syntax::syntax_errors::SyntaxError>>,
    script_swatches: Option<Swatches>,
    blocks: Option<Arc<[tempest_syntax::sfc::Block]>>,
}

impl DocumentSyntax {
    pub(crate) fn sync_language<'a>(
        &mut self,
        folds: &mut Folds,
        parked: impl IntoIterator<Item = &'a mut Folds>,
        language: Option<&'static str>,
    ) -> bool {
        let parser_changed = self.set_language(language);
        let mut changed = folds.set_language(language) || parser_changed;
        for folds in parked {
            if parser_changed {
                folds.clear();
            }
            changed |= folds.set_language(language);
        }
        changed
    }

    fn set_language(&mut self, language: Option<&'static str>) -> bool {
        if self.language == language {
            return false;
        }
        let changed = self.language_revision != 0;
        self.language = language;
        self.language_revision += 1;
        if changed {
            self.worker = None;
            self.job = None;
            self.pending.clear();
            self.completed = None;
            self.candidates_completed = None;
            self.candidates = Arc::default();
            self.published = None;
            self.stable_tag_base = None;
            self.unpublished.clear();
            self.in_job = 0;
            self.expansion.clear();
            self.spans = Arc::default();
            self.swatches = SwatchState::default();
            self.blocks = None;
            self.error = None;
            self.generation += 1;
        }
        changed
    }

    pub fn tree(&self, version: u64) -> Option<&TreeSnapshot> {
        self.published
            .as_ref()
            .filter(|(v, _)| *v == version)
            .map(|(_, tree)| tree)
    }

    pub fn blocks(&self, version: u64) -> Option<&[tempest_syntax::sfc::Block]> {
        self.blocks
            .as_ref()
            .filter(|(published, _)| *published == version)
            .map(|(_, blocks)| blocks.as_ref())
    }

    /// A published tree brought to `buffer` by the records since it.
    pub(crate) fn caught_up_tree(
        &self,
        language: &LanguageConfig,
        buffer: &Buffer,
    ) -> Option<TreeSnapshot> {
        let (_, tree) = self.published.as_ref()?;
        let (tree, edits) = self
            .stable_tag_base
            .as_ref()
            .map_or((tree, self.unpublished.as_slice()), |(tree, edits)| {
                (tree, edits.as_slice())
            });
        tree.clone()
            .reparse_after_edits(language, buffer, edits)
            .ok()
    }

    pub(crate) fn edited_tree(
        &self,
        preview: &AppliedTransaction,
    ) -> Option<(TreeSnapshot, Vec<Range<usize>>)> {
        let edit = |tree: &TreeSnapshot, records: &[AppliedTransaction]| {
            let ranges = edited_ranges(records.iter().chain(std::iter::once(preview)))?;
            let tree = tree.edited(records).edited(std::slice::from_ref(preview));
            Some((tree, ranges))
        };
        if let Some((tree, records)) = &self.stable_tag_base
            && let Some(edited) = edit(tree, records)
        {
            return Some(edited);
        }
        let (_, tree) = self.published.as_ref()?;
        edit(tree, &self.unpublished)
    }

    pub(crate) fn request_swatches(&mut self, buffer: &Buffer, version: u64) -> Option<ScanJob> {
        let (parsed, tree) = self.published.as_ref()?;
        if *parsed != version {
            return None;
        }
        self.swatches
            .request(self.language?, version, &self.desired, tree, buffer)
    }

    pub(crate) fn swatches_settled(&self, version: u64) -> bool {
        self.language
            .is_none_or(|language| self.swatches.settled(language, version, &self.desired))
    }

    pub fn take_pending(
        &mut self,
        version: u64,
        now: Duration,
        force: bool,
    ) -> Option<SyntaxCommand> {
        let pending = self.pending_command?;
        if force
            || pending.version != version
            || self.tree(version).is_some()
            || now >= pending.deadline
        {
            self.pending_command = None;
            Some(pending.id)
        } else {
            None
        }
    }
    #[cfg(test)]
    pub(crate) fn worker_lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.worker.as_ref().expect("completed parser").lifetime)
    }

    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        if let Some((_, edits)) = &mut self.stable_tag_base {
            if edited_ranges(edits.iter().chain(records)).is_some() {
                edits.extend(
                    records
                        .iter()
                        .filter(|record| !record.edits.is_empty())
                        .cloned(),
                );
            } else {
                self.stable_tag_base = None;
            }
        }
        for record in records.iter().filter(|record| !record.edits.is_empty()) {
            shift_spans(Arc::make_mut(&mut self.spans), record);
            self.swatches.snapshot = self.swatches.snapshot.shifted(record);
            shift_candidates(Arc::make_mut(&mut self.candidates), record);
            self.pending.push(record.clone());
            self.unpublished.push(record.clone());
            self.generation += 1;
        }
    }

    pub(crate) fn set_header_windows(&mut self, ranges: Vec<Range<usize>>) {
        self.header_windows = ranges;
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
        self.set_language(Some(language.id));
        self.desired = ranges;
        let candidates_ready = self
            .candidates_completed
            .as_ref()
            .is_some_and(|(v, windows)| *v == version && *windows == self.header_windows);
        if self.job.is_some()
            || self.error.is_some()
            || (self.ready(version, &self.desired) && candidates_ready)
        {
            return None;
        }
        let id = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
        self.job = Some(id);
        self.in_job = self.unpublished.len();
        Some(SyntaxJob {
            id,
            language,
            buffer,
            version,
            ranges: self.desired.clone(),
            header_windows: self.header_windows.clone(),
            suspect_windows: Vec::new(),
            edits: std::mem::take(&mut self.pending),
            worker: self.worker.take(),
            collect_errors: self.tree(version).is_none()
                && matches!(language.id, "javascript" | "typescript" | "tsx"),
        })
    }

    /// A stale result still returns its parser for the next incremental job,
    /// but must never overwrite shifted spans for newer text or another viewport.
    pub fn finish(&mut self, result: SyntaxResult, version: u64) -> bool {
        if self.job != Some(result.id) {
            return false;
        }
        self.job = None;
        self.validation = None;
        match result.result {
            Ok(result) => {
                let tree = result.worker.state.snapshot();
                let stable = tree.has_stable_tag_context();
                let previous = self.published.replace((result.version, tree));
                if stable {
                    self.stable_tag_base = None;
                } else if let Some((_, tree)) = previous
                    && tree.has_stable_tag_context()
                    && edited_ranges(&self.unpublished).is_some()
                {
                    // Keep all records since the old publication, including
                    // those covered by the job that just returned.
                    self.stable_tag_base = Some((tree, self.unpublished.clone()));
                }
                self.unpublished.drain(..self.in_job);
                self.in_job = 0;
                self.worker = Some(result.worker);
                let candidates_ready =
                    result.version == version && result.header_windows == self.header_windows;
                let highlights_ready = result.version == version && result.ranges == self.desired;
                let candidates_changed =
                    candidates_ready && self.candidates.as_slice() != result.candidates;
                if candidates_ready {
                    self.candidates_completed = Some((version, result.header_windows));
                    self.candidates = Arc::new(result.candidates);
                }
                if highlights_ready {
                    if let Some(swatches) = result.script_swatches {
                        self.swatches
                            .publish(version, result.ranges.clone(), swatches);
                    }
                    self.completed = Some((version, result.ranges));
                    self.spans = Arc::new(result.spans);
                }
                if highlights_ready || candidates_changed {
                    self.generation += 1;
                }
                if result.version == version {
                    self.blocks = result.blocks.map(|blocks| (version, blocks));
                    self.validation = result.validation;
                    self.syntax_errors = result.syntax_errors;
                }
            }
            Err(error) => self.error = Some(error),
        }
        true
    }

    /// Fold validation from the job that `finish` just accepted, for the current version only.
    pub(crate) fn take_validation(&mut self) -> Option<Vec<Fold>> {
        self.validation.take()
    }

    pub(crate) fn take_syntax_errors(
        &mut self,
    ) -> Option<Vec<tempest_syntax::syntax_errors::SyntaxError>> {
        self.syntax_errors.take()
    }
}

impl SyntaxJob {
    pub(crate) fn with_fold_validation<'a>(
        mut self,
        folds: impl IntoIterator<Item = &'a Folds>,
    ) -> Self {
        // The syntax query unions and deduplicates the collected windows.
        self.suspect_windows = folds
            .into_iter()
            .flat_map(|folds| folds.suspect_windows(&self.buffer))
            .collect();
        self
    }

    /// This is the only parse/query path; callers move the job to an executor.
    pub fn run(self) -> SyntaxResult {
        SyntaxResult {
            id: self.id,
            result: self.parse(),
        }
    }

    fn parse(self) -> Result<CompletedSyntax, String> {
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
                sfc: None,
            },
        };
        let syntax_errors = self
            .collect_errors
            .then(|| worker.state.syntax_errors(&self.buffer, 100));
        if self.language.id == "html" {
            tempest_syntax::html_tags::prepare_tag_context(&worker.state.snapshot(), &self.buffer);
        }
        let spans = self
            .ranges
            .iter()
            .flat_map(|range| {
                worker
                    .highlighter
                    .spans(worker.state.tree(), &self.buffer, range.clone())
            })
            .collect();
        let (spans, blocks) =
            if let Some(flavour) = tempest_syntax::sfc::Flavour::for_language(self.language.id) {
                let (spans, blocks) = super::sfc_syntax::highlight(
                    &mut worker.sfc,
                    &worker.state,
                    &self.buffer,
                    flavour,
                    &self.edits,
                    &self.ranges,
                    spans,
                );
                (spans, Some(blocks))
            } else {
                (spans, None)
            };
        let candidates = if self.header_windows.is_empty() {
            Vec::new()
        } else {
            tempest_syntax::fold_candidates(
                &worker.state.snapshot(),
                &self.buffer,
                self.language.id,
                &self.header_windows,
            )
        };
        let validation = (!self.suspect_windows.is_empty()).then(|| {
            let mut folds: Vec<_> = tempest_syntax::structure::fold_candidates_in_windows(
                &worker.state.snapshot(),
                &self.buffer,
                self.language.id,
                &self.suspect_windows,
            )
            .iter()
            .filter_map(|candidate| Fold::from_candidate(&self.buffer, candidate))
            .collect();
            folds.sort_by_key(|fold| (fold.start, fold.end));
            folds
        });
        // Keep script swatches on the same syntax pass as script highlighting.
        // Stylesheets use the separate scan to keep up with large-file scrolling.
        let script_swatches = (!self.ranges.is_empty() && script(self.language.id)).then(|| {
            Swatches::scan(
                &worker.state.snapshot(),
                &self.buffer,
                self.language.id,
                &self.ranges,
            )
        });
        Ok(CompletedSyntax {
            worker,
            version: self.version,
            ranges: self.ranges,
            spans,
            header_windows: self.header_windows,
            candidates,
            validation,
            syntax_errors,
            script_swatches,
            blocks,
        })
    }
}

pub(crate) fn shift_candidates(candidates: &mut Vec<FoldCandidate>, record: &AppliedTransaction) {
    for edit in &record.edits {
        candidates.retain_mut(|candidate| {
            if candidate.end <= edit.old_range.start {
                return true;
            }
            if candidate.start < edit.old_range.end {
                return false;
            }
            let shift = |byte| edit.new_range.end + (byte - edit.old_range.end);
            candidate.start = shift(candidate.start);
            candidate.end = shift(candidate.end);
            if let Some(closer) = &mut candidate.closer {
                *closer = shift(closer.start)..shift(closer.end);
            }
            true
        });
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

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    fn syntax() -> DocumentSyntax {
        let mut syntax = DocumentSyntax::default();
        let buffer = Buffer::new("f(a);");
        let job = syntax
            .request(
                tempest_syntax::language_for_path("a.ts").unwrap(),
                buffer,
                7,
                vec![0..5],
            )
            .unwrap();
        syntax.finish(job.run(), 7);
        syntax
    }
    #[test]
    fn finished_job_publishes_the_tree_with_its_version() {
        let syntax = syntax();
        assert_eq!(
            tempest_syntax::structure::ancestor_ranges(syntax.tree(7).unwrap(), 2..3),
            vec![2..3, 1..4, 0..4, 0..5]
        );
    }
    #[test]
    fn tree_is_not_offered_for_a_newer_document_version() {
        assert!(syntax().tree(8).is_none());
    }
    #[test]
    fn tree_survives_while_the_next_job_runs() {
        let mut syntax = syntax();
        let snapshot = syntax.tree(7).unwrap().clone();
        let _job = syntax
            .request(
                tempest_syntax::language_for_path("a.ts").unwrap(),
                Buffer::new("f(a);"),
                7,
                vec![0..1],
            )
            .unwrap();
        assert!(syntax.tree(7).is_some());
        assert_eq!(
            tempest_syntax::structure::ancestor_ranges(&snapshot, 2..3)[0],
            2..3
        );
    }
    #[test]
    fn pending_command_runs_when_the_tree_for_its_version_arrives() {
        let mut syntax = DocumentSyntax::default();
        syntax.pending_command = Some(PendingCommand {
            id: SyntaxCommand::DuplicateLine,
            version: 7,
            deadline: Duration::from_millis(100),
        });
        assert_eq!(syntax.take_pending(7, Duration::ZERO, false), None);
        let job = syntax
            .request(
                tempest_syntax::language_for_path("a.ts").unwrap(),
                Buffer::new("f(a);"),
                7,
                vec![0..5],
            )
            .unwrap();
        syntax.finish(job.run(), 7);
        assert_eq!(
            syntax.take_pending(7, Duration::ZERO, false),
            Some(SyntaxCommand::DuplicateLine)
        );
        assert!(syntax.pending_command.is_none());
    }
    #[test]
    fn pending_command_survives_a_document_version_change() {
        for force in [false, true] {
            let mut syntax = DocumentSyntax::default();
            syntax.pending_command = Some(PendingCommand {
                id: SyntaxCommand::MoveToMatchingBracket,
                version: 7,
                deadline: Duration::from_millis(100),
            });
            assert_eq!(
                syntax.take_pending(8, Duration::from_millis(100), force),
                Some(SyntaxCommand::MoveToMatchingBracket)
            );
        }
    }
    #[test]
    fn pending_command_falls_back_at_the_deadline() {
        let mut syntax = DocumentSyntax::default();
        syntax.pending_command = Some(PendingCommand {
            id: SyntaxCommand::DuplicateLine,
            version: 7,
            deadline: Duration::from_millis(100),
        });
        assert_eq!(
            syntax.take_pending(7, Duration::from_millis(99), false),
            None
        );
        assert_eq!(
            syntax.take_pending(7, Duration::from_millis(100), false),
            Some(SyntaxCommand::DuplicateLine)
        );
    }
}

#[cfg(test)]
mod stable_tag_base_tests {
    use super::*;
    use tempest_syntax::{LanguageConfig, emmet_context, html_tags, language_for_path};
    use tempest_text::{Change, SelectionSet, Transaction};

    fn html() -> (&'static LanguageConfig, Buffer, usize) {
        let mut text = String::from("<!doctype html>\n<html><body>\n");
        let first = text.len();
        for index in 0..2_000 {
            text.push_str(&format!("<div class=\"item-{index}\">Item {index}</div>\n"));
        }
        text.push_str("</body></html>\n");
        assert!(text.len() > html_tags::TAG_WINDOW_BYTES);
        (
            language_for_path("a.html").unwrap(),
            Buffer::new(&text),
            first,
        )
    }

    fn insert(buffer: &mut Buffer, inserts: &[(usize, &str)]) -> AppliedTransaction {
        let mut selections = SelectionSet::caret(inserts[0].0);
        let changes = inserts
            .iter()
            .map(|&(at, text)| Change::new(at..at, text))
            .collect();
        Transaction::new(changes, selections.clone(), selections.clone())
            .apply(buffer, &mut selections)
            .unwrap()
    }

    fn publish(
        syntax: &mut DocumentSyntax,
        language: &'static LanguageConfig,
        buffer: &Buffer,
        version: u64,
    ) {
        let job = syntax
            .request(language, buffer.snapshot(), version, vec![0..64])
            .unwrap();
        syntax.finish(job.run(), version);
    }

    /// An unfinished tag publishes an error tree while one more edit is pending,
    /// so later tag work starts from the retained stable tree.
    fn with_stable_base() -> (DocumentSyntax, &'static LanguageConfig, Buffer, usize) {
        let (language, mut buffer, first) = html();
        let mut syntax = DocumentSyntax::default();
        publish(&mut syntax, language, &buffer, 0);
        assert!(syntax.tree(0).unwrap().has_stable_tag_context());

        syntax.edited(&[insert(&mut buffer, &[(first, "<section")])]);
        let job = syntax
            .request(language, buffer.snapshot(), 1, vec![0..64])
            .unwrap();
        let close = first + "<section".len();
        syntax.edited(&[insert(&mut buffer, &[(close, "></section>")])]);
        syntax.finish(job.run(), 2);
        let (version, published) = syntax.published.as_ref().unwrap();
        assert_eq!(*version, 1);
        assert!(!published.has_stable_tag_context());
        assert_eq!(syntax.stable_tag_base.as_ref().unwrap().1.len(), 2);

        // A mirrored rename after the error tree was published.
        let partner = close + "></".len() + "section".len();
        syntax.edited(&[insert(&mut buffer, &[(close, "x"), (partner, "x")])]);
        assert!(buffer.serialize()[first..].starts_with("<sectionx></sectionx><div"));
        assert_eq!(syntax.stable_tag_base.as_ref().unwrap().1.len(), 3);
        (syntax, language, buffer, first)
    }

    #[test]
    fn tag_mirror_and_emmet_on_the_retained_stable_tree_match_a_fresh_parse() {
        let (syntax, language, buffer, first) = with_stable_base();
        let caught_up = syntax.caught_up_tree(language, &buffer).unwrap();
        let fresh = SyntaxState::new(language, &buffer).unwrap().snapshot();
        let text = buffer.serialize();
        let mut paired = 0;
        for name in ["sectionx", "div", "body", "html"] {
            for (at, _) in text.match_indices(name).take(3) {
                let selection = at + 1..at + 1;
                let mirrored = html_tags::matching_names(&caught_up, &buffer, selection.clone());
                assert_eq!(
                    mirrored,
                    html_tags::matching_names(&fresh, &buffer, selection),
                    "tag mirror at {at}"
                );
                paired += usize::from(mirrored.is_some());
            }
        }
        assert!(paired >= 6, "the probes must reach real tag pairs");
        let item = text[first..].find("Item 3").unwrap() + first;
        for range in [first + 1..first + 4, item..item + 4, item + 5..item + 6] {
            assert_eq!(
                emmet_context::html(&caught_up, &buffer, range.clone()),
                emmet_context::html(&fresh, &buffer, range.clone()),
                "emmet context at {range:?}"
            );
        }
        assert!(emmet_context::html(&fresh, &buffer, item..item + 4));
    }

    #[test]
    fn tag_mirror_and_emmet_match_a_fresh_parse_with_an_unfinished_tag() {
        for unfinished in ["<span", "<span class=\""] {
            let (mut syntax, language, mut buffer, first) = with_stable_base();
            let at = first
                + buffer.serialize()[first..]
                    .find("<div class=\"item-3\"")
                    .unwrap();
            syntax.edited(&[insert(&mut buffer, &[(at, unfinished)])]);
            assert!(syntax.stable_tag_base.is_some());

            let caught_up = syntax.caught_up_tree(language, &buffer).unwrap();
            let parsed = SyntaxState::new(language, &buffer).unwrap();
            assert!(parsed.tree().root_node().has_error());
            let fresh = parsed.snapshot();
            let text = buffer.serialize();
            let item = text.find("Item 1<").unwrap();
            assert!(emmet_context::html(&fresh, &buffer, item..item + 4));

            let mut pairs = 0;
            for (start, _) in text[..text.find("Item 8<").unwrap()].match_indices('<') {
                let caret = start + 2..start + 2;
                let expected = html_tags::matching_names(&fresh, &buffer, caret.clone());
                assert_eq!(
                    html_tags::matching_names(&caught_up, &buffer, caret),
                    expected,
                    "tag mirror at {start} with {unfinished:?}"
                );
                pairs += usize::from(expected.is_some());
            }
            assert!(pairs > 0, "the probes must reach real tag pairs");
            for (start, _) in text[..text.find("Item 8<").unwrap()].match_indices("Item ") {
                let range = start..start + 4;
                assert_eq!(
                    emmet_context::html(&caught_up, &buffer, range.clone()),
                    emmet_context::html(&fresh, &buffer, range.clone()),
                    "Emmet at {range:?} with {unfinished:?}"
                );
            }
            let name = at + 1..at + "<span".len();
            assert_eq!(
                emmet_context::html(&caught_up, &buffer, name.clone()),
                emmet_context::html(&fresh, &buffer, name),
                "Emmet inside {unfinished:?}"
            );
        }
    }

    #[test]
    fn auto_close_on_the_retained_stable_tree_matches_a_fresh_parse() {
        let (mut syntax, language, mut buffer, first) = with_stable_base();
        let at = buffer.serialize()[first..]
            .find("<div class=\"item-40\"")
            .unwrap()
            + first;
        syntax.edited(&[insert(&mut buffer, &[(at, "<span")])]);
        let mut preview = buffer.snapshot();
        let typed = insert(&mut preview, &[(at + "<span".len(), ">")]);
        let caret = at + "<span>".len();
        let (context, edits) = syntax.edited_tree(&typed).unwrap();
        let nearby = html_tags::after_opening_tag_near(
            &context,
            &preview,
            caret,
            &edits,
            html_tags::TAG_WINDOW_BYTES,
        )
        .expect("the stable base answers without a full parse");
        let fresh = SyntaxState::new(language, &preview).unwrap().snapshot();
        assert_eq!(
            nearby,
            html_tags::after_opening_tag(&fresh, &preview, caret)
        );
        assert_eq!(nearby.as_deref(), Some("</span>"));
    }

    #[test]
    fn edits_past_the_tag_window_budget_drop_the_stable_base() {
        let budgets: [&dyn Fn(&mut Buffer, usize) -> Vec<AppliedTransaction>; 2] = [
            &|buffer, at| {
                let bytes = "a".repeat(html_tags::TAG_WINDOW_BYTES + 1);
                vec![insert(buffer, &[(at, bytes.as_str())])]
            },
            &|buffer, at| {
                (0..64)
                    .map(|index| insert(buffer, &[(at + index * 2, "b")]))
                    .collect()
            },
        ];
        for budget in budgets {
            let (mut syntax, language, mut buffer, first) = with_stable_base();
            let records = budget(&mut buffer, first);
            syntax.edited(&records);
            assert!(syntax.stable_tag_base.is_none());
            assert!(syntax.caught_up_tree(language, &buffer).is_some());
        }
    }

    #[test]
    fn a_stable_publication_replaces_the_retained_base() {
        let (mut syntax, language, buffer, _) = with_stable_base();
        publish(&mut syntax, language, &buffer, 3);
        assert!(
            syntax
                .published
                .as_ref()
                .unwrap()
                .1
                .has_stable_tag_context()
        );
        assert!(syntax.stable_tag_base.is_none());
    }
}

impl super::documents::Document {
    /// Syntax actions mutate their owner without borrowing any window state.
    pub(crate) fn run_syntax_command(
        &mut self,
        id: SyntaxCommand,
        settings: &super::settings::Settings,
        paths: Option<&tempest_syntax::CommentConfigPaths>,
        now: Duration,
    ) -> bool {
        let mut changed = false;
        let before = self.selections.clone();
        match id {
            SyntaxCommand::Fold => {
                self.fold_at_carets();
            }
            SyntaxCommand::ReindentLines => {
                if let Some(tx) = Some(&*self).and_then(|doc| {
                    if tempest_syntax::language_for_path(&doc.path)
                        .is_some_and(|language| language.id == "python")
                    {
                        return None;
                    }
                    let buffer = doc.buffer.as_ref()?;
                    let indentation = doc.indentation(settings);
                    let tree = doc.syntax.tree(doc.version);
                    let fallback = tree
                        .is_none()
                        .then(|| tempest_text::lines::fallback_indent_levels(buffer));
                    tempest_text::lines::reindent_transaction(
                        buffer,
                        &doc.selections,
                        indentation.size,
                        indentation.insert_spaces,
                        |row| {
                            if let Some(tree) = tree {
                                let language = tempest_syntax::language_for_path(&doc.path)?;
                                tempest_syntax::structure::indentation_level(
                                    tree,
                                    buffer,
                                    row,
                                    language.id,
                                )
                            } else {
                                fallback
                                    .as_ref()
                                    .and_then(|levels| levels.get(row))
                                    .copied()
                            }
                        },
                    )
                    .ok()
                }) {
                    changed = self
                        .apply(&tx, tempest_text::EditKind::Isolated, now)
                        .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
                }
            }
            SyntaxCommand::ToggleComment | SyntaxCommand::ToggleBlockComment => {
                if let Some(tx) = Some(&*self).and_then(|doc| {
                    let buffer = doc.buffer.as_ref()?;
                    let tokens = tempest_syntax::comment_tokens_for_path(&doc.path, paths)?;
                    let id = if tokens.block_open.is_empty() && tokens.block_close.is_empty() {
                        SyntaxCommand::ToggleComment
                    } else {
                        id
                    };
                    if id == SyntaxCommand::ToggleBlockComment {
                        tempest_text::lines::toggle_block_comments(
                            buffer,
                            &doc.selections,
                            tokens.block_open,
                            tokens.block_close,
                            |byte| {
                                doc.syntax.tree(doc.version).is_some_and(|tree| {
                                    tempest_syntax::structure::among_jsx_children(tree, byte)
                                })
                            },
                        )
                        .ok()
                    } else if tokens.line.is_empty() {
                        None
                    } else {
                        tempest_text::lines::toggle_line_comments(
                            buffer,
                            &doc.selections,
                            tokens.line,
                            |row| {
                                let line = buffer.line(row).unwrap().to_string();
                                let point = buffer.line_to_byte(row) + line.len()
                                    - line.trim_start_matches([' ', '\t']).len();
                                doc.syntax.tree(doc.version).is_some_and(|tree| {
                                    tempest_syntax::structure::among_jsx_children(tree, point)
                                })
                            },
                        )
                        .ok()
                    }
                }) {
                    changed = self
                        .apply(&tx, tempest_text::EditKind::Isolated, now)
                        .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
                }
            }
            SyntaxCommand::MoveToMatchingBracket
            | SyntaxCommand::MoveToBlockStart
            | SyntaxCommand::MoveToBlockEnd
            | SyntaxCommand::SelectToBlockStart
            | SyntaxCommand::SelectToBlockEnd => {
                let doc = &mut *self;
                if let Some(buffer) = &doc.buffer {
                    let tree = doc.syntax.tree(doc.version);
                    let braces_only = id != SyntaxCommand::MoveToMatchingBracket;
                    let to_start = matches!(
                        id,
                        SyntaxCommand::MoveToBlockStart | SyntaxCommand::SelectToBlockStart
                    );
                    let extend = matches!(
                        id,
                        SyntaxCommand::SelectToBlockStart | SyntaxCommand::SelectToBlockEnd
                    );
                    for selection in &mut doc.selections.selections {
                        let pair = if let Some(tree) = tree {
                            tempest_syntax::structure::bracket_pair(
                                tree,
                                selection.head,
                                braces_only,
                            )
                        } else {
                            crate::state::brackets::scan_pair(buffer, selection.head, braces_only)
                        };
                        if let Some(pair) = pair {
                            let target = if braces_only {
                                let edge = |pair: &Range<usize>| {
                                    if to_start { pair.start } else { pair.end - 1 }
                                };
                                let target = edge(&pair);
                                if target == selection.head {
                                    let enclosing = if let Some(tree) = tree {
                                        tempest_syntax::structure::enclosing_bracket_pair(
                                            tree, pair, true,
                                        )
                                    } else {
                                        crate::state::brackets::scan_enclosing_pair(
                                            buffer, pair, true,
                                        )
                                    };
                                    enclosing.as_ref().map_or(target, edge)
                                } else {
                                    target
                                }
                            } else if selection.head >= pair.end - 1 {
                                pair.start
                            } else {
                                pair.end - 1
                            };
                            if extend {
                                selection.head = target;
                            } else {
                                *selection = tempest_text::Selection::caret(target);
                            }
                        }
                    }
                    doc.selections.normalize();
                    doc.history.break_group();
                }
            }
            SyntaxCommand::ExpandSelection | SyntaxCommand::ShrinkSelection => {
                let doc = &mut *self;
                if let Some(buffer) = &doc.buffer {
                    let tree = doc.syntax.tree(doc.version).cloned();
                    if id == SyntaxCommand::ShrinkSelection {
                        doc.syntax
                            .expansion
                            .shrink(&mut doc.selections, doc.version);
                    } else {
                        doc.syntax.expansion.expand(
                            buffer,
                            &mut doc.selections,
                            doc.version,
                            tree.as_ref(),
                            settings.camel_humps,
                        );
                    }
                    doc.history.break_group();
                }
            }
            SyntaxCommand::DuplicateLine => {
                if let Some(tx) = self.buffer.as_ref().and_then(|buffer| {
                    tempest_text::lines::line_transaction(
                        buffer,
                        &self.selections,
                        tempest_text::lines::LineCommand::Duplicate,
                    )
                    .ok()
                }) {
                    changed = self
                        .apply(&tx, tempest_text::EditKind::Isolated, now)
                        .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
                }
            }
            SyntaxCommand::PreviousMember
            | SyntaxCommand::NextMember
            | SyntaxCommand::SelectToPreviousMember
            | SyntaxCommand::SelectToNextMember => {
                let doc = &mut *self;
                if let Some(tree) = doc.syntax.tree(doc.version) {
                    let search = match id {
                        SyntaxCommand::PreviousMember | SyntaxCommand::SelectToPreviousMember => {
                            tempest_syntax::members::previous_member
                        }
                        _ => tempest_syntax::members::next_member,
                    };
                    let extend = matches!(
                        id,
                        SyntaxCommand::SelectToPreviousMember | SyntaxCommand::SelectToNextMember
                    );
                    for selection in &mut doc.selections.selections {
                        if let Some(target) = search(tree, selection.head) {
                            if extend {
                                selection.head = target;
                            } else {
                                *selection = tempest_text::Selection::caret(target);
                            }
                        }
                    }
                    doc.selections.normalize();
                    doc.history.break_group();
                }
            }
            SyntaxCommand::CompleteStatement => {
                let group = self.syntax.statement_group.take();
                if let Some(tx) =
                    self.statement_transaction(self.syntax.tree(self.version), settings)
                {
                    if group.is_some() {
                        let version = self.version;
                        changed =
                            self.apply_joined(&tx, group, None).is_ok() && self.version != version;
                    } else {
                        changed = self
                            .apply(&tx, tempest_text::EditKind::Isolated, now)
                            .is_ok_and(|records| records.iter().any(|r| !r.edits.is_empty()));
                    }
                }
            }
        }
        self.pairs.observe(&self.selections);
        if self.selections != before
            && !matches!(
                id,
                SyntaxCommand::ExpandSelection | SyntaxCommand::ShrinkSelection
            )
        {
            self.syntax.expansion.clear();
        }
        changed
    }

    pub(crate) fn statement_transaction(
        &self,
        tree: Option<&TreeSnapshot>,
        settings: &super::settings::Settings,
    ) -> Option<tempest_text::Transaction> {
        let buffer = self.buffer.as_ref()?;
        let Some(language) = statement_language(&self.path) else {
            return tempest_text::lines::line_transaction(
                buffer,
                &self.selections,
                tempest_text::lines::LineCommand::NewBelow,
            )
            .ok();
        };
        let indentation = self.indentation(settings);
        let semicolons = match self
            .code_style
            .as_ref()
            .map_or(settings.code_style_semicolons, |style| {
                style.semicolons.value
            }) {
            super::code_style::Semicolons::Auto => None,
            super::code_style::Semicolons::Insert => Some(true),
            super::code_style::Semicolons::Remove => Some(false),
        };
        tempest_syntax::statement::complete_statements(
            tree?,
            buffer,
            &self.selections,
            language.id,
            tempest_syntax::statement::Indent {
                size: indentation.size,
                insert_spaces: indentation.insert_spaces,
            },
            semicolons,
        )
    }
}

pub(crate) fn statement_language(path: &std::path::Path) -> Option<&'static LanguageConfig> {
    tempest_syntax::language_for_path(path)
        .filter(|language| matches!(language.id, "javascript" | "typescript" | "tsx"))
}

/// Select editor syntax using both the path and the content of ambiguous configs.
pub(crate) fn syntax_language(
    path: &std::path::Path,
    buffer: Option<&Buffer>,
) -> Option<&'static LanguageConfig> {
    let language = tempest_syntax::language_for_path(path)?;
    if tempest_syntax::json_needs_probe(path) {
        let buffer = buffer?;
        let chunks = buffer.chunks(0..buffer.len_bytes()).ok()?;
        if !tempest_syntax::looks_like_json_chunks(chunks) {
            return None;
        }
    }
    Some(language)
}
