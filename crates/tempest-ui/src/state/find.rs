//! Find state and single-line text targets, independent of the rendering toolkit.
use super::{focus::FocusRegion, line_input::LineInput};
use std::{
    cell::Cell,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempest_text::{
    AppliedTransaction, Buffer, Matches, ReplaceTemplate, SearchError, SearchOptions, SearchQuery,
    Seek,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Field {
    #[default]
    Find,
    Replace,
}

#[derive(Default)]
pub struct FindBar {
    pub closed: bool,
    pub query_scroll: Cell<f32>,
    pub query_bounds: Cell<super::tooltip::Rect>,
    pub replacement_scroll: Cell<f32>,
    pub replacement_bounds: Cell<super::tooltip::Rect>,
    pub active_document: Option<super::documents::DocumentId>,
    pub last_applied: Option<Key>,
    pub reveal_current: Cell<bool>,
    pub opened_query: String,
    pub opened_options: SearchOptions,
    pub query: LineInput,
    pub replacement: LineInput,
    pub focused: Field,
    pub replace_wanted: bool,
    pub options: SearchOptions,
    pub in_selection: bool,
    pub requests: Requests,
    pub counter: Counter,
    pub compiled: Option<CompiledQuery>,
    replacement_key: Option<(String, String, SearchOptions)>,
    pub template: Option<Result<ReplaceTemplate, SearchError>>,
    pub changed_since_navigation: bool,
    pub search_started: Option<Duration>,
}

pub const REPLACE_ALL_MAX: usize = 100_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Key {
    pub document: super::documents::DocumentId,
    pub version: u64,
    pub query: String,
    pub options: SearchOptions,
    pub scope: Vec<Range<usize>>,
}

#[derive(Default)]
pub struct Marks {
    pub ranges: Arc<Vec<Range<usize>>>,
    pub capped: bool,
    pub scope: Vec<Range<usize>>,
    pub anchor: usize,
    pub current: Option<Range<usize>>,
    pub key: Option<Key>,
    #[cfg(test)]
    comparisons: usize,
}

impl Marks {
    pub const LIMIT: usize = 20_000;

    /// Err means the answer may lie beyond a capped prefix and needs the engine.
    pub fn seek(&self, from: usize, seek: Seek) -> Result<Option<Range<usize>>, ()> {
        let ranges = &self.ranges;
        let found = match seek {
            Seek::AtOrAfter | Seek::After => {
                let index = ranges.partition_point(|range| {
                    range.start < from || (seek == Seek::After && range.start == from)
                });
                ranges
                    .get(index)
                    .or_else(|| (!self.capped).then(|| ranges.first()).flatten())
            }
            Seek::Before => {
                if self.capped && ranges.last().is_none_or(|range| from > range.start) {
                    return Err(());
                }
                let index = ranges.partition_point(|range| range.start < from);
                index
                    .checked_sub(1)
                    .and_then(|index| ranges.get(index))
                    .or_else(|| (!self.capped).then(|| ranges.last()).flatten())
            }
        };
        if found.is_none() && self.capped {
            Err(())
        } else {
            Ok(found.cloned())
        }
    }

    pub fn publish(&mut self, key: Key, matches: Matches) {
        self.ranges = Arc::new(matches.ranges);
        self.capped = matches.capped;
        self.scope = key.scope.clone();
        self.key = Some(key);
        if !self.current.as_ref().is_some_and(|current| {
            self.ranges
                .binary_search_by_key(&current.start, |range| range.start)
                .is_ok_and(|index| self.ranges[index] == *current)
        }) {
            let index = self
                .ranges
                .partition_point(|range| range.start < self.anchor);
            self.current = self
                .ranges
                .get(index)
                .or_else(|| self.ranges.first())
                .cloned();
        }
    }

    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        #[cfg(test)]
        {
            self.comparisons = 0;
        }
        for record in records.iter().filter(|record| !record.edits.is_empty()) {
            // Applied edits use sequential coordinates. Restore their common
            // pre-transaction coordinates once before merging the ordered marks.
            let mut delta = 0;
            let edits = record
                .edits
                .iter()
                .map(|edit| {
                    let old =
                        shifted(edit.old_range.start, -delta)..shifted(edit.old_range.end, -delta);
                    delta = edit.new_range.end as isize - old.end as isize;
                    Shift {
                        old,
                        new: edit.new_range.clone(),
                    }
                })
                .collect::<Vec<_>>();
            let mut cursor = ShiftCursor::new(&edits);
            Arc::make_mut(&mut self.ranges).retain_mut(|range| match cursor.match_range(range) {
                Ok(mapped) => {
                    *range = mapped;
                    true
                }
                Err(_) => false,
            });
            #[cfg(test)]
            {
                self.comparisons += cursor.comparisons;
            }
            let mut scope_cursor = ShiftCursor::new(&edits);
            for range in &mut self.scope {
                *range =
                    scope_cursor.point(range.start, false)..scope_cursor.point(range.end, true);
            }
            self.anchor = ShiftCursor::new(&edits).point(self.anchor, true);
            if let Some(current) = self.current.take() {
                match ShiftCursor::new(&edits).match_range(&current) {
                    Ok(mapped) => self.current = Some(mapped),
                    Err(end) => self.anchor = end,
                }
            }
        }
    }
}

struct Shift {
    old: Range<usize>,
    new: Range<usize>,
}

struct ShiftCursor<'a> {
    edits: &'a [Shift],
    next: usize,
    delta: isize,
    #[cfg(test)]
    comparisons: usize,
}

fn shifted(byte: usize, delta: isize) -> usize {
    byte.checked_add_signed(delta)
        .expect("valid shifted find offset")
}

impl<'a> ShiftCursor<'a> {
    fn new(edits: &'a [Shift]) -> Self {
        Self {
            edits,
            next: 0,
            delta: 0,
            #[cfg(test)]
            comparisons: 0,
        }
    }
    fn advance(&mut self, edit: &Shift) {
        self.delta = edit.new.end as isize - edit.old.end as isize;
        self.next += 1;
    }
    fn match_range(&mut self, range: &Range<usize>) -> Result<Range<usize>, usize> {
        let mut touched = None;
        loop {
            #[cfg(test)]
            {
                self.comparisons += 1;
            }
            let Some(edit) = self.edits.get(self.next) else {
                break;
            };
            if edit.old.end <= range.start
                && !(range.is_empty() && edit.old.is_empty() && edit.old.start == range.start)
            {
                self.advance(edit);
            } else if edit.old.start < range.end
                || (range.is_empty() && edit.old.start == range.start)
            {
                touched = Some(edit.new.end);
                if edit.old.end > range.end {
                    break;
                }
                self.advance(edit);
            } else {
                break;
            }
        }
        match touched {
            Some(end) => Err(end),
            None => Ok(shifted(range.start, self.delta)..shifted(range.end, self.delta)),
        }
    }
    fn point(&mut self, byte: usize, right: bool) -> usize {
        while let Some(edit) = self.edits.get(self.next) {
            if edit.old.end <= byte && (!edit.old.is_empty() || right || edit.old.end < byte) {
                self.advance(edit);
            } else if edit.old.start < byte || (edit.old.start == byte && right) {
                return if right { edit.new.end } else { edit.new.start };
            } else {
                break;
            }
        }
        shifted(byte, self.delta)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Counter {
    #[default]
    Empty,
    Searching,
    Count {
        current: Option<usize>,
        total: usize,
        capped: bool,
    },
    NoResults,
    Invalid(String),
    InvalidReplacement(String),
    Refused(String),
}

impl Counter {
    pub fn from_marks(marks: &Marks) -> Self {
        if marks.ranges.is_empty() {
            return Self::NoResults;
        }
        let current = marks.current.as_ref().and_then(|current| {
            marks
                .ranges
                .binary_search_by_key(&current.start, |range| range.start)
                .ok()
                .filter(|index| marks.ranges[*index] == *current)
                .map(|index| index + 1)
        });
        Self::Count {
            current,
            total: marks.ranges.len(),
            capped: marks.capped,
        }
    }
    pub fn text(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Searching => "Searching…".into(),
            Self::NoResults => "No results".into(),
            Self::Invalid(message) | Self::InvalidReplacement(message) | Self::Refused(message) => {
                message.clone()
            }
            Self::Count {
                current,
                total,
                capped,
            } => {
                let total = format!("{total}{}", if *capped { "+" } else { "" });
                current.map_or(total.clone(), |index| format!("{index} of {total}"))
            }
        }
    }
}

pub struct CompiledQuery {
    pub text: String,
    pub options: SearchOptions,
    pub query: SearchQuery,
}

pub struct Request {
    pub id: u64,
    pub key: Key,
    pub buffer: Buffer,
    pub cancelled: Arc<AtomicBool>,
    pub anchor: usize,
    pub current: Option<Range<usize>>,
    #[cfg(test)]
    hold: Option<Arc<Hold>>,
}

pub struct Results {
    pub id: u64,
    pub key: Key,
    pub query: Result<Option<SearchQuery>, SearchError>,
    pub matches: Matches,
    anchor: usize,
    previous_current: Option<Range<usize>>,
    pub current: Option<Range<usize>>,
}

impl Request {
    /// Run on the caller's background executor; this owns the snapshot it searches.
    pub fn run(&self) -> Option<Results> {
        #[cfg(test)]
        if let Some(hold) = &self.hold {
            hold.entered.send(()).unwrap();
            let _ = hold.release.lock().unwrap().recv();
        }
        if self.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let query = SearchQuery::new(&self.key.query, self.key.options);
        let matches = match &query {
            Ok(Some(query)) => query.find(&self.buffer, &self.key.scope, Marks::LIMIT, &|| {
                self.cancelled.load(Ordering::Relaxed)
            })?,
            _ => Matches {
                ranges: Vec::new(),
                capped: false,
            },
        };
        if self.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let current = query
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .and_then(|query| self.current_for(query, &matches));
        if self.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        Some(Results {
            id: self.id,
            key: self.key.clone(),
            query,
            matches,
            anchor: self.anchor,
            previous_current: self.current.clone(),
            current,
        })
    }
    fn current_for(&self, query: &SearchQuery, matches: &Matches) -> Option<Range<usize>> {
        let ranges = &matches.ranges;
        let last = ranges.last()?;
        if let Some(current) = &self.current {
            if ranges
                .binary_search_by_key(&current.start, |range| range.start)
                .is_ok_and(|index| ranges[index] == *current)
            {
                return Some(current.clone());
            }
            if matches.capped
                && current.start > last.start
                && let Some(found) = query.seek(
                    &self.buffer,
                    &self.key.scope,
                    current.start,
                    Seek::AtOrAfter,
                )
                && found == *current
            {
                return Some(found);
            }
        }
        let index = ranges.partition_point(|range| range.start < self.anchor);
        if let Some(range) = ranges.get(index) {
            Some(range.clone())
        } else if matches.capped {
            query.seek(&self.buffer, &self.key.scope, self.anchor, Seek::AtOrAfter)
        } else {
            ranges.first().cloned()
        }
    }
}

pub struct Running {
    pub id: u64,
    pub cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Requests {
    next: u64,
    pub wanted: Option<(u64, Key)>,
    pub running: Option<Running>,
    pub queued: Option<Request>,
}

impl Requests {
    pub fn submit(&mut self, key: Key, buffer: Buffer) -> Option<Request> {
        self.next += 1;
        self.wanted = Some((self.next, key.clone()));
        let request = Request {
            id: self.next,
            key,
            buffer,
            cancelled: Arc::new(AtomicBool::new(false)),
            anchor: 0,
            current: None,
            #[cfg(test)]
            hold: None,
        };
        if let Some(running) = &self.running {
            running.cancelled.store(true, Ordering::Relaxed);
            self.queued = Some(request);
            None
        } else {
            Some(self.start(request))
        }
    }
    fn start(&mut self, request: Request) -> Request {
        self.running = Some(Running {
            id: request.id,
            cancelled: request.cancelled.clone(),
        });
        request
    }
    pub fn finished(&mut self, id: u64) -> Option<Request> {
        if self.running.as_ref().is_none_or(|running| running.id != id) {
            return None;
        }
        self.running = None;
        self.queued.take().map(|request| self.start(request))
    }
    pub fn still_wanted(&self, id: u64, key: &Key, current: &Key) -> bool {
        key == current
            && self
                .wanted
                .as_ref()
                .is_some_and(|(wanted, wanted_key)| *wanted == id && wanted_key == key)
    }
}

impl FindBar {
    pub fn validate_replacement(&mut self, marks: &Marks) {
        let Some(compiled) = &self.compiled else {
            return;
        };
        let query = self.query.text();
        if compiled.text != query || compiled.options != self.options {
            return;
        }
        let text = self.replacement.text();
        let key = (query, text.clone(), self.options);
        if self.replacement_key.as_ref() != Some(&key) {
            let had_error = matches!(self.template, Some(Err(_)));
            self.template = Some(ReplaceTemplate::parse(&text, &compiled.query));
            self.replacement_key = Some(key);
            if had_error {
                self.counter = Counter::from_marks(marks);
            }
        }
        if let Some(Err(error)) = &self.template {
            self.counter = Counter::InvalidReplacement(error.message.clone());
        }
    }

    pub fn request(
        &mut self,
        key: Key,
        buffer: Buffer,
        now: Duration,
        marks: &Marks,
    ) -> Option<Request> {
        self.search_started = Some(now);
        let mut started = self.requests.submit(key, buffer);
        let request = started
            .as_mut()
            .or(self.requests.queued.as_mut())
            .expect("submitted find request");
        request.anchor = marks.anchor;
        request.current = marks.current.clone();
        started
    }
    pub fn update_searching(&mut self, now: Duration, delay: Duration) {
        if self
            .search_started
            .is_some_and(|start| now.saturating_sub(start) >= delay)
        {
            self.counter = Counter::Searching;
        }
    }
    pub fn apply_results(&mut self, results: Results, current: &Key, marks: &mut Marks) -> bool {
        if !self
            .requests
            .still_wanted(results.id, &results.key, current)
        {
            return false;
        }
        self.search_started = None;
        self.compiled = None;
        let same_position =
            marks.anchor == results.anchor && marks.current == results.previous_current;
        let previous_current = marks.current.clone();
        marks.publish(results.key.clone(), results.matches);
        if same_position {
            marks.current = results.current;
        } else if !marks.ranges.is_empty() && previous_current.is_some() {
            marks.current = previous_current;
        }
        self.counter = match results.query {
            Ok(Some(query)) => {
                self.compiled = Some(CompiledQuery {
                    text: results.key.query,
                    options: results.key.options,
                    query,
                });
                Counter::from_marks(marks)
            }
            Ok(None) => Counter::Empty,
            Err(error) => Counter::Invalid(error.message),
        };
        self.validate_replacement(marks);
        true
    }
}

#[cfg(test)]
struct Hold {
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

pub fn line_action_context(
    context: &mut super::actions::ActionContext,
    input: Option<&LineInput>,
    picker_open: bool,
) {
    if let Some(input) = input {
        context.has_active_tab = true;
        if picker_open {
            context.read_only = false;
        }
        context.has_selection = !input.visible_snapshot().1.selections[0].is_empty();
        context.can_undo = input.history.can_undo() || input.composition().is_some();
        context.can_redo = input.history.can_redo();
    }
}

pub fn line_target<'a>(
    picker: &'a Option<LineInput>,
    find: &'a Option<FindBar>,
    focus: FocusRegion,
) -> Option<&'a LineInput> {
    picker.as_ref().or_else(|| {
        let bar = find
            .as_ref()
            .filter(|bar| !bar.closed && focus == FocusRegion::Find)?;
        Some(match bar.focused {
            Field::Find => &bar.query,
            Field::Replace => &bar.replacement,
        })
    })
}

pub fn line_target_mut<'a>(
    picker: &'a mut Option<LineInput>,
    find: &'a mut Option<FindBar>,
    focus: FocusRegion,
) -> Option<&'a mut LineInput> {
    picker.as_mut().or_else(|| {
        let bar = find
            .as_mut()
            .filter(|bar| !bar.closed && focus == FocusRegion::Find)?;
        Some(match bar.focused {
            Field::Find => &mut bar.query,
            Field::Replace => &mut bar.replacement,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_text::{Change, EditCommand, EditKind, SelectionSet, Transaction};

    #[test]
    fn seeking_marks_agrees_with_the_engine_or_requests_the_missing_tail() {
        let buffer = Buffer::new("aa aa aa");
        let query = SearchQuery::new("aa", SearchOptions::default())
            .unwrap()
            .unwrap();
        for limit in [0, 1, 2, 3] {
            let mut marks = Marks::default();
            marks.publish(
                key("aa"),
                query.find(&buffer, &[], limit, &|| false).unwrap(),
            );
            for from in 0..=buffer.len_bytes() + 1 {
                for seek in [Seek::AtOrAfter, Seek::After, Seek::Before] {
                    if let Ok(found) = marks.seek(from, seek) {
                        assert_eq!(found, query.seek(&buffer, &[], from, seek));
                    } else {
                        assert!(marks.capped);
                    }
                }
            }
        }
    }

    fn key(pattern: &str) -> Key {
        Key {
            document: 1,
            version: 0,
            query: pattern.into(),
            options: SearchOptions {
                regex: true,
                ..Default::default()
            },
            scope: Vec::new(),
        }
    }
    fn marks_for(text: &str, pattern: &str, anchor: usize) -> (Buffer, Marks) {
        let buffer = Buffer::new(text);
        let key = key(pattern);
        let matches = SearchQuery::new(pattern, key.options)
            .unwrap()
            .unwrap()
            .find(&buffer, &[], Marks::LIMIT, &|| false)
            .unwrap();
        let mut marks = Marks {
            anchor,
            ..Default::default()
        };
        marks.publish(key, matches);
        (buffer, marks)
    }
    fn edit_records(buffer: &mut Buffer, changes: Vec<Change>) -> Vec<AppliedTransaction> {
        let mut selections = SelectionSet::caret(0);
        vec![
            Transaction::new(changes, selections.clone(), selections.clone())
                .apply(buffer, &mut selections)
                .unwrap(),
        ]
    }

    #[test]
    fn marks_after_an_edit_shift_by_its_length_change() {
        let (mut buffer, mut marks) = marks_for("a a a", "a", 0);
        let records = edit_records(
            &mut buffer,
            vec![Change::new(0..0, "xx"), Change::new(1..2, "")],
        );
        marks.edited(&records);
        assert_eq!(*marks.ranges, [2..3, 3..4, 5..6]);
        // A later record is in its own pre-transaction coordinates.
        let records = edit_records(&mut buffer, vec![Change::new(0..1, "")]);
        marks.edited(&records);
        assert_eq!(*marks.ranges, [1..2, 2..3, 4..5]);
    }

    #[test]
    fn mark_touched_by_an_edit_is_dropped() {
        for (pattern, range) in [("abc", 1..2), ("abc", 1..1), ("^", 0..0)] {
            let (mut buffer, mut marks) = marks_for("abc abc", pattern, 0);
            let records = edit_records(&mut buffer, vec![Change::new(range, "x")]);
            marks.edited(&records);
            assert_eq!(marks.ranges.len(), usize::from(pattern != "^"));
            assert!(marks.ranges.iter().all(|range| range.start >= 4));
        }
        let (mut buffer, mut marks) = marks_for("abc abc", "abc", 0);
        let records = edit_records(&mut buffer, vec![Change::new(0..7, "x")]);
        marks.edited(&records);
        assert!(marks.ranges.is_empty());
    }

    #[test]
    fn scope_range_grows_with_text_typed_inside_it() {
        let (mut buffer, mut marks) = marks_for("xxabczz", "abc", 0);
        marks.scope = vec![2..5];
        let records = edit_records(&mut buffer, vec![Change::new(3..3, "long")]);
        marks.edited(&records);
        assert_eq!(marks.scope, [2..9]);
        let records = edit_records(&mut buffer, vec![Change::new(3..7, "")]);
        marks.edited(&records);
        assert_eq!(marks.scope, [2..5]);
    }

    #[test]
    fn anchor_shifts_with_text_typed_above_it() {
        let (mut buffer, mut marks) = marks_for("a a a", "a", 4);
        let records = edit_records(&mut buffer, vec![Change::new(0..0, "xx")]);
        marks.edited(&records);
        assert_eq!(marks.anchor, 6);
    }

    #[test]
    fn current_match_survives_an_edit_above_it() {
        let (mut buffer, mut marks) = marks_for("a a a", "a", 2);
        let records = edit_records(&mut buffer, vec![Change::new(0..0, "xx")]);
        marks.edited(&records);
        assert_eq!(marks.current, Some(4..5));
        let matches = SearchQuery::new("a", key("a").options)
            .unwrap()
            .unwrap()
            .find(&buffer, &[], Marks::LIMIT, &|| false)
            .unwrap();
        marks.anchor = 0;
        marks.publish(key("a"), matches);
        assert_eq!(marks.current, Some(4..5));
    }

    #[test]
    fn edited_current_match_falls_back_to_the_anchor() {
        let (mut buffer, mut marks) = marks_for("one two three", "one|two|three", 0);
        let records = edit_records(&mut buffer, vec![Change::new(1..2, "xx")]);
        marks.edited(&records);
        assert_eq!(marks.current, None);
        assert_eq!(marks.anchor, 3);
        let matches = SearchQuery::new("one|two|three", key("").options)
            .unwrap()
            .unwrap()
            .find(&buffer, &[], Marks::LIMIT, &|| false)
            .unwrap();
        marks.publish(key("one|two|three"), matches);
        assert_eq!(marks.current, Some(5..8));
    }

    #[test]
    fn shifting_marks_visits_each_mark_once() {
        let (mut buffer, mut marks) = marks_for(&"a ".repeat(Marks::LIMIT), "a", 0);
        let changes = (0..100)
            .map(|index| Change::new(index * 400..index * 400, "x"))
            .collect();
        let records = edit_records(&mut buffer, changes);
        marks.edited(&records);
        assert_eq!(marks.ranges.len(), 20_000);
        assert_eq!(marks.ranges[19_999], 40_098..40_099);
        assert!(marks.comparisons > 0);
        assert!(
            marks.comparisons <= 20_100,
            "{} comparisons",
            marks.comparisons
        );
    }

    #[test]
    fn results_for_an_older_document_version_are_discarded() {
        let mut bar = FindBar::default();
        let old = key("a");
        let request = bar
            .request(
                old.clone(),
                Buffer::new("a a"),
                Duration::ZERO,
                &Marks::default(),
            )
            .unwrap();
        let results = request.run().unwrap();
        let mut current = old;
        current.version += 1;
        let mut marks = Marks::default();
        assert!(!bar.apply_results(results, &current, &mut marks));
        assert!(marks.key.is_none() && marks.ranges.is_empty());
        assert!(bar.compiled.is_none());
    }

    #[test]
    fn results_for_an_older_query_are_discarded() {
        let mut bar = FindBar::default();
        let first = bar
            .request(
                key("a"),
                Buffer::new("a b"),
                Duration::ZERO,
                &Marks::default(),
            )
            .unwrap();
        let results = first.run().unwrap();
        let current = key("b");
        assert!(
            bar.request(
                current.clone(),
                Buffer::new("a b"),
                Duration::ZERO,
                &Marks::default()
            )
            .is_none()
        );
        let mut marks = Marks::default();
        assert!(!bar.apply_results(results, &current, &mut marks));
        assert!(marks.ranges.is_empty());
        let latest = bar.requests.finished(first.id).unwrap();
        assert!(bar.apply_results(latest.run().unwrap(), &current, &mut marks));
        assert_eq!(*marks.ranges, [2..3]);
        assert_eq!(bar.compiled.as_ref().unwrap().text, "b");
    }

    #[test]
    fn results_must_match_the_request_document_options_and_scope() {
        let mut requests = Requests::default();
        let original = key("a");
        let request = requests.submit(original.clone(), Buffer::new("a")).unwrap();
        assert!(requests.still_wanted(request.id, &original, &original));
        assert!(!requests.still_wanted(request.id + 1, &original, &original));
        for field in ["document", "options", "scope"] {
            let mut current = original.clone();
            match field {
                "document" => current.document += 1,
                "options" => current.options.case_sensitive = true,
                "scope" => current.scope = vec![0..1],
                _ => unreachable!(),
            }
            assert!(
                !requests.still_wanted(request.id, &original, &current),
                "{field}"
            );
        }
    }

    #[test]
    fn newer_request_cancels_the_running_one_and_queues_once() {
        let mut requests = Requests::default();
        let mut first = requests.submit(key("a"), Buffer::new("a b c")).unwrap();
        let first_id = first.id;
        let cancelled = first.cancelled.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        first.hold = Some(Arc::new(Hold {
            entered: entered_tx,
            release: std::sync::Mutex::new(release_rx),
        }));
        let job = std::thread::spawn(move || first.run());
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let second = requests.submit(key("b"), Buffer::new("a b c"));
        let third = requests.submit(key("c"), Buffer::new("a b c"));
        release_tx.send(()).unwrap();
        let result = job.join().unwrap();
        assert!(second.is_none() && third.is_none());
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(result.is_none());
        assert_eq!(requests.running.as_ref().unwrap().id, first_id);
        assert_eq!(requests.queued.as_ref().unwrap().key.query, "c");
        assert_eq!(requests.queued.as_ref().unwrap().id, first_id + 2);
        assert!(requests.finished(first_id + 10).is_none());
        let latest = requests.finished(first_id).unwrap();
        assert!(requests.queued.is_none());
        assert_eq!(requests.running.as_ref().unwrap().id, latest.id);
        assert_eq!(latest.run().unwrap().matches.ranges, [4..5]);
        assert!(requests.finished(latest.id).is_none());
        assert!(requests.running.is_none());
    }

    #[test]
    fn current_match_is_the_first_at_or_after_the_anchor_and_wraps() {
        for (anchor, expected) in [(0, 0..1), (1, 2..3), (4, 4..5), (5, 0..1)] {
            let (_, marks) = marks_for("a a a", "a", anchor);
            assert_eq!(marks.current, Some(expected));
        }
    }

    #[test]
    fn counter_reads_no_results_for_a_query_without_matches() {
        let (_, marks) = marks_for("abc", "xyz", 0);
        assert_eq!(Counter::from_marks(&marks), Counter::NoResults);
        assert_eq!(Counter::from_marks(&marks).text(), "No results");
    }

    #[test]
    fn counter_marks_a_capped_list() {
        let (_, marks) = marks_for(&"a ".repeat(Marks::LIMIT + 1), "a", 4);
        assert!(marks.capped);
        assert_eq!(Counter::from_marks(&marks).text(), "3 of 20000+");
    }

    #[test]
    fn counter_beyond_the_list_has_no_index() {
        let (_, mut marks) = marks_for(&"a ".repeat(Marks::LIMIT + 1), "a", 0);
        marks.current = Some(40_000..40_001);
        assert_eq!(
            Counter::from_marks(&marks),
            Counter::Count {
                current: None,
                total: Marks::LIMIT,
                capped: true
            }
        );
        assert_eq!(Counter::from_marks(&marks).text(), "20000+");
    }

    #[test]
    fn current_match_beyond_the_list_is_kept_when_results_arrive() {
        for current in [None, Some(40_000..40_001)] {
            let buffer = Buffer::new(&"a ".repeat(Marks::LIMIT + 1));
            let mut marks = Marks {
                anchor: 40_000,
                current,
                ..Default::default()
            };
            let mut bar = FindBar::default();
            let request = bar
                .request(key("a"), buffer, Duration::ZERO, &marks)
                .unwrap();
            assert!(bar.apply_results(request.run().unwrap(), &key("a"), &mut marks));
            assert_eq!(marks.current, Some(40_000..40_001));
            assert_eq!(bar.counter.text(), "20000+");
        }
    }

    #[test]
    fn late_results_keep_a_newer_current_match_beyond_the_list() {
        let (buffer, mut marks) = marks_for(&"a ".repeat(Marks::LIMIT + 1), "a", 0);
        let mut bar = FindBar::default();
        let request = bar
            .request(key("a"), buffer, Duration::ZERO, &marks)
            .unwrap();
        let results = request.run().unwrap();
        marks.anchor = 40_000;
        marks.current = Some(40_000..40_001);
        assert!(bar.apply_results(results, &key("a"), &mut marks));
        assert_eq!(marks.current, Some(40_000..40_001));
        assert_eq!(bar.counter.text(), "20000+");
    }

    #[test]
    fn out_of_prefix_current_is_revalidated_against_the_query() {
        let buffer = Buffer::new(&("a ".repeat(Marks::LIMIT) + "b a"));
        let mut marks = Marks {
            anchor: 40_000,
            current: Some(40_000..40_001),
            ..Default::default()
        };
        let mut bar = FindBar::default();
        let request = bar
            .request(key("a"), buffer, Duration::ZERO, &marks)
            .unwrap();
        assert!(bar.apply_results(request.run().unwrap(), &key("a"), &mut marks));
        assert_eq!(marks.current, Some(40_002..40_003));
    }

    #[test]
    fn counter_keeps_the_previous_count_while_a_new_search_runs() {
        let (_, marks) = marks_for("a a a", "a", 2);
        let mut bar = FindBar {
            counter: Counter::from_marks(&marks),
            ..Default::default()
        };
        bar.request(key("b"), Buffer::new("a a a"), Duration::ZERO, &marks);
        bar.update_searching(Duration::from_millis(199), Duration::from_millis(200));
        assert_eq!(bar.counter.text(), "2 of 3");
    }

    #[test]
    fn counter_reads_searching_after_the_delay() {
        let mut bar = FindBar::default();
        let request = bar
            .request(
                key("a"),
                Buffer::new("a"),
                Duration::from_millis(50),
                &Marks::default(),
            )
            .unwrap();
        bar.update_searching(Duration::from_millis(249), Duration::from_millis(200));
        assert_eq!(bar.counter, Counter::Empty);
        bar.update_searching(Duration::from_millis(250), Duration::from_millis(200));
        assert_eq!(bar.counter.text(), "Searching…");
        assert!(bar.apply_results(request.run().unwrap(), &key("a"), &mut Marks::default()));
        bar.update_searching(Duration::from_secs(1), Duration::from_millis(200));
        assert_eq!(bar.counter.text(), "1 of 1");
    }

    fn insert(input: &mut LineInput, text: &str) {
        assert!(input.edit(
            EditCommand::Insert(text),
            EditKind::Isolated,
            std::time::Duration::ZERO
        ));
    }

    #[test]
    fn picker_input_wins_over_a_find_field() {
        let mut picker = Some(LineInput::default());
        let mut find = Some(FindBar::default());
        insert(
            line_target_mut(&mut picker, &mut find, FocusRegion::Find).unwrap(),
            "picker",
        );
        assert_eq!(
            line_target(&picker, &find, FocusRegion::Find)
                .unwrap()
                .text(),
            "picker"
        );
        assert_eq!(find.as_ref().unwrap().query.text(), "");
    }

    #[test]
    fn find_field_is_the_target_only_while_the_bar_owns_focus() {
        let mut picker = None;
        let mut find = Some(FindBar::default());
        for field in [Field::Find, Field::Replace] {
            find.as_mut().unwrap().focused = field;
            insert(
                line_target_mut(&mut picker, &mut find, FocusRegion::Find).unwrap(),
                "text",
            );
            assert_eq!(
                line_target(&picker, &find, FocusRegion::Find)
                    .unwrap()
                    .text(),
                "text"
            );
            for focus in [FocusRegion::Tree, FocusRegion::Query, FocusRegion::Editor] {
                assert!(line_target(&picker, &find, focus).is_none());
                assert!(line_target_mut(&mut picker, &mut find, focus).is_none());
            }
        }
        assert_eq!(find.as_ref().unwrap().query.text(), "text");
        assert_eq!(find.as_ref().unwrap().replacement.text(), "text");
    }

    #[test]
    fn closing_a_picker_keeps_the_find_fields_text() {
        let mut picker = Some(LineInput::default());
        let mut find = Some(FindBar::default());
        let bar = find.as_mut().unwrap();
        insert(&mut bar.query, "query");
        insert(&mut bar.replacement, "replacement");
        insert(
            line_target_mut(&mut picker, &mut find, FocusRegion::Find).unwrap(),
            "picker",
        );
        picker = None;
        assert!(line_target(&picker, &find, FocusRegion::Editor).is_none());
        assert_eq!(find.as_ref().unwrap().query.text(), "query");
        assert_eq!(find.as_ref().unwrap().replacement.text(), "replacement");
    }

    #[test]
    fn no_target_when_the_editor_owns_focus_with_the_bar_open() {
        let mut find = Some(FindBar::default());
        assert!(line_target(&None, &find, FocusRegion::Editor).is_none());
        assert!(line_target_mut(&mut None, &mut find, FocusRegion::Editor).is_none());
    }
}
