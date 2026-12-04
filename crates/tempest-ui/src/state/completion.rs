//! Document-owned completion data, immutable server coordinates and edit mapping.
use super::completion_accept::{self, AcceptItem};
pub use super::lsp::{
    Additional, AdditionalReason, CompletionAnswer, ItemIdentity, ItemPayload, ItemRanges,
    MainEdit, ResolvedAnswer,
};
use super::{
    documents::{DocumentEdit, DocumentId},
    fuzzy::{self, PreparedCandidate},
    requests::{CompletionSlots, Current, Ticket},
    snippet::SnippetSession,
};
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    ops::Range,
    sync::Arc,
    time::Duration,
};
use tempest_text::{
    AppliedTransaction, Buffer, Movement, Selection, UndoGroupToken, move_selection,
};
use unicode_segmentation::UnicodeSegmentation;

pub fn identifier_grapheme(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
}
pub fn grapheme_boundary(buffer: &Buffer, byte: usize) -> bool {
    if !buffer.is_char_boundary(byte) {
        return false;
    }
    if byte == 0 || byte == buffer.len_bytes() {
        return true;
    }
    let Ok(left) = move_selection(buffer, Selection::caret(byte), Movement::Left, false, None)
    else {
        return false;
    };
    move_selection(buffer, left.selection, Movement::Right, false, None)
        .is_ok_and(|right| right.selection.head == byte)
}
pub fn word_start(buffer: &Buffer, caret: usize) -> Option<usize> {
    word_start_with(buffer, caret, false)
}

pub(crate) fn completion_grapheme(text: &str, web: bool) -> bool {
    identifier_grapheme(text) || (web && text == "-")
}

pub(crate) fn word_start_with(buffer: &Buffer, caret: usize, web: bool) -> Option<usize> {
    if !grapheme_boundary(buffer, caret) {
        return None;
    }
    let mut start = caret;
    while start != 0 {
        let previous = move_selection(buffer, Selection::caret(start), Movement::Left, false, None)
            .ok()?
            .selection
            .head;
        if !completion_grapheme(&buffer.slice(previous..start).ok()?.to_string(), web) {
            break;
        }
        if caret - previous > 256 {
            return None;
        }
        start = previous;
    }
    Some(start)
}
pub fn query(buffer: &Buffer, start: usize, caret: usize) -> Option<String> {
    query_with(buffer, start, caret, false)
}

pub(crate) fn query_with(buffer: &Buffer, start: usize, caret: usize, web: bool) -> Option<String> {
    if caret < start
        || caret - start > 256
        || !grapheme_boundary(buffer, start)
        || !grapheme_boundary(buffer, caret)
    {
        return None;
    }
    let text = buffer.slice(start..caret).ok()?.to_string();
    text.graphemes(true)
        .all(|grapheme| completion_grapheme(grapheme, web))
        .then_some(text)
}

#[derive(Clone, Copy, Debug)]
struct Span {
    start: usize,
    removed: usize,
    inserted: usize,
}
#[derive(Clone, Debug)]
struct Entry {
    version: u64,
    spans: Vec<Span>,
}
#[derive(Default, Clone, Debug)]
pub struct EditLog {
    entries: VecDeque<Entry>,
    pub floor: u64,
    pub version: u64,
}
fn shifted(byte: usize, span: Span) -> Option<usize> {
    byte.checked_sub(span.removed)?.checked_add(span.inserted)
}
fn map_span(range: Range<usize>, span: Span) -> Option<Range<usize>> {
    let end = span.start.checked_add(span.removed)?;
    if span.removed == 0 {
        if span.start <= range.start {
            return Some(
                range.start.checked_add(span.inserted)?..range.end.checked_add(span.inserted)?,
            );
        }
        if span.start < range.end {
            return None;
        }
    } else if end <= range.start {
        return Some(shifted(range.start, span)?..shifted(range.end, span)?);
    } else if span.start < range.end || (range.is_empty() && span.start <= range.start) {
        return None;
    }
    Some(range)
}
fn anchor(byte: usize, span: Span, right: bool) -> usize {
    if span.removed == 0 {
        if span.start < byte || (right && span.start == byte) {
            byte + span.inserted
        } else {
            byte
        }
    } else if span.start + span.removed <= byte {
        shifted(byte, span).unwrap()
    } else if span.start <= byte {
        span.start + if right { span.inserted } else { 0 }
    } else {
        byte
    }
}
impl EditLog {
    pub const LIMIT: usize = 256;
    pub fn can_map(&self, from: u64) -> bool {
        self.floor <= from && from <= self.version
    }
    pub fn map(&self, mut range: Range<usize>, from: u64) -> Option<Range<usize>> {
        if !self.can_map(from) || range.start > range.end {
            return None;
        }
        for entry in self.entries.iter().filter(|entry| entry.version > from) {
            for &span in &entry.spans {
                range = map_span(range, span)?;
            }
        }
        Some(range)
    }
    /// Keep a pointer anchored before text inserted at the same byte, and
    /// collapse it to the start if its original text was replaced.
    pub fn map_anchor(&self, mut byte: usize, from: u64) -> Option<usize> {
        if !self.can_map(from) {
            return None;
        }
        for entry in self.entries.iter().filter(|entry| entry.version > from) {
            for &span in &entry.spans {
                byte = anchor(byte, span, false);
            }
        }
        Some(byte)
    }
    /// A request caret is the old word end: typing exactly there extends the
    /// accepted range rather than moving that original end past the new text.
    pub fn map_end(&self, mut byte: usize, from: u64) -> Option<usize> {
        if !self.can_map(from) {
            return None;
        }
        for entry in self.entries.iter().filter(|entry| entry.version > from) {
            for &span in &entry.spans {
                if span.removed != 0 && span.start < byte && byte < span.start + span.removed {
                    return None;
                }
                byte = anchor(byte, span, false);
            }
        }
        Some(byte)
    }
    fn push(&mut self, entry: Entry) {
        self.version = entry.version;
        self.entries.push_back(entry);
        while self.entries.len() > Self::LIMIT {
            self.floor = self.entries.pop_front().unwrap().version;
        }
    }
}

#[derive(Clone, Debug)]
pub struct Note {
    pub document: DocumentId,
    pub version: u64,
    pub caret: usize,
    pub last: char,
}
#[derive(Clone, Debug)]
pub struct Armed {
    pub note: Note,
    pub deadline: Duration,
    pub timer: u64,
}
#[derive(Clone, Debug)]
pub struct Requesting {
    pub ticket: Ticket,
    pub word_start: usize,
    pub request_caret: usize,
    pub origin_caret: usize,
    pub displaced: bool,
    pub manual: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveFailure {
    Unsupported,
    Error,
    Timeout,
    Closed,
    Displaced,
}
#[derive(Clone, Debug)]
pub enum ResolveState {
    NotRequested,
    InFlight { epoch: u64, sent_version: u64 },
    Resolved(ResolvedAnswer),
    Failed(ResolveFailure),
    Consumed,
}
impl ResolveState {
    pub fn start(&mut self, epoch: u64, sent_version: u64) -> bool {
        if !matches!(self, Self::NotRequested) {
            return false;
        }
        *self = Self::InFlight {
            epoch,
            sent_version,
        };
        true
    }
    pub fn finish(&mut self, epoch: u64, result: Result<ResolvedAnswer, ResolveFailure>) -> bool {
        let Self::InFlight {
            epoch: current,
            sent_version,
        } = self
        else {
            return false;
        };
        if epoch != *current
            || result
                .as_ref()
                .is_ok_and(|answer| answer.version != *sent_version)
        {
            return false;
        }
        *self = match result {
            Ok(answer) => Self::Resolved(answer),
            Err(reason) => Self::Failed(reason),
        };
        true
    }
    pub fn consume(&mut self) {
        *self = Self::Consumed;
    }
}
#[derive(Clone, Debug)]
pub struct PendingAccept {
    pub id: u64,
    pub document: DocumentId,
    pub version: u64,
    pub selections: tempest_text::SelectionSet,
    pub identity: ItemIdentity,
    pub item: AcceptItem,
    pub resolve: ResolveState,
    pub deadline: Duration,
    pub pairs_on: bool,
}
pub struct Accepted {
    pub id: u64,
    pub identity: ItemIdentity,
    pub records: Vec<AppliedTransaction>,
    pub warnings: Vec<completion_accept::Warning>,
    pub unresolved: bool,
    pub(crate) undo_group: Option<UndoGroupToken>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub item: u32,
    pub matched: Vec<Range<usize>>,
}
pub struct RankedView {
    pub list: u64,
    pub revision: u64,
    pub rows: Vec<Row>,
}
pub(crate) type WebOrigin = (tempest_lsp::lifecycle::ServerId, u64);

#[derive(Clone)]
pub struct List {
    pub id: u64,
    pub ticket: Ticket,
    pub request_version: u64,
    /// Live anchor, maintained only by Document::apply.
    pub request_caret: usize,
    /// Immutable coordinate in request_version, used by the accept mapper.
    pub origin_caret: usize,
    pub word_start: usize,
    pub payload: Arc<[ItemPayload]>,
    pub ranges: Arc<[ItemRanges]>,
    pub prepared: Arc<Vec<PreparedCandidate>>,
    pub view: Vec<Row>,
    width_candidate: Cell<Option<(f32, u32)>>,
    pub selected: usize,
    pub query: String,
    pub query_revision: u64,
    pub incomplete: bool,
    pub truncated: bool,
    pub manual: bool,
    pub displaced: bool,
    pub resolve: HashMap<u32, ResolveState>,
    pub(crate) postfix_pending: bool,
    pub(crate) postfix_start: Option<usize>,
    pub(crate) web_origin: Option<WebOrigin>,
    tailwind_origin: Option<WebOrigin>,
    /// End of the secondary prefix, including its leading framework rows.
    tailwind_count: usize,
    pub(crate) tailwind_anchor: bool,
    framework_origin: Option<WebOrigin>,
    framework_count: usize,
}
impl List {
    pub fn ranking(&self) -> Ranking {
        Ranking {
            id: self.id,
            query_revision: self.query_revision,
            query: self.query.clone(),
            payload: self.payload.clone(),
            prepared: self.prepared.clone(),
            postfix_start: self.postfix_start,
            tailwind_count: self.tailwind_count,
            framework_count: self.framework_count,
        }
    }
    /// Run this preparation, and rank(), on the caller's background executor.
    pub fn prepare(id: u64, request: &Requesting, answer: CompletionAnswer) -> Self {
        #[cfg(test)]
        PREPARATIONS.with(|count| count.set(count.get() + 1));
        let (payload, ranges): (Vec<_>, Vec<_>) = answer
            .items
            .into_iter()
            .map(|item| (item.payload, item.ranges))
            .unzip();
        let prepared = Arc::new(
            payload
                .iter()
                .map(|item| PreparedCandidate::new(&item.filter_text))
                .collect(),
        );
        Self {
            id,
            ticket: request.ticket.clone(),
            request_version: answer.version,
            request_caret: request.request_caret,
            origin_caret: request.origin_caret,
            word_start: request.word_start,
            payload: payload.into(),
            ranges: ranges.into(),
            prepared,
            view: Vec::new(),
            width_candidate: Cell::new(None),
            selected: 0,
            query: String::new(),
            query_revision: 0,
            incomplete: answer.incomplete,
            truncated: answer.truncated,
            manual: request.manual,
            displaced: request.displaced,
            resolve: HashMap::new(),
            postfix_pending: false,
            postfix_start: None,
            web_origin: None,
            tailwind_origin: None,
            tailwind_count: 0,
            tailwind_anchor: false,
            framework_origin: None,
            framework_count: 0,
        }
    }
    pub fn set_query(&mut self, buffer: &Buffer, caret: usize) -> bool {
        let Some(query) = query_with(
            buffer,
            self.word_start,
            caret,
            self.web_origin.is_some() || self.tailwind_anchor || self.framework_origin.is_some(),
        ) else {
            return false;
        };
        if query != self.query {
            self.query = query;
            self.query_revision = self.query_revision.wrapping_add(1);
        }
        true
    }
    pub fn rank(&self, cancelled: impl Fn() -> bool) -> Option<RankedView> {
        self.ranking().run(cancelled)
    }
    pub fn apply_ranked(&mut self, ranked: RankedView) -> bool {
        if ranked.list != self.id || ranked.revision != self.query_revision {
            return false;
        }
        let tailwind_first = ranked
            .rows
            .first()
            .is_some_and(|row| (row.item as usize) < self.tailwind_count);
        let framework_first = ranked
            .rows
            .first()
            .is_some_and(|row| (row.item as usize) < self.framework_count);
        self.selected = ranked
            .rows
            .iter()
            .position(|row| {
                self.payload[row.item as usize].preselect
                    && (!framework_first || (row.item as usize) < self.framework_count)
                    && (!tailwind_first || (row.item as usize) < self.tailwind_count)
            })
            .unwrap_or(0);
        self.view = ranked.rows;
        self.width_candidate.set(None);
        true
    }
    pub(crate) fn widest(&self, detail_cap_chars: f32) -> Option<u32> {
        if let Some((cap, item)) = self.width_candidate.get()
            && cap == detail_cap_chars
        {
            return Some(item);
        }
        let widest = self
            .view
            .iter()
            .map(|row| {
                #[cfg(test)]
                WIDEST_SCANS.with(|count| count.set(count.get() + 1));
                let item = &self.payload[row.item as usize];
                let label_chars = item.label.chars().count()
                    + item.label_detail.as_ref().map_or(0, |v| v.chars().count());
                let detail_chars = item
                    .detail
                    .as_ref()
                    .or(item.label_description.as_ref())
                    .map_or(0, |v| v.chars().count());
                (
                    row.item,
                    label_chars as f32 + (detail_chars as f32).min(detail_cap_chars),
                )
            })
            .max_by(|(_, left), (_, right)| left.total_cmp(right))
            .map(|(item, _)| item);
        self.width_candidate
            .set(widest.map(|item| (detail_cap_chars, item)));
        widest
    }

    #[cfg(test)]
    pub(crate) fn cached_widest(&self) -> Option<u32> {
        self.width_candidate.get().map(|(_, item)| item)
    }

    /// Adopt the two replies at their shared document version. The prefix is
    /// kept as one group through filtering and carries its own resolve target.
    pub(crate) fn with_tailwind(
        id: u64,
        request: &Requesting,
        primary: Option<CompletionAnswer>,
        primary_origin: Option<WebOrigin>,
        secondary: Option<(CompletionAnswer, WebOrigin)>,
        tailwind_anchor: bool,
    ) -> Option<Self> {
        let (answer, tailwind_count, tailwind_origin) = match secondary {
            Some((mut answer, origin)) => {
                let count = answer.items.len();
                if let Some(primary) = primary {
                    if primary.version != answer.version {
                        return None;
                    }
                    answer.items.extend(primary.items);
                    answer.incomplete |= primary.incomplete;
                    answer.truncated |= primary.truncated;
                }
                (answer, count, Some(origin))
            }
            None => (primary?, 0, None),
        };
        let mut list = Self::prepare(id, request, answer);
        list.web_origin = primary_origin;
        list.tailwind_count = tailwind_count;
        list.tailwind_origin = tailwind_origin;
        list.tailwind_anchor = tailwind_anchor;
        Some(list)
    }

    pub(crate) fn origin_at(&self, item: u32) -> Option<WebOrigin> {
        if (item as usize) < self.framework_count {
            return self.framework_origin;
        }
        if (item as usize) < self.tailwind_count {
            self.tailwind_origin
        } else {
            self.web_origin
        }
    }
    pub(crate) fn adopt_leading_group(
        list: Option<Self>,
        id: u64,
        request: &Requesting,
        leading: Option<(CompletionAnswer, WebOrigin)>,
    ) -> Option<Self> {
        let Some((answer, origin)) = leading else {
            return list;
        };
        if list
            .as_ref()
            .is_some_and(|list| list.request_version != answer.version)
        {
            return list;
        }
        let mut first = Self::prepare(id, request, answer);
        let count = first.payload.len();
        first.framework_origin = Some(origin);
        first.framework_count = count;
        first.tailwind_count = count;
        if let Some(rest) = list {
            first.web_origin = rest.web_origin;
            first.tailwind_origin = rest.tailwind_origin;
            first.tailwind_count += rest.tailwind_count;
            first.tailwind_anchor = rest.tailwind_anchor;
            first.incomplete |= rest.incomplete;
            first.truncated |= rest.truncated;
            first.payload = first
                .payload
                .iter()
                .chain(rest.payload.iter())
                .cloned()
                .collect();
            first.ranges = first
                .ranges
                .iter()
                .chain(rest.ranges.iter())
                .cloned()
                .collect();
            // Both lists have just been prepared on this worker.
            let mut prepared = Arc::into_inner(first.prepared).expect("unpublished leading list");
            prepared.extend(Arc::into_inner(rest.prepared).expect("unpublished secondary list"));
            first.prepared = Arc::new(prepared);
        } else {
            first.web_origin = Some(origin);
        }
        Some(first)
    }
}
pub struct Ranking {
    id: u64,
    query_revision: u64,
    query: String,
    payload: Arc<[ItemPayload]>,
    prepared: Arc<Vec<PreparedCandidate>>,
    postfix_start: Option<usize>,
    tailwind_count: usize,
    framework_count: usize,
}
impl Ranking {
    pub fn run(self, cancelled: impl Fn() -> bool) -> Option<RankedView> {
        let mut matches = fuzzy::rank_cancellable(&self.query, &self.prepared, &cancelled)?;
        matches.sort_by(|a, b| {
            (b.index < self.tailwind_count)
                .cmp(&(a.index < self.tailwind_count))
                .then_with(|| {
                    (b.index < self.framework_count).cmp(&(a.index < self.framework_count))
                })
                .then_with(|| b.matched.score.cmp(&a.matched.score))
                .then_with(|| {
                    if self.postfix_start.is_some() && !self.query.is_empty() {
                        let exact = |index: usize| self.payload[index].filter_text == self.query;
                        exact(b.index).cmp(&exact(a.index))
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| {
                    let a = &self.payload[a.index];
                    let b = &self.payload[b.index];
                    a.sort_text
                        .as_ref()
                        .unwrap_or(&a.label)
                        .cmp(b.sort_text.as_ref().unwrap_or(&b.label))
                })
                .then_with(|| a.index.cmp(&b.index))
        });
        if cancelled() {
            return None;
        }
        let rows = matches
            .into_iter()
            .filter_map(|matched| {
                let payload = &self.payload[matched.index];
                let postfix = self
                    .postfix_start
                    .is_some_and(|start| matched.index >= start);
                if postfix && !payload.filter_text.starts_with(&self.query) {
                    return None;
                }
                Some(Row {
                    item: matched.index as u32,
                    matched: if payload.filter_text == payload.label {
                        matched.matched.positions
                    } else if postfix {
                        matched
                            .matched
                            .positions
                            .into_iter()
                            .map(|range| range.start + 1..range.end + 1)
                            .collect()
                    } else {
                        Vec::new()
                    },
                })
            })
            .collect();
        Some(RankedView {
            list: self.id,
            revision: self.query_revision,
            rows,
        })
    }
}
#[derive(Default)]
pub struct Completion {
    pub showing: Option<List>,
    pub note: Option<Note>,
    pub armed: Option<Armed>,
    pub requesting: Option<Requesting>,
    pub slots: CompletionSlots,
    pub log: EditLog,
    pub pending: Option<PendingAccept>,
    pub accept_logs: u64,
    pub next_list: u64,
    pub next_accept: u64,
}
impl Completion {
    pub fn note(
        &mut self,
        document: DocumentId,
        selections: &tempest_text::SelectionSet,
        buffer: Option<&Buffer>,
    ) {
        #[cfg(test)]
        NOTE_CALLS.with(|count| count.set(count.get() + 1));
        self.note = (|| {
            let buffer = buffer?;
            let caret = selections.selections[0].head;
            let start =
                move_selection(buffer, Selection::caret(caret), Movement::Left, false, None)
                    .ok()?
                    .selection
                    .head;
            let last = buffer
                .slice(start..caret)
                .ok()?
                .to_string()
                .chars()
                .next()?;
            Some(Note {
                document,
                version: self.log.version,
                caret,
                last,
            })
        })();
    }
    pub fn clear_note(&mut self) {
        self.note = None;
        self.armed = None;
    }
    pub fn next_list_id(&mut self) -> u64 {
        self.next_list = self.next_list.wrapping_add(1);
        self.next_list
    }
    pub fn begin(
        &mut self,
        current: &Current,
        word_start: usize,
        caret: usize,
        manual: bool,
    ) -> Requesting {
        let request = Requesting {
            ticket: self.slots.completion.begin(current),
            word_start,
            request_caret: caret,
            origin_caret: caret,
            displaced: false,
            manual,
        };
        self.requesting = Some(request.clone());
        request
    }
    pub fn close(&mut self) {
        #[cfg(test)]
        CLOSE_CALLS.with(|count| count.set(count.get() + 1));
        self.slots.completion.cancel();
        self.slots.resolve.cancel();
        self.showing = None;
        self.requesting = None;
        self.armed = None;
        self.note = None;
    }
    pub fn has_state(&self) -> bool {
        self.showing.is_some()
            || self.requesting.is_some()
            || self.armed.is_some()
            || self.note.is_some()
    }
    pub fn adopt(
        &mut self,
        mut list: List,
        current: &Current,
        buffer: &Buffer,
        caret: usize,
        composing: bool,
    ) -> bool {
        let Some(request) = &self.requesting else {
            return false;
        };
        if composing
            || self.pending.is_some()
            || !self.slots.completion.accepts_origin(&list.ticket, current)
            || request.ticket.epoch != list.ticket.epoch
            || request.displaced
            || list.request_version != list.ticket.version
            || !self.log.can_map(list.request_version)
            || self.log.version != current.version
            || list
                .ranges
                .iter()
                .any(|ranges| ranges.version != list.request_version)
        {
            return false;
        }
        list.word_start = request.word_start;
        list.request_caret = request.request_caret;
        if !list.set_query(buffer, caret) {
            return false;
        }
        self.requesting = None;
        self.showing = if list.payload.is_empty() && !list.manual && !list.postfix_pending {
            None
        } else {
            Some(list)
        };
        true
    }
    pub fn edited(&mut self, records: &[AppliedTransaction], version: u64) {
        let count = records.iter().filter(|r| !r.edits.is_empty()).count() as u64;
        let mut next = version - count;
        for record in records.iter().filter(|r| !r.edits.is_empty()) {
            next += 1;
            let mut spans = Vec::with_capacity(record.edits.len());
            for edit in &record.edits {
                #[cfg(test)]
                EDIT_WORK.with(|count| count.set(count.get() + 1));
                let span = Span {
                    start: edit.old_range.start,
                    removed: edit.old_range.len(),
                    inserted: edit.new_range.len(),
                };
                if let Some(list) = &mut self.showing {
                    list.displaced |= span.start < list.word_start;
                    list.word_start = anchor(list.word_start, span, false);
                    list.request_caret = anchor(list.request_caret, span, false);
                }
                if let Some(request) = &mut self.requesting {
                    request.displaced |= span.start < request.word_start;
                    request.word_start = anchor(request.word_start, span, false);
                    request.request_caret = anchor(request.request_caret, span, false);
                }
                spans.push(span);
            }
            self.log.push(Entry {
                version: next,
                spans,
            });
        }
    }
}
#[cfg(test)]
thread_local! {
    pub(crate) static NOTE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static CLOSE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static WIDEST_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
impl super::documents::Document {
    pub fn hold_pending_accept(
        &mut self,
        item: AcceptItem,
        resolve: ResolveState,
        deadline: Duration,
        pairs_on: bool,
    ) -> Option<u64> {
        if self.completion.pending.is_some() {
            return None;
        }
        self.completion.next_accept = self.completion.next_accept.wrapping_add(1);
        let id = self.completion.next_accept;
        self.completion.pending = Some(PendingAccept {
            id,
            document: self.id,
            version: self.version,
            selections: self.selections.clone(),
            identity: item.identity,
            item,
            resolve,
            deadline,
            pairs_on,
        });
        self.completion.slots.completion.cancel();
        self.completion.showing = None;
        self.completion.requesting = None;
        self.completion.armed = None;
        self.completion.note = None;
        Some(id)
    }
    /// Feeding a reply changes only the captured record. Its UI owner drains it.
    pub fn feed_pending_resolve(&mut self, answer: ResolvedAnswer) -> bool {
        let Some(pending) = &mut self.completion.pending else {
            return false;
        };
        if pending.document != self.id
            || pending.identity != answer.identity
            || matches!(
                pending.resolve,
                ResolveState::Resolved(_) | ResolveState::Failed(_) | ResolveState::Consumed
            )
        {
            return false;
        }
        let valid = self.completion.log.can_map(answer.version)
            && self.completion.log.version == self.version
            && match pending.resolve {
                ResolveState::InFlight { sent_version, .. } => sent_version == answer.version,
                _ => true,
            };
        pending.resolve = if valid {
            ResolveState::Resolved(answer)
        } else {
            ResolveState::Failed(ResolveFailure::Error)
        };
        true
    }
    fn log_accept_failure(&mut self, message: &str) {
        self.completion.accept_logs = self.completion.accept_logs.wrapping_add(1);
        eprintln!("tempest-lsp-failed: {message}");
    }
    /// Forced by every pre-mutation carrier, even before the deadline. A timer
    /// checks its captured id before calling; taking the record makes it inert.
    pub fn drain_pending_accept(&mut self, now: Duration) -> Option<Accepted> {
        let mut pending = self.completion.pending.take()?;
        if pending.document != self.id
            || pending.version != self.version
            || pending.selections != self.selections
            || self.read_only_reason.is_some()
        {
            self.log_accept_failure("completion accept origin changed or became read-only");
            return None;
        }
        let resolved = match &pending.resolve {
            ResolveState::Resolved(answer)
                if answer.identity == pending.identity
                    && self.completion.log.can_map(answer.version) =>
            {
                Some(answer)
            }
            _ => None,
        };
        let unresolved = resolved.is_none();
        if unresolved {
            pending.item.ranges.additional = Additional::Valid(Vec::new());
        }
        let plan = match completion_accept::plan(self, &pending.item, resolved, pending.pairs_on) {
            Ok(plan) => plan,
            Err(_) => {
                self.log_accept_failure("completion accept plan refused");
                return None;
            }
        };
        let mut undo_group = None;
        let records = match self.apply(
            DocumentEdit::JoinedAccept(&plan.transaction, &plan.edit_participants, &mut undo_group),
            tempest_text::EditKind::Isolated,
            now,
        ) {
            Ok(records) => records,
            Err(_) => {
                self.log_accept_failure("completion accept transaction refused");
                return None;
            }
        };
        if let Some(stops) = plan.stops
            && let Some(session) = SnippetSession::start(stops, &self.selections)
        {
            self.snippet = Some(session);
        }
        self.pairs.inserted(&self.selections, plan.pair_positions);
        for &warning in &plan.warnings {
            self.log_accept_failure(warning.message());
        }
        Some(Accepted {
            id: pending.id,
            identity: pending.identity,
            records,
            warnings: plan.warnings,
            unresolved,
            undo_group,
        })
    }
}
#[cfg(test)]
thread_local! {
    static EDIT_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PREPARATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::{
        documents::{Document, DocumentEdit, Documents},
        lsp::ItemAnswer,
        requests::Anchor,
    };
    use super::*;
    use tempest_text::{Change, EditKind, SelectionSet, Transaction};
    pub(crate) fn document(text: &str) -> Document {
        let mut documents = Documents::default();
        documents
            .request_open("completion.ts".into(), None)
            .unwrap();
        let mut doc = documents.tabs.remove(0);
        doc.buffer = Some(Buffer::new(""));
        doc.valid_utf8 = true;
        edit(&mut doc, 0..0, text);
        doc
    }
    pub(crate) fn edit(doc: &mut Document, range: Range<usize>, text: &str) {
        let end = range.start + text.len();
        let tx = Transaction::new(
            vec![Change::new(range, text)],
            doc.selections.clone(),
            SelectionSet::caret(end),
        );
        doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
    }
    pub(crate) fn payload(label: &str) -> ItemPayload {
        ItemPayload {
            label: label.into(),
            label_detail: None,
            label_description: None,
            kind: 6,
            detail: None,
            documentation: None,
            deprecated: false,
            preselect: false,
            sort_text: None,
            filter_text: label.into(),
            insert: label.into(),
            snippet: false,
            edit_text: None,
            raw: Arc::new(serde_json::json!({"label":label})),
        }
    }
    pub(crate) fn current(doc: &Document) -> Current {
        Current {
            session: 1,
            generation: Some(1),
            document: Some(doc.id),
            version: doc.version,
            anchor: Anchor::Selections(doc.selections.clone()),
        }
    }
    fn prepared(doc: &mut Document, items: Vec<ItemPayload>, start: usize) -> List {
        let current = current(doc);
        let caret = doc.selections.selections[0].head;
        let request = doc.completion.begin(&current, start, caret, true);
        let id = doc.completion.next_list_id();
        List::prepare(
            id,
            &request,
            CompletionAnswer {
                version: doc.version,
                items: items
                    .into_iter()
                    .map(|payload| ItemAnswer {
                        payload,
                        ranges: ItemRanges {
                            version: doc.version,
                            main: MainEdit::Default { invalid: false },
                            additional: Additional::Valid(vec![]),
                        },
                    })
                    .collect(),
                incomplete: false,
                truncated: false,
            },
        )
    }
    pub(crate) fn showing(doc: &mut Document, items: Vec<ItemPayload>, start: usize) {
        let list = prepared(doc, items, start);
        let current = current(doc);
        assert!(doc.completion.adopt(
            list,
            &current,
            doc.buffer.as_ref().unwrap(),
            doc.selections.selections[0].head,
            false
        ));
    }
    fn rank(doc: &mut Document) {
        let list = doc.completion.showing.as_mut().unwrap();
        let ranked = list.rank(|| false).unwrap();
        assert!(list.apply_ranked(ranked));
    }
    #[test]
    fn identifier_graphemes_include_dollar_underscore_and_combining_marks() {
        for word in ["$value", "_x", "tiếng", "tie\u{302}\u{301}ng"] {
            let doc = document(&format!("prefix {word}"));
            let buffer = doc.buffer.as_ref().unwrap();
            assert_eq!(word_start(buffer, buffer.len_bytes()), Some(7));
            assert_eq!(query(buffer, 7, buffer.len_bytes()).as_deref(), Some(word));
        }
        for length in [256, 257] {
            let doc = document(&format!("prefix {}", "a".repeat(length)));
            let buffer = doc.buffer.as_ref().unwrap();
            assert_eq!(
                word_start(buffer, buffer.len_bytes()),
                (length == 256).then_some(7)
            );
        }
    }
    #[test]
    fn the_query_is_committed_text_from_the_word_start() {
        let mut doc = document("prefix $us");
        showing(&mut doc, vec![payload("$user")], 7);
        assert_eq!(doc.completion.showing.as_ref().unwrap().query, "$us");
    }
    #[test]
    fn typing_after_an_empty_trigger_range_grows_the_query() {
        let mut doc = document("obj.");
        showing(&mut doc, vec![payload("member")], 4);
        edit(&mut doc, 4..4, "me");
        let list = doc.completion.showing.as_mut().unwrap();
        assert!(list.set_query(doc.buffer.as_ref().unwrap(), 6));
        assert_eq!(list.query, "me");
    }
    #[test]
    fn an_insertion_at_the_word_start_does_not_move_it() {
        let mut doc = document("obj.");
        showing(&mut doc, vec![payload("member")], 4);
        edit(&mut doc, 4..4, "m");
        let list = doc.completion.showing.as_ref().unwrap();
        assert_eq!(list.word_start, 4);
        assert!(!list.displaced);
    }
    #[test]
    fn an_edit_before_the_word_marks_the_list_displaced() {
        let mut doc = document("obj.me");
        showing(&mut doc, vec![payload("member")], 4);
        edit(&mut doc, 0..0, "//\n");
        let list = doc.completion.showing.as_ref().unwrap();
        assert!(list.displaced);
        assert_eq!(list.word_start, 7);
        assert_eq!(list.request_caret, 9);
        assert_eq!(list.origin_caret, 6);
    }
    #[test]
    fn ranges_map_through_the_log_and_an_intersected_range_is_none() {
        let mut doc = document("prefix word tail");
        let version = doc.version;
        edit(&mut doc, 0..0, "😀\n");
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.completion.log.map(7..11, version), Some(7..11));
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.completion.log.map(7..11, version), Some(12..16));
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        edit(&mut doc, 9..9, "X");
        assert_eq!(doc.completion.log.map(7..11, version), None);
        let mut doc = document("abc");
        let version = doc.version;
        edit(&mut doc, 0..0, "x");
        assert_eq!(doc.completion.log.map(0..3, version), Some(1..4));
        let version = doc.version;
        edit(&mut doc, 4..4, "x");
        assert_eq!(doc.completion.log.map(1..4, version), Some(1..4));
    }
    #[test]
    fn a_range_older_than_the_log_floor_is_none() {
        let mut doc = document("x");
        let version = doc.version;
        for _ in 0..257 {
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            edit(&mut doc, end..end, "a");
        }
        assert!(doc.completion.log.floor > version);
        assert_eq!(doc.completion.log.map(0..1, version), None);
        assert_eq!(doc.completion.log.entries.len(), EditLog::LIMIT);
    }
    #[test]
    fn edited_costs_the_same_at_twenty_thousand_items() {
        let mut counts = Vec::new();
        for count in [1, 20_000] {
            let mut doc = document("a");
            showing(&mut doc, vec![payload("alpha"); count], 0);
            let ranges = doc.completion.showing.as_ref().unwrap().ranges.clone();
            EDIT_WORK.with(|work| work.set(0));
            edit(&mut doc, 1..1, "b");
            counts.push(EDIT_WORK.with(|work| work.get()));
            assert!(Arc::ptr_eq(
                &ranges,
                &doc.completion.showing.as_ref().unwrap().ranges
            ));
        }
        assert_eq!(counts, [1, 1]);
    }
    #[test]
    fn ranking_orders_by_score_then_sort_text_then_server_order() {
        assert!(
            fuzzy::match_candidate("a", "a").unwrap().score
                > fuzzy::match_candidate("a", "zza").unwrap().score
        );
        let mut doc = document("a");
        let mut values = vec![payload("z"), payload("y"), payload("x"), payload("later")];
        for value in &mut values[..3] {
            value.filter_text = "a".into();
            value.sort_text = Some("same".into());
        }
        values[0].sort_text = Some("second".into());
        values[3].filter_text = "zza".into();
        values[3].sort_text = Some("first".into());
        showing(&mut doc, values, 0);
        rank(&mut doc);
        assert_eq!(
            doc.completion
                .showing
                .as_ref()
                .unwrap()
                .view
                .iter()
                .map(|row| row.item)
                .collect::<Vec<_>>(),
            [1, 2, 0, 3]
        );
        assert!(
            doc.completion.showing.as_ref().unwrap().view[0]
                .matched
                .is_empty()
        );
    }
    #[test]
    fn an_empty_query_keeps_sort_text_order() {
        let mut doc = document(".");
        let mut first = payload("z");
        first.sort_text = Some("a".into());
        showing(&mut doc, vec![payload("b"), first], 1);
        rank(&mut doc);
        assert_eq!(
            doc.completion
                .showing
                .as_ref()
                .unwrap()
                .view
                .iter()
                .map(|row| row.item)
                .collect::<Vec<_>>(),
            [1, 0]
        );
    }
    #[test]
    fn a_preselected_item_is_selected() {
        let mut doc = document("a");
        let mut first = payload("alpha");
        first.preselect = true;
        showing(&mut doc, vec![payload("a"), first], 0);
        rank(&mut doc);
        let list = doc.completion.showing.as_ref().unwrap();
        assert_eq!(list.view[list.selected].item, 1);
    }
    #[test]
    fn diacritic_folded_query_matches() {
        let mut doc = document("usẻ");
        showing(&mut doc, vec![payload("userService")], 0);
        rank(&mut doc);
        assert_eq!(
            doc.completion.showing.as_ref().unwrap().view[0].matched,
            vec![0..1, 1..2, 2..3]
        );
    }
    #[test]
    fn a_ranking_of_an_older_query_revision_is_not_applied() {
        let mut doc = document("a");
        showing(&mut doc, vec![payload("ab")], 0);
        let ranked = doc
            .completion
            .showing
            .as_ref()
            .unwrap()
            .rank(|| false)
            .unwrap();
        edit(&mut doc, 1..1, "b");
        let list = doc.completion.showing.as_mut().unwrap();
        assert!(list.set_query(doc.buffer.as_ref().unwrap(), 2));
        assert!(!list.apply_ranked(ranked));
    }
    #[test]
    fn prepared_candidates_are_built_once_per_list() {
        PREPARATIONS.with(|count| count.set(0));
        let mut doc = document("a");
        showing(&mut doc, vec![payload("ab")], 0);
        rank(&mut doc);
        edit(&mut doc, 1..1, "b");
        assert!(
            doc.completion
                .showing
                .as_mut()
                .unwrap()
                .set_query(doc.buffer.as_ref().unwrap(), 2)
        );
        rank(&mut doc);
        assert_eq!(PREPARATIONS.with(|count| count.get()), 1);
    }
    #[test]
    fn an_answer_for_an_older_version_is_adopted_through_the_log() {
        let mut doc = document("a");
        let list = prepared(&mut doc, vec![payload("ab")], 0);
        edit(&mut doc, 1..1, "b");
        let current = current(&doc);
        assert!(
            doc.completion
                .adopt(list, &current, doc.buffer.as_ref().unwrap(), 2, false)
        );
        let list = doc.completion.showing.as_ref().unwrap();
        assert_eq!(list.query, "ab");
        assert_eq!(list.request_version, 1);
        assert_eq!(list.ranges[0].version, 1);
    }
    #[test]
    fn an_answer_that_cannot_be_mapped_is_dropped() {
        let mut doc = document("a");
        let list = prepared(&mut doc, vec![payload("ab")], 0);
        for _ in 0..257 {
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            edit(&mut doc, end..end, "b");
        }
        let current = current(&doc);
        assert!(
            !doc.completion
                .adopt(list, &current, doc.buffer.as_ref().unwrap(), 258, false)
        );
        assert!(doc.completion.showing.is_none());
    }
    #[test]
    fn resolve_states_are_terminal_after_failure_and_consumption() {
        let mut doc = document("a");
        showing(&mut doc, vec![payload("alpha")], 0);
        for reason in [
            ResolveFailure::Unsupported,
            ResolveFailure::Error,
            ResolveFailure::Timeout,
            ResolveFailure::Closed,
            ResolveFailure::Displaced,
        ] {
            let mut state = ResolveState::NotRequested;
            assert!(state.start(1, doc.version));
            assert!(state.finish(1, Err(reason)));
            assert!(!state.start(2, doc.version));
            assert!(!state.finish(1, Err(ResolveFailure::Error)));
            state.consume();
            assert!(!state.start(3, doc.version));
        }
    }
    #[test]
    fn answers_require_the_current_origin_epoch_and_an_unmarked_document() {
        let mut doc = document("a");
        let list = prepared(&mut doc, vec![payload("alpha")], 0);
        let origin = current(&doc);
        for stale in [
            Current {
                session: 2,
                ..origin.clone()
            },
            Current {
                generation: Some(2),
                ..origin.clone()
            },
            Current {
                document: Some(doc.id + 1),
                ..origin.clone()
            },
            Current {
                version: doc.version + 1,
                ..origin.clone()
            },
        ] {
            assert!(!doc.completion.adopt(
                list.clone(),
                &stale,
                doc.buffer.as_ref().unwrap(),
                1,
                false
            ));
        }
        assert!(!doc.completion.adopt(
            list.clone(),
            &origin,
            doc.buffer.as_ref().unwrap(),
            1,
            true
        ));
        doc.completion.slots.completion.cancel();
        assert!(
            !doc.completion
                .adopt(list, &origin, doc.buffer.as_ref().unwrap(), 1, false)
        );
    }
}

#[cfg(test)]
mod pending_tests {
    use super::super::{
        documents::{Document, DocumentEdit, Documents},
        syntax::{PendingCommand, SyntaxCommand},
    };
    use super::tests::{document, edit, payload, showing};
    use super::*;
    use tempest_text::{EditKind, SelectionSet};
    fn accept_item(doc: &mut Document, text: &str, snippet: bool) -> AcceptItem {
        let caret = doc.selections.selections[0].head;
        let start = word_start(doc.buffer.as_ref().unwrap(), caret).unwrap();
        let mut payload = payload("format");
        payload.insert = text.into();
        payload.snippet = snippet;
        showing(doc, vec![payload], start);
        AcceptItem::from_list(doc.completion.showing.as_ref().unwrap(), 0).unwrap()
    }
    fn hold(doc: &mut Document, item: AcceptItem, resolve: ResolveState) -> u64 {
        doc.hold_pending_accept(item, resolve, Duration::from_millis(300), true)
            .unwrap()
    }
    fn answer(doc: &Document, identity: ItemIdentity) -> ResolvedAnswer {
        ResolvedAnswer {
            version: doc.version,
            identity,
            text: Some(("g(${1:y})$0".into(), true)),
            detail: None,
            documentation: None,
            edit_text: None,
            edit_range: None,
            additional: Additional::Valid(vec![(0..0, "import g;\n".into())]),
        }
    }
    #[test]
    fn the_drain_applies_once_and_the_record_is_gone() {
        let mut doc = document("fo");
        let item = accept_item(&mut doc, "f($0)", true);
        let id = hold(&mut doc, item.clone(), ResolveState::NotRequested);
        assert!(doc.completion.showing.is_none());
        assert_eq!(
            doc.completion.pending.as_ref().unwrap().deadline,
            Duration::from_millis(300)
        );
        assert!(
            doc.hold_pending_accept(item, ResolveState::NotRequested, Duration::MAX, true)
                .is_none()
        );
        let version = doc.version;
        let accepted = doc.drain_pending_accept(Duration::ZERO).unwrap();
        assert_eq!(accepted.id, id);
        assert_eq!(accepted.records.len(), 1);
        assert_eq!(doc.version, version + 1);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "f()");
        assert!(doc.completion.pending.is_none());
        let (type_over, _) = doc
            .pairs
            .typed(
                doc.buffer.as_ref().unwrap(),
                &doc.selections,
                ')',
                true,
                true,
                true,
            )
            .unwrap();
        assert!(type_over.changes.is_empty());
        assert_eq!(type_over.selections_after, SelectionSet::caret(3));
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "fo");
    }
    #[test]
    fn a_second_drain_does_nothing() {
        let mut doc = document("fo");
        let item = accept_item(&mut doc, "format", false);
        let identity = item.identity;
        hold(&mut doc, item, ResolveState::NotRequested);
        doc.drain_pending_accept(Duration::ZERO).unwrap();
        let version = doc.version;
        assert!(doc.drain_pending_accept(Duration::MAX).is_none());
        let late = answer(&doc, identity);
        assert!(!doc.feed_pending_resolve(late));
        assert_eq!(doc.version, version);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "format");
    }
    #[test]
    fn a_changed_version_or_selection_drops_the_record_and_logs_once() {
        for change in ["version", "selection", "document"] {
            let mut doc = document("fo");
            let item = accept_item(&mut doc, "format", false);
            hold(&mut doc, item, ResolveState::NotRequested);
            match change {
                "version" => edit(&mut doc, 2..2, "x"),
                "selection" => doc.selections = SelectionSet::caret(0),
                "document" => doc.id += 1,
                _ => unreachable!(),
            }
            let text = doc.buffer.as_ref().unwrap().to_string();
            let version = doc.version;
            assert!(doc.drain_pending_accept(Duration::ZERO).is_none());
            assert_eq!(doc.completion.accept_logs, 1);
            assert!(doc.completion.pending.is_none());
            assert!(doc.drain_pending_accept(Duration::MAX).is_none());
            assert_eq!(doc.completion.accept_logs, 1);
            assert_eq!(doc.version, version);
            assert_eq!(doc.buffer.as_ref().unwrap().to_string(), text);
        }
    }
    #[test]
    fn a_read_only_document_drops_the_record() {
        let mut doc = document("fo");
        let item = accept_item(&mut doc, "format", false);
        hold(&mut doc, item, ResolveState::NotRequested);
        doc.read_only_reason = Some("locked".into());
        let version = doc.version;
        assert!(doc.drain_pending_accept(Duration::ZERO).is_none());
        assert_eq!(doc.completion.accept_logs, 1);
        assert_eq!(doc.version, version);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "fo");
        assert!(doc.completion.pending.is_none());
    }
    #[test]
    fn a_matching_resolve_feeds_the_record_and_a_stale_identity_does_not() {
        let mut doc = document("\nfo");
        let item = accept_item(&mut doc, "format", false);
        let identity = item.identity;
        let version = doc.version;
        hold(
            &mut doc,
            item,
            ResolveState::InFlight {
                epoch: 7,
                sent_version: version,
            },
        );
        let answer = answer(&doc, identity);
        for stale in [
            ItemIdentity {
                list: identity.list + 1,
                ..identity
            },
            ItemIdentity {
                index: identity.index + 1,
                ..identity
            },
        ] {
            let mut stale_answer = answer.clone();
            stale_answer.identity = stale;
            assert!(!doc.feed_pending_resolve(stale_answer));
        }
        assert!(matches!(
            doc.completion.pending.as_ref().unwrap().resolve,
            ResolveState::InFlight { .. }
        ));
        assert!(doc.feed_pending_resolve(answer.clone()));
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "\nfo");
        assert_eq!(doc.version, version);
        let accepted = doc.drain_pending_accept(Duration::ZERO).unwrap();
        assert!(!accepted.unresolved);
        assert!(
            doc.snippet
                .as_ref()
                .unwrap()
                .mirror_complete(&doc.selections)
        );
        assert_eq!(accepted.records.len(), 1);
        assert_eq!(
            doc.buffer.as_ref().unwrap().to_string(),
            "import g;\n\ng(y)"
        );
        assert_eq!(doc.selections.selections[0].range(), 13..14);
        assert!(!doc.feed_pending_resolve(answer));
        assert_eq!(doc.version, version + 1);
    }
    #[test]
    fn leaving_a_document_drains_its_pending_accept_before_its_syntax_command() {
        let mut documents = Documents::default();
        let first = documents.request_open("first.ts".into(), None).unwrap().id;
        {
            let doc = documents.get_mut(first).unwrap();
            doc.buffer = Some(Buffer::new(""));
            doc.valid_utf8 = true;
            edit(doc, 0..0, "fo");
        }
        let second = documents.request_open("second.ts".into(), None).unwrap().id;
        {
            let doc = documents.get_mut(second).unwrap();
            doc.buffer = Some(Buffer::new(""));
            doc.valid_utf8 = true;
            edit(doc, 0..0, "other");
        }
        documents.switch(first);
        {
            let doc = documents.get_mut(first).unwrap();
            let item = accept_item(doc, "f(${1:x})$0", true);
            hold(doc, item, ResolveState::NotRequested);
            doc.syntax.pending_command = Some(PendingCommand {
                id: SyntaxCommand::ToggleComment,
                version: doc.version,
                deadline: Duration::MAX,
            });
        }
        documents.switch(second);
        assert_eq!(documents.active, Some(second));
        let doc = documents.get_mut(first).unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "// f(x)");
        assert!(doc.completion.pending.is_none());
        assert!(doc.syntax.pending_command.is_none());
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "f(x)");
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "fo");
    }
    #[test]
    fn the_unresolved_fallback_inserts_the_main_text_without_imports() {
        for state in [
            ResolveState::NotRequested,
            ResolveState::InFlight {
                epoch: 1,
                sent_version: 1,
            },
            ResolveState::Failed(ResolveFailure::Timeout),
        ] {
            let mut doc = document("\nfo");
            let mut item = accept_item(&mut doc, "f(${1:x})$0", true);
            item.ranges.additional = Additional::Valid(vec![(0..0, "unresolved import\n".into())]);
            let identity = item.identity;
            hold(&mut doc, item, state);
            let accepted = doc.drain_pending_accept(Duration::ZERO).unwrap();
            assert!(accepted.unresolved);
            assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "\nf(x)");
            assert_eq!(doc.selections.selections[0].range(), 3..4);
            assert_eq!(accepted.records[0].edits.len(), 1);
            let late = answer(&doc, identity);
            assert!(!doc.feed_pending_resolve(late));
            assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "\nf(x)");
        }
    }
}

impl List {
    pub(crate) fn with_alias_rows(
        original: Option<Self>,
        id: u64,
        request: &Requesting,
        rows: Vec<super::lsp::ItemAnswer>,
    ) -> Option<Self> {
        if rows.is_empty() {
            return original;
        }
        if let Some(mut list) = original {
            let mut payload = list.payload.to_vec();
            let mut ranges = list.ranges.to_vec();
            if Arc::get_mut(&mut list.prepared).is_none() {
                list.prepared = Arc::new(
                    payload
                        .iter()
                        .map(|item| PreparedCandidate::new(&item.filter_text))
                        .collect(),
                );
            }
            let prepared = Arc::get_mut(&mut list.prepared).unwrap();
            for row in rows {
                prepared.push(PreparedCandidate::new(&row.payload.filter_text));
                payload.push(row.payload);
                ranges.push(row.ranges);
            }
            list.payload = payload.into();
            list.ranges = ranges.into();
            list.incomplete = true;
            Some(list)
        } else {
            Some(Self::prepare(
                id,
                request,
                CompletionAnswer {
                    version: request.ticket.version,
                    items: rows,
                    incomplete: true,
                    truncated: false,
                },
            ))
        }
    }
}
