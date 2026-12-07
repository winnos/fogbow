//! Diagnostic state. Times are monotonic milliseconds from process launch.
use super::find_results::SessionId;
use serde::Serialize;

#[derive(Debug, Default, Clone, Serialize)]
pub struct Distribution {
    pub count: usize,
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
}
pub fn distribution(samples: &[f64]) -> Distribution {
    if samples.is_empty() {
        return Distribution::default();
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = |percent: usize| sorted[(sorted.len() * percent).div_ceil(100) - 1];
    Distribution {
        count: sorted.len(),
        p50: rank(50),
        p95: rank(95),
        max: *sorted.last().unwrap(),
    }
}

#[cfg(test)]
mod symbol_phase_tests {
    use super::*;
    fn query(revision: u64) -> Target {
        Target::LineInput {
            session: 1,
            revision,
            generation: 0,
        }
    }
    #[test]
    fn structure_results_end_at_application_and_ignore_query_paint() {
        let mut m = Measurement::default();
        m.language_phase = Some(LanguagePhaseKind::Structure);
        m.edited(1., Target::Document(1, 1, 0));
        m.edited(1., query(1));
        m.edit_painted(query(1), 2.);
        m.submitted(1.5, 3., None, None);
        assert!(m.symbol_phases[0].result_samples.is_empty());
        m.results_applied(query(1), 7.);
        assert_eq!(m.symbol_phases[0].result_samples, [6.]);
        assert!(m.symbol_phases[0].samples.is_empty());
        assert!(m.keystroke_samples.is_empty());
    }
    #[test]
    fn symbol_keys_require_line_input_paint_and_keep_results_separate() {
        let mut m = Measurement::default();
        m.language_phase = Some(LanguagePhaseKind::Symbol);
        m.edited(1., Target::Document(1, 1, 0));
        m.edited(1., query(1));
        m.edit_painted(Target::Document(1, 1, 0), 2.);
        m.submitted(1.5, 3., None, None);
        assert!(m.symbol_phases[1].samples.is_empty());
        m.edit_painted(query(1), 4.);
        m.submitted(3.5, 5., None, None);
        assert_eq!(m.symbol_phases[1].samples, [4.]);
        m.results_applied(query(1), 9.);
        assert_eq!(m.symbol_phases[1].result_samples, [8.]);
        assert!(m.quick_open_results_samples.is_empty());
        assert!(m.keystroke_samples.is_empty());
    }
}
#[derive(Debug, Serialize)]
pub struct Listing {
    pub path: String,
    pub requested: f64,
    pub completed: f64,
    pub background_started: f64,
    pub background_finished: f64,
    pub entries: usize,
    pub phases_ms: Option<(f64, f64, f64)>,
    pub visible: Option<f64>,
}
#[derive(Debug, Default, Serialize)]
pub struct MemoryMark {
    pub name: String,
    pub resident_mb: f64,
    pub footprint_mb: Option<f64>,
}
#[derive(Debug, Default, Serialize)]
pub struct FileTiming {
    pub document: u64,
    pub path: String,
    pub requested: f64,
    pub text: Option<f64>,
    pub coloured: Option<f64>,
}
/// A query revision cannot be satisfied by a document's paint stamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Document(u64, u64, u64),
    LineInput {
        session: u64,
        revision: u64,
        generation: u64,
    },
    FindField {
        replace: bool,
        revision: u64,
        generation: u64,
    },
}
impl From<(u64, u64, u64)> for Target {
    fn from((document, version, generation): (u64, u64, u64)) -> Self {
        Self::Document(document, version, generation)
    }
}
impl Target {
    fn painted_by(self, painted: Self) -> bool {
        match (self, painted) {
            (Self::Document(id, version, generation), Self::Document(other, newer, composed)) => {
                id == other && (version, generation) <= (newer, composed)
            }
            (
                Self::LineInput {
                    session,
                    revision,
                    generation,
                },
                Self::LineInput {
                    session: other,
                    revision: newer,
                    generation: composed,
                },
            ) => session == other && (revision, generation) <= (newer, composed),
            (
                Self::FindField {
                    replace,
                    revision,
                    generation,
                },
                Self::FindField {
                    replace: other,
                    revision: newer,
                    generation: composed,
                },
            ) => replace == other && (revision, generation) <= (newer, composed),
            _ => false,
        }
    }
}

#[cfg(test)]
mod find_target_tests {
    use super::*;

    fn rejects_paint(painted: Target) {
        let mut m = Measurement::default();
        let target = Target::FindField {
            replace: false,
            revision: 1,
            generation: 0,
        };
        m.edited(1., target);
        m.edit_painted(painted, 2.);
        m.submitted(1.5, 3., None, None);
        assert!(m.keystroke_samples.is_empty());
        assert_eq!(m.staged_inputs().1, 0);
        m.edit_painted(target, 4.);
        m.submitted(3.5, 5., None, None);
        assert_eq!(m.keystroke_samples, [4.]);
    }
    #[test]
    fn replace_field_paint_does_not_close_a_find_field_sample() {
        rejects_paint(Target::FindField {
            replace: true,
            revision: 1,
            generation: 0,
        });
    }
    #[test]
    fn picker_paint_does_not_close_a_find_field_sample() {
        rejects_paint(Target::LineInput {
            session: 0,
            revision: 1,
            generation: 0,
        });
    }
    fn find_target(revision: u64) -> Target {
        Target::FindField {
            replace: false,
            revision,
            generation: 0,
        }
    }
    #[test]
    fn find_phase_records_its_match_count() {
        let mut m = Measurement::default();
        m.find_phase = Some(FindPhaseKind::Editor);
        m.find_results_applied(find_target(1), 1., 20_000);
        m.edited(2., Target::Document(1, 1, 0));
        m.edit_painted(Target::Document(1, 1, 0), 3.);
        m.submitted(2.5, 4., None, None);
        assert_eq!(m.find_phases[2].match_count, 20_000);
        assert_eq!(m.find_phases[2].keystroke_samples, [2.]);
    }
    #[test]
    fn the_scope_match_reading_serializes_into_the_record() {
        let m = Measurement {
            scope_match: Some(ScopeMatchReading {
                complete: true,
                paths: 100_000,
                compile_ms: 0.5,
                patterns: [ScopePatternReading {
                    matches: 12,
                    expected: 12,
                    samples_ms: [5.; 5],
                }; 3],
            }),
            ..Default::default()
        };
        let record = serde_json::to_value(m).unwrap();
        let pattern = serde_json::json!({
            "matches": 12, "expected": 12, "samples_ms": [5., 5., 5., 5., 5.]
        });
        let patterns = vec![pattern; 3];
        assert_eq!(
            record["scope_match"],
            serde_json::json!({
                "complete": true,
                "paths": 100_000,
                "compile_ms": 0.5,
                "patterns": patterns,
            })
        );
    }
    #[test]
    fn find_result_sample_ends_when_results_for_that_query_apply() {
        let mut m = Measurement::default();
        m.find_phase = Some(FindPhaseKind::Results);
        m.edited(1., find_target(2));
        m.edit_painted(find_target(2), 3.);
        m.submitted(2., 4., None, None);
        m.find_results_applied(find_target(1), 5., 1);
        assert!(m.find_phases[1].result_samples.is_empty());
        m.find_results_applied(find_target(2), 8., 12);
        assert_eq!(m.find_phases[1].result_samples, [7.]);
        assert_eq!(m.find_phases[1].match_count, 12);
        assert!(m.keystroke_samples.is_empty());
    }
    #[test]
    fn find_results_do_not_enter_the_quick_open_bucket() {
        let mut m = Measurement::default();
        m.picker_phase = Some(PickerPhase::QuickOpen);
        m.find_phase = Some(FindPhaseKind::Results);
        m.edited(1., find_target(1));
        m.find_results_applied(find_target(1), 6., 10);
        assert_eq!(m.find_phases[1].result_samples, [5.]);
        assert!(m.quick_open_results_samples.is_empty());
        assert!(m.pending_results.is_empty());
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerPhase {
    Palette,
    QuickOpen,
}
#[derive(Debug, Default, Serialize)]
pub struct CaretPhase {
    /// Minimum live selection count among this phase's sampled keys.
    pub selection_count: usize,
    pub samples: Vec<f64>,
}
#[derive(Debug, Default, Serialize)]
pub struct FindPhase {
    pub match_count: usize,
    pub keystroke_samples: Vec<f64>,
    pub result_samples: Vec<f64>,
}
#[derive(Debug, Serialize)]
pub struct ReplaceTiming {
    pub apply_ms: f64,
    pub undo_ms: f64,
    pub match_count: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindPhaseKind {
    Field,
    Results,
    Editor,
    Huge,
}

#[derive(Debug, serde::Serialize)]
pub struct ScopeMatchReading {
    pub complete: bool,
    pub paths: usize,
    pub compile_ms: f64,
    pub patterns: [ScopePatternReading; 3],
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct ScopePatternReading {
    pub matches: usize,
    pub expected: usize,
    pub samples_ms: [f64; 5],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguagePhaseKind {
    Signature,
    Usage,
    Kept,
    Structure,
    Symbol,
}
impl LanguagePhaseKind {
    fn index(self) -> usize {
        match self {
            Self::Signature => 0,
            Self::Usage => 1,
            Self::Kept => 2,
            Self::Structure => 3,
            Self::Symbol => 4,
        }
    }
}
#[derive(Debug, Default, Serialize)]
pub struct LanguagePhase {
    pub samples: Vec<f64>,
    pub result_samples: Vec<f64>,
    pub symbol_count: usize,
    pub popup_visible_frames: usize,
    pub range_counts: [usize; 2],
    pub request_count: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageFeature {
    Signature,
    Usage,
    Hover,
    HoverLarge,
}
#[derive(Debug)]
struct PendingLanguage {
    feature: LanguageFeature,
    ticket: super::requests::Ticket,
    received: f64,
}
#[derive(Debug)]
struct PendingKey {
    start: f64,
    target: Target,
    phase: Option<PickerPhase>,
    caret_phase: Option<(usize, usize)>,
    find_phase: Option<usize>,
    language_phase: Option<usize>,
    visible_paints: Vec<f64>,
    painted: Vec<f64>,
}
#[derive(Debug, Default, Serialize)]
pub struct CompletionPhase {
    pub item_count: usize,
    pub popup_visible_frames: usize,
    pub expected_revisions: Vec<u64>,
    pub samples: Vec<CompletionSample>,
    pub complete: bool,
}
#[derive(Debug, Serialize)]
pub struct CompletionSample {
    pub revision: u64,
    pub ms: f64,
}
#[derive(Debug)]
struct CompletionKey {
    start: f64,
    target: Target,
    phase: usize,
    list: u64,
    revision: u64,
    painted: Vec<f64>,
}
#[derive(Debug, Clone)]
pub struct CompletionPaint {
    pub target: Target,
    pub list: Option<u64>,
    pub revision: Option<u64>,
    pub item_count: usize,
    pub visible: bool,
    pub documentation: Option<(u64, u32)>,
}
impl Measurement {
    pub fn completion_request(&mut self, list: u64, at: f64) {
        self.completion_requests.insert(list, at);
    }
    pub fn completion_reply(&mut self, list: u64, at: f64) {
        if let Some(start) = self.completion_requests.remove(&list) {
            self.completion_response_ms.push(at - start);
            self.completion_replies.insert(list, at);
            if let Some(postfix) = &mut self.postfix {
                postfix.reply = Some((list, at));
                postfix.merged = None;
            }
        }
    }
    pub(crate) fn completion_postfix_merged(&mut self, list: u64, revision: u64) {
        if let Some(postfix) = &mut self.postfix {
            postfix.merged = Some((list, revision));
        }
    }
    pub fn completion_resolve_requested(&mut self, identity: (u64, u32), at: f64) {
        self.completion_resolves.insert(identity, at);
    }
    pub fn completion_resolved(&mut self, identity: (u64, u32), at: f64) {
        if let Some(start) = self.completion_resolves.remove(&identity) {
            self.completion_resolve_ms.push(at - start);
            self.completion_docs.insert(identity, at);
        }
    }
    pub fn completion_accepted(&mut self, target: Target, at: f64) {
        self.completion_accept = Some((target, at));
    }
    pub fn completion_painted(&mut self, paint: CompletionPaint, at: f64) {
        self.completion_paints.push((paint, at));
    }
    fn completion_submitted(&mut self, draw_start: f64, submitted: f64) {
        for (paint, at) in &self.completion_paints {
            if *at < draw_start || *at > submitted {
                continue;
            }
            self.completion_keys.retain(|key| {
                if key.target != paint.target
                    || key.start > *at
                    || !key
                        .painted
                        .iter()
                        .any(|at| *at >= draw_start && *at <= submitted)
                {
                    return true;
                }
                if key.phase == 1
                    && (paint.list != Some(key.list)
                        || paint.revision != Some(key.revision)
                        || !paint.visible)
                {
                    return true;
                }
                let phase = &mut self.completion_phases[key.phase];
                phase.item_count = if phase.samples.is_empty() {
                    paint.item_count
                } else {
                    phase.item_count.min(paint.item_count)
                };
                phase.popup_visible_frames += usize::from(paint.visible);
                phase.samples.push(CompletionSample {
                    revision: key.revision,
                    ms: submitted - key.start,
                });
                false
            });
            if paint.visible
                && let Some(list) = paint.list
                && let Some(received) = self.completion_replies.remove(&list)
            {
                self.completion_show_ms.push(submitted - received);
            }
            if paint.visible
                && let Some(postfix) = &mut self.postfix
                && let Some((list, revision)) = postfix.merged
                && paint.list == Some(list)
                && paint.revision == Some(revision)
                && let Some((reply_list, at)) = postfix.reply.take()
                && reply_list == list
            {
                postfix.prepared.push(submitted - at);
                postfix.merged = None;
            }
            if let Some(identity) = paint.documentation
                && let Some(received) = self.completion_docs.remove(&identity)
            {
                self.completion_doc_show_ms.push(submitted - received);
            }
            if let Some((target, start)) = self.completion_accept
                && target == paint.target
            {
                self.completion_accept_ms.push(submitted - start);
                self.completion_accept = None;
            }
        }
        self.completion_paints.retain(|(_, at)| *at > submitted);
    }
    pub fn finish_completion_phase(&mut self, phase: usize) -> bool {
        let record = &mut self.completion_phases[phase];
        record.complete = record.samples.len() >= 100
            && record.samples.len() == record.expected_revisions.len()
            && record
                .expected_revisions
                .windows(2)
                .all(|pair| pair[0] < pair[1])
            && (phase == 0 || record.samples.iter().all(|sample| sample.ms <= 1000.))
            && record.item_count >= 1000
            && record.popup_visible_frames * 10 >= record.samples.len() * 9
            && !self.completion_keys.iter().any(|key| key.phase == phase)
            && record
                .samples
                .iter()
                .map(|sample| sample.revision)
                .eq(record.expected_revisions.iter().copied());
        record.complete
    }
}
pub const FOLD_MIN_COUNT: usize = 1_000;
pub const FOLD_SCROLL_SAMPLES: usize = 300;
pub const FOLD_KEY_SAMPLES: usize = 100;

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct FoldWork {
    pub map_builds: usize,
    pub edit_visits: usize,
}

thread_local! {
    static FOLD_WORK: std::cell::Cell<Option<FoldWork>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn enable_fold_work() {
    FOLD_WORK.set(Some(FoldWork::default()));
}

pub(crate) fn fold_work() -> Option<FoldWork> {
    FOLD_WORK.get()
}

#[cfg(test)]
pub(crate) fn clear_fold_work() {
    FOLD_WORK.set(None);
}

pub(crate) fn count_fold_work(update: impl FnOnce(&mut FoldWork)) {
    if let Some(mut work) = fold_work() {
        update(&mut work);
        FOLD_WORK.set(Some(work));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldRevision {
    pub document: u64,
    pub version: u64,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FoldViewport {
    pub(crate) revision: FoldRevision,
    pub(crate) first_row: usize,
    pub(crate) folded_header: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct FoldReadings {
    pub scroll_ms: Vec<f64>,
    pub keystroke_ms: Vec<f64>,
    initial_fold_count: usize,
    final_fold_count: usize,
    typing_work: FoldWork,
    complete: bool,
}

#[derive(Debug, Default)]
enum FoldPhase {
    #[default]
    Setup,
    Scroll {
        start: f64,
        previous: FoldViewport,
    },
    Typing {
        before: FoldWork,
        key: Option<(FoldRevision, f64)>,
    },
    Complete,
}

#[derive(Debug, Default)]
struct FoldRun {
    document: u64,
    phase: FoldPhase,
    paints: Vec<(FoldViewport, f64)>,
    submitted: Option<(FoldViewport, f64)>,
    error: Option<&'static str>,
}

impl Measurement {
    pub(crate) fn begin_fold(&mut self, document: u64) {
        self.fold = Some(FoldReadings::default());
        self.fold_run.document = document;
        self.pending_inputs.clear();
        self.pending_keys.clear();
    }

    pub fn fold_ready(
        &self,
        revision: FoldRevision,
        count: usize,
        fresh: bool,
        after: f64,
    ) -> bool {
        fresh && count >= FOLD_MIN_COUNT && self.fold_viewport_submitted(revision, after)
    }

    pub fn fold_viewport_submitted(&self, revision: FoldRevision, after: f64) -> bool {
        self.fold_run.document == revision.document
            && revision.generation != 0
            && self.fold_run.submitted.is_some_and(|(stamp, draw_start)| {
                stamp.revision == revision && stamp.folded_header && draw_start >= after
            })
    }

    pub fn fold_scroll(&mut self, start: f64) {
        let (previous, _) = self
            .fold_run
            .submitted
            .expect("submitted starting viewport");
        self.fold_run.phase = FoldPhase::Scroll { start, previous };
    }

    pub fn finish_fold_scroll(&mut self) -> Result<(), &'static str> {
        self.fold_run.phase = FoldPhase::Setup;
        if let Some(error) = self.fold_run.error {
            return Err(error);
        }
        if self.fold.as_ref().unwrap().scroll_ms.len() < FOLD_SCROLL_SAMPLES {
            return Err("fewer than 300 advancing folded scroll submissions");
        }
        Ok(())
    }

    pub(crate) fn fold_typing(&mut self, count: usize, before: FoldWork) {
        self.fold.as_mut().unwrap().initial_fold_count = count;
        self.fold_run.phase = FoldPhase::Typing { before, key: None };
    }

    pub fn fold_key(&mut self, revision: FoldRevision, start: f64) {
        let FoldPhase::Typing { key, .. } = &mut self.fold_run.phase else {
            unreachable!("fold key outside typing phase");
        };
        assert!(key.replace((revision, start)).is_none());
    }

    pub fn fold_error(&self) -> Option<&'static str> {
        self.fold_run.error
    }

    pub(crate) fn finish_fold(
        &mut self,
        count: usize,
        after: FoldWork,
    ) -> Result<(), &'static str> {
        let FoldPhase::Typing { before, key } = self.fold_run.phase else {
            return Err("missing fold typing phase");
        };
        if let Some(error) = self.fold_run.error {
            return Err(error);
        }
        let readings = self.fold.as_mut().unwrap();
        if readings.scroll_ms.len() < FOLD_SCROLL_SAMPLES {
            return Err("fewer than 300 advancing folded scroll submissions");
        }
        readings.final_fold_count = count;
        readings.typing_work = FoldWork {
            map_builds: after.map_builds - before.map_builds,
            edit_visits: after.edit_visits - before.edit_visits,
        };
        if key.is_some() || readings.keystroke_ms.len() < FOLD_KEY_SAMPLES {
            return Err("fewer than 100 matching folded keystroke submissions");
        }
        if count != readings.initial_fold_count
            || count < FOLD_MIN_COUNT
            || readings.typing_work.map_builds != 0
        {
            return Err("fold count changed or the display map rebuilt during typing");
        }
        if !self.submission_errors.is_empty() {
            return Err("frame submission errors during fold workload");
        }
        readings.complete = true;
        self.fold_run.phase = FoldPhase::Complete;
        Ok(())
    }

    pub(crate) fn fold_painted(&mut self, stamp: FoldViewport, at: f64) {
        self.fold_run.paints.push((stamp, at));
    }

    fn fold_submitted(&mut self, draw_start: f64, submitted: f64) {
        let run = &mut self.fold_run;
        let mut stamp = None;
        run.paints.retain(|&(paint, at)| {
            if (draw_start..=submitted).contains(&at) {
                stamp = Some(paint);
            }
            at > submitted
        });
        let Some(stamp) = stamp else { return };
        run.submitted = Some((stamp, draw_start));
        let folded = stamp.revision.document == run.document
            && stamp.revision.generation != 0
            && stamp.folded_header;
        let readings = self.fold.as_mut().expect("fold measurement");
        match &mut run.phase {
            FoldPhase::Scroll { start, previous }
                if (*start..=*start + 10_000.).contains(&draw_start) =>
            {
                if !folded || stamp.revision != previous.revision {
                    run.error =
                        Some("scroll submission changed document, revision or folded viewport");
                } else if stamp.first_row > previous.first_row {
                    *previous = stamp;
                    readings.scroll_ms.push(submitted - draw_start);
                }
            }
            FoldPhase::Typing { key, .. } => {
                if !folded {
                    run.error =
                        Some("typing submission used another document or an unfolded viewport");
                } else if let Some((revision, start)) = *key
                    && revision == stamp.revision
                    && start <= draw_start
                {
                    readings.keystroke_ms.push(submitted - start);
                    *key = None;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod fold_measurement_tests {
    use super::*;

    fn viewport(version: u64, generation: u64, first_row: usize) -> FoldViewport {
        FoldViewport {
            revision: FoldRevision {
                document: 1,
                version,
                generation,
            },
            first_row,
            folded_header: true,
        }
    }

    fn submit(m: &mut Measurement, stamp: FoldViewport, at: f64) {
        m.fold_painted(stamp, at + 0.5);
        m.submitted(at, at + 1., None, None);
    }

    #[test]
    fn fold_readiness_requires_an_adopted_and_submitted_map() {
        let mut m = Measurement::default();
        m.begin_fold(1);
        let adopted = viewport(1, 5, 0);
        let ready =
            |m: &Measurement, count, fresh| m.fold_ready(adopted.revision, count, fresh, 1.);
        submit(&mut m, viewport(1, 4, 0), 1.);
        assert!(!ready(&m, 1_000, true));
        m.fold_painted(adopted, 3.);
        assert!(!ready(&m, 1_000, true));
        m.submitted(3.5, 4., None, None);
        assert!(!ready(&m, 1_000, true));
        submit(&mut m, adopted, 5.);
        assert!(!ready(&m, 999, true));
        assert!(!ready(&m, 1_000, false));
        assert!(ready(&m, 1_000, true));
        assert!(!m.fold_viewport_submitted(adopted.revision, 5.5));
    }

    #[test]
    fn stationary_scroll_samples_are_invalid() {
        let mut m = Measurement::default();
        m.begin_fold(1);
        let start = viewport(1, 5, 10);
        submit(&mut m, start, 1.);
        m.fold_scroll(3.);
        for tick in 0..300 {
            submit(&mut m, start, f64::from(tick) * 5. + 4.);
        }
        assert!(m.fold.as_ref().unwrap().scroll_ms.is_empty());
        assert!(m.finish_fold_scroll().is_err());
        m.fold_scroll(2_000.);
        for tick in 0..300 {
            submit(&mut m, viewport(1, 5, 11 + tick), tick as f64 * 5. + 2_001.);
        }
        assert_eq!(m.fold.as_ref().unwrap().scroll_ms, vec![1.; 300]);
        assert!(m.finish_fold_scroll().is_ok());
    }

    #[test]
    fn a_sample_from_another_document_or_an_unfolded_viewport_is_invalid() {
        let valid = viewport(1, 5, 10);
        let mut wrong_document = valid;
        wrong_document.revision.document = 2;
        let unfolded = FoldViewport {
            folded_header: false,
            ..valid
        };
        for invalid in [wrong_document, unfolded] {
            let mut m = Measurement::default();
            m.begin_fold(1);
            submit(&mut m, valid, 1.);
            m.fold_scroll(3.);
            submit(
                &mut m,
                FoldViewport {
                    first_row: 11,
                    ..invalid
                },
                4.,
            );
            assert!(m.fold_error().is_some());
            assert!(m.fold.as_ref().unwrap().scroll_ms.is_empty());

            let mut m = Measurement::default();
            m.begin_fold(1);
            m.fold_typing(1_000, FoldWork::default());
            m.fold_key(valid.revision, 3.);
            submit(&mut m, invalid, 4.);
            submit(&mut m, valid, 6.);
            assert!(m.fold_error().is_some());
            assert!(m.finish_fold(1_000, FoldWork::default()).is_err());
        }
    }

    #[test]
    fn fold_samples_do_not_enter_other_buckets() {
        let mut m = Measurement::default();
        m.begin_fold(1);
        m.scroll_window = Some((0., 20.));
        submit(&mut m, viewport(1, 5, 0), 1.);
        m.fold_scroll(3.);
        submit(&mut m, viewport(1, 5, 1), 4.);
        m.fold_typing(1_000, FoldWork::default());
        let keyed = viewport(2, 6, 1);
        m.fold_key(keyed.revision, 6.);
        m.input(6.);
        m.edited(6., Target::Document(1, 2, 0));
        m.edit_painted(Target::Document(1, 2, 0), 7.);
        submit(&mut m, viewport(3, 6, 1), 7.);
        submit(&mut m, viewport(2, 5, 1), 9.);
        assert!(m.fold.as_ref().unwrap().keystroke_ms.is_empty());
        submit(&mut m, keyed, 11.);
        assert!(m.scroll_samples.is_empty());
        assert!(m.keystroke_samples.is_empty());
        assert!(m.input_samples.is_empty());
        assert_eq!(m.fold.as_ref().unwrap().scroll_ms, [1.]);
        assert_eq!(m.fold.as_ref().unwrap().keystroke_ms, [6.]);

        let mut ordinary = Measurement::default();
        ordinary.scroll_window = Some((0., 10.));
        ordinary.edited(1., Target::Document(1, 2, 0));
        ordinary.edit_painted(Target::Document(1, 2, 0), 2.);
        ordinary.submitted(1.5, 3., None, None);
        assert_eq!(ordinary.scroll_samples, [1.5]);
        assert_eq!(ordinary.keystroke_samples, [2.]);
        assert!(ordinary.fold.is_none());
    }
}

pub const SNIPPET_CARETS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetStamp {
    pub document: u64,
    pub version: u64,
    pub selections: tempest_text::SelectionSet,
}

pub struct SnippetProbe {
    pub stamp: SnippetStamp,
    pub participants: usize,
    pub stop_count: usize,
    pub stop: usize,
}

#[derive(Clone, Copy, Debug)]
pub enum SnippetSampleKind {
    Accept,
    Keystroke,
    Tab,
}

#[derive(Debug)]
struct PendingSnippetSample {
    kind: SnippetSampleKind,
    stamp: SnippetStamp,
    start: f64,
    stop: usize,
    paints: Vec<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct SnippetReadings {
    pub seed: &'static str,
    pub participant_count: usize,
    pub stop_count: usize,
    pub session_live: bool,
    pub stop: usize,
    pub keystroke_ms: Vec<f64>,
    pub submissions_ms: Vec<f64>,
    pub accept_ms: Option<f64>,
    pub tab_ms: Option<f64>,
}

impl Measurement {
    pub fn begin_snippet(&mut self, seed: &'static str, stop_count: usize) {
        self.snippet = Some(SnippetReadings {
            seed,
            stop_count,
            ..SnippetReadings::default()
        });
    }

    pub fn stage_snippet_sample(
        &mut self,
        kind: SnippetSampleKind,
        probe: Option<SnippetProbe>,
        start: f64,
    ) -> bool {
        let Some(probe) = probe else {
            return false;
        };
        let Some(readings) = &mut self.snippet else {
            return false;
        };
        let stop = usize::from(matches!(kind, SnippetSampleKind::Tab));
        if self.snippet_pending.is_some()
            || probe.participants != SNIPPET_CARETS
            || probe.stop_count != readings.stop_count
            || probe.stop != stop
        {
            return false;
        }
        readings.participant_count = probe.participants;
        readings.session_live = true;
        self.snippet_pending = Some(PendingSnippetSample {
            kind,
            stamp: probe.stamp,
            start,
            stop,
            paints: Vec::new(),
        });
        true
    }

    pub(crate) fn snippet_painted(&mut self, stamp: &SnippetStamp, at: f64) {
        if let Some(sample) = &mut self.snippet_pending
            && sample.stamp == *stamp
            && sample.start <= at
        {
            sample.paints.push(at);
        }
    }

    fn snippet_submitted(&mut self, draw_start: f64, submitted: f64) {
        if !self.snippet_pending.as_ref().is_some_and(|sample| {
            sample
                .paints
                .iter()
                .any(|at| (draw_start..=submitted).contains(at))
        }) {
            return;
        }
        let sample = self.snippet_pending.take().expect("painted snippet sample");
        let record = self.snippet.as_mut().expect("snippet readings");
        let duration = submitted - sample.start;
        record.stop = sample.stop;
        match sample.kind {
            SnippetSampleKind::Accept => record.accept_ms = Some(duration),
            SnippetSampleKind::Keystroke => {
                record.keystroke_ms.push(duration);
                record.submissions_ms.push(submitted);
            }
            SnippetSampleKind::Tab => record.tab_ms = Some(duration),
        }
    }
}

#[cfg(test)]
mod snippet_measurement_tests {
    use super::*;

    fn probe(version: u64, head: usize) -> SnippetProbe {
        SnippetProbe {
            stamp: SnippetStamp {
                document: 1,
                version,
                selections: tempest_text::SelectionSet::caret(head),
            },
            participants: SNIPPET_CARETS,
            stop_count: 3,
            stop: 0,
        }
    }

    #[test]
    fn snippet_phase_requires_a_live_session_at_every_caret() {
        let mut m = Measurement::default();
        m.begin_snippet("seed", 3);
        assert!(!m.stage_snippet_sample(SnippetSampleKind::Accept, None, 1.));
        let mut state = probe(1, 7);
        state.participants -= 1;
        assert!(!m.stage_snippet_sample(SnippetSampleKind::Accept, Some(state), 1.));
        assert!(m.stage_snippet_sample(SnippetSampleKind::Accept, Some(probe(1, 7)), 1.));
        assert!(m.snippet.unwrap().session_live);
    }

    #[test]
    fn snippet_samples_close_only_on_a_matching_version_and_selection() {
        let mut m = Measurement::default();
        m.begin_snippet("seed", 3);
        assert!(m.stage_snippet_sample(SnippetSampleKind::Keystroke, Some(probe(4, 7)), 1.));
        m.snippet_painted(&probe(3, 7).stamp, 2.);
        m.snippet_painted(&probe(4, 5).stamp, 2.5);
        m.submitted(1.5, 3., None, None);
        assert!(m.snippet.as_ref().unwrap().keystroke_ms.is_empty());
        m.snippet_painted(&probe(4, 7).stamp, 4.);
        m.submitted(4.5, 5., None, None);
        assert!(m.snippet.as_ref().unwrap().keystroke_ms.is_empty());
        m.snippet_painted(&probe(4, 7).stamp, 6.);
        m.submitted(5.5, 7., None, None);
        m.submitted(7.5, 8., None, None);
        assert_eq!(m.snippet.as_ref().unwrap().keystroke_ms, [6.]);
        assert_eq!(m.snippet.unwrap().submissions_ms, [7.]);
    }

    #[test]
    fn snippet_samples_do_not_enter_the_completion_buckets() {
        let mut m = Measurement {
            completion_phase: Some(0),
            completion_expected: Some((7, 1)),
            ..Measurement::default()
        };
        m.begin_snippet("seed", 3);
        assert!(m.stage_snippet_sample(SnippetSampleKind::Keystroke, Some(probe(1, 7)), 1.));
        m.edited(1., (1, 1, 0));
        m.edit_painted((1, 1, 0), 2.);
        m.snippet_painted(&probe(1, 7).stamp, 2.);
        m.submitted(1.5, 3., None, None);
        assert_eq!(m.snippet.unwrap().keystroke_ms, [2.]);
        assert!(m.completion_keys.is_empty());
        assert!(
            m.completion_phases
                .iter()
                .all(|phase| phase.samples.is_empty())
        );
        assert!(m.keystroke_samples.is_empty());
    }
}

#[derive(Debug, Default, Serialize)]
pub struct GitReadings {
    pub complete: bool,
    pub initial_marker_count: usize,
    pub final_marker_count: usize,
    pub keystroke_ms: Vec<f64>,
    pub recompute_ms: Vec<f64>,
    pub diff_open_ms: Option<f64>,
    pub diff_hunk_count: usize,
    pub diff_split_rows: usize,
    pub diff_unified_rows: usize,
    pub diff_split_scroll_ms: Vec<f64>,
    pub diff_unified_scroll_ms: Vec<f64>,
    pub merge_chunk_count: usize,
    pub merge_scroll_ms: Vec<f64>,
    #[serde(skip)]
    merge_painted: Option<MergePaint>,
    #[serde(skip)]
    merge_scrolled: Option<f32>,
    #[serde(skip)]
    diff_requested: Option<f64>,
    #[serde(skip)]
    diff_painted: Option<DiffPaint>,
    #[serde(skip)]
    diff_scrolled: Option<(super::git_view::DiffMode, f32)>,
    #[serde(skip)]
    pub(crate) sample_start: Option<usize>,
}

#[derive(Debug, Default, Serialize)]
pub struct SearchReadings {
    pub complete: bool,
    pub tree_rows: usize,
    pub tree_files: usize,
    pub first_result_ms: Option<f64>,
    pub search_ms: Option<f64>,
    pub scroll_ms: Vec<f64>,
    pub expand_all_ms: Vec<f64>,
    pub collapse_all_ms: Vec<f64>,
    pub replace_preview_ms: Vec<f64>,
    pub usage_count: usize,
    pub usages_response_ms: Option<f64>,
    pub usages_classify_ms: Option<f64>,
    pub usages_timeout: Option<&'static str>,
    pub everywhere_open_ms: Option<f64>,
    pub everywhere_files_ms: Vec<f64>,
    pub everywhere_all_ms: Vec<f64>,
    pub everywhere_files_results_ms: Vec<f64>,
    pub everywhere_all_results_ms: Vec<f64>,
    pub everywhere_index_files: usize,
    #[serde(skip)]
    query_at: f64,
    #[serde(skip)]
    painted: Vec<FindTreePaint>,
    #[serde(skip)]
    pending: Option<(FindTreeOperation, f64, f32, usize)>,
    #[serde(skip)]
    replace_preview_pending: Option<(u64, f64)>,
    #[serde(skip)]
    measure_usages: bool,
    #[serde(skip)]
    usages_answer: Option<((SessionId, u64), f64)>,
    #[serde(skip)]
    everywhere: Option<EverywhereRun>,
}

#[derive(Debug, Default)]
struct EverywhereRun {
    painted: Vec<EverywherePaint>,
    pending: Option<EverywhereKey>,
}

#[derive(Debug)]
struct EverywhereKey {
    popup: u64,
    generation: u64,
    tab: super::search_everywhere::Tab,
    at: f64,
    query_submitted: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct EverywherePaint {
    pub at: f64,
    pub popup: u64,
    pub generation: u64,
    pub tab: super::search_everywhere::Tab,
    pub index_files: usize,
    pub settled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindTreeOperation {
    PageDown,
    Expand,
    Collapse,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FindTreePaint {
    pub at: f64,
    pub y: f32,
    pub rows: usize,
    pub done: Option<(usize, usize)>,
    pub replace_epoch: Option<u64>,
    pub usages_run: Option<(SessionId, u64)>,
}

impl SearchReadings {
    pub(crate) fn begin(query_at: f64) -> Self {
        Self {
            query_at,
            ..Self::default()
        }
    }

    pub(crate) fn paint(&mut self, paint: FindTreePaint) {
        self.painted.push(paint);
    }

    pub(crate) fn begin_usages(at: f64) -> Self {
        Self {
            measure_usages: true,
            ..Self::begin(at)
        }
    }

    pub(crate) fn begin_everywhere(at: f64) -> Self {
        Self {
            everywhere: Some(EverywhereRun::default()),
            ..Self::begin(at)
        }
    }

    pub(crate) fn everywhere_paint(&mut self, paint: EverywherePaint) {
        if let Some(run) = &mut self.everywhere {
            run.painted.push(paint);
        }
    }

    pub(crate) fn start_everywhere_key(
        &mut self,
        popup: u64,
        generation: u64,
        tab: super::search_everywhere::Tab,
        at: f64,
    ) -> bool {
        use super::search_everywhere::Tab;
        let Some(run) = &mut self.everywhere else {
            return false;
        };
        if run.pending.is_some() || !matches!(tab, Tab::Files | Tab::All) {
            return false;
        }
        run.pending = Some(EverywhereKey {
            popup,
            generation,
            tab,
            at,
            query_submitted: false,
        });
        true
    }

    fn everywhere_submitted(&mut self, draw_start: f64, submitted: f64) {
        use super::search_everywhere::Tab;
        let Some(run) = &mut self.everywhere else {
            return;
        };
        let mut frame = None;
        run.painted.retain(|paint| {
            if (draw_start.max(self.query_at)..=submitted).contains(&paint.at) {
                frame = Some(*paint);
            }
            paint.at > submitted
        });
        let Some(frame) = frame else { return };
        if frame.tab == Tab::All && frame.generation == 0 && draw_start >= self.query_at {
            self.everywhere_open_ms
                .get_or_insert(submitted - self.query_at);
        }
        self.everywhere_index_files = self.everywhere_index_files.max(frame.index_files);
        if let Some(key) = &mut run.pending
            && draw_start >= key.at
            && frame.popup == key.popup
            && frame.generation > key.generation
            && frame.tab == key.tab
        {
            let (keystrokes, results) = if key.tab == Tab::All {
                (
                    &mut self.everywhere_all_ms,
                    &mut self.everywhere_all_results_ms,
                )
            } else {
                (
                    &mut self.everywhere_files_ms,
                    &mut self.everywhere_files_results_ms,
                )
            };
            let latency = submitted - key.at;
            if !key.query_submitted {
                keystrokes.push(latency);
                key.query_submitted = true;
            }
            if frame.index_files > 0 && frame.settled {
                results.push(latency);
                run.pending = None;
            }
        }
    }

    pub(crate) fn usage_answer(&mut self, run: (SessionId, u64), started: f64, answered: f64) {
        if self.measure_usages && self.usages_response_ms.is_none() && started >= self.query_at {
            self.usages_response_ms = Some(answered - started);
            self.usages_answer = Some((run, answered));
        }
    }

    pub(crate) fn start_operation(
        &mut self,
        op: FindTreeOperation,
        at: f64,
        y: f32,
        rows: usize,
    ) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some((op, at, y, rows));
        true
    }

    pub fn operation_done(&self) -> bool {
        self.pending.is_none()
    }

    pub(crate) fn start_replace_preview(&mut self, epoch: u64, at: f64) -> bool {
        if self.replace_preview_pending.is_some() {
            return false;
        }
        self.replace_preview_pending = Some((epoch, at));
        true
    }

    fn submitted(&mut self, draw_start: f64, submitted: f64) {
        self.everywhere_submitted(draw_start, submitted);
        let mut frame = None;
        self.painted.retain(|paint| {
            if (draw_start.max(self.query_at)..=submitted).contains(&paint.at) {
                frame = Some(*paint);
            }
            paint.at > submitted
        });
        let Some(frame) = frame else { return };
        if let Some((run, answered)) = self.usages_answer
            && frame.usages_run == Some(run)
            && draw_start >= answered
            && frame.rows > 0
            && let Some((count, _)) = frame.done
        {
            self.usages_classify_ms = Some(submitted - answered);
            self.usage_count = count;
            self.usages_answer = None;
        }
        if frame.rows > 0 {
            self.first_result_ms
                .get_or_insert(submitted - self.query_at);
        }
        if let Some((rows, files)) = frame.done {
            self.search_ms.get_or_insert(submitted - self.query_at);
            self.tree_rows = rows;
            self.tree_files = files;
        }
        if let Some((epoch, start)) = self.replace_preview_pending
            && draw_start >= start
            && frame.rows >= 5000
            && frame.replace_epoch.is_some_and(|painted| painted > epoch)
        {
            self.replace_preview_ms.push(submitted - start);
            self.replace_preview_pending = None;
        }
        if let Some((op, start, before_y, before_rows)) =
            self.pending.filter(|(_, start, _, _)| draw_start >= *start)
        {
            let changed = match op {
                FindTreeOperation::PageDown => frame.y != before_y,
                FindTreeOperation::Expand => frame.rows > before_rows,
                FindTreeOperation::Collapse => frame.rows < before_rows,
            };
            if changed {
                let (samples, ms) = match op {
                    FindTreeOperation::PageDown => (&mut self.scroll_ms, submitted - draw_start),
                    FindTreeOperation::Expand => (&mut self.expand_all_ms, submitted - start),
                    FindTreeOperation::Collapse => (&mut self.collapse_all_ms, submitted - start),
                };
                samples.push(ms);
                self.pending = None;
            }
        }
    }
}

#[cfg(test)]
#[test]
fn search_everywhere_records_the_first_submitted_query_while_results_load() {
    use super::search_everywhere::Tab;
    let mut search = SearchReadings::begin_everywhere(2.);
    assert!(search.start_everywhere_key(4, 0, Tab::All, 6.));
    let loading = EverywherePaint {
        at: 7.,
        popup: 4,
        generation: 1,
        tab: Tab::All,
        index_files: 0,
        settled: false,
    };
    search.everywhere_paint(loading);
    search.submitted(6., 8.);
    assert_eq!(search.everywhere_all_ms, [2.]);
    assert!(search.everywhere_all_results_ms.is_empty());
    assert!(!search.start_everywhere_key(4, 1, Tab::All, 8.));

    let settled = EverywherePaint {
        at: 11.,
        index_files: 200,
        settled: true,
        ..loading
    };
    search.everywhere_paint(settled);
    search.submitted(10., 12.);
    search.everywhere_paint(EverywherePaint { at: 13., ..settled });
    search.submitted(12., 14.);
    assert_eq!(search.everywhere_all_ms, [2.]);
    assert_eq!(search.everywhere_all_results_ms, [6.]);
    assert!(search.start_everywhere_key(4, 1, Tab::All, 15.));
}

#[cfg(test)]
#[test]
fn search_everywhere_measures_only_a_submitted_current_answer_with_a_file_index() {
    use super::search_everywhere::Tab;
    let mut search = SearchReadings::begin_everywhere(2.);
    let opened = EverywherePaint {
        at: 3.,
        popup: 4,
        generation: 0,
        tab: Tab::All,
        index_files: 0,
        settled: false,
    };
    search.everywhere_paint(opened);
    search.submitted(2., 5.);
    assert_eq!(search.everywhere_open_ms, Some(3.));
    assert!(search.start_everywhere_key(4, 0, Tab::Files, 6.));
    let ready = EverywherePaint {
        at: 7.,
        tab: Tab::Files,
        generation: 1,
        index_files: 200,
        settled: true,
        ..opened
    };
    for stale in [
        EverywherePaint { popup: 5, ..ready },
        EverywherePaint {
            tab: Tab::All,
            ..ready
        },
        EverywherePaint {
            generation: 0,
            ..ready
        },
        EverywherePaint {
            index_files: 0,
            ..ready
        },
        EverywherePaint {
            settled: false,
            ..ready
        },
    ] {
        search.everywhere_paint(stale);
        search.submitted(6., 8.);
        assert!(search.everywhere_files_results_ms.is_empty());
    }
    search.everywhere_paint(ready);
    search.submitted(6., 9.);
    assert_eq!(search.everywhere_files_ms, [2.]);
    assert_eq!(search.everywhere_files_results_ms, [3.]);
    assert!(search.start_everywhere_key(4, 1, Tab::All, 10.));
    search.everywhere_paint(EverywherePaint {
        at: 11.,
        generation: 2,
        tab: Tab::All,
        ..ready
    });
    search.submitted(10., 13.);
    assert_eq!(search.everywhere_all_ms, [3.]);
    assert_eq!(search.everywhere_all_results_ms, [3.]);
    assert_eq!(search.everywhere_index_files, 200);
}

#[test]
fn search_readings_serialize_under_search() {
    let mut m = Measurement {
        search: Some(SearchReadings::begin(2.)),
        ..Default::default()
    };
    let search = m.search.as_mut().unwrap();
    search.paint(FindTreePaint {
        at: 4.,
        y: 0.,
        rows: 1,
        done: None,
        replace_epoch: None,
        usages_run: None,
    });
    m.submitted(3., 5., None, None);
    let search = m.search.as_mut().unwrap();
    assert_eq!(search.first_result_ms, Some(3.));
    search.paint(FindTreePaint {
        at: 7.,
        y: 0.,
        rows: 5300,
        done: Some((5000, 300)),
        replace_epoch: None,
        usages_run: None,
    });
    m.submitted(6., 8., None, None);
    let search = m.search.as_mut().unwrap();
    assert!(search.start_operation(FindTreeOperation::PageDown, 9., 0., 5300));
    search.paint(FindTreePaint {
        at: 11.,
        y: 0.,
        rows: 5300,
        done: Some((5000, 300)),
        replace_epoch: None,
        usages_run: None,
    });
    m.submitted(10., 12., None, None);
    let search = m.search.as_mut().unwrap();
    assert!(!search.operation_done());
    search.paint(FindTreePaint {
        at: 14.,
        y: -200.,
        rows: 5300,
        done: Some((5000, 300)),
        replace_epoch: None,
        usages_run: None,
    });
    m.submitted(13., 15., None, None);
    let json = serde_json::to_value(&m).unwrap();
    assert_eq!(json["search"]["tree_rows"], 5000);
    assert_eq!(json["search"]["tree_files"], 300);
    assert_eq!(json["search"]["search_ms"], 6.);
    assert_eq!(json["search"]["scroll_ms"], serde_json::json!([2.]));
    assert!(json["search"].get("painted").is_none());
}

#[test]
fn replace_preview_requires_a_submitted_frame_with_a_new_preview_epoch() {
    let mut search = SearchReadings::begin(1.);
    assert!(search.start_replace_preview(5, 2.));
    assert!(!search.start_replace_preview(5, 3.));
    let frame = FindTreePaint {
        at: 4.,
        y: 0.,
        rows: 5300,
        done: Some((5000, 300)),
        replace_epoch: Some(5),
        usages_run: None,
    };
    search.paint(frame);
    search.submitted(3., 5.);
    assert!(search.replace_preview_ms.is_empty());
    search.paint(FindTreePaint {
        at: 7.,
        replace_epoch: Some(6),
        ..frame
    });
    search.submitted(6., 8.);
    assert_eq!(search.replace_preview_ms, [6.]);
    assert!(search.start_replace_preview(6, 9.));
}

#[test]
fn usage_measurements_require_a_submitted_tree_for_the_answered_run() {
    use super::find_results::{FindWindow, Source, TextQuery};
    let mut window = FindWindow::default();
    let id = window.begin(Source::Text(TextQuery::default()));
    let mut search = SearchReadings::begin_usages(1.);
    search.usage_answer((id, 3), 2., 6.);
    let frame = FindTreePaint {
        at: 8.,
        y: 0.,
        rows: 181,
        done: Some((174, 1)),
        replace_epoch: None,
        usages_run: Some((id, 2)),
    };
    search.paint(frame);
    search.submitted(7., 10.);
    assert_eq!(search.usages_response_ms, Some(4.));
    assert_eq!(search.usages_classify_ms, None);

    search.paint(FindTreePaint {
        usages_run: Some((id, 3)),
        at: 12.,
        ..frame
    });
    search.submitted(11., 14.);
    assert_eq!(search.usages_classify_ms, Some(8.));
    assert_eq!(search.usage_count, 174);
}

#[derive(Debug)]
struct DiffPaint {
    mode: super::git_view::DiffMode,
    y: f32,
    rows: usize,
    hunks: usize,
    at: f64,
}

#[derive(Debug)]
struct MergePaint {
    y: f32,
    chunks: usize,
    at: f64,
}

impl Measurement {
    pub(crate) fn git_merge_painted(&mut self, y: f32, chunks: usize, at: f64) {
        if let Some(git) = &mut self.git {
            git.merge_painted = Some(MergePaint { y, chunks, at });
        }
    }

    pub fn git_merge_scroll_samples(&self) -> usize {
        self.git.as_ref().map_or(0, |git| git.merge_scroll_ms.len())
    }

    fn git_merge_submitted(&mut self, started: f64, submitted: f64) {
        let Some(git) = &mut self.git else { return };
        let Some(frame) = git.merge_painted.take() else {
            return;
        };
        if frame.at > submitted {
            git.merge_painted = Some(frame);
            return;
        }
        if frame.at < started {
            return;
        }
        git.merge_chunk_count = frame.chunks;
        if git.merge_scrolled.is_some_and(|y| y != frame.y) {
            git.merge_scroll_ms.push(submitted - started);
        }
        git.merge_scrolled = Some(frame.y);
    }

    pub(crate) fn git_diff_requested(&mut self, at: f64) {
        if let Some(git) = &mut self.git {
            git.diff_requested = Some(at);
        }
    }

    pub(crate) fn git_diff_painted(
        &mut self,
        mode: super::git_view::DiffMode,
        y: f32,
        rows: usize,
        hunks: usize,
        at: f64,
    ) {
        if let Some(git) = &mut self.git {
            git.diff_painted = Some(DiffPaint {
                mode,
                y,
                rows,
                hunks,
                at,
            });
        }
    }

    pub fn git_diff_scroll_samples(&self, mode: super::git_view::DiffMode) -> usize {
        use super::git_view::DiffMode;
        self.git.as_ref().map_or(0, |git| match mode {
            DiffMode::SideBySide => git.diff_split_scroll_ms.len(),
            DiffMode::Unified => git.diff_unified_scroll_ms.len(),
        })
    }

    fn git_diff_submitted(&mut self, started: f64, submitted: f64) {
        use super::git_view::DiffMode;
        let Some(git) = &mut self.git else { return };
        let Some(frame) = git.diff_painted.take() else {
            return;
        };
        if frame.at > submitted {
            git.diff_painted = Some(frame);
            return;
        }
        if frame.at < started {
            return;
        }
        let Some(requested) = git.diff_requested else {
            return;
        };
        git.diff_open_ms.get_or_insert(submitted - requested);
        git.diff_hunk_count = frame.hunks;
        let samples = match frame.mode {
            DiffMode::SideBySide => {
                git.diff_split_rows = frame.rows;
                &mut git.diff_split_scroll_ms
            }
            DiffMode::Unified => {
                git.diff_unified_rows = frame.rows;
                &mut git.diff_unified_scroll_ms
            }
        };
        if git
            .diff_scrolled
            .is_some_and(|(mode, y)| mode == frame.mode && y != frame.y)
        {
            samples.push(submitted - started);
        }
        git.diff_scrolled = Some((frame.mode, frame.y));
    }

    pub(crate) fn git_recomputed(&mut self, ms: f64) {
        if let Some(git) = self.git.as_mut().filter(|git| git.sample_start.is_some()) {
            git.recompute_ms.push(ms);
        }
    }

    pub fn git_keystrokes(&self) -> usize {
        self.git
            .as_ref()
            .and_then(|git| git.sample_start)
            .map_or(0, |start| self.keystroke_samples.len() - start)
    }
}

#[test]
fn diff_perf_samples_require_submitted_scroll_frames_in_the_same_layout() {
    use super::git_view::DiffMode::{SideBySide, Unified};
    let mut measurement = Measurement {
        git: Some(GitReadings::default()),
        ..Default::default()
    };
    measurement.git_diff_requested(3.);
    measurement.git_diff_painted(SideBySide, 0., 50_000, 1_000, 12.);
    measurement.submitted(10., 11., None, None);
    assert!(measurement.git.as_ref().unwrap().diff_open_ms.is_none());
    measurement.submitted(11., 13., None, None);
    assert_eq!(measurement.git.as_ref().unwrap().diff_open_ms, Some(10.));
    measurement.git_diff_painted(SideBySide, 0., 50_000, 1_000, 14.);
    measurement.submitted(13., 15., None, None);
    assert_eq!(measurement.git_diff_scroll_samples(SideBySide), 0);
    measurement.git_diff_painted(SideBySide, 400., 50_000, 1_000, 18.);
    measurement.submitted(16., 19., None, None);
    measurement.git_diff_painted(Unified, 420., 51_000, 1_000, 20.);
    measurement.submitted(19., 21., None, None);
    assert_eq!(measurement.git_diff_scroll_samples(Unified), 0);
    measurement.git_diff_painted(Unified, 440., 51_000, 1_000, 22.);
    measurement.submitted(21., 24., None, None);
    let git = measurement.git.as_ref().unwrap();
    assert_eq!(git.diff_split_scroll_ms, [3.]);
    assert_eq!(git.diff_unified_scroll_ms, [3.]);
}

#[test]
fn merge_perf_samples_require_a_submitted_frame_with_a_new_scroll_position() {
    let mut measurement = Measurement {
        git: Some(GitReadings::default()),
        ..Default::default()
    };
    measurement.git_merge_painted(0., 250, 12.);
    measurement.submitted(10., 11., None, None);
    assert_eq!(measurement.git.as_ref().unwrap().merge_chunk_count, 0);
    measurement.submitted(11., 13., None, None);
    measurement.git_merge_painted(0., 250, 14.);
    measurement.submitted(13., 15., None, None);
    assert_eq!(measurement.git_merge_scroll_samples(), 0);
    measurement.git_merge_painted(400., 250, 18.);
    measurement.submitted(16., 19., None, None);
    let git = measurement.git.as_ref().unwrap();
    assert_eq!(git.merge_chunk_count, 250);
    assert_eq!(git.merge_scroll_ms, [3.]);
}

#[derive(Debug, Default, Serialize)]
pub struct DebugVarsReadings {
    pub complete: bool,
    pub row_count: usize,
    pub scroll_ms: Vec<f64>,
    pub expand_ms: Vec<f64>,
    #[serde(skip)]
    painted: Option<DebugVarsPaint>,
    #[serde(skip)]
    last_scroll_y: Option<f32>,
    #[serde(skip)]
    pub(crate) expanding: Option<(usize, f64)>,
}

#[derive(Debug)]
struct DebugVarsPaint {
    y: f32,
    rows: usize,
    at: f64,
}

impl DebugVarsReadings {
    pub const ROW_COUNT: usize = 5_000;
    pub const SCROLL_SAMPLES: usize = 300;
    pub const EXPAND_SAMPLES: usize = 20;

    pub(crate) fn painted(&mut self, y: f32, rows: usize, at: f64) {
        self.painted = Some(DebugVarsPaint { y, rows, at });
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some(frame) = self.painted.take() else {
            return;
        };
        if frame.at > submitted {
            self.painted = Some(frame);
            return;
        }
        if frame.at < started {
            return;
        }
        self.row_count = self.row_count.max(frame.rows);
        if self.scroll_ms.len() < Self::SCROLL_SAMPLES && frame.rows >= Self::ROW_COUNT {
            if self.last_scroll_y.is_some_and(|y| y != frame.y) {
                self.scroll_ms.push(submitted - started);
            }
            self.last_scroll_y = Some(frame.y);
        }
        if let Some((expected_rows, requested)) = self.expanding
            && frame.rows == expected_rows
            && requested <= frame.at
        {
            self.expand_ms.push(submitted - requested);
            self.expanding = None;
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct TestTreeReadings {
    pub complete: bool,
    pub test_count: usize,
    pub file_count: usize,
    pub scroll_ms: Vec<f64>,
    pub apply_ms: Vec<f64>,
    #[serde(skip)]
    pub row_count: usize,
    #[serde(skip)]
    pub(crate) epoch: u64,
    #[serde(skip)]
    pub(crate) applying: Option<(usize, f64)>,
    #[serde(skip)]
    painted: Option<TestTreePaint>,
    #[serde(skip)]
    last_scroll_y: Option<f32>,
}

#[derive(Debug)]
struct TestTreePaint {
    y: f32,
    rows: usize,
    revision: usize,
    at: f64,
}

impl TestTreeReadings {
    pub const FILE_COUNT: usize = 200;
    pub const TEST_COUNT: usize = 5_000;
    pub const ROW_COUNT: usize = Self::TEST_COUNT + Self::FILE_COUNT + 1;
    pub const SCROLL_SAMPLES: usize = 300;
    pub const APPLY_SAMPLES: usize = 50;

    pub(crate) fn painted(&mut self, y: f32, rows: usize, revision: usize, at: f64) {
        self.painted = Some(TestTreePaint {
            y,
            rows,
            revision,
            at,
        });
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some(frame) = self.painted.take() else {
            return;
        };
        if frame.at > submitted {
            self.painted = Some(frame);
            return;
        }
        if frame.at < started || frame.rows < Self::ROW_COUNT {
            return;
        }
        self.row_count = self.row_count.max(frame.rows);
        if self.scroll_ms.len() < Self::SCROLL_SAMPLES {
            if self.last_scroll_y.is_some_and(|y| y != frame.y) {
                self.scroll_ms.push(submitted - started);
            }
            self.last_scroll_y = Some(frame.y);
        }
        if let Some((expected, requested)) = self.applying
            && frame.revision >= expected
            && requested <= frame.at
        {
            self.apply_ms.push(submitted - requested);
            self.applying = None;
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Measurement {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fold: Option<FoldReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<GitReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<SearchReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_vars: Option<DebugVarsReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_tree: Option<TestTreeReadings>,
    #[serde(skip)]
    fold_run: FoldRun,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<SnippetReadings>,
    #[serde(skip)]
    snippet_pending: Option<PendingSnippetSample>,
    pub completion_phases: [CompletionPhase; 2],
    pub completion_response_ms: Vec<f64>,
    pub completion_show_ms: Vec<f64>,
    pub completion_accept_ms: Vec<f64>,
    pub completion_resolve_ms: Vec<f64>,
    pub completion_doc_show_ms: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_informational_failure: Option<String>,
    #[serde(skip)]
    pub completion_phase: Option<usize>,
    #[serde(skip)]
    pub completion_expected: Option<(u64, u64)>,
    #[serde(skip)]
    pub completion_accept_started: Option<f64>,
    #[serde(skip)]
    completion_keys: Vec<CompletionKey>,
    #[serde(skip)]
    pub completion_ranked: std::collections::HashMap<u64, u64>,
    #[serde(skip)]
    completion_requests: std::collections::HashMap<u64, f64>,
    #[serde(skip)]
    completion_replies: std::collections::HashMap<u64, f64>,
    #[serde(skip)]
    completion_resolves: std::collections::HashMap<(u64, u32), f64>,
    #[serde(skip)]
    completion_docs: std::collections::HashMap<(u64, u32), f64>,
    #[serde(skip)]
    completion_accept: Option<(Target, f64)>,
    #[serde(skip)]
    completion_paints: Vec<(CompletionPaint, f64)>,
    pub definition_requests: Vec<(f64, Option<f64>)>,
    pub lsp_progress: Vec<(f64, String, Option<u32>)>,
    pub lsp_memory_limit_mb: Option<u32>,
    pub server_resident_mb: Option<f64>,
    pub work_profiles: Vec<WorkProfile>,
    pub frame_profiles: Vec<(f64, f64, f64, f64, f64, f64)>,
    pub startup_marks: Vec<(String, f64)>,
    pub submission_errors: Vec<String>,
    pub first_frame: Option<f64>,
    pub root_rows_drawn: Option<f64>,
    pub root_frame: Option<f64>,
    pub interactive: Option<f64>,
    pub listings_before_interactive: Option<usize>,
    pub listings: Vec<Listing>,
    pub listings_requested: usize,
    pub files: Vec<FileTiming>,
    pub memory: Vec<MemoryMark>,
    pub peak_resident_mb: f64,
    pub refresh_ms: Option<f64>,
    pub window_display_ids: Vec<Option<u64>>,
    pub input_samples: Vec<f64>,
    pub keystroke_samples: Vec<f64>,
    pub language_phases: [LanguagePhase; 3],
    pub symbol_phases: [LanguagePhase; 2],
    pub structure_open_ms: Option<f64>,
    #[serde(skip)]
    pending_symbol_results: Vec<(Target, f64, LanguagePhaseKind)>,
    pub signature_show_ms: Vec<f64>,
    pub usage_apply_ms: Vec<f64>,
    pub usage_response_ms: Vec<f64>,
    pub hover_not_run_reason: Option<String>,
    pub hover_show_ms: Option<f64>,
    pub hover_show_large_ms: Option<f64>,
    pub hover_sweep_frames: Vec<f64>,
    pub hover_sweep_points: usize,
    #[serde(skip)]
    pub language_phase: Option<LanguagePhaseKind>,
    #[serde(skip)]
    pub signature_panel_visible: bool,
    #[serde(skip)]
    pub hover_sweep: bool,
    #[serde(skip)]
    pub hover_sweep_started: f64,
    #[serde(skip)]
    pub hover_sweep_last_point: f64,
    #[serde(skip)]
    hover_sweep_last_draw: f64,
    #[serde(skip)]
    pending_language: Vec<PendingLanguage>,
    pub caret_phases: [CaretPhase; 3],
    pub find_phases: [FindPhase; 3],
    pub replace_all: Option<ReplaceTiming>,
    pub replace_all_line_start: Option<ReplaceTiming>,
    #[serde(skip)]
    pub replace_match_count: usize,
    pub find_huge_results_samples: Vec<f64>,
    pub find_huge_match_count: usize,
    pub find_next_sync_huge_ms: Option<f64>,
    pub find_huge_resident_before_mb: Option<f64>,
    pub find_huge_resident_after_mb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_match: Option<ScopeMatchReading>,
    #[serde(skip)]
    pub find_phase: Option<FindPhaseKind>,
    #[serde(skip)]
    pub find_match_count: usize,
    #[serde(skip)]
    pending_find_results: Vec<(Target, f64, FindPhaseKind)>,
    #[serde(skip)]
    pub caret_phase: Option<(usize, usize)>,
    pub palette_keystroke_samples: Vec<f64>,
    pub quick_open_keystroke_samples: Vec<f64>,
    pub quick_open_results_max_ms: Option<f64>,
    pub quick_open_results_samples: Vec<f64>,
    #[serde(skip)]
    pub picker_results_only: bool,
    #[serde(skip)]
    pub picker_phase: Option<PickerPhase>,
    #[serde(skip)]
    pending_results: Vec<(Target, f64)>,
    pub window_focus: Vec<(f64, bool)>,
    #[serde(skip)]
    pending_keys: Vec<PendingKey>,
    pub scroll_samples: Vec<f64>,
    pub scroll_ticks_missed: usize,
    pub scroll_ticks: usize,
    #[serde(skip)]
    pending_inputs: Vec<f64>,
    #[serde(skip)]
    pending_text: Vec<(u64, f64)>,
    #[serde(skip)]
    pending_coloured: Vec<(u64, f64)>,
    pub scroll_window: Option<(f64, f64)>,
    #[serde(skip)]
    previous_scroll_signal: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refactor: Option<RefactorReadings>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub problems_tree: Option<ProblemsTreeReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_validate: Option<JsonValidateReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_breakpoints: Option<DebugBreakpointsReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_chat: Option<AgentChatReadings>,
    pub debug_console: Option<DebugConsoleReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_attach_picker: Option<DebugAttachPickerReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structure_nav: Option<StructureNavReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inlay: Option<InlayReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_view: Option<EditorViewReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_assist: Option<EditAssistReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub large_untracked: Option<LargeUntrackedReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_save: Option<PowerSaveReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_log: Option<GitLogReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postfix: Option<PostfixReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safe_delete: Option<SafeDeleteReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<WebReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo_tree: Option<TodoTreeReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_vision: Option<CodeVisionReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub navigation_dropdown: Option<NavigationDropdownReadings>,
    #[serde(skip)]
    pub(crate) rust: Option<RustReadings>,
}

#[derive(Debug, Default)]
pub(crate) struct RustReadings {
    pub(crate) outline_build_ms: Option<f64>,
    pub(crate) structure_adopt_ms: Option<f64>,
    pub(crate) filter_ms: Vec<f64>,
    pub(crate) structure_request: Option<(String, f64)>,
}

/// Nested spans are inclusive; CPU time distinguishes work from descheduling.
#[derive(Debug, Serialize)]
pub struct WorkProfile {
    pub scope: &'static str,
    pub start: f64,
    pub wall_ms: f64,
    pub cpu_ms: f64,
}
#[cfg(test)]
mod completion_tests {
    use super::*;
    fn paint(m: &mut Measurement, revision: u64, count: usize, visible: bool) {
        m.edit_painted(Target::Document(1, 1, 0), 3.);
        m.completion_painted(
            CompletionPaint {
                target: Target::Document(1, 1, 0),
                list: Some(7),
                revision: Some(revision),
                item_count: count,
                visible,
                documentation: None,
            },
            3.,
        );
        m.submitted(2., 4., None, None);
    }
    fn stroke(phase: usize) -> Measurement {
        let mut m = Measurement::default();
        m.completion_phase = Some(phase);
        m.completion_expected = Some((7, 2));
        m.edited(1., Target::Document(1, 1, 0));
        m
    }
    #[test]
    fn completion_phase_records_item_count_and_visibility() {
        let mut m = stroke(0);
        paint(&mut m, 1, 1234, true);
        assert_eq!(m.completion_phases[0].item_count, 1234);
        assert_eq!(m.completion_phases[0].popup_visible_frames, 1);
        assert_eq!(m.completion_phases[0].samples[0].ms, 3.);
        m.completion_expected = Some((7, 3));
        m.edited(1., Target::Document(1, 1, 0));
        paint(&mut m, 2, 1200, false);
        assert_eq!(m.completion_phases[0].item_count, 1200);
        assert_eq!(m.completion_phases[0].popup_visible_frames, 1);
        assert_eq!(m.completion_phases[0].samples.len(), 2);
        assert!(!m.finish_completion_phase(0));
    }
    #[test]
    fn completion_samples_do_not_enter_the_document_bucket() {
        for phase in 0..2 {
            let mut m = stroke(phase);
            paint(&mut m, 2, 1000, true);
            assert_eq!(m.completion_phases[phase].samples.len(), 1);
            assert!(m.keystroke_samples.is_empty());
            assert!(m.completion_phases[1 - phase].samples.is_empty());
        }
    }
    #[test]
    fn filter_samples_carry_their_query_revision() {
        let mut m = stroke(1);
        paint(&mut m, 1, 1000, true);
        assert!(m.completion_phases[1].samples.is_empty());
        paint(&mut m, 3, 1000, true);
        assert!(m.completion_phases[1].samples.is_empty());
        paint(&mut m, 2, 1000, true);
        let samples = &m.completion_phases[1].samples;
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].revision, 2);
        assert_eq!(samples[0].ms, 3.);
        paint(&mut m, 2, 1000, true);
        assert_eq!(m.completion_phases[1].samples.len(), 1);
    }
    #[test]
    fn a_completed_filter_phase_requires_unique_revisions_within_the_deadline() {
        let mut m = Measurement::default();
        m.completion_phases[1] = CompletionPhase {
            item_count: 1000,
            popup_visible_frames: 100,
            expected_revisions: (1..=100).collect(),
            samples: (1..=100)
                .map(|revision| CompletionSample {
                    revision,
                    ms: 1000.,
                })
                .collect(),
            complete: false,
        };
        assert!(m.finish_completion_phase(1));
        m.completion_phases[1].samples[99].ms = 1000.001;
        assert!(!m.finish_completion_phase(1));
        m.completion_phases[1].samples[99].ms = 1.;
        m.completion_phases[1].samples[99].revision = 99;
        m.completion_phases[1].expected_revisions[99] = 99;
        assert!(!m.finish_completion_phase(1));
    }
    #[test]
    fn completion_samples_require_document_paint_and_its_submission() {
        let mut m = stroke(0);
        m.completion_painted(
            CompletionPaint {
                target: Target::Document(1, 1, 0),
                list: Some(7),
                revision: Some(2),
                item_count: 1000,
                visible: true,
                documentation: None,
            },
            3.,
        );
        m.submitted(2., 4., None, None);
        assert!(m.completion_phases[0].samples.is_empty());
        paint(&mut m, 2, 1000, true);
        assert_eq!(m.completion_phases[0].samples.len(), 1);
    }
    #[test]
    fn completion_informational_times_end_at_their_own_submission() {
        let mut m = Measurement::default();
        m.completion_request(7, 1.);
        m.completion_reply(7, 2.);
        m.completion_resolve_requested((7, 0), 2.);
        m.completion_resolved((7, 0), 3.);
        m.completion_accepted(Target::Document(1, 1, 0), 1.);
        assert_eq!(m.completion_response_ms, [1.]);
        assert_eq!(m.completion_resolve_ms, [1.]);
        m.completion_painted(
            CompletionPaint {
                target: Target::Document(1, 1, 0),
                list: Some(7),
                revision: Some(2),
                item_count: 1000,
                visible: true,
                documentation: Some((7, 0)),
            },
            4.,
        );
        assert!(m.completion_show_ms.is_empty());
        m.submitted(3.5, 5., None, None);
        assert_eq!(m.completion_show_ms, [3.]);
        assert_eq!(m.completion_doc_show_ms, [2.]);
        assert_eq!(m.completion_accept_ms, [4.]);
    }

    #[test]
    fn postfix_preparation_ends_at_the_merged_revisions_submission() {
        let mut m = Measurement {
            postfix: Some(PostfixReadings::default()),
            ..Default::default()
        };
        m.completion_request(7, 1.);
        m.completion_reply(7, 2.);
        m.completion_postfix_merged(7, 2);
        paint(&mut m, 1, 3, true);
        assert_eq!(m.completion_show_ms, [2.]);
        assert!(m.postfix.as_ref().unwrap().prepared.is_empty());
        m.completion_painted(
            CompletionPaint {
                target: Target::Document(1, 1, 0),
                list: Some(7),
                revision: Some(2),
                item_count: 5,
                visible: true,
                documentation: None,
            },
            5.,
        );
        m.submitted(4.5, 6., None, None);
        assert_eq!(m.postfix.as_ref().unwrap().prepared, [4.]);
        assert_eq!(m.completion_show_ms, [2.]);
    }
}
impl Measurement {
    #[cfg(test)]
    pub(crate) fn staged_inputs(&self) -> (usize, usize) {
        (
            self.pending_inputs.len(),
            self.pending_keys
                .iter()
                .filter(|k| !k.painted.is_empty())
                .count(),
        )
    }
    pub fn edited(&mut self, start: f64, target: impl Into<Target>) {
        if self.fold.is_some() {
            return;
        }
        let target = target.into();
        if self.snippet.is_some() && matches!(target, Target::Document(..)) {
            return;
        }
        if let Some(phase) = self.completion_phase {
            if matches!(target, Target::Document(..))
                && let Some((list, revision)) = self.completion_expected
            {
                if let Some(key) = self
                    .completion_keys
                    .iter_mut()
                    .find(|key| key.start == start)
                {
                    key.target = target;
                } else {
                    self.completion_phases[phase]
                        .expected_revisions
                        .push(revision);
                    self.completion_keys.push(CompletionKey {
                        start,
                        target,
                        phase,
                        list,
                        revision,
                        painted: Vec::new(),
                    });
                }
            }
            return;
        }
        if let Some(phase @ (LanguagePhaseKind::Structure | LanguagePhaseKind::Symbol)) =
            self.language_phase
        {
            if !matches!(target, Target::LineInput { .. }) {
                return;
            }
            if let Some(entry) = self
                .pending_symbol_results
                .iter_mut()
                .find(|(_, at, _)| *at == start)
            {
                entry.0 = target;
            } else {
                self.pending_symbol_results.push((target, start, phase));
            }
            if phase == LanguagePhaseKind::Structure {
                return;
            }
        }
        let phase = matches!(target, Target::LineInput { .. })
            .then_some(self.picker_phase)
            .flatten();
        if phase == Some(PickerPhase::QuickOpen) {
            if let Some(entry) = self.pending_results.iter_mut().find(|(_, at)| *at == start) {
                entry.0 = target;
            } else {
                self.pending_results.push((target, start));
            }
        }
        if matches!(target, Target::FindField { replace: false, .. })
            && let Some(find_phase @ (FindPhaseKind::Results | FindPhaseKind::Huge)) =
                self.find_phase
        {
            if let Some(entry) = self
                .pending_find_results
                .iter_mut()
                .find(|(_, at, _)| *at == start)
            {
                entry.0 = target;
            } else {
                self.pending_find_results.push((target, start, find_phase));
            }
        }
        if matches!(
            self.find_phase,
            Some(FindPhaseKind::Results | FindPhaseKind::Huge)
        ) {
            return;
        }
        if self.picker_results_only {
            return;
        }
        if let Some(key) = self.pending_keys.iter_mut().find(|key| key.start == start) {
            key.target = target;
            key.painted.clear();
        } else {
            self.pending_keys.push(PendingKey {
                start,
                target,
                phase,
                caret_phase: matches!(target, Target::Document(..))
                    .then_some(self.caret_phase)
                    .flatten(),
                find_phase: match (self.find_phase, target) {
                    (Some(FindPhaseKind::Field), Target::FindField { replace: false, .. }) => {
                        Some(0)
                    }
                    (Some(FindPhaseKind::Editor), Target::Document(..)) => Some(2),
                    _ => None,
                },
                language_phase: (matches!(target, Target::Document(..))
                    || (matches!(target, Target::LineInput { .. })
                        && self.language_phase == Some(LanguagePhaseKind::Symbol)))
                .then_some(self.language_phase)
                .flatten()
                .map(LanguagePhaseKind::index),
                visible_paints: Vec::new(),
                painted: Vec::new(),
            });
        }
    }
    pub fn edit_painted(&mut self, target: impl Into<Target>, at: f64) {
        let target = target.into();
        if let Some(run) = &mut self.structure_nav
            && let Target::Document(id, version, _) = target
            && id == run.document
        {
            run.editor_paint = Some((version, at));
        }
        if let Some(run) = &mut self.inlay {
            run.painted(target, at);
        }
        if let Target::Document(id, _, _) = target
            && let Some(run) = self.web.as_mut().and_then(|web| web.swatches.as_mut())
            && id == run.document
        {
            run.painted(target, at);
        }
        if let Target::Document(id, version, _) = target
            && let Some((document, revision, _, paint)) = self
                .web
                .as_mut()
                .and_then(|web| web.pending_tag_key.as_mut())
            && (id, version) == (*document, *revision)
        {
            *paint = Some(at);
        }
        if let Target::Document(id, version, _) = target
            && let Some((document, revision, _, paint)) = self
                .web
                .as_mut()
                .and_then(|web| web.pending_emmet_tab.as_mut())
            && (id, version) == (*document, *revision)
        {
            *paint = Some(at);
        }
        if let Some(run) = &mut self.power_save {
            run.painted(target, at);
        }
        for key in &mut self.completion_keys {
            if key.target == target && key.start <= at {
                key.painted.push(at);
            }
        }
        for key in &mut self.pending_keys {
            if key.target.painted_by(target) && key.start <= at {
                key.painted.push(at);
            }
        }
    }
    pub fn has_pending_results(&self) -> bool {
        !self.pending_results.is_empty() || !self.pending_symbol_results.is_empty()
    }
    pub fn find_results_applied(&mut self, target: Target, at: f64, matches: usize) {
        self.find_match_count = matches;
        match self.find_phase {
            Some(FindPhaseKind::Field) => {
                self.find_phases[0].match_count = self.find_phases[0].match_count.max(matches)
            }
            Some(FindPhaseKind::Editor) => {
                self.find_phases[2].match_count = self.find_phases[2].match_count.max(matches)
            }
            _ => {}
        }
        self.pending_find_results.retain(|(pending, start, phase)| {
            if *pending == target {
                match phase {
                    FindPhaseKind::Results => {
                        self.find_phases[1].result_samples.push(at - start);
                        self.find_phases[1].match_count =
                            self.find_phases[1].match_count.max(matches);
                    }
                    FindPhaseKind::Huge => {
                        self.find_huge_results_samples.push(at - start);
                        self.find_huge_match_count = self.find_huge_match_count.max(matches);
                    }
                    _ => unreachable!(),
                }
            }
            !pending.painted_by(target)
        });
    }
    pub fn results_applied(&mut self, target: Target, at: f64) {
        self.pending_symbol_results
            .retain(|(pending, start, phase)| {
                if *pending == target {
                    self.symbol_phases[phase.index() - 3]
                        .result_samples
                        .push(at - start);
                }
                !pending.painted_by(target)
            });
        self.pending_results.retain(|(pending, start)| {
            if *pending == target {
                let elapsed = at - start;
                self.quick_open_results_samples.push(elapsed);
                self.quick_open_results_max_ms =
                    Some(self.quick_open_results_max_ms.unwrap_or(0.).max(elapsed));
            }
            !pending.painted_by(target)
        });
    }
    pub fn text_drawn(&mut self, document: u64, at: f64) {
        if self
            .files
            .iter()
            .any(|f| f.document == document && f.text.is_none())
        {
            self.pending_text.push((document, at));
        }
    }
    pub fn syntax_drawn(&mut self, document: u64, at: f64) {
        if self
            .files
            .iter()
            .any(|f| f.document == document && f.coloured.is_none())
        {
            self.pending_coloured.push((document, at));
        }
    }
    pub fn input(&mut self, at: f64) {
        if self.fold.is_some() {
            return;
        }
        if self.interactive.is_none() && self.root_frame.is_some_and(|frame| at >= frame) {
            self.interactive = Some(at);
            self.listings_before_interactive = Some(self.listings_requested);
        }
        self.pending_inputs.push(at);
    }
    pub fn submitted(
        &mut self,
        draw_start: f64,
        submitted: f64,
        signal: Option<f64>,
        refresh: Option<f64>,
    ) {
        if self.fold.is_some() {
            self.fold_submitted(draw_start, submitted);
        } else if self.snippet.is_some() {
            self.snippet_submitted(draw_start, submitted);
        } else {
            self.completion_submitted(draw_start, submitted);
        }
        if let Some(safe_delete) = &mut self.safe_delete {
            safe_delete.submit(draw_start, submitted);
        }
        self.pending_keys.retain_mut(|key| {
            if key
                .painted
                .iter()
                .any(|at| *at >= draw_start && *at <= submitted)
            {
                let elapsed = submitted - key.start;
                if let Some(run) = &mut self.large_untracked
                    && matches!(key.target, Target::Document(..))
                {
                    run.edit_presented(draw_start, submitted);
                }
                if let Some(phase) = key.language_phase {
                    let record = if phase < 3 {
                        &mut self.language_phases[phase]
                    } else {
                        &mut self.symbol_phases[phase - 3]
                    };
                    record.samples.push(elapsed);
                    if phase == 0
                        && key
                            .visible_paints
                            .iter()
                            .any(|at| *at >= draw_start && *at <= submitted)
                    {
                        record.popup_visible_frames += 1;
                    }
                } else if let Some(phase) = key.find_phase {
                    self.find_phases[phase].keystroke_samples.push(elapsed);
                    self.find_phases[phase].match_count = self.find_phases[phase]
                        .match_count
                        .max(self.find_match_count);
                } else if let Some((phase, count)) = key.caret_phase {
                    let record = &mut self.caret_phases[phase];
                    record.selection_count = if record.samples.is_empty() {
                        count
                    } else {
                        record.selection_count.min(count)
                    };
                    record.samples.push(elapsed);
                } else {
                    match key.phase {
                        Some(PickerPhase::Palette) => self.palette_keystroke_samples.push(elapsed),
                        Some(PickerPhase::QuickOpen) => {
                            self.quick_open_keystroke_samples.push(elapsed)
                        }
                        None => self.keystroke_samples.push(elapsed),
                    }
                }
                false
            } else {
                key.painted.retain(|at| *at > submitted);
                true
            }
        });
        if self.hover_sweep && draw_start >= self.hover_sweep_started {
            self.hover_sweep_frames.push(submitted - draw_start);
            self.hover_sweep_last_draw = draw_start;
        }
        self.git_diff_submitted(draw_start, submitted);
        self.git_merge_submitted(draw_start, submitted);
        if let Some(search) = self.search.as_mut() {
            search.submitted(draw_start, submitted);
        }
        if let Some(debug_vars) = &mut self.debug_vars {
            debug_vars.submitted(draw_start, submitted);
        }
        if let Some(test_tree) = &mut self.test_tree {
            test_tree.submitted(draw_start, submitted);
        }
        if let Some(problems_tree) = &mut self.problems_tree {
            problems_tree.submitted(draw_start, submitted);
        }
        if let Some(debug_breakpoints) = &mut self.debug_breakpoints {
            debug_breakpoints.submitted(draw_start, submitted);
        }
        if let Some(debug_console) = &mut self.debug_console {
            debug_console.submitted(draw_start, submitted);
        }
        if let Some(agent_chat) = &mut self.agent_chat {
            agent_chat.submitted(draw_start, submitted);
        }
        if let Some(debug_attach_picker) = &mut self.debug_attach_picker {
            debug_attach_picker.submitted(draw_start, submitted);
        }
        if let Some(run) = &mut self.structure_nav {
            run.submitted(draw_start, submitted);
        }
        if let Some(run) = &mut self.inlay {
            run.submitted(draw_start, submitted);
        }
        if let Some(history) = &mut self.history {
            history.submitted(draw_start, submitted);
        }
        if let Some(run) = &mut self.power_save {
            run.submitted(draw_start, submitted);
        }
        if let Some(run) = &mut self.git_log {
            run.submitted(draw_start, submitted);
        }
        if let Some(run) = &mut self.todo_tree {
            run.submitted(draw_start, submitted);
        }
        if let Some(run) = &mut self.code_vision {
            run.submitted(draw_start, submitted);
        }
        if let Some(run) = &mut self.navigation_dropdown {
            run.submitted(draw_start, submitted);
        }
        self.first_frame.get_or_insert(submitted);
        self.refresh_ms = refresh.or(self.refresh_ms);
        if self.root_frame.is_none() && self.root_rows_drawn.is_some_and(|at| at <= submitted) {
            self.root_frame = Some(submitted);
        }
        self.pending_inputs.retain(|at| {
            if *at <= draw_start {
                self.input_samples.push(submitted - *at);
                false
            } else {
                true
            }
        });
        self.pending_text.retain(|(document, at)| {
            if *at > submitted {
                return true;
            }
            if *at >= draw_start
                && let Some(file) = self
                    .files
                    .iter_mut()
                    .find(|f| f.document == *document && f.text.is_none())
            {
                file.text = Some(submitted);
            }
            false
        });
        self.pending_coloured.retain(|(document, at)| {
            if *at > submitted {
                return true;
            }
            if *at >= draw_start
                && let Some(file) = self
                    .files
                    .iter_mut()
                    .find(|f| f.document == *document && f.coloured.is_none())
            {
                file.coloured = Some(submitted);
            }
            false
        });
        for listing in &mut self.listings {
            if listing.visible.is_none() && listing.completed <= draw_start {
                listing.visible = Some(submitted);
            }
        }
        if self.fold.is_none()
            && self
                .scroll_window
                .is_some_and(|(start, end)| draw_start >= start && draw_start <= end)
        {
            self.scroll_samples.push(submitted - draw_start);
            if let (Some(signal), Some(refresh)) = (signal, refresh) {
                if let Some(previous) = self.previous_scroll_signal {
                    let ticks = ((signal - previous) / refresh).round().max(1.) as usize;
                    self.scroll_ticks += ticks;
                    self.scroll_ticks_missed += ticks - 1;
                }
                self.previous_scroll_signal = Some(signal);
            }
        }
        if let Some(web) = &mut self.web {
            web.submitted(draw_start, submitted);
        }
        if let Some(refactor) = &mut self.refactor {
            refactor.submitted(draw_start, submitted);
        }
        if let Some(editor_view) = &mut self.editor_view {
            editor_view.submitted(draw_start, submitted);
        }
        if let Some(edit_assist) = &mut self.edit_assist {
            edit_assist.submitted(draw_start, submitted);
        }
    }
    pub fn memory(&mut self, name: String, resident_mb: f64, footprint_mb: Option<f64>) {
        self.peak_resident_mb = self.peak_resident_mb.max(resident_mb);
        self.memory.push(MemoryMark {
            name,
            resident_mb,
            footprint_mb,
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_problems_tree_and_refactor_readings_are_omitted() {
        let record = serde_json::to_value(Measurement::default()).unwrap();
        assert!(
            record.get("problems_tree").is_none(),
            "absent Problems readings should be omitted"
        );
        assert!(record.get("refactor").is_none());
    }

    #[test]
    fn percentiles_from_known_samples() {
        let values = distribution(&(1..=100).rev().map(f64::from).collect::<Vec<_>>());
        assert_eq!(
            (values.count, values.p50, values.p95, values.max),
            (100, 50., 95., 100.)
        );
        assert_eq!(distribution(&[]).count, 0);
        assert_eq!(distribution(&[7.]).p95, 7.);
    }
    #[test]
    fn scripted_scroll_frames_feed_only_the_frame_time_block() {
        let mut m = Measurement {
            scroll_window: Some((10., 100.)),
            ..Default::default()
        };
        m.submitted(20., 23., Some(19.), Some(10.));
        m.submitted(40., 45., Some(39.), Some(10.));
        assert_eq!(m.scroll_samples, [3., 5.]);
        assert!(m.input_samples.is_empty());
        assert_eq!((m.scroll_ticks, m.scroll_ticks_missed), (2, 1));
        m.submitted(110., 111., Some(109.), Some(10.));
        assert_eq!(m.scroll_samples.len(), 2);
    }
    #[test]
    fn interactive_mark_needs_root_rows_and_a_handled_input() {
        let mut m = Measurement::default();
        m.input(1.);
        m.submitted(2., 3., None, None);
        m.input(4.);
        assert!(m.interactive.is_none());
        m.root_rows_drawn = Some(5.);
        m.submitted(6., 7., None, None);
        assert!(m.interactive.is_none());
        m.listings_requested = 2;
        m.input(8.);
        assert_eq!(m.interactive, Some(8.));
        assert_eq!(m.listings_before_interactive, Some(2));
        assert_eq!(m.input_samples, [2., 3.]);
        m.submitted(9., 10., None, None);
        assert_eq!(m.input_samples, [2., 3., 2.]);
    }

    #[test]
    fn debug_breakpoints_samples_require_the_workload_paint_in_the_submitted_frame() {
        let mut m = Measurement {
            debug_breakpoints: Some(Default::default()),
            ..Default::default()
        };
        let run = |m: &mut Measurement, y, expanded, at| {
            m.debug_breakpoints
                .as_mut()
                .unwrap()
                .painted(y, 5_000, 200, expanded, at);
        };
        run(&mut m, 0., true, 2.);
        m.submitted(1., 3., None, None);
        run(&mut m, -40., true, 6.);
        m.submitted(4., 5., None, None);
        assert!(m.debug_breakpoints.as_ref().unwrap().scroll_ms.is_empty());
        m.submitted(5., 8., None, None);
        assert_eq!(m.debug_breakpoints.as_ref().unwrap().scroll_ms, [3.]);

        m.debug_breakpoints.as_mut().unwrap().toggling = Some((false, 9.));
        run(&mut m, -40., true, 10.);
        m.submitted(9.5, 12., None, None);
        assert!(m.debug_breakpoints.as_ref().unwrap().toggle_ms.is_empty());
        run(&mut m, 0., false, 14.);
        m.submitted(13., 15., None, None);
        m.submitted(16., 17., None, None);
        let readings = m.debug_breakpoints.unwrap();
        assert_eq!(readings.scroll_ms, [3.]);
        assert_eq!(readings.toggle_ms, [6.]);
    }

    #[test]
    fn structure_nav_scroll_needs_a_changed_paint_in_the_submitted_frame() {
        let mut m = Measurement {
            structure_nav: Some(StructureNavReadings::new(7)),
            ..Default::default()
        };
        let paint = |m: &mut Measurement, document, y, at| {
            m.structure_nav
                .as_mut()
                .unwrap()
                .structure_painted(document, "", 50_000, y, false, at);
        };
        paint(&mut m, 7, 0., 2.);
        m.submitted(1., 3., None, None);
        m.structure_nav.as_mut().unwrap().scrolling = true;
        paint(&mut m, 8, -30., 4.);
        m.submitted(4., 5., None, None);
        paint(&mut m, 7, -30., 7.);
        m.submitted(6., 6.5, None, None);
        assert!(m.structure_nav.as_ref().unwrap().scroll_ms.is_empty());
        m.submitted(6.5, 8., None, None);
        paint(&mut m, 7, -30., 9.);
        m.submitted(8., 10., None, None);
        assert_eq!(m.structure_nav.unwrap().scroll_ms, [1.5]);
    }

    #[test]
    fn structure_nav_fixture_needs_fifty_thousand_submitted_symbols() {
        let mut run = StructureNavReadings::new(7);
        run.structure_painted(7, "", 49_999, 0., false, 2.);
        run.submitted(1., 3.);
        assert!(!run.fixture_rendered());
        run.structure_painted(7, "", 50_000, 0., false, 4.);
        assert!(!run.fixture_rendered());
        run.submitted(3., 5.);
        assert!(run.fixture_rendered());
    }

    #[test]
    fn structure_nav_call_hierarchy_requires_full_matching_submitted_paints() {
        let mut run = StructureNavReadings::new(7);
        run.begin_call_hierarchy(8, 1.);
        run.call_hierarchy_painted(8, 4_999, 0., 2.);
        run.submitted(1.5, 3.);
        run.call_hierarchy_painted(9, 5_000, 0., 4.);
        run.submitted(3., 5.);
        assert_eq!(run.call_hierarchy_adopt_ms, None);
        run.call_hierarchy_painted(8, 5_000, 0., 6.);
        run.submitted(5., 7.);
        assert_eq!(run.call_hierarchy_adopt_ms, Some(6.));

        run.call_hierarchy_scrolling = true;
        run.call_hierarchy_painted(8, 4_999, -10., 8.);
        run.submitted(7., 9.);
        run.call_hierarchy_painted(8, 5_000, -10., 11.);
        run.submitted(9., 10.);
        assert!(run.call_hierarchy_scroll_ms.is_empty());
        run.submitted(10., 12.);
        run.call_hierarchy_painted(8, 5_000, -10., 13.);
        run.submitted(12., 14.);
        assert_eq!(run.call_hierarchy_scroll_ms, [2.]);
    }

    #[test]
    fn structure_nav_recent_locations_requires_fifty_ready_entries_with_disk_snippets() {
        let mut run = StructureNavReadings::new(7);
        run.begin_recent_locations(8, 1.);
        run.recent_locations_painted(8, 49, 25, 2.);
        run.submitted(1.5, 3.);
        run.recent_locations_painted(8, 50, 24, 4.);
        run.submitted(3., 5.);
        run.recent_locations_painted(9, 50, 25, 6.);
        run.submitted(5., 7.);
        assert_eq!(run.recent_locations_open_ms, None);
        run.recent_locations_painted(8, 50, 25, 8.);
        run.submitted(7., 9.);
        assert_eq!(run.recent_locations_open_ms, Some(8.));
    }

    #[test]
    fn structure_nav_typing_needs_editor_structure_and_crumbs_in_one_submission() {
        let mut m = Measurement {
            structure_nav: Some(StructureNavReadings::new(7)),
            ..Default::default()
        };
        m.structure_nav.as_mut().unwrap().request(
            StructureNavInput::Typing {
                version: 4,
                head: 30,
                enabled: true,
            },
            1.,
        );
        m.edit_painted((7, 4, 0), 2.);
        m.structure_nav
            .as_mut()
            .unwrap()
            .structure_painted(7, "", 50_000, 0., false, 2.);
        m.submitted(1.5, 3., None, None);
        m.structure_nav
            .as_mut()
            .unwrap()
            .crumb_painted(7, 4, 30, 4.);
        m.submitted(3., 5., None, None);
        assert!(m.structure_nav.as_ref().unwrap().typing_ms.is_empty());
        m.edit_painted((7, 4, 0), 6.);
        let run = m.structure_nav.as_mut().unwrap();
        run.structure_painted(7, "", 50_000, 0., false, 6.);
        run.crumb_painted(7, 4, 30, 6.);
        m.submitted(5., 7., None, None);
        assert_eq!(m.structure_nav.unwrap().typing_ms, [6.]);
    }

    #[test]
    fn structure_nav_filter_needs_the_requested_adoption_and_its_painted_tree() {
        let mut run = StructureNavReadings::new(7);
        run.request(StructureNavInput::Filter("9".into()), 1.);
        run.structure_painted(7, "9", 100, 0., false, 2.);
        run.submitted(1., 3.);
        run.adopted(7, "9", 4., 5.);
        run.structure_painted(7, "", 50_000, 0., false, 6.);
        run.submitted(5., 7.);
        assert!(run.filter_ms.is_empty());
        run.structure_painted(7, "9", 100, 0., false, 8.);
        run.submitted(7., 9.);
        assert_eq!(run.filter_ms, [4.]);
    }

    #[test]
    fn structure_nav_baseline_and_caret_require_their_own_paints() {
        let mut m = Measurement {
            structure_nav: Some(StructureNavReadings::new(7)),
            ..Default::default()
        };
        m.structure_nav.as_mut().unwrap().request(
            StructureNavInput::Typing {
                version: 4,
                head: 30,
                enabled: false,
            },
            1.,
        );
        m.edit_painted((7, 3, 0), 2.);
        m.submitted(1., 3., None, None);
        assert!(m.structure_nav.as_ref().unwrap().baseline_ms.is_empty());
        m.edit_painted((7, 4, 0), 4.);
        m.submitted(3., 5., None, None);
        let run = m.structure_nav.as_mut().unwrap();
        assert_eq!(run.baseline_ms, [4.]);
        run.request(
            StructureNavInput::Caret {
                version: 4,
                head: 81,
            },
            6.,
        );
        run.crumb_painted(7, 4, 30, 7.);
        run.submitted(6., 8.);
        assert!(run.caret_ms.is_empty());
        run.crumb_painted(7, 4, 81, 9.);
        run.submitted(8., 10.);
        assert_eq!(run.caret_ms, [4.]);
    }

    #[test]
    fn inlay_readings_record_submitted_frames() {
        let mut m = Measurement {
            inlay: Some(InlayReadings::new(7)),
            ..Measurement::default()
        };
        let layout = |m: &mut Measurement, row, shaped_labels| {
            m.inlay.as_mut().unwrap().layout(InlayViewport {
                first_row: row,
                rows: 40,
                visible_hints: 80,
                shaped_labels,
            });
        };
        layout(&mut m, 0, 80);
        m.edit_painted(Target::Document(7, 1, 0), 1.);
        m.submitted(2., 3., None, None);
        assert!(!m.inlay.as_ref().unwrap().ready());

        layout(&mut m, 0, 80);
        m.edit_painted(Target::Document(7, 1, 0), 4.);
        m.submitted(3., 5., None, None);
        assert!(m.inlay.as_ref().unwrap().ready());
        m.inlay.as_mut().unwrap().scrolling = true;

        layout(&mut m, 0, 80);
        m.edit_painted(Target::Document(7, 1, 0), 6.);
        m.submitted(5., 7., None, None);
        assert!(m.inlay.as_ref().unwrap().scroll.is_empty());

        layout(&mut m, 8, 81);
        m.edit_painted(Target::Document(7, 1, 0), 9.);
        m.submitted(8., 11., None, None);
        let run = m.inlay.as_mut().unwrap();
        assert_eq!(run.scroll.len(), 1);
        assert_eq!(run.scroll[0].ms, 3.);
        assert_eq!(run.scroll[0].visible_hints, 80);
        assert_eq!(run.scroll[0].shaped_labels, 81);
        run.request_key(2, 12.);

        for (id, version) in [(9, 2), (7, 1)] {
            layout(&mut m, 8, 80);
            m.edit_painted(Target::Document(id, version, 0), 14.);
            m.submitted(13., 16., None, None);
            assert!(m.inlay.as_ref().unwrap().keystrokes.is_empty());
        }
        layout(&mut m, 8, 80);
        m.edit_painted(Target::Document(7, 2, 0), 18.);
        m.submitted(17., 20., None, None);
        let run = m.inlay.as_ref().unwrap();
        assert_eq!(run.scroll.len(), 1);
        assert_eq!(run.keystrokes.len(), 1);
        assert_eq!(run.keystrokes[0].ms, 8.);
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;
    #[test]
    fn file_timing_needs_its_own_painted_text_and_the_matching_submission() {
        let mut m = Measurement::default();
        m.files.push(FileTiming {
            document: 1,
            requested: 1.,
            ..Default::default()
        });
        m.files.push(FileTiming {
            document: 2,
            requested: 1.,
            ..Default::default()
        });
        m.submitted(2., 3., None, None);
        assert!(m.files.iter().all(|f| f.text.is_none()));
        m.text_drawn(2, 5.);
        m.text_drawn(2, 8.);
        m.submitted(4., 6., None, None);
        assert_eq!(m.files[1].text, Some(6.));
        assert!(m.files[0].text.is_none());
        m.submitted(7., 9., None, None);
        assert_eq!(m.files[1].text, Some(6.));
    }
    #[test]
    fn coloured_timing_needs_its_own_syntax_paint_and_submission() {
        let mut m = Measurement::default();
        m.files.push(FileTiming {
            document: 1,
            requested: 1.,
            ..Default::default()
        });
        m.text_drawn(1, 2.);
        m.submitted(1., 3., None, None);
        assert_eq!(m.files[0].text, Some(3.));
        assert!(m.files[0].coloured.is_none());
        m.syntax_drawn(2, 4.);
        m.submitted(3., 5., None, None);
        assert!(m.files[0].coloured.is_none());
        m.syntax_drawn(1, 6.);
        m.submitted(5., 7., None, None);
        assert_eq!(m.files[0].coloured, Some(7.));
        m.syntax_drawn(1, 9.);
        m.submitted(8., 10., None, None);
        assert_eq!(m.files[0].coloured, Some(7.));
    }
}

#[cfg(test)]
mod keystroke_tests {
    use super::*;
    #[test]
    fn timer_driven_frames_add_no_input_samples() {
        let mut m = Measurement::default();
        for at in [1., 501., 1031.] {
            m.submitted(at, at + 2., None, None);
        }
        assert!(m.keystroke_samples.is_empty() && m.input_samples.is_empty());
        m.input(1100.);
        m.edited(1100., (1, 1, 0));
        // A background tab and a prior version cannot submit this edit.
        m.edit_painted((2, 1, 0), 1102.);
        m.edit_painted((1, 0, 0), 1102.);
        m.submitted(1101., 1105., None, None);
        assert!(m.keystroke_samples.is_empty());
        m.edit_painted((1, 1, 0), 1107.);
        m.submitted(1106., 1110., None, None);
        assert_eq!(m.keystroke_samples, [10.]);
        let inputs = m.input_samples.clone();
        m.edit_painted((1, 1, 0), 1502.);
        m.submitted(1501., 1505., None, None);
        assert_eq!(m.keystroke_samples, [10.]);
        assert_eq!(m.input_samples, inputs);
    }
    #[test]
    fn one_key_native_callbacks_keep_the_earliest_start_and_latest_edit() {
        let mut m = Measurement::default();
        m.edited(10., (1, 1, 0));
        m.edited(10., (1, 2, 1));
        m.edit_painted((1, 1, 0), 12.);
        m.submitted(11., 13., None, None);
        assert!(m.keystroke_samples.is_empty());
        m.edit_painted((1, 2, 1), 15.);
        m.submitted(14., 18., None, None);
        assert_eq!(m.keystroke_samples, [8.]);
    }
}

#[cfg(test)]
mod journal_delay_tests {
    use super::Measurement;
    #[test]
    fn first_painted_edit_survives_delayed_submission_collection() {
        let mut m = Measurement::default();
        m.edited(10., (1, 1, 0));
        m.edit_painted((1, 1, 0), 12.);
        // The journal may be polled after another frame has already painted.
        m.edit_painted((1, 1, 0), 15.);
        m.submitted(11., 13., None, None);
        assert_eq!(
            m.keystroke_samples,
            [3.],
            "the first matching submitted frame ends the edit latency"
        );
        let mut coalesced = Measurement::default();
        coalesced.edited(10., (1, 1, 0));
        coalesced.edit_painted((1, 1, 0), 12.);
        coalesced.edit_painted((1, 1, 0), 15.);
        coalesced.submitted(14., 17., None, None);
        assert_eq!(
            coalesced.keystroke_samples,
            [7.],
            "a superseded draw is not a submission"
        );
    }
}

#[cfg(test)]
mod busy_window_tests {
    use super::*;
    #[test]
    fn pending_definition_and_scroll_window_are_both_in_the_measurement_record() {
        let measurement = Measurement {
            scroll_window: Some((10., 100.)),
            definition_requests: vec![(20., None)],
            ..Default::default()
        };
        let record = serde_json::to_value(measurement).unwrap();
        assert_eq!(record["scroll_window"], serde_json::json!([10., 100.]));
        assert_eq!(
            record["definition_requests"],
            serde_json::json!([[20., null]])
        );
    }
}

#[cfg(test)]
mod picker_tests {
    use super::*;
    fn query(session: u64, revision: u64, generation: u64) -> Target {
        Target::LineInput {
            session,
            revision,
            generation,
        }
    }
    #[test]
    fn line_input_key_finishes_on_the_frame_that_painted_its_revision() {
        let mut m = Measurement {
            picker_phase: Some(PickerPhase::Palette),
            ..Default::default()
        };
        m.edited(10., query(1, 2, 1));
        m.edit_painted(query(1, 1, 1), 12.);
        m.edit_painted(query(2, 2, 1), 12.);
        m.submitted(11., 13., None, None);
        assert!(m.palette_keystroke_samples.is_empty());
        m.edit_painted(query(1, 2, 1), 15.);
        m.edit_painted(query(1, 3, 0), 18.);
        m.submitted(14., 16., None, None);
        assert_eq!(m.palette_keystroke_samples, [6.]);
        m.picker_phase = Some(PickerPhase::QuickOpen);
        m.edited(20., query(2, 1, 0));
        m.edit_painted(query(2, 1, 0), 22.);
        m.results_applied(query(2, 1, 0), 23.);
        m.submitted(21., 24., None, None);
        assert_eq!(m.quick_open_keystroke_samples, [4.]);
        assert_eq!(m.quick_open_results_max_ms, Some(3.));
        assert!(m.keystroke_samples.is_empty());
    }
    #[test]
    fn editor_paint_alone_does_not_finish_a_palette_key() {
        let mut m = Measurement {
            picker_phase: Some(PickerPhase::Palette),
            ..Default::default()
        };
        m.edited(10., query(1, 2, 0));
        m.edit_painted(Target::Document(0, 2, 0), 12.);
        m.edit_painted(Target::Document(1, 2, 0), 12.);
        m.submitted(11., 14., None, None);
        assert!(m.palette_keystroke_samples.is_empty());
        assert!(m.keystroke_samples.is_empty());
        assert_eq!(m.pending_keys.len(), 1);
    }
}

#[cfg(test)]
mod result_latency_tests {
    use super::*;
    #[test]
    fn quick_open_result_samples_keep_only_applied_query_latencies() {
        let mut m = Measurement {
            picker_phase: Some(PickerPhase::QuickOpen),
            ..Default::default()
        };
        let target = |revision| Target::LineInput {
            session: 1,
            revision,
            generation: 0,
        };
        m.edited(10., target(1));
        m.edited(20., target(2));
        m.results_applied(target(2), 23.);
        m.edited(30., target(3));
        m.results_applied(target(3), 35.);
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(
            json["quick_open_results_samples"],
            serde_json::json!([3., 5.])
        );
        assert_eq!(m.quick_open_results_max_ms, Some(5.));
    }
}

#[cfg(test)]
mod result_phase_tests {
    use super::*;
    #[test]
    fn result_sampling_phase_does_not_change_the_rapid_keystroke_samples() {
        let mut m = Measurement {
            picker_phase: Some(PickerPhase::QuickOpen),
            picker_results_only: true,
            ..Default::default()
        };
        let target = Target::LineInput {
            session: 1,
            revision: 1,
            generation: 0,
        };
        m.edited(10., target);
        m.results_applied(target, 15.);
        m.edit_painted(target, 16.);
        m.submitted(16., 18., None, None);
        assert_eq!(m.quick_open_results_samples, [5.]);
        assert!(m.quick_open_keystroke_samples.is_empty());
        assert!(m.keystroke_samples.is_empty());
        assert!(!m.has_pending_results());
    }
}

#[cfg(test)]
mod caret_tests {
    use super::*;
    #[test]
    fn multi_caret_phase_records_its_selection_count() {
        let mut m = Measurement::default();
        for (phase, count) in [(0, 100), (1, 100), (2, 1000)] {
            m.caret_phase = Some((phase, count));
            m.edited(10., (1, phase as u64 + 1, 0));
            // Attribution belongs to the input even if the active phase changes
            // before its submitted frame arrives.
            m.caret_phase = None;
            m.edit_painted((1, phase as u64 + 1, 0), 12.);
            m.submitted(11., 14., None, None);
            assert_eq!(m.caret_phases[phase].selection_count, count);
            assert_eq!(m.caret_phases[phase].samples, [4.]);
        }
        assert!(m.keystroke_samples.is_empty());
        m.caret_phase = Some((0, 99));
        m.edited(20., (1, 4, 0));
        m.edit_painted((1, 4, 0), 22.);
        m.submitted(21., 24., None, None);
        let record = serde_json::to_value(m).unwrap();
        assert_eq!(record["caret_phases"][0]["selection_count"], 99);
        assert_eq!(
            record["caret_phases"][0]["samples"],
            serde_json::json!([4., 4.])
        );
        assert_eq!(record["caret_phases"][2]["selection_count"], 1000);
    }
}

impl Measurement {
    pub fn hover_sweep_complete(&self) -> bool {
        self.hover_sweep_points >= 200
            && self.hover_sweep_frames.len() >= 200
            && self.hover_sweep_last_draw >= self.hover_sweep_last_point
    }
    pub fn language_answer(
        &mut self,
        feature: LanguageFeature,
        ticket: super::requests::Ticket,
        received: f64,
    ) {
        self.pending_language.retain(|p| p.feature != feature);
        self.pending_language.push(PendingLanguage {
            feature,
            ticket,
            received,
        });
    }
    pub fn language_usage_answer(&mut self, identifier: usize, ranges: usize, requests: u64) {
        let record = &mut self.language_phases[1];
        let count = &mut record.range_counts[identifier];
        *count = if *count == 0 {
            ranges
        } else {
            (*count).min(ranges)
        };
        record.request_count = requests;
    }
    pub fn language_painted(
        &mut self,
        current: Option<&super::requests::Current>,
        signature: bool,
        usages: bool,
        hover: bool,
        at: f64,
    ) {
        self.signature_panel_visible = signature;
        if signature {
            for key in &mut self.pending_keys {
                if key.language_phase == Some(0) {
                    key.visible_paints.push(at);
                }
            }
        }
        for pending in std::mem::take(&mut self.pending_language) {
            if !current.is_some_and(|c| {
                c.session == pending.ticket.session
                    && c.generation == Some(pending.ticket.generation)
                    && c.document == pending.ticket.document
                    && c.version == pending.ticket.version
            }) {
                continue;
            }
            let visible = match pending.feature {
                LanguageFeature::Signature => signature,
                LanguageFeature::Usage => usages,
                _ => hover,
            };
            if !visible {
                self.pending_language.push(pending);
                continue;
            }
            let elapsed = at - pending.received;
            match pending.feature {
                LanguageFeature::Signature => self.signature_show_ms.push(elapsed),
                LanguageFeature::Usage => self.usage_apply_ms.push(elapsed),
                LanguageFeature::Hover => self.hover_show_ms = Some(elapsed),
                LanguageFeature::HoverLarge => self.hover_show_large_ms = Some(elapsed),
            }
        }
    }
}
#[cfg(test)]
mod language_tests {
    use super::*;
    fn sample(m: &mut Measurement, phase: LanguagePhaseKind, visible: bool) {
        m.language_phase = Some(phase);
        m.edited(1., (1, 1, 0));
        m.edit_painted((1, 1, 0), 2.);
        m.language_painted(None, visible, false, false, 2.5);
        m.submitted(1.5, 3., None, None);
    }
    #[test]
    fn hover_sweep_uses_only_its_own_submitted_frames_and_finishes_after_its_last_point() {
        let mut m = Measurement::default();
        m.hover_sweep = true;
        m.hover_sweep_started = 2.;
        m.hover_sweep_points = 200;
        m.hover_sweep_last_point = 4.;
        m.submitted(1., 1.5, None, None);
        assert!(
            m.hover_sweep_frames.is_empty(),
            "a buffered pre-sweep frame is outside this phase"
        );
        for _ in 0..200 {
            m.submitted(3., 3.5, None, None);
        }
        assert!(
            !m.hover_sweep_complete(),
            "the last pointer input has no submitted frame yet"
        );
        m.submitted(4.1, 4.5, None, None);
        assert!(m.hover_sweep_complete());
    }
    #[test]
    fn signature_phase_records_how_often_the_popup_was_showing() {
        let mut m = Measurement::default();
        sample(&mut m, LanguagePhaseKind::Signature, true);
        sample(&mut m, LanguagePhaseKind::Signature, false);
        assert_eq!(m.language_phases[0].samples, [2., 2.]);
        assert_eq!(m.language_phases[0].popup_visible_frames, 1);
    }
    #[test]
    fn usage_phase_records_its_range_counts_and_request_count() {
        let mut m = Measurement::default();
        sample(&mut m, LanguagePhaseKind::Usage, false);
        m.language_usage_answer(0, 1500, 1);
        m.language_usage_answer(1, 1200, 2);
        m.language_usage_answer(0, 1400, 3);
        assert_eq!(m.language_phases[1].range_counts, [1400, 1200]);
        assert_eq!(m.language_phases[1].request_count, 3);
        assert_eq!(
            serde_json::to_value(&m).unwrap()["language_phases"][1]["samples"],
            serde_json::json!([2.])
        );
    }
    #[test]
    fn language_samples_do_not_enter_the_document_keystroke_bucket() {
        let mut m = Measurement::default();
        for phase in [
            LanguagePhaseKind::Signature,
            LanguagePhaseKind::Usage,
            LanguagePhaseKind::Kept,
        ] {
            sample(&mut m, phase, true);
        }
        assert!(m.keystroke_samples.is_empty());
        assert!(m.language_phases.iter().all(|p| p.samples == [2.]));
    }

    #[test]
    fn debug_vars_samples_require_the_workload_paint_in_the_submitted_frame() {
        let mut m = Measurement {
            debug_vars: Some(Default::default()),
            ..Default::default()
        };
        m.debug_vars.as_mut().unwrap().painted(0., 5_000, 2.);
        m.submitted(1., 3., None, None);
        m.debug_vars.as_mut().unwrap().painted(-40., 5_000, 6.);
        m.submitted(4., 5., None, None);
        assert!(m.debug_vars.as_ref().unwrap().scroll_ms.is_empty());
        m.submitted(5., 8., None, None);
        assert_eq!(m.debug_vars.as_ref().unwrap().scroll_ms, [3.]);

        let vars = m.debug_vars.as_mut().unwrap();
        vars.expanding = Some((3_119, 9.));
        vars.painted(-40., 3_020, 10.);
        m.submitted(9.5, 12., None, None);
        assert!(m.debug_vars.as_ref().unwrap().expand_ms.is_empty());
        m.debug_vars.as_mut().unwrap().painted(-40., 3_119, 14.);
        m.submitted(13., 15., None, None);
        m.submitted(16., 17., None, None);
        let vars = m.debug_vars.unwrap();
        assert_eq!(vars.row_count, 5_000);
        assert_eq!(vars.expand_ms, [6.]);
    }

    #[test]
    fn test_tree_samples_require_a_submitted_paint_of_the_expected_revision_and_size() {
        let rows = TestTreeReadings::ROW_COUNT;
        let mut m = Measurement {
            test_tree: Some(Default::default()),
            ..Default::default()
        };
        m.test_tree.as_mut().unwrap().painted(0., rows, 1, 2.);
        m.submitted(1., 3., None, None);
        m.test_tree.as_mut().unwrap().painted(-40., rows, 1, 6.);
        m.submitted(4., 5., None, None);
        assert!(m.test_tree.as_ref().unwrap().scroll_ms.is_empty());
        m.submitted(5., 8., None, None);
        assert_eq!(m.test_tree.as_ref().unwrap().scroll_ms, [3.]);

        let tree = m.test_tree.as_mut().unwrap();
        tree.applying = Some((2, 9.));
        tree.painted(-40., rows, 1, 10.);
        m.submitted(9.5, 12., None, None);
        let tree = m.test_tree.as_mut().unwrap();
        assert!(tree.apply_ms.is_empty());
        tree.painted(-40., rows - 1, 2, 14.);
        m.submitted(13., 15., None, None);
        let tree = m.test_tree.as_mut().unwrap();
        assert!(tree.apply_ms.is_empty());
        tree.painted(-40., rows, 2, 17.);
        m.submitted(16., 18., None, None);
        m.submitted(19., 20., None, None);
        let tree = m.test_tree.unwrap();
        assert_eq!(tree.row_count, rows);
        assert_eq!(tree.apply_ms, [9.]);
        assert_eq!(tree.scroll_ms, [3.]);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefactorSurface {
    Actions { revision: u64 },
    Preview { files: usize },
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum RefactorOperation {
    OpenActions,
    Filter { revision: u64 },
    ScrollActions { previous: f64 },
    OpenPreview,
    ScrollPreview { previous: f64 },
}

#[derive(Debug, Clone, Copy)]
struct RefactorFrame {
    surface: RefactorSurface,
    rows: usize,
    offset: f64,
    at: f64,
}

#[derive(Debug, Default, Serialize)]
pub struct RefactorReadings {
    pub complete: bool,
    pub action_count: usize,
    pub preview_edit_count: usize,
    pub preview_file_count: usize,
    pub code_action_open_ms: Option<f64>,
    pub code_action_filter_ms: Vec<f64>,
    pub code_action_scroll_ms: Vec<f64>,
    pub refactor_preview_open_ms: Option<f64>,
    pub refactor_preview_scroll_ms: Vec<f64>,
    #[serde(skip)]
    pending: Option<(RefactorOperation, f64)>,
    #[serde(skip)]
    paints: Vec<RefactorFrame>,
}

impl RefactorReadings {
    pub const ACTIONS: usize = 5_000;
    pub const PREVIEW_FILES: usize = 500;
    pub const PREVIEW_EDITS: usize = 10_000;
    pub const FILTER_SAMPLES: usize = 100;
    pub const SCROLL_SAMPLES: usize = 300;

    pub(crate) fn start(&mut self, operation: RefactorOperation, at: f64) {
        assert!(
            self.pending.is_none(),
            "previous refactor sample is unsubmitted"
        );
        self.pending = Some((operation, at));
    }

    pub(crate) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn painted(&mut self, surface: RefactorSurface, rows: usize, offset: f64, at: f64) {
        if self.waiting() {
            self.paints.push(RefactorFrame {
                surface,
                rows,
                offset,
                at,
            });
        }
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let frame = self
            .pending
            .filter(|(_, requested)| *requested <= started)
            .and_then(|(operation, _)| {
                self.paints.iter().copied().find(|frame| {
                    (started..=submitted).contains(&frame.at) && operation.matches(*frame)
                })
            });
        self.paints.retain(|frame| frame.at > submitted);
        let Some(frame) = frame else { return };
        let (operation, requested) = self.pending.take().unwrap();
        match operation {
            RefactorOperation::OpenActions => {
                self.action_count = frame.rows;
                self.code_action_open_ms = Some(submitted - requested);
            }
            RefactorOperation::Filter { .. } => {
                self.code_action_filter_ms.push(submitted - requested)
            }
            RefactorOperation::ScrollActions { .. } => {
                self.code_action_scroll_ms.push(submitted - started)
            }
            RefactorOperation::OpenPreview => {
                let RefactorSurface::Preview { files } = frame.surface else {
                    unreachable!()
                };
                self.preview_file_count = files;
                self.preview_edit_count = frame.rows;
                self.refactor_preview_open_ms = Some(submitted - requested);
            }
            RefactorOperation::ScrollPreview { .. } => {
                self.refactor_preview_scroll_ms.push(submitted - started)
            }
        }
    }

    pub(crate) fn finish(&mut self) -> Result<(), &'static str> {
        if self.waiting()
            || self.code_action_open_ms.is_none()
            || self.refactor_preview_open_ms.is_none()
            || self.action_count < Self::ACTIONS
            || self.preview_file_count < Self::PREVIEW_FILES
            || self.preview_edit_count < Self::PREVIEW_EDITS
            || self.code_action_filter_ms.len() < Self::FILTER_SAMPLES
            || self.code_action_scroll_ms.len() < Self::SCROLL_SAMPLES
            || self.refactor_preview_scroll_ms.len() < Self::SCROLL_SAMPLES
        {
            return Err("insufficient refactor rows or submitted samples");
        }
        self.complete = true;
        Ok(())
    }
}

impl RefactorOperation {
    fn matches(self, frame: RefactorFrame) -> bool {
        use RefactorSurface::{Actions, Preview};
        match (self, frame.surface) {
            (Self::OpenActions, Actions { revision: 0 }) => frame.rows >= RefactorReadings::ACTIONS,
            (Self::Filter { revision }, Actions { revision: painted }) => {
                let expected_rows = RefactorReadings::ACTIONS / (1 + (revision % 2) as usize);
                revision == painted && frame.rows == expected_rows
            }
            (Self::ScrollActions { previous }, Actions { .. }) => {
                frame.rows >= RefactorReadings::ACTIONS && frame.offset != previous
            }
            (Self::OpenPreview | Self::ScrollPreview { .. }, Preview { files }) => {
                frame.rows >= RefactorReadings::PREVIEW_EDITS
                    && files >= RefactorReadings::PREVIEW_FILES
                    && !matches!(self, Self::ScrollPreview { previous } if previous == frame.offset)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod refactor_tests {
    use super::*;

    #[test]
    fn action_open_and_filter_require_the_matching_submitted_list() {
        let mut m = Measurement {
            refactor: Some(Default::default()),
            ..Default::default()
        };
        let actions = RefactorSurface::Actions { revision: 0 };
        let readings = m.refactor.as_mut().unwrap();
        readings.start(RefactorOperation::OpenActions, 1.);
        readings.painted(actions, 4_999, 0., 3.);
        m.submitted(2., 4., None, None);
        let readings = m.refactor.as_mut().unwrap();
        assert!(readings.code_action_open_ms.is_none());
        readings.painted(actions, 5_000, 0., 6.);
        m.submitted(5., 7., None, None);

        let readings = m.refactor.as_mut().unwrap();
        assert_eq!(readings.code_action_open_ms, Some(6.));
        assert_eq!(readings.action_count, 5_000);
        readings.start(RefactorOperation::Filter { revision: 1 }, 8.);
        readings.painted(actions, 2_500, 0., 10.);
        m.submitted(9., 11., None, None);
        let readings = m.refactor.as_mut().unwrap();
        assert!(readings.code_action_filter_ms.is_empty());
        readings.painted(RefactorSurface::Actions { revision: 1 }, 2_500, 0., 12.);
        m.submitted(13., 14., None, None);
        let readings = m.refactor.as_mut().unwrap();
        assert!(readings.code_action_filter_ms.is_empty());
        readings.painted(RefactorSurface::Actions { revision: 1 }, 2_500, 0., 16.);
        m.submitted(15., 17., None, None);
        assert_eq!(m.refactor.unwrap().code_action_filter_ms, [9.]);
    }

    #[test]
    fn scrolling_requires_changed_offsets_and_preview_open_requires_edit_rows_and_files() {
        let mut m = Measurement {
            refactor: Some(Default::default()),
            ..Default::default()
        };
        let preview = RefactorSurface::Preview { files: 500 };
        let readings = m.refactor.as_mut().unwrap();
        readings.start(RefactorOperation::ScrollActions { previous: 0. }, 1.);
        readings.painted(RefactorSurface::Actions { revision: 100 }, 5_000, 0., 3.);
        m.submitted(2., 4., None, None);
        let readings = m.refactor.as_mut().unwrap();
        assert!(readings.code_action_scroll_ms.is_empty());
        readings.painted(RefactorSurface::Actions { revision: 100 }, 5_000, -96., 6.);
        m.submitted(5., 7., None, None);
        let readings = m.refactor.as_mut().unwrap();
        assert_eq!(readings.code_action_scroll_ms, [2.]);
        readings.start(RefactorOperation::OpenPreview, 8.);
        readings.painted(preview, 9_999, 0., 9.);
        readings.painted(RefactorSurface::Preview { files: 499 }, 10_000, 0., 10.);
        m.submitted(9., 11., None, None);
        let readings = m.refactor.as_mut().unwrap();
        assert!(readings.refactor_preview_open_ms.is_none());
        readings.painted(preview, 10_000, 0., 13.);
        m.submitted(12., 14., None, None);

        let readings = m.refactor.as_mut().unwrap();
        assert_eq!(readings.refactor_preview_open_ms, Some(6.));
        assert_eq!(
            (readings.preview_edit_count, readings.preview_file_count),
            (10_000, 500)
        );
        readings.start(RefactorOperation::ScrollPreview { previous: 0. }, 15.);
        readings.painted(preview, 10_000, 0., 17.);
        m.submitted(16., 18., None, None);
        let readings = m.refactor.as_mut().unwrap();
        assert!(readings.refactor_preview_scroll_ms.is_empty());
        readings.painted(preview, 10_000, -96., 20.);
        m.submitted(19., 22., None, None);
        assert_eq!(m.refactor.unwrap().refactor_preview_scroll_ms, [3.]);
    }

    #[test]
    fn the_record_serializes_only_after_initialization_and_finishes_with_all_samples() {
        let mut m = Measurement::default();
        assert!(serde_json::to_value(&m).unwrap().get("refactor").is_none());
        m.refactor = Some(RefactorReadings {
            action_count: 5_000,
            preview_file_count: 500,
            preview_edit_count: 10_000,
            code_action_open_ms: Some(5.),
            refactor_preview_open_ms: Some(8.),
            code_action_filter_ms: vec![2.; 100],
            code_action_scroll_ms: vec![3.; 300],
            refactor_preview_scroll_ms: vec![4.; 299],
            ..Default::default()
        });
        let readings = m.refactor.as_mut().unwrap();
        assert!(readings.finish().is_err());
        assert!(!readings.complete);
        readings.refactor_preview_scroll_ms.push(4.);
        readings.finish().unwrap();
        let json = serde_json::to_value(m).unwrap();
        assert_eq!(json["refactor"]["complete"], true);
        assert_eq!(json["refactor"]["preview_edit_count"], 10_000);
    }
}

#[derive(Debug, Default, Serialize)]
pub struct ProblemsTreeReadings {
    pub complete: bool,
    pub file_count: usize,
    pub problem_count: usize,
    pub scroll_ms: Vec<f64>,
    pub update_ms: Option<f64>,
    #[serde(skip)]
    painted: Option<ProblemsTreePaint>,
    #[serde(skip)]
    last_scroll_y: Option<f32>,
    #[serde(skip)]
    pub(crate) updating: Option<(usize, f64)>,
}

#[derive(Debug)]
struct ProblemsTreePaint {
    y: f32,
    file_count: usize,
    problem_count: usize,
    revision: usize,
    at: f64,
}

impl ProblemsTreeReadings {
    pub const FILE_COUNT: usize = 200;
    pub const PROBLEM_COUNT: usize = 10_000;
    pub const SCROLL_SAMPLES: usize = 300;

    pub fn full_tree_submitted(&self) -> bool {
        self.file_count == Self::FILE_COUNT && self.problem_count == Self::PROBLEM_COUNT
    }

    pub(crate) fn painted(
        &mut self,
        y: f32,
        file_count: usize,
        problem_count: usize,
        revision: usize,
        at: f64,
    ) {
        self.painted = Some(ProblemsTreePaint {
            y,
            file_count,
            problem_count,
            revision,
            at,
        });
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some(frame) = self.painted.take() else {
            return;
        };
        if frame.at > submitted {
            self.painted = Some(frame);
            return;
        }
        if frame.at < started
            || frame.file_count != Self::FILE_COUNT
            || frame.problem_count != Self::PROBLEM_COUNT
        {
            return;
        }
        self.file_count = frame.file_count;
        self.problem_count = frame.problem_count;
        if self.scroll_ms.len() < Self::SCROLL_SAMPLES {
            if self.last_scroll_y.is_some_and(|y| y != frame.y) {
                self.scroll_ms.push(submitted - started);
            }
            self.last_scroll_y = Some(frame.y);
        }
        if let Some((revision, answered)) = self.updating
            && revision == frame.revision
            && answered <= frame.at
        {
            self.update_ms = Some(submitted - answered);
            self.updating = None;
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct JsonValidateReadings {
    pub complete: bool,
    pub lines: usize,
    pub large_bytes: usize,
    normal: Vec<JsonValidateSample>,
    large: Vec<JsonValidateSample>,
    #[serde(skip)]
    pub(crate) pending: Option<JsonValidateEdit>,
}

#[derive(Debug)]
pub(crate) struct JsonValidateEdit {
    pub document: super::documents::DocumentId,
    pub version: u64,
    pub large: bool,
    pub sync_ms: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct JsonValidateSample {
    pub elapsed_ms: f64,
    pub ui_ms: f64,
}

impl JsonValidateReadings {
    pub const EDITS: usize = 20;

    pub fn samples(&self, large: bool) -> &[JsonValidateSample] {
        if large { &self.large } else { &self.normal }
    }

    pub(crate) fn landed(
        &mut self,
        document: super::documents::DocumentId,
        version: u64,
        elapsed_ms: f64,
        ingress_ms: f64,
    ) {
        let Some(edit) = self
            .pending
            .as_ref()
            .filter(|edit| edit.document == document && edit.version == version)
        else {
            return;
        };
        let Some(sync_ms) = edit.sync_ms else {
            return;
        };
        let target = if edit.large {
            &mut self.large
        } else {
            &mut self.normal
        };
        target.push(JsonValidateSample {
            elapsed_ms,
            ui_ms: sync_ms + ingress_ms,
        });
        self.pending = None;
    }
}

#[test]
fn json_validation_samples_require_matching_sync_and_ingress() {
    let mut readings = JsonValidateReadings::default();
    readings.pending = Some(JsonValidateEdit {
        document: 2,
        version: 6,
        large: true,
        sync_ms: None,
    });
    readings.landed(2, 6, 65., 0.5);
    assert!(readings.samples(true).is_empty());
    readings.pending.as_mut().unwrap().sync_ms = Some(1.);
    readings.landed(1, 6, 65., 0.5);
    readings.landed(2, 5, 65., 0.5);
    assert!(readings.samples(true).is_empty());
    readings.landed(2, 6, 65., 0.5);
    assert_eq!(readings.samples(true)[0].elapsed_ms, 65.);
    assert_eq!(readings.samples(true)[0].ui_ms, 1.5);
    assert!(readings.pending.is_none());
    assert!(readings.samples(false).is_empty());
}

/// Readings from submitted frames of the virtualized Breakpoints list.
#[derive(Debug, Default, Serialize)]
pub struct DebugBreakpointsReadings {
    pub complete: bool,
    pub breakpoint_count: usize,
    pub file_count: usize,
    pub scroll_ms: Vec<f64>,
    pub toggle_ms: Vec<f64>,
    #[serde(skip)]
    toggling: Option<(bool, f64)>,
    #[serde(skip)]
    painted: Option<DebugBreakpointsPaint>,
    #[serde(skip)]
    last_scroll_y: Option<f32>,
}

#[derive(Debug)]
struct DebugBreakpointsPaint {
    y: f32,
    breakpoints: usize,
    files: usize,
    expanded: bool,
    at: f64,
}

impl DebugBreakpointsReadings {
    pub const BREAKPOINTS: usize = 5_000;
    pub const FILES: usize = 200;
    pub const SCROLL_SAMPLES: usize = 300;
    pub const TOGGLE_SAMPLES: usize = 20;

    pub(crate) fn painted(
        &mut self,
        y: f32,
        breakpoints: usize,
        files: usize,
        expanded: bool,
        at: f64,
    ) {
        self.painted = Some(DebugBreakpointsPaint {
            y,
            breakpoints,
            files,
            expanded,
            at,
        });
    }

    pub(crate) fn toggle_requested(&mut self, expand: bool, at: f64) {
        self.toggling = Some((expand, at));
    }

    pub fn fixture_rendered(&self) -> bool {
        self.breakpoint_count == Self::BREAKPOINTS && self.file_count == Self::FILES
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some(frame) = self.painted.take() else {
            return;
        };
        if frame.at > submitted {
            self.painted = Some(frame);
            return;
        }
        if frame.at < started {
            return;
        }
        self.breakpoint_count = frame.breakpoints;
        self.file_count = frame.files;
        if !self.fixture_rendered() {
            return;
        }
        if self.scroll_ms.len() < Self::SCROLL_SAMPLES && self.toggling.is_none() {
            if self.last_scroll_y.is_some_and(|y| y != frame.y) {
                self.scroll_ms.push(submitted - started);
            }
            self.last_scroll_y = Some(frame.y);
        }
        if let Some((expanded, requested)) = self.toggling
            && frame.expanded == expanded
            && frame.y == 0.
            && requested <= frame.at
        {
            self.toggle_ms.push(submitted - requested);
            self.toggling = None;
        }
    }
}

/// Readings from streaming and scrolling in the virtualized Debug console.
#[derive(Debug, Default, Serialize)]
pub struct DebugConsoleReadings {
    pub complete: bool,
    pub row_count: usize,
    pub object_entries: usize,
    pub index_rebuilds_streaming: usize,
    pub stream_ms: Vec<f64>,
    pub scroll_ms: Vec<f64>,
    #[serde(skip)]
    requested: Option<(f64, Option<f32>)>,
    #[serde(skip)]
    painted: Option<(f64, usize, f32)>,
}

impl DebugConsoleReadings {
    pub const STREAM_BATCHES: usize = 300;
    pub const SCROLL_SAMPLES: usize = 300;

    pub(crate) fn request_stream(&mut self, at: f64) {
        self.requested = Some((at, None));
    }

    pub(crate) fn request_scroll(&mut self, y: f32, at: f64) {
        self.requested = Some((at, Some(y)));
    }

    pub(crate) fn painted(&mut self, rows: usize, y: f32, at: f64) {
        self.painted = Some((at, rows, y));
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some((painted, rows, y)) = self.painted else {
            return;
        };
        if painted > submitted {
            return;
        }
        self.painted = None;
        let Some((requested, scroll_y)) = self.requested else {
            return;
        };
        if painted < started || painted < requested || rows == 0 {
            return;
        }
        let elapsed = submitted - started;
        match scroll_y {
            None => {
                self.row_count = rows;
                self.stream_ms.push(elapsed);
            }
            Some(expected) if expected == y => self.scroll_ms.push(elapsed),
            Some(_) => return,
        }
        self.requested = None;
    }
}

#[test]
fn debug_console_samples_require_the_workload_paint_in_the_submitted_frame() {
    let mut measurement = Measurement {
        debug_console: Some(DebugConsoleReadings::default()),
        ..Default::default()
    };
    let readings = measurement.debug_console.as_mut().unwrap();
    readings.request_stream(1.);
    readings.painted(50, -10., 2.);
    measurement.submitted(3., 4., None, None);
    assert!(
        measurement
            .debug_console
            .as_ref()
            .unwrap()
            .stream_ms
            .is_empty()
    );
    measurement
        .debug_console
        .as_mut()
        .unwrap()
        .painted(50, -10., 6.);
    measurement.submitted(4., 5., None, None);
    assert!(
        measurement
            .debug_console
            .as_ref()
            .unwrap()
            .stream_ms
            .is_empty()
    );
    measurement.submitted(5., 8., None, None);
    let readings = measurement.debug_console.as_mut().unwrap();
    assert_eq!(readings.stream_ms, [3.]);
    readings.request_scroll(0., 9.);
    readings.painted(10_000, -10., 11.);
    measurement.submitted(10., 12., None, None);
    let readings = measurement.debug_console.as_mut().unwrap();
    assert!(readings.scroll_ms.is_empty());
    readings.painted(10_000, 0., 14.);
    measurement.submitted(13., 16., None, None);
    assert_eq!(measurement.debug_console.as_ref().unwrap().scroll_ms, [3.]);
}

/// Submitted Agent Chat frames while streaming and scrolling.
#[derive(Debug, Default, Serialize)]
pub struct AgentChatReadings {
    pub complete: bool,
    pub item_count: usize,
    pub render_thread_parses: usize,
    pub render_thread_highlights: usize,
    pub tail_follow_held: bool,
    pub coloured_tail_samples: usize,
    pub stream_frames_over_budget: usize,
    pub stream_ms: Vec<f64>,
    pub scroll_ms: Vec<f64>,
    #[serde(skip)]
    streaming: bool,
    #[serde(skip)]
    requested: Option<(f64, Option<bool>)>,
    #[serde(skip)]
    painted: Option<(f64, usize, bool, bool)>,
}

impl AgentChatReadings {
    pub const STREAM_BATCHES: usize = 3_000;
    pub const FENCE_GROWTH_BATCHES: usize = 300;
    pub const SCROLL_SAMPLES: usize = 300;

    pub(crate) fn request_stream(&mut self, at: f64) {
        if !self.streaming {
            self.streaming = true;
            self.tail_follow_held = true;
        }
        self.requested = Some((at, None));
    }

    pub(crate) fn request_scroll(&mut self, at: f64, bottom: bool) {
        self.streaming = false;
        self.requested = Some((at, Some(bottom)));
    }

    pub(crate) fn painted(&mut self, at: f64, items: usize, bottom: bool, coloured_tail: bool) {
        self.painted = Some((at, items, bottom, coloured_tail));
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some((painted, items, bottom, coloured_tail)) = self.painted else {
            return;
        };
        if painted > submitted {
            return;
        }
        self.painted = None;
        if painted < started || items == 0 {
            return;
        }
        let elapsed = submitted - started;
        if self.streaming {
            self.tail_follow_held &= bottom;
            self.stream_frames_over_budget += usize::from(elapsed > 16.7);
        }
        let Some((requested, scroll_bottom)) = self.requested else {
            return;
        };
        if painted < requested {
            return;
        }
        match scroll_bottom {
            None => {
                self.item_count = items;
                self.stream_ms.push(elapsed);
                if self.stream_ms.len() > Self::STREAM_BATCHES - Self::FENCE_GROWTH_BATCHES {
                    self.coloured_tail_samples += usize::from(coloured_tail);
                }
            }
            Some(expected) if expected == bottom => self.scroll_ms.push(elapsed),
            Some(_) => return,
        }
        self.requested = None;
    }
}

#[test]
fn agent_chat_samples_require_the_workload_paint_in_the_submitted_frame() {
    let mut measurement = Measurement {
        agent_chat: Some(AgentChatReadings::default()),
        ..Default::default()
    };
    let readings = measurement.agent_chat.as_mut().unwrap();
    readings.request_stream(1.);
    readings.painted(2., 500, true, false);
    measurement.submitted(3., 4., None, None);
    assert!(
        measurement
            .agent_chat
            .as_ref()
            .unwrap()
            .stream_ms
            .is_empty()
    );

    measurement
        .agent_chat
        .as_mut()
        .unwrap()
        .painted(6., 501, true, false);
    measurement.submitted(5., 22., None, None);
    let readings = measurement.agent_chat.as_mut().unwrap();
    assert_eq!(readings.stream_ms, [17.]);
    assert_eq!(readings.stream_frames_over_budget, 1);
    assert!(readings.tail_follow_held);
    readings.request_scroll(23., false);
    readings.painted(24., 501, true, false);
    measurement.submitted(24., 25., None, None);
    let readings = measurement.agent_chat.as_mut().unwrap();
    assert!(readings.scroll_ms.is_empty());
    readings.painted(26., 501, false, false);
    measurement.submitted(26., 29., None, None);
    assert_eq!(measurement.agent_chat.as_ref().unwrap().scroll_ms, [3.]);
}

/// Readings from the pinned row of the virtualized attach picker.
#[derive(Debug, Default, Serialize)]
pub struct DebugAttachPickerReadings {
    pub complete: bool,
    pub row_count: usize,
    pub open_ms: Option<f64>,
    pub filter_ms: Vec<f64>,
    #[serde(skip)]
    requested: Option<(f64, usize)>,
    #[serde(skip)]
    painted: Option<(f64, usize, usize)>,
    #[serde(skip)]
    submitted_query_len: usize,
}

impl DebugAttachPickerReadings {
    pub const PROCESS_ROWS: usize = 5_000;
    pub const FILTER: &str = "work";
    pub const FILTER_PASSES: usize = 5;
    pub const FILTER_SAMPLES: usize = Self::FILTER.len() * Self::FILTER_PASSES;

    pub(crate) fn request(&mut self, query_len: usize, at: f64) {
        self.requested = Some((at, query_len));
    }

    pub(crate) fn painted(&mut self, rows: usize, query_len: usize, at: f64) {
        self.painted = Some((at, rows, query_len));
    }

    pub fn filter_cleared(&self) -> bool {
        self.submitted_query_len == 0
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some((painted, rows, query_len)) = self.painted else {
            return;
        };
        if painted > submitted {
            return;
        }
        self.painted = None;
        if painted < started || rows < Self::PROCESS_ROWS {
            return;
        }
        self.submitted_query_len = query_len;
        let Some((requested, expected_query_len)) = self.requested else {
            return;
        };
        if painted < requested || query_len != expected_query_len {
            return;
        }
        if query_len == 0 {
            self.row_count = rows;
            self.open_ms = Some(submitted - requested);
        } else {
            self.filter_ms.push(submitted - requested);
        }
        self.requested = None;
    }
}

#[test]
fn debug_attach_picker_samples_require_the_workload_paint_in_the_submitted_frame() {
    let mut measurement = Measurement {
        debug_attach_picker: Some(DebugAttachPickerReadings::default()),
        ..Default::default()
    };
    let readings = measurement.debug_attach_picker.as_mut().unwrap();
    readings.request(0, 1.);
    readings.painted(5_000, 0, 2.);
    measurement.submitted(3., 4., None, None);
    assert_eq!(
        measurement.debug_attach_picker.as_ref().unwrap().open_ms,
        None
    );
    measurement
        .debug_attach_picker
        .as_mut()
        .unwrap()
        .painted(5_000, 0, 6.);
    measurement.submitted(4., 5., None, None);
    assert_eq!(
        measurement.debug_attach_picker.as_ref().unwrap().open_ms,
        None
    );
    measurement.submitted(5., 8., None, None);
    let readings = measurement.debug_attach_picker.as_mut().unwrap();
    assert_eq!(readings.open_ms, Some(7.));
    readings.request(2, 9.);
    readings.painted(5_000, 1, 11.);
    measurement.submitted(10., 12., None, None);
    let readings = measurement.debug_attach_picker.as_mut().unwrap();
    assert!(readings.filter_ms.is_empty());
    readings.painted(5_000, 2, 14.);
    measurement.submitted(13., 16., None, None);
    measurement.submitted(17., 18., None, None);
    assert_eq!(
        measurement.debug_attach_picker.as_ref().unwrap().filter_ms,
        [7.]
    );
}

#[derive(Debug, Default, Serialize)]
pub struct StructureNavReadings {
    pub complete: bool,
    pub symbol_count: usize,
    pub apply_ms: Option<f64>,
    pub scroll_ms: Vec<f64>,
    pub filter_ms: Vec<f64>,
    pub baseline_ms: Vec<f64>,
    pub typing_ms: Vec<f64>,
    pub caret_ms: Vec<f64>,
    #[serde(skip)]
    pub editor_rendered: bool,
    #[serde(skip)]
    pub filter_rendered: bool,
    #[serde(skip)]
    pub(crate) scrolling: bool,
    #[serde(skip)]
    document: u64,
    #[serde(skip)]
    pending: Option<(StructureNavInput, f64)>,
    #[serde(skip)]
    editor_paint: Option<(u64, f64)>,
    #[serde(skip)]
    structure_paint: Option<(StructureNavPaint, f64)>,
    #[serde(skip)]
    crumb_paint: Option<((u64, usize), f64)>,
    #[serde(skip)]
    filter_adopted_at: Option<f64>,
    #[serde(skip)]
    last_scroll_y: Option<f32>,
    pub call_hierarchy_count: usize,
    pub call_hierarchy_adopt_ms: Option<f64>,
    pub call_hierarchy_scroll_ms: Vec<f64>,
    pub recent_locations_count: usize,
    pub recent_locations_disk_count: usize,
    pub recent_locations_open_ms: Option<f64>,
    #[serde(skip)]
    call_hierarchy_request: Option<(u64, f64)>,
    #[serde(skip)]
    call_hierarchy_paint: Option<(f32, f64)>,
    #[serde(skip)]
    pub(crate) call_hierarchy_scrolling: bool,
    #[serde(skip)]
    last_call_hierarchy_y: Option<f32>,
    #[serde(skip)]
    recent_locations_request: Option<(u64, f64)>,
    #[serde(skip)]
    recent_locations_paint: Option<((usize, usize), f64)>,
}

#[derive(Debug)]
pub(crate) enum StructureNavInput {
    Filter(String),
    Typing {
        version: u64,
        head: usize,
        enabled: bool,
    },
    Caret {
        version: u64,
        head: usize,
    },
}

#[derive(Debug)]
struct StructureNavPaint {
    query: String,
    rows: usize,
    y: f32,
    filter_focused: bool,
}

impl StructureNavReadings {
    pub const SYMBOLS: usize = 50_000;
    pub const SCROLL_SAMPLES: usize = 300;
    pub const KEY_SAMPLES: usize = 100;
    pub const CALLERS: usize = 5_000;
    pub(crate) const RECENT_LOCATIONS: usize = 50;
    pub(crate) const RECENT_FROM_DISK: usize = 25;

    pub(crate) fn new(document: u64) -> Self {
        Self {
            document,
            ..Self::default()
        }
    }

    pub fn fixture_rendered(&self) -> bool {
        self.symbol_count == Self::SYMBOLS
    }

    pub(crate) fn request(&mut self, input: StructureNavInput, at: f64) {
        self.pending = Some((input, at));
        self.filter_adopted_at = None;
    }

    pub(crate) fn structure_painted(
        &mut self,
        document: u64,
        query: &str,
        rows: usize,
        y: f32,
        filter_focused: bool,
        at: f64,
    ) {
        if document == self.document {
            self.structure_paint = Some((
                StructureNavPaint {
                    query: query.into(),
                    rows,
                    y,
                    filter_focused,
                },
                at,
            ));
        }
    }

    pub(crate) fn crumb_painted(&mut self, document: u64, version: u64, head: usize, at: f64) {
        if document == self.document {
            self.crumb_paint = Some(((version, head), at));
        }
    }

    pub(crate) fn adopted(&mut self, document: u64, query: &str, start: f64, end: f64) {
        if document != self.document {
            return;
        }
        if query.is_empty() {
            self.apply_ms.get_or_insert(end - start);
        }
        if let Some((StructureNavInput::Filter(expected), requested)) = &self.pending
            && expected == query
            && *requested <= start
        {
            self.filter_adopted_at = Some(end);
        }
    }

    fn submitted(&mut self, start: f64, end: f64) {
        self.call_hierarchy_submitted(start, end);
        self.recent_locations_submitted(start, end);
        let editor = submitted_paint(&mut self.editor_paint, start, end);
        let tree = submitted_paint(&mut self.structure_paint, start, end);
        let crumb = submitted_paint(&mut self.crumb_paint, start, end);
        self.editor_rendered |= editor.is_some();
        self.filter_rendered |= tree.as_ref().is_some_and(|tree| tree.filter_focused);
        let full_tree = tree.as_ref().filter(|tree| tree.query.is_empty());
        if let Some(tree) = full_tree {
            self.symbol_count = tree.rows;
            if self.fixture_rendered()
                && self.scrolling
                && self.scroll_ms.len() < Self::SCROLL_SAMPLES
                && self.last_scroll_y.is_some_and(|y| y != tree.y)
            {
                self.scroll_ms.push(end - start);
            }
            self.last_scroll_y = Some(tree.y);
        }

        let Some((input, requested)) = &self.pending else {
            return;
        };
        if *requested > start {
            return;
        }
        let elapsed = end - requested;
        match input {
            StructureNavInput::Filter(query) => {
                let Some(adopted) = self.filter_adopted_at.filter(|&at| at <= end) else {
                    return;
                };
                if !tree.is_some_and(|tree| {
                    tree.query == *query
                        && if query.is_empty() {
                            tree.rows == Self::SYMBOLS
                        } else {
                            tree.rows > 0 && tree.rows < Self::SYMBOLS
                        }
                }) {
                    return;
                }
                self.filter_ms.push(adopted - requested);
            }
            StructureNavInput::Typing {
                version,
                head,
                enabled,
            } if editor == Some(*version) => {
                if *enabled
                    && full_tree.is_some_and(|tree| tree.rows == Self::SYMBOLS)
                    && crumb == Some((*version, *head))
                {
                    self.typing_ms.push(elapsed);
                } else if !enabled && tree.is_none() && crumb.is_none() {
                    self.baseline_ms.push(elapsed);
                } else {
                    return;
                }
            }
            StructureNavInput::Caret { version, head } if crumb == Some((*version, *head)) => {
                self.caret_ms.push(elapsed);
            }
            _ => return,
        }
        self.pending = None;
    }

    pub(crate) fn finish(&mut self) -> Result<(), &'static str> {
        if !self.fixture_rendered()
            || self.apply_ms.is_none()
            || self.scroll_ms.len() < Self::SCROLL_SAMPLES
            || [
                &self.filter_ms,
                &self.baseline_ms,
                &self.typing_ms,
                &self.caret_ms,
            ]
            .iter()
            .any(|samples| samples.len() < Self::KEY_SAMPLES)
        {
            return Err("the full Structure fixture and submitted samples from every phase");
        }
        if self.call_hierarchy_adopt_ms.is_none()
            || self.call_hierarchy_scroll_ms.len() < Self::SCROLL_SAMPLES
        {
            return Err("the full call hierarchy and submitted scroll samples");
        }
        if self.recent_locations_open_ms.is_none() {
            return Err("the Recent Locations popup with all snippets ready");
        }
        self.complete = true;
        Ok(())
    }

    pub(crate) fn begin_call_hierarchy(&mut self, generation: u64, at: f64) {
        self.scrolling = false;
        self.call_hierarchy_request = Some((generation, at));
    }

    pub(crate) fn call_hierarchy_painted(&mut self, generation: u64, rows: usize, y: f32, at: f64) {
        if rows == Self::CALLERS
            && self
                .call_hierarchy_request
                .is_some_and(|(id, requested)| id == generation && at >= requested)
        {
            self.call_hierarchy_paint = Some((y, at));
        }
    }

    fn call_hierarchy_submitted(&mut self, start: f64, end: f64) {
        if let Some(y) = submitted_paint(&mut self.call_hierarchy_paint, start, end) {
            self.call_hierarchy_count = Self::CALLERS;
            let (_, requested) = self.call_hierarchy_request.unwrap();
            self.call_hierarchy_adopt_ms.get_or_insert(end - requested);
            if self.call_hierarchy_scrolling
                && self.call_hierarchy_scroll_ms.len() < Self::SCROLL_SAMPLES
                && self.last_call_hierarchy_y.is_some_and(|last| last != y)
            {
                self.call_hierarchy_scroll_ms.push(end - start);
            }
            self.last_call_hierarchy_y = Some(y);
        }
    }

    pub(crate) fn begin_recent_locations(&mut self, generation: u64, at: f64) {
        self.call_hierarchy_scrolling = false;
        self.recent_locations_request = Some((generation, at));
    }

    pub(crate) fn recent_locations_painted(
        &mut self,
        generation: u64,
        rows: usize,
        disk: usize,
        at: f64,
    ) {
        if rows == Self::RECENT_LOCATIONS
            && disk >= Self::RECENT_FROM_DISK
            && self
                .recent_locations_request
                .is_some_and(|(id, requested)| id == generation && at >= requested)
        {
            self.recent_locations_paint = Some(((rows, disk), at));
        }
    }

    fn recent_locations_submitted(&mut self, start: f64, end: f64) {
        if let Some((rows, disk)) = submitted_paint(&mut self.recent_locations_paint, start, end) {
            self.recent_locations_count = rows;
            self.recent_locations_disk_count = disk;
            let (_, requested) = self.recent_locations_request.unwrap();
            self.recent_locations_open_ms.get_or_insert(end - requested);
        }
    }
}

fn submitted_paint<T>(paint: &mut Option<(T, f64)>, start: f64, end: f64) -> Option<T> {
    if paint.as_ref().is_some_and(|(_, at)| *at > end) {
        return None;
    }
    paint
        .take()
        .filter(|(_, at)| *at >= start)
        .map(|(data, _)| data)
}

thread_local! {
    // Like fold work, count only on the measuring UI thread.
    static INLAY_LABELS_SHAPED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn measure_inlay_labels(enabled: bool) {
    INLAY_LABELS_SHAPED.set(enabled.then_some(0));
}

pub(crate) fn count_inlay_label() {
    if let Some(count) = INLAY_LABELS_SHAPED.get() {
        INLAY_LABELS_SHAPED.set(Some(count + 1));
    }
}

pub(crate) fn take_inlay_labels() -> usize {
    INLAY_LABELS_SHAPED.replace(Some(0)).unwrap_or_default()
}

#[derive(Debug, Serialize)]
pub struct InlaySample {
    pub ms: f64,
    pub visible_hints: usize,
    pub shaped_labels: usize,
}

#[derive(Debug)]
pub(crate) struct InlayViewport {
    pub(crate) first_row: usize,
    pub(crate) rows: usize,
    pub(crate) visible_hints: usize,
    pub(crate) shaped_labels: usize,
}

#[derive(Debug, Serialize)]
pub struct InlayReadings {
    pub scroll: Vec<InlaySample>,
    pub keystrokes: Vec<InlaySample>,
    pub complete: bool,
    #[serde(skip)]
    document: u64,
    #[serde(skip)]
    last_row: Option<usize>,
    #[serde(skip)]
    ready: bool,
    #[serde(skip)]
    pub(crate) scrolling: bool,
    #[serde(skip)]
    key: Option<(u64, f64)>,
    #[serde(skip)]
    layout: Option<InlayViewport>,
    #[serde(skip)]
    paint: Option<((u64, InlayViewport), f64)>,
}

impl InlayReadings {
    pub const SCROLL_SAMPLES: usize = 300;
    pub const KEY_SAMPLES: usize = 100;

    pub(crate) fn new(document: u64) -> Self {
        Self {
            scroll: Vec::with_capacity(Self::SCROLL_SAMPLES),
            keystrokes: Vec::with_capacity(Self::KEY_SAMPLES),
            complete: false,
            document,
            last_row: None,
            ready: false,
            scrolling: false,
            key: None,
            layout: None,
            paint: None,
        }
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    pub(crate) fn layout(&mut self, viewport: InlayViewport) {
        self.layout = Some(viewport);
    }

    pub(crate) fn request_key(&mut self, version: u64, at: f64) {
        self.scrolling = false;
        self.key = Some((version, at));
    }

    fn painted(&mut self, target: Target, at: f64) {
        if let Some(viewport) = self.layout.take()
            && let Target::Document(id, version, _) = target
            && id == self.document
        {
            self.paint = Some(((version, viewport), at));
        }
    }

    fn submitted(&mut self, start: f64, end: f64) {
        let Some((version, viewport)) = submitted_paint(&mut self.paint, start, end) else {
            return;
        };
        let InlayViewport {
            first_row,
            rows,
            visible_hints,
            shaped_labels,
        } = viewport;
        self.ready |= visible_hints == 2 * rows && shaped_labels == visible_hints && rows > 0;
        let moved = self
            .last_row
            .replace(first_row)
            .is_some_and(|last| last != first_row);
        if self.scrolling && moved && self.scroll.len() < Self::SCROLL_SAMPLES {
            self.scroll.push(InlaySample {
                ms: end - start,
                visible_hints,
                shaped_labels,
            });
        }
        if let Some((expected, at)) = self.key
            && version == expected
            && at <= start
        {
            self.key = None;
            self.keystrokes.push(InlaySample {
                ms: end - at,
                visible_hints,
                shaped_labels,
            });
        }
    }

    pub(crate) fn finish(&mut self) -> Result<(), &'static str> {
        if self.scroll.len() < Self::SCROLL_SAMPLES || self.keystrokes.len() < Self::KEY_SAMPLES {
            return Err("300 submitted inlay scroll frames and 100 submitted keystrokes");
        }
        if self
            .scroll
            .iter()
            .chain(&self.keystrokes)
            .any(|sample| sample.visible_hints == 0 || sample.shaped_labels > sample.visible_hints)
        {
            return Err("visible inlay hints and no excess label shaping on every sampled frame");
        }
        self.complete = true;
        Ok(())
    }
}

mod editor_view;
pub use editor_view::{EditorViewFrame, EditorViewPaint, EditorViewReadings};

/// Local History model, worker handoff and submitted list frame timings.
#[derive(Debug, Default, Serialize)]
pub struct HistoryReadings {
    pub complete: bool,
    pub revision_count: usize,
    pub event_count: usize,
    pub external_change_count: usize,
    pub vcs_file_count: usize,
    pub rebuild_ms: Vec<f64>,
    pub scroll_ms: Vec<f64>,
    pub filter_ms: Vec<f64>,
    pub external_ui_ms: Vec<f64>,
    pub vcs_ms: Option<f64>,
    #[serde(skip)]
    painted: Option<(usize, f32, f64)>,
    #[serde(skip)]
    last_scroll_y: Option<f32>,
}

impl HistoryReadings {
    pub const REVISIONS: usize = 5_000;
    pub const EVENTS: usize = 10_000;
    pub const EXTERNAL_CHANGES: usize = 5_000;
    pub const VCS_FILES: usize = 1_000;
    pub const SCROLL_SAMPLES: usize = 300;
    pub const OPERATION_SAMPLES: usize = 20;

    pub(crate) fn painted(&mut self, rows: usize, y: f32, at: f64) {
        self.painted = Some((rows, y, at));
    }

    pub fn fixture_rendered(&self) -> bool {
        self.revision_count == Self::REVISIONS
    }

    pub(crate) fn finish(&mut self) -> Result<(), &'static str> {
        if !self.fixture_rendered()
            || self.event_count != Self::EVENTS
            || self.external_change_count != Self::EXTERNAL_CHANGES
            || self.vcs_file_count != Self::VCS_FILES
            || self.scroll_ms.len() != Self::SCROLL_SAMPLES
            || self.rebuild_ms.len() != Self::OPERATION_SAMPLES
            || self.filter_ms.len() != Self::OPERATION_SAMPLES
            || self.external_ui_ms.len() != Self::OPERATION_SAMPLES
            || self.vcs_ms.is_none()
        {
            return Err("incomplete History workload");
        }
        self.complete = true;
        Ok(())
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some((rows, y, at)) = self.painted.take() else {
            return;
        };
        if at > submitted {
            self.painted = Some((rows, y, at));
            return;
        }
        if at < started {
            return;
        }
        self.revision_count = rows;
        if !self.fixture_rendered() {
            self.last_scroll_y = None;
            return;
        }
        if self.scroll_ms.len() < Self::SCROLL_SAMPLES
            && self.last_scroll_y.is_some_and(|last| last != y)
        {
            self.scroll_ms.push(submitted - started);
        }
        self.last_scroll_y = Some(y);
    }
}

#[test]
fn history_samples_require_a_submitted_list_with_a_changed_scroll_offset() {
    let mut m = Measurement {
        history: Some(Default::default()),
        ..Measurement::default()
    };
    let paint = |m: &mut Measurement, rows, y, at| {
        m.history.as_mut().unwrap().painted(rows, y, at);
    };
    paint(&mut m, 4_999, 0., 2.);
    m.submitted(1., 3., None, None);
    assert!(!m.history.as_ref().unwrap().fixture_rendered());

    paint(&mut m, 5_000, 0., 5.);
    m.submitted(4., 6., None, None);
    assert!(m.history.as_ref().unwrap().fixture_rendered());
    assert!(m.history.as_ref().unwrap().scroll_ms.is_empty());

    paint(&mut m, 5_000, 200., 9.);
    m.submitted(7., 8., None, None);
    assert!(m.history.as_ref().unwrap().scroll_ms.is_empty());
    m.submitted(8., 10., None, None);

    paint(&mut m, 5_000, 200., 12.);
    m.submitted(11., 13., None, None);
    paint(&mut m, 5_000, 300., 14.);
    m.submitted(15., 16., None, None);
    assert_eq!(m.history.unwrap().scroll_ms, [2.]);
}

mod edit_assist;
pub use edit_assist::{EditAssistReadings, EditAssistSample};

#[derive(Debug, Default, Serialize)]
pub struct LargeUntrackedReadings {
    pub typing_edits: Vec<[f64; 3]>,
    pub untracked_count: Option<usize>,
    pub peak_footprint_mb: Option<f64>,
    #[serde(skip)]
    dispatch_started: Option<f64>,
}

impl LargeUntrackedReadings {
    pub fn dispatch_edit(&mut self, started: f64) {
        self.dispatch_started = Some(started);
    }

    fn edit_presented(&mut self, draw_start: f64, presented: f64) {
        if let Some(dispatched) = self.dispatch_started.take() {
            self.typing_edits.push([dispatched, draw_start, presented]);
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PowerSaveReadings {
    pub off_keystrokes: Vec<f64>,
    pub on_keystrokes: Vec<f64>,
    pub complete: bool,
    #[serde(skip)]
    document: u64,
    #[serde(skip)]
    phase_started: f64,
    #[serde(skip)]
    on: bool,
    #[serde(skip)]
    ready: bool,
    #[serde(skip)]
    key: Option<(u64, f64)>,
    #[serde(skip)]
    paint: Option<(u64, f64)>,
    pub ports_scan_ms: Option<f64>,
    pub off_port_scans: u64,
    pub on_port_scans: u64,
    #[serde(skip)]
    port_scans_at_phase_start: u64,
}

pub const POSTFIX_SAMPLES: usize = 20;

#[derive(Default, Debug, Serialize)]
pub struct PostfixReadings {
    pub complete: bool,
    pub off_reply_to_popup: Vec<f64>,
    pub on_reply_to_popup: Vec<f64>,
    pub prepared: Vec<f64>,
    #[serde(skip)]
    reply: Option<(u64, f64)>,
    #[serde(skip)]
    merged: Option<(u64, u64)>,
}

impl PowerSaveReadings {
    pub const KEY_SAMPLES: usize = 100;

    pub(crate) fn new(document: u64, at: f64, scans_started: u64) -> Self {
        Self {
            off_keystrokes: Vec::with_capacity(Self::KEY_SAMPLES),
            on_keystrokes: Vec::with_capacity(Self::KEY_SAMPLES),
            complete: false,
            document,
            phase_started: at,
            on: false,
            ready: false,
            key: None,
            paint: None,
            ports_scan_ms: None,
            off_port_scans: 0,
            on_port_scans: 0,
            port_scans_at_phase_start: scans_started,
        }
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    pub fn sample_count(&self) -> usize {
        if self.on {
            self.on_keystrokes.len()
        } else {
            self.off_keystrokes.len()
        }
    }

    pub(crate) fn start_on(&mut self, at: f64, scans_started: u64) -> Option<()> {
        if self.on || self.off_keystrokes.len() != Self::KEY_SAMPLES || self.key.is_some() {
            return None;
        }
        self.on = true;
        self.off_port_scans = scans_started - self.port_scans_at_phase_start;
        self.port_scans_at_phase_start = scans_started;
        self.phase_started = at;
        self.ready = false;
        self.paint = None;
        Some(())
    }

    pub(crate) fn request_key(&mut self, document: u64, version: u64, at: f64) -> Option<()> {
        if document != self.document
            || !self.ready
            || self.key.is_some()
            || self.sample_count() == Self::KEY_SAMPLES
        {
            return None;
        }
        self.key = Some((version, at));
        Some(())
    }

    fn painted(&mut self, target: Target, at: f64) {
        if let Target::Document(doc, version, _) = target
            && doc == self.document
            && at >= self.phase_started
            && self.key.is_none_or(|(_, requested)| at >= requested)
        {
            self.paint = Some((version, at));
        }
    }

    fn submitted(&mut self, start: f64, end: f64) {
        let Some(version) = submitted_paint(&mut self.paint, start, end) else {
            return;
        };
        self.ready = true;
        if let Some((expected, at)) = self.key
            && version == expected
        {
            self.key = None;
            let samples = if self.on {
                &mut self.on_keystrokes
            } else {
                &mut self.off_keystrokes
            };
            samples.push(end - at);
        }
    }

    pub(crate) fn finish(&mut self, scans_started: u64) -> Option<()> {
        if self.off_keystrokes.len() != Self::KEY_SAMPLES
            || self.on_keystrokes.len() != Self::KEY_SAMPLES
        {
            return None;
        }
        self.on_port_scans = scans_started - self.port_scans_at_phase_start;
        self.complete = true;
        Some(())
    }
}

#[test]
fn power_save_samples_require_the_edited_revision_in_a_submitted_frame() {
    let mut run = PowerSaveReadings::new(1, 0., 0);
    run.painted(Target::Document(1, 0, 0), 1.);
    run.submitted(0., 2.);
    assert!(run.ready());
    assert_eq!(run.request_key(1, 1, 2.), Some(()));
    run.painted(Target::Document(1, 0, 0), 3.);
    run.submitted(3., 4.);
    run.painted(Target::Document(2, 1, 0), 5.);
    run.submitted(5., 6.);
    assert_eq!(run.sample_count(), 0);
    run.painted(Target::Document(1, 1, 0), 7.);
    run.submitted(6., 6.5);
    assert_eq!(run.sample_count(), 0);
    run.submitted(7., 8.);
    assert_eq!(run.off_keystrokes, [6.]);
    assert_eq!(run.start_on(8., 0), None);
    assert_eq!(run.finish(0), None);
}

#[test]
fn power_save_counts_starts_in_each_phase_relative_to_its_baseline() {
    let mut run = PowerSaveReadings::new(1, 0., 4);
    run.off_keystrokes
        .resize(PowerSaveReadings::KEY_SAMPLES, 1.);
    run.start_on(10., 7).unwrap();
    run.on_keystrokes.resize(PowerSaveReadings::KEY_SAMPLES, 1.);
    run.finish(8).unwrap();
    assert_eq!((run.off_port_scans, run.on_port_scans), (3, 1));
}

#[derive(Debug, Default, Serialize)]
pub struct GitLogReadings {
    pub complete: bool,
    pub rows: usize,
    pub first_page_ms: Option<f64>,
    pub scroll_ms: Vec<f64>,
    pub page_adopt_ms: Vec<f64>,
    pub all_pages_ms: Option<f64>,
    pub rss_delta_mb: Option<f64>,
    #[serde(skip)]
    opened_at: f64,
    #[serde(skip)]
    paint: Option<((usize, f32), f64)>,
    #[serde(skip)]
    last_y: Option<f32>,
}

impl GitLogReadings {
    pub const ROWS: usize = 100_000;
    pub const SCROLL_SAMPLES: usize = 300;

    pub(crate) fn new(opened_at: f64) -> Self {
        Self {
            opened_at,
            ..Default::default()
        }
    }

    pub(crate) fn painted(&mut self, rows: usize, y: f32, at: f64) {
        self.paint = Some(((rows, y), at));
    }

    fn submitted(&mut self, start: f64, end: f64) {
        let Some((rows, y)) = submitted_paint(&mut self.paint, start, end) else {
            return;
        };
        if self.rows == 0 {
            self.first_page_ms = Some(end - self.opened_at);
        } else if rows > self.rows {
            self.page_adopt_ms.push(end - start);
        } else if rows == self.rows
            && self.scroll_ms.len() < Self::SCROLL_SAMPLES
            && self.last_y.is_some_and(|last| last != y)
        {
            self.scroll_ms.push(end - start);
        }
        if rows == Self::ROWS {
            self.all_pages_ms.get_or_insert(end - self.opened_at);
        }
        self.rows = rows;
        self.last_y = Some(y);
    }

    pub(crate) fn finish(&mut self, rss_delta_mb: f64) -> Result<(), &'static str> {
        if self.rows != Self::ROWS
            || self.all_pages_ms.is_none()
            || self.scroll_ms.len() != Self::SCROLL_SAMPLES
            || self.page_adopt_ms.len() != Self::ROWS.div_ceil(super::git_log::PAGE) - 1
        {
            return Err("incomplete Git Log workload");
        }
        self.rss_delta_mb = Some(rss_delta_mb);
        self.complete = true;
        Ok(())
    }
}

#[test]
fn git_log_readings_serialize_their_samples() {
    use crate::state::git_log::PAGE;

    let mut measurement = Measurement {
        git_log: Some(GitLogReadings::new(10.)),
        ..Default::default()
    };
    // A zero-row paint is absent. A draw without the Log's paint has no sample.
    measurement.submitted(11., 12., None, None);
    let run = measurement.git_log.as_mut().unwrap();
    assert_eq!(run.first_page_ms, None);
    run.painted(PAGE, 0., 15.);
    measurement.submitted(12., 14., None, None);
    assert_eq!(measurement.git_log.as_ref().unwrap().rows, 0);
    measurement.submitted(15., 17., None, None);
    measurement.submitted(18., 19., None, None);
    let mut frame = 20.;
    for row in 1..=GitLogReadings::SCROLL_SAMPLES {
        measurement
            .git_log
            .as_mut()
            .unwrap()
            .painted(PAGE, row as f32, frame + 1.);
        measurement.submitted(frame, frame + 2., None, None);
        frame += 3.;
    }
    let run = measurement.git_log.as_mut().unwrap();
    assert!(run.finish(42.).is_err());
    run.painted(PAGE, 300., frame);
    run.submitted(frame, frame + 4.);
    for rows in (2 * PAGE..=GitLogReadings::ROWS).step_by(PAGE) {
        frame += 5.;
        run.painted(rows, 300., frame + 1.);
        run.submitted(frame, frame + 3.);
    }
    run.finish(42.).unwrap();
    assert_eq!(
        serde_json::to_value(&measurement).unwrap()["git_log"],
        serde_json::json!({
            "complete": true,
            "rows": 100_000,
            "first_page_ms": 7.,
            "scroll_ms": vec![2.; 300],
            "page_adopt_ms": vec![3.; 49],
            "all_pages_ms": frame + 3. - 10.,
            "rss_delta_mb": 42.,
        })
    );
}

#[derive(Debug, Serialize)]
pub struct SafeDeleteReadings {
    pub complete: bool,
    pub usages: usize,
    pub dialog_ready_ms: Option<f64>,
    pub scroll_ms: Vec<f64>,
    #[serde(skip)]
    started: f64,
    #[serde(skip)]
    modal_painted: Option<f64>,
    #[serde(skip)]
    scroll_requested: Option<f64>,
}

impl SafeDeleteReadings {
    pub const USAGES: usize = 5_000;
    pub const SCROLL_SAMPLES: usize = 32;

    pub fn begin(started: f64) -> Self {
        Self {
            complete: false,
            usages: 0,
            dialog_ready_ms: None,
            scroll_ms: Vec::with_capacity(Self::SCROLL_SAMPLES),
            started,
            modal_painted: None,
            scroll_requested: None,
        }
    }

    pub(crate) fn paint_modal(&mut self, now: f64) {
        if self.dialog_ready_ms.is_none() {
            self.modal_painted = Some(now);
        }
    }

    pub(crate) fn request_scroll(&mut self, now: f64) {
        self.scroll_requested = Some(now);
    }

    fn submit(&mut self, draw_start: f64, presented: f64) {
        if self
            .modal_painted
            .is_some_and(|painted| (draw_start..=presented).contains(&painted))
        {
            self.dialog_ready_ms = Some(presented - self.started);
            self.modal_painted = None;
        }
        if self.scroll_requested.is_some_and(|time| time <= draw_start) {
            self.scroll_ms.push(presented - draw_start);
            self.scroll_requested = None;
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct WebReadings {
    pub outline_build_ms: Option<f64>,
    pub structure_rows: usize,
    pub structure_scroll_frames: Vec<f64>,
    pub cold_index_build_ms: Option<f64>,
    pub cold_index_copies: usize,
    #[serde(skip)]
    pub scrolling: bool,
    #[serde(skip)]
    pub pending_structure: Option<(f64, f32)>,
    #[serde(skip)]
    last_structure_offset: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swatches: Option<InlayReadings>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub picker_drag_frames: Vec<PickerDragFrame>,
    #[serde(skip)]
    pub picker_drag_pending: Option<(u64, usize, Option<f64>)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tailwind_completion_scroll_frames: Vec<f64>,
    #[serde(skip)]
    pub scrolling_tailwind: bool,
    #[serde(skip)]
    pub pending_tailwind_scroll: Option<(f64, f32)>,
    #[serde(skip)]
    last_tailwind_scroll_offset: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tag_keystrokes: Vec<f64>,
    #[serde(skip)]
    pub(crate) pending_tag_key: Option<(u64, u64, f64, Option<f64>)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub emmet_tabs: Vec<f64>,
    #[serde(skip)]
    pub(crate) pending_emmet_tab: Option<(u64, u64, f64, Option<f64>)>,
}

#[derive(Debug, Serialize)]
pub struct PickerDragFrame {
    ms: f64,
    edits: usize,
}

impl WebReadings {
    fn submitted(&mut self, started: f64, submitted: f64) {
        if let Some((_, _, key, Some(painted))) = self.pending_tag_key
            && (started..=submitted).contains(&painted)
        {
            self.tag_keystrokes.push(submitted - key);
            self.pending_tag_key = None;
        }
        if let Some((_, _, key, Some(painted))) = self.pending_emmet_tab
            && (started..=submitted).contains(&painted)
        {
            self.emmet_tabs.push(submitted - key);
            self.pending_emmet_tab = None;
        }
        if let Some((_, edits, Some(painted))) = self.picker_drag_pending
            && (started..=submitted).contains(&painted)
        {
            self.picker_drag_frames.push(PickerDragFrame {
                ms: submitted - started,
                edits,
            });
            self.picker_drag_pending = None;
        }
        if let Some(swatches) = &mut self.swatches {
            swatches.submitted(started, submitted);
        }
        if let Some((painted, offset)) = self.pending_tailwind_scroll.take() {
            if painted > submitted {
                self.pending_tailwind_scroll = Some((painted, offset));
            } else if painted >= started && offset != self.last_tailwind_scroll_offset {
                self.last_tailwind_scroll_offset = offset;
                self.tailwind_completion_scroll_frames
                    .push(submitted - started);
            }
        }
        let Some((painted, offset)) = self.pending_structure.take() else {
            return;
        };
        if painted > submitted {
            self.pending_structure = Some((painted, offset));
        } else if painted >= started && offset != self.last_structure_offset {
            self.last_structure_offset = offset;
            self.structure_scroll_frames.push(submitted - started);
        }
    }
}

#[test]
fn web_structure_scroll_requires_movement_in_a_submitted_frame() {
    let mut m = Measurement {
        web: Some(WebReadings::default()),
        ..Measurement::default()
    };
    for (drawn, presented, paint) in [
        (1., 3., Some((0., -20.))),
        (4., 7., Some((6., -40.))),
        (8., 10., Some((9., -40.))),
        (11., 12., Some((11.5, -60.))),
    ] {
        m.web.as_mut().unwrap().pending_structure = paint;
        m.submitted(drawn, presented, None, None);
    }
    assert_eq!(m.web.unwrap().structure_scroll_frames, [3., 1.]);
}

#[test]
fn web_swatch_layout_survives_the_structure_filter_paint() {
    let mut swatches = InlayReadings::new(7);
    swatches.request_key(2, 1.);
    swatches.layout(InlayViewport {
        first_row: 10,
        rows: 20,
        visible_hints: 80,
        shaped_labels: 0,
    });
    let mut m = Measurement {
        web: Some(WebReadings {
            swatches: Some(swatches),
            ..Default::default()
        }),
        ..Default::default()
    };
    m.edit_painted(
        Target::LineInput {
            session: 0,
            revision: 1,
            generation: 0,
        },
        3.,
    );
    m.edit_painted(Target::Document(7, 2, 0), 4.);
    m.submitted(2., 5., None, None);
    let samples = m.web.unwrap().swatches.unwrap().keystrokes;
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].ms, 4.);
    assert_eq!(samples[0].visible_hints, 80);
}

#[test]
fn html_tag_keystrokes_require_a_submitted_frame_of_the_expected_edit() {
    let mut measurement = Measurement {
        web: Some(WebReadings {
            pending_tag_key: Some((1, 2, 1., None)),
            ..WebReadings::default()
        }),
        ..Measurement::default()
    };
    measurement.edit_painted(Target::Document(9, 2, 0), 3.);
    measurement.edit_painted(Target::Document(1, 1, 0), 3.5);
    measurement.submitted(2., 4., None, None);
    assert!(measurement.web.as_ref().unwrap().tag_keystrokes.is_empty());
    measurement.edit_painted(Target::Document(1, 2, 0), 6.);
    measurement.submitted(5., 7., None, None);
    measurement.submitted(8., 9., None, None);
    assert_eq!(measurement.web.unwrap().tag_keystrokes, [6.]);
}

#[derive(Debug, Default, Serialize)]
pub struct TodoTreeReadings {
    pub complete: bool,
    pub hit_count: usize,
    pub first_scan_ms: Option<f64>,
    pub open_to_frame_ms: Option<f64>,
    pub scroll_frame_p95: Option<f64>,
    pub scroll_frames: usize,
    pub rss_delta_mb: Option<f64>,
    #[serde(skip)]
    opened_at: f64,
    #[serde(skip)]
    scan_started_at: Option<f64>,
    #[serde(skip)]
    rss_before: f64,
    #[serde(skip)]
    painted: Option<TodoTreePaint>,
    #[serde(skip)]
    last_scroll_y: Option<f32>,
    #[serde(skip)]
    scroll_ms: Vec<f64>,
}

#[derive(Debug)]
struct TodoTreePaint {
    rows: usize,
    file_count: usize,
    y: f32,
    at: f64,
}

impl TodoTreeReadings {
    pub const FILE_COUNT: usize = 2_000;
    pub const HITS_PER_FILE: usize = 10;
    pub const HIT_COUNT: usize = Self::FILE_COUNT * Self::HITS_PER_FILE;
    pub const SCROLL_SAMPLES: usize = 300;

    pub(crate) fn new(opened_at: f64, rss_before: f64) -> Self {
        Self {
            opened_at,
            rss_before,
            scroll_ms: Vec::with_capacity(Self::SCROLL_SAMPLES),
            ..Self::default()
        }
    }

    pub(crate) fn scan_started(&mut self, at: f64) {
        self.scan_started_at = Some(at);
    }

    pub(crate) fn scan_finished(&mut self, at: f64) {
        self.first_scan_ms = self.scan_started_at.take().map(|start| at - start);
    }

    pub(crate) fn painted(&mut self, rows: usize, file_count: usize, y: f32, at: f64) {
        self.painted = Some(TodoTreePaint {
            rows,
            file_count,
            y,
            at,
        });
    }

    fn submitted(&mut self, started: f64, submitted: f64) {
        let Some(frame) = self.painted.take() else {
            return;
        };
        if frame.at > submitted {
            self.painted = Some(frame);
            return;
        }
        if frame.at < started
            || self.first_scan_ms.is_none()
            || frame.file_count != Self::FILE_COUNT
            || frame.rows != Self::FILE_COUNT + Self::HIT_COUNT
        {
            return;
        }
        self.hit_count = frame.rows - frame.file_count;
        self.open_to_frame_ms
            .get_or_insert(submitted - self.opened_at);
        if self.scroll_frames < Self::SCROLL_SAMPLES
            && self
                .last_scroll_y
                .replace(frame.y)
                .is_some_and(|y| y != frame.y)
        {
            self.scroll_ms.push(submitted - started);
            self.scroll_frames += 1;
        }
    }

    pub(crate) fn finish(&mut self, rss_after: f64) -> Result<(), &'static str> {
        if self.open_to_frame_ms.is_none() || self.scroll_frames != Self::SCROLL_SAMPLES {
            return Err("insufficient TODO hits or submitted pages");
        }
        self.rss_delta_mb = Some(rss_after - self.rss_before);
        self.scroll_frame_p95 = Some(distribution(&self.scroll_ms).p95);
        self.complete = true;
        Ok(())
    }
}

#[test]
fn perf_todo_tree_requires_a_scan_and_submitted_scroll_changes() {
    let mut measurement = Measurement {
        todo_tree: Some(TodoTreeReadings::new(10., 100.)),
        ..Default::default()
    };
    let paint = |measurement: &mut Measurement, rows, y, at| {
        measurement
            .todo_tree
            .as_mut()
            .unwrap()
            .painted(rows, TodoTreeReadings::FILE_COUNT, y, at);
    };
    let rows = TodoTreeReadings::FILE_COUNT + TodoTreeReadings::HIT_COUNT;
    paint(&mut measurement, rows, 0., 12.);
    measurement.submitted(11., 13., None, None);
    let run = measurement.todo_tree.as_mut().unwrap();
    assert_eq!(run.open_to_frame_ms, None);
    run.scan_started(14.);
    run.scan_finished(22.);
    paint(&mut measurement, rows - 10, 0., 23.);
    measurement.submitted(22., 24., None, None);
    assert_eq!(
        measurement.todo_tree.as_ref().unwrap().open_to_frame_ms,
        None
    );
    paint(&mut measurement, rows, 0., 26.);
    measurement.submitted(24., 25., None, None);
    assert_eq!(
        measurement.todo_tree.as_ref().unwrap().open_to_frame_ms,
        None
    );
    measurement.submitted(25., 27., None, None);
    paint(&mut measurement, rows, 0., 28.);
    measurement.submitted(27., 29., None, None);
    let run = measurement.todo_tree.as_mut().unwrap();
    assert_eq!(run.scroll_frames, 0);
    assert!(run.finish(115.).is_err());
    let mut frame = 30.;
    for index in 1..=TodoTreeReadings::SCROLL_SAMPLES {
        paint(&mut measurement, rows, -(index as f32), frame + 1.);
        let submitted = frame + index as f64;
        measurement.submitted(frame, submitted, None, None);
        frame = submitted + 1.;
    }
    measurement
        .todo_tree
        .as_mut()
        .unwrap()
        .finish(115.)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&measurement).unwrap()["todo_tree"],
        serde_json::json!({
            "complete": true,
            "hit_count": 20_000,
            "first_scan_ms": 8.,
            "open_to_frame_ms": 17.,
            "scroll_frame_p95": 285.,
            "scroll_frames": 300,
            "rss_delta_mb": 15.,
        })
    );
}

#[derive(Debug, Default, Serialize)]
pub struct CodeVisionReadings {
    pub complete: bool,
    pub lens_rows: usize,
    pub requests_per_screen: Option<usize>,
    pub scroll_frame_p95: Option<f64>,
    pub scroll_frame_p95_off: Option<f64>,
    pub scroll_frames: usize,
    pub scroll_frames_off: usize,
    #[serde(skip)]
    on: bool,
    #[serde(skip)]
    last_y: Option<f32>,
    #[serde(skip)]
    paint: Option<((f32, usize), f64)>,
    #[serde(skip)]
    samples: [Vec<f64>; 2],
}

impl CodeVisionReadings {
    pub const SOURCE_LINES: usize = 5_000;
    pub const DECLARATIONS: usize = 800;
    pub const SCROLL_SAMPLES: usize = 300;

    pub(crate) fn start_phase(&mut self, on: bool, lens_rows: usize) {
        self.on = on;
        self.last_y = None;
        self.paint = None;
        if on {
            self.lens_rows = lens_rows;
        }
    }

    pub fn ready(&self) -> bool {
        self.last_y.is_some() && self.requests_per_screen.is_some_and(|count| count > 0)
    }

    pub fn scroll_step(&self) -> usize {
        self.samples[usize::from(self.on)].len()
    }

    pub(crate) fn painted(&mut self, y: f32, labels: usize, at: f64) {
        self.paint = Some(((y, labels), at));
    }

    fn submitted(&mut self, start: f64, end: f64) {
        let Some((y, labels)) = submitted_paint(&mut self.paint, start, end) else {
            return;
        };
        if (labels > 0) != self.on {
            return;
        }
        let samples = &mut self.samples[usize::from(self.on)];
        if samples.len() < Self::SCROLL_SAMPLES
            && self.last_y.replace(y).is_some_and(|last| last != y)
        {
            samples.push(end - start);
        }
    }

    pub(crate) fn finish(&mut self) -> Result<(), &'static str> {
        let [off, on] = &self.samples;
        if self.lens_rows != Self::DECLARATIONS
            || self.requests_per_screen.is_none_or(|count| count == 0)
            || off.len() != Self::SCROLL_SAMPLES
            || on.len() != Self::SCROLL_SAMPLES
        {
            return Err(
                "expected 800 lens rows, recorded requests and 300 submitted scroll frames per phase",
            );
        }
        self.scroll_frames = on.len();
        self.scroll_frames_off = off.len();
        self.scroll_frame_p95 = Some(distribution(on).p95);
        self.scroll_frame_p95_off = Some(distribution(off).p95);
        self.complete = true;
        Ok(())
    }
}

#[test]
fn code_vision_measures_only_moved_submitted_frames_with_the_expected_lenses() {
    let run = &mut CodeVisionReadings::default();
    run.requests_per_screen = Some(8);
    for (enabled, duration) in [(true, 4.), (false, 2.)] {
        run.start_phase(enabled, if enabled { 800 } else { 0 });
        run.painted(0., usize::from(enabled), 3.);
        run.submitted(1., 2.);
        assert!(!run.ready());
        run.submitted(2., 4.);
        assert!(run.ready());
        run.painted(1., usize::from(!enabled), 5.);
        run.submitted(4., 6.);
        assert_eq!(run.scroll_step(), 0);
        run.painted(0., usize::from(enabled), 7.);
        run.submitted(6., 8.);
        assert_eq!(run.scroll_step(), 0);
        for frame in 1..=CodeVisionReadings::SCROLL_SAMPLES {
            let start = frame as f64 * 10.;
            run.painted(frame as f32, usize::from(enabled), start + 1.);
            run.submitted(start, start + duration);
        }
    }
    run.finish().unwrap();
    assert_eq!(run.scroll_frame_p95, Some(4.));
    assert_eq!(run.scroll_frame_p95_off, Some(2.));
}

#[derive(Debug, Serialize)]
pub struct NavigationDropdownReadings {
    #[serde(skip)]
    opened_at: f64,
    #[serde(skip)]
    paint: Option<((), f64)>,
    pub open_to_frame_ms: Option<f64>,
}

impl NavigationDropdownReadings {
    pub const FILE_COUNT: usize = 5_000;

    pub(crate) fn new(opened_at: f64) -> Self {
        Self {
            opened_at,
            paint: None,
            open_to_frame_ms: None,
        }
    }

    pub(crate) fn painted(&mut self, at: f64) {
        self.paint = Some(((), at));
    }

    fn submitted(&mut self, start: f64, end: f64) {
        if submitted_paint(&mut self.paint, start, end).is_some() {
            self.open_to_frame_ms.get_or_insert(end - self.opened_at);
        }
    }
}

#[test]
fn navigation_dropdown_measures_the_first_submitted_paint() {
    let mut readings = NavigationDropdownReadings::new(10.);
    readings.submitted(11., 12.);
    assert_eq!(readings.open_to_frame_ms, None);
    readings.painted(14.);
    readings.submitted(11., 12.);
    assert_eq!(readings.open_to_frame_ms, None);
    readings.submitted(13., 16.);
    assert_eq!(readings.open_to_frame_ms, Some(6.));
    readings.painted(17.);
    readings.submitted(17., 18.);
    assert_eq!(readings.open_to_frame_ms, Some(6.));
}
