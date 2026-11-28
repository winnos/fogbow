use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, VecDeque},
    ops::Range,
};

use tempest_dap::{
    MAX_OUTPUT_ENTRIES, OutputCategory, SessionId, completion_range,
    protocol::{CompletionItem, EvaluateResult, Variable},
};

use super::{
    debug::{EvaluatePurpose, FrameSelection, Ticket, VariableRow},
    evaluate::{Evaluation, ValueResult},
    fuzzy::{Match, RankedMatch},
    line_input::LineInput,
    popup::{Item, Popup},
    virtual_tree::{Key, Node},
};

const MAX_LINE_CHARS: usize = 10_000;

pub(crate) type CompletionTarget = (Ticket, Option<FrameSelection>);

pub(crate) struct Completion {
    pub(crate) request: u64,
    target: CompletionTarget,
    revision: u64,
    pub(crate) caret: usize,
    pub(crate) text: String,
    word: Range<usize>,
    pub(crate) items: Vec<CompletionItem>,
    pub(crate) list: Option<Popup>,
}

impl Completion {
    pub(crate) fn new(request: u64, target: CompletionTarget, input: &LineInput) -> Self {
        let text = committed_text(input);
        let caret = input.selections.selections[0].head;
        let word_start = text[..caret].trim_end_matches(identifier).len();
        let word_end = text.len() - text[caret..].trim_start_matches(identifier).len();
        Self {
            request,
            target,
            revision: input.revision,
            caret,
            text,
            word: word_start..word_end,
            items: Vec::new(),
            list: None,
        }
    }

    pub(crate) fn reply(
        &mut self,
        target: Option<CompletionTarget>,
        input: &LineInput,
        result: Result<Vec<CompletionItem>, String>,
        max_visible: usize,
    ) -> bool {
        if self.list.is_some() || !self.sync(target, input) {
            return false;
        }
        let Ok(mut items) = result else {
            return false;
        };
        if items.is_empty() {
            return false;
        }
        items.sort_by(|a, b| {
            a.sort_text
                .as_deref()
                .unwrap_or(&a.label)
                .cmp(b.sort_text.as_deref().unwrap_or(&b.label))
        });
        self.list = Some(Popup::list_only(
            items
                .iter()
                .map(|item| Item {
                    text: item.label.clone(),
                    enabled: true,
                })
                .collect(),
            max_visible,
        ));
        self.items = items;
        true
    }

    pub(crate) fn sync(&mut self, target: Option<CompletionTarget>, input: &LineInput) -> bool {
        if !self.targets(target) {
            return false;
        }
        let selection = input.selections.selections[0];
        if !selection.is_empty() {
            return false;
        }
        let text = committed_text(input);
        let Some(word) = self.current_word(&text) else {
            return false;
        };
        match &mut self.list {
            Some(list) if word.start <= selection.head && selection.head <= word.end => {
                let query = if input.revision != self.revision
                    || selection.head != self.caret
                    || text != self.text
                {
                    &text[word.start..selection.head]
                } else {
                    ""
                };
                if query != list.query() {
                    // JavaScript identifiers distinguish case and accents.
                    let matches = list
                        .items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| item.text.starts_with(query))
                        .map(|(index, _)| RankedMatch {
                            index,
                            matched: Match {
                                score: 0,
                                positions: Vec::new(),
                            },
                        })
                        .collect();
                    list.set_ranked(query, matches);
                }
                true
            }
            Some(_) => false,
            None => {
                input.revision == self.revision && selection.head == self.caret && text == self.text
            }
        }
    }

    pub(crate) fn targets(&self, target: Option<CompletionTarget>) -> bool {
        target == Some(self.target)
    }

    fn current_word(&self, text: &str) -> Option<Range<usize>> {
        let word = text
            .strip_prefix(&self.text[..self.word.start])?
            .strip_suffix(&self.text[self.word.end..])?;
        word.chars()
            .all(identifier)
            .then_some(self.word.start..self.word.start + word.len())
    }

    pub(crate) fn replacement<'a>(
        &'a self,
        input: &LineInput,
        index: usize,
    ) -> (Range<usize>, &'a str) {
        let text = committed_text(input);
        let word = self
            .current_word(&text)
            .expect("completion is synced before acceptance");
        let item = &self.items[index];
        let range = completion_range(&self.text, item)
            .map(|range| map_completion_range(range, &self.text, &text, &self.word, &word))
            .unwrap_or(word.start..input.selections.selections[0].head);
        (range, item.text.as_deref().unwrap_or(&item.label))
    }
}

fn committed_text(input: &LineInput) -> String {
    input
        .buffer
        .slice(0..input.buffer.len_bytes())
        .expect("whole input")
        .to_string()
}

fn identifier(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '$' | '_')
}

// DAP offsets are relative to the requested text. Track the edited span within
// the identifier so accepting a filtered item also replaces the letters typed since the request.
fn map_completion_range(
    range: Range<usize>,
    before: &str,
    after: &str,
    old_word: &Range<usize>,
    new_word: &Range<usize>,
) -> Range<usize> {
    let old = &before[old_word.clone()];
    let new = &after[new_word.clone()];
    let shared_prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let shared_suffix = old[shared_prefix..]
        .chars()
        .rev()
        .zip(new[shared_prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let start = old_word.start + shared_prefix;
    let old_end = old_word.end - shared_suffix;
    let new_end = new_word.end - shared_suffix;
    let project = |byte: usize, right: bool| {
        if byte < start || byte == start && !right {
            byte
        } else if byte >= old_end {
            new_end + (byte - old_end)
        } else if right {
            new_end
        } else {
            start
        }
    };
    project(range.start, false)..project(range.end, true)
}

pub(crate) fn completion_kind(kind: Option<&str>) -> u32 {
    match kind {
        Some("method") => 2,
        Some("function") => 3,
        Some("constructor") => 4,
        Some("field") => 5,
        Some("variable") => 6,
        Some("class") => 7,
        Some("interface") => 8,
        Some("module") => 9,
        Some("property") => 10,
        Some("unit") => 11,
        Some("value") => 12,
        Some("enum") => 13,
        Some("keyword") => 14,
        Some("snippet") => 15,
        _ => 1,
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    use crate::state::line_input::LineInput;
    use std::time::Duration;
    use tempest_text::{EditCommand, EditKind};

    const TARGET: (Ticket, Option<FrameSelection>) = (
        Ticket {
            launch: 1,
            session: SessionId::ROOT,
            generation: 0,
        },
        None,
    );

    fn item(label: &str, range: Option<(u32, u32)>) -> tempest_dap::protocol::CompletionItem {
        tempest_dap::protocol::CompletionItem {
            label: label.into(),
            text: None,
            sort_text: None,
            kind: None,
            start: range.map(|(start, _)| start),
            length: range.map(|(_, length)| length),
        }
    }

    fn showing(input: &LineInput, items: Vec<tempest_dap::protocol::CompletionItem>) -> Completion {
        let mut completion = Completion::new(1, TARGET, input);
        assert!(completion.reply(Some(TARGET), input, Ok(items), 5));
        completion
    }

    fn type_text(input: &mut LineInput, text: &str) {
        assert!(input.edit(EditCommand::Insert(text), EditKind::Typing, Duration::ZERO));
    }

    #[test]
    fn a_stale_completion_reply_is_dropped_after_an_edit() {
        let mut input = LineInput::multiline("o.al");
        let mut completion = Completion::new(1, TARGET, &input);
        input.selections.selections[0] = tempest_text::Selection { anchor: 3, head: 4 };
        type_text(&mut input, "b");
        assert_eq!(input.selections.selections[0].head, 4);
        assert!(!completion.reply(Some(TARGET), &input, Ok(vec![item("alpha", None)]), 5));
    }

    #[test]
    fn typing_identifier_characters_filters_without_a_new_request() {
        let mut input = LineInput::multiline("o.a");
        let mut completion = showing(
            &input,
            vec![item("about", None), item("alpha", Some((2, 1)))],
        );
        type_text(&mut input, "l");
        assert!(completion.sync(Some(TARGET), &input));
        assert_eq!(completion.request, 1);
        let list = completion.list.as_ref().unwrap();
        assert_eq!(list.query(), "al");
        assert_eq!(list.filtered.len(), 1);
        assert_eq!(list.filtered[0].index, 1);
        assert_eq!(completion.replacement(&input, 1), (2..4, "alpha"));
    }

    #[test]
    fn typing_vietnamese_letters_keeps_the_list_open() {
        let mut input = LineInput::multiline("o.");
        let mut completion = showing(&input, vec![item("tiếng", None), item("timer", None)]);
        type_text(&mut input, "tiế");
        assert!(completion.sync(Some(TARGET), &input));
        let list = completion.list.as_ref().unwrap();
        assert_eq!(list.query(), "tiế");
        assert_eq!(list.filtered.len(), 1);
        assert_eq!(
            completion.replacement(&input, list.filtered[0].index),
            (2..7, "tiếng")
        );
    }

    #[test]
    fn a_non_identifier_character_closes_the_list() {
        let mut input = LineInput::multiline("o.al");
        let mut completion = showing(&input, vec![item("alpha", None)]);
        type_text(&mut input, ".");
        assert!(!completion.sync(Some(TARGET), &input));
    }

    #[test]
    fn accepting_replaces_the_adapter_range_given_in_utf16() {
        let input = LineInput::multiline("'😀 tiếng'; o.al");
        let text = input.buffer.serialize();
        let start = text.find(".al").unwrap() + 1;
        let item = tempest_dap::protocol::CompletionItem {
            text: Some("alternative".into()),
            ..item(
                "alpha",
                Some((text[..start].encode_utf16().count() as u32, 2)),
            )
        };
        let completion = showing(&input, vec![item]);
        assert_eq!(
            completion.replacement(&input, 0),
            (start..text.len(), "alternative")
        );
    }

    #[test]
    fn accepting_without_a_range_replaces_the_word_before_the_caret() {
        let input = LineInput::multiline("object.$al");
        let completion = showing(&input, vec![item("$alpha", None)]);
        assert_eq!(completion.replacement(&input, 0), (7..10, "$alpha"));
    }

    #[test]
    fn accepting_in_a_multiline_input_uses_offsets_in_the_whole_text() {
        let input = LineInput::multiline("'😀'\no.al");
        let completion = showing(&input, vec![item("alpha", Some((7, 2)))]);
        assert_eq!(completion.replacement(&input, 0), (9..11, "alpha"));
    }

    #[test]
    fn dap_types_map_to_completion_kinds() {
        let kinds = [
            "text",
            "method",
            "function",
            "constructor",
            "field",
            "variable",
            "class",
            "interface",
            "module",
            "property",
            "unit",
            "value",
            "enum",
            "keyword",
            "snippet",
        ];
        for (index, kind) in kinds.into_iter().enumerate() {
            assert_eq!(completion_kind(Some(kind)), index as u32 + 1, "{kind}");
        }
        assert_eq!(completion_kind(None), 1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Stop {
        ticket: Ticket,
        frame: FrameSelection,
    },
    Session {
        launch: u64,
        session: SessionId,
    },
}

impl Scope {
    pub(crate) fn evaluation(ticket: Ticket, frame: Option<FrameSelection>) -> Self {
        match frame {
            Some(frame) => Self::Stop { ticket, frame },
            None => Self::Session {
                launch: ticket.launch,
                session: ticket.session,
            },
        }
    }
}

#[derive(Debug)]
pub(crate) enum RowView<'a> {
    Text {
        category: &'a OutputCategory,
        text: Cow<'a, str>,
    },
    Input {
        text: Cow<'a, str>,
        first: bool,
        pending: bool,
    },
    Pending,
    Error(&'a str),
    Value {
        seq: u64,
        key: &'a Key,
        depth: usize,
        name: Option<&'a str>,
        value: &'a str,
        type_name: Option<&'a str>,
        expandable: bool,
        expanded: bool,
        loading: bool,
    },
}

struct Entry {
    seq: u64,
    kind: Kind,
}

enum Kind {
    Text(Text),
    Input {
        lines: Vec<DisplayLine>,
        pending: Option<Scope>,
    },
    Result(ConsoleValue),
    Object(ConsoleValue),
}

struct Text {
    session: SessionId,
    category: OutputCategory,
    lines: VecDeque<DisplayLine>,
    first_line: usize,
    open: bool,
    after_cr: bool,
}

struct ConsoleValue {
    scope: Scope,
    value: ValueResult,
    loaded: BTreeSet<Key>,
}

impl ConsoleValue {
    fn new(scope: Scope, seq: u64) -> Self {
        let (ticket, frame) = match scope {
            Scope::Stop { ticket, frame } => (ticket, frame),
            Scope::Session { launch, session } => (
                Ticket {
                    launch,
                    session,
                    generation: 0,
                },
                FrameSelection::NONE,
            ),
        };
        Self {
            scope,
            value: ValueResult::new(
                Evaluation {
                    ticket,
                    frame,
                    purpose: EvaluatePurpose::Console(seq),
                },
                String::new(),
            ),
            loaded: BTreeSet::new(),
        }
    }

    fn rows(&self) -> Range<usize> {
        let count = self.value.tree.len() + usize::from(self.value.error.is_some());
        let count = count.max(1);
        0..count.min(MAX_OUTPUT_ENTRIES)
    }
}

impl Entry {
    fn rows(&self) -> Range<usize> {
        match &self.kind {
            Kind::Text(text) => text.first_line..text.first_line + text.lines.len(),
            Kind::Input { lines, .. } => 0..lines.len(),
            Kind::Result(value) | Kind::Object(value) => value.rows(),
        }
    }

    fn value_mut(&mut self) -> Option<&mut ConsoleValue> {
        match &mut self.kind {
            Kind::Result(value) | Kind::Object(value) => Some(value),
            _ => None,
        }
    }

    fn row(&self, sub_row: usize, live: impl FnOnce(Scope) -> bool) -> RowView<'_> {
        match &self.kind {
            Kind::Text(text) => RowView::Text {
                category: &text.category,
                text: text.lines[sub_row - text.first_line].display(),
            },
            Kind::Input { lines, pending } => RowView::Input {
                text: lines[sub_row].display(),
                first: sub_row == 0,
                pending: pending.is_some() && sub_row + 1 == lines.len(),
            },
            Kind::Result(console) | Kind::Object(console) => {
                let value = &console.value;
                if let Some(row) = value.tree.rows().get(sub_row) {
                    let variable = value.tree.get(&row.key).unwrap();
                    let expandable = row.expandable
                        && (console.loaded.contains(&row.key) || live(console.scope));
                    RowView::Value {
                        seq: self.seq,
                        key: &row.key,
                        depth: row.depth,
                        name: (row.depth > 0).then_some(variable.name.as_str()),
                        value: &variable.value,
                        type_name: variable.type_name.as_deref(),
                        expandable,
                        expanded: expandable && row.expanded,
                        loading: expandable && row.loading,
                    }
                } else if let Some(error) = &value.error {
                    RowView::Error(error)
                } else {
                    RowView::Pending
                }
            }
        }
    }

    fn width(&self, sub_row: usize) -> usize {
        match &self.kind {
            Kind::Text(text) => text.lines[sub_row - text.first_line].width(),
            // Reserve the prompt and pending suffix so removing the mark leaves the index intact.
            Kind::Input { lines, .. } => {
                lines[sub_row].width() + 2 + 2 * usize::from(sub_row + 1 == lines.len())
            }
            _ => match self.row(sub_row, |_| true) {
                RowView::Value {
                    depth,
                    name,
                    value,
                    type_name,
                    loading,
                    ..
                } => {
                    3 + depth * 2
                        + value.chars().count()
                        + name.map_or(0, |name| name.chars().count() + 2)
                        + type_name.map_or(0, |ty| ty.chars().count() + 2)
                        + 2 * usize::from(loading)
                }
                RowView::Error(error) => error.chars().count(),
                RowView::Pending => 1,
                _ => unreachable!(),
            },
        }
    }
}

#[derive(Default)]
struct DisplayLine {
    text: String,
    chars: usize,
    omitted: usize,
}

impl DisplayLine {
    fn extend(&mut self, chars: impl Iterator<Item = char>) {
        for ch in chars {
            if self.chars < MAX_LINE_CHARS {
                self.text.push(ch);
                self.chars += 1;
            } else {
                self.omitted += 1;
            }
        }
    }

    fn display(&self) -> Cow<'_, str> {
        if self.omitted == 0 {
            Cow::Borrowed(&self.text)
        } else {
            Cow::Owned(format!("{}… ({} more characters)", self.text, self.omitted))
        }
    }

    fn width(&self) -> usize {
        self.chars
            + if self.omitted == 0 {
                0
            } else {
                "… ( more characters)".chars().count() + self.omitted.ilog10() as usize + 1
            }
    }
}

fn bounded_inline(text: &str) -> String {
    let mut line = DisplayLine::default();
    line.extend(text.chars().map(|ch| match ch {
        '\r' | '\n' => ' ',
        ch => ch,
    }));
    if line.omitted == 0 {
        line.text
    } else {
        line.display().into_owned()
    }
}

fn bound_variable(variable: &mut Variable) {
    variable.name = bounded_inline(&variable.name);
    variable.value = bounded_inline(&variable.value);
    variable.type_name = variable.type_name.as_deref().map(bounded_inline);
}

#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Start,
    Intermediate,
    Csi,
    Osc,
    OscEnd,
}

impl Escape {
    fn keep(&mut self, ch: char) -> bool {
        use Escape::*;
        *self = match (&*self, ch) {
            (Text, '\x1b') => Start,
            (Text, '\u{9b}') | (Start, '[') => Csi,
            (Text, '\u{9d}') | (Start, ']') => Osc,
            (Text, '\n' | '\r' | '\t') => return true,
            (Text, ch) => return !ch.is_control(),
            (Start | Intermediate, ' '..='/') => Intermediate,
            (Csi, '@'..='~') | (Osc | OscEnd, '\x07' | '\u{9c}') | (OscEnd, '\\') => Text,
            (Csi, _) => Csi,
            (Osc | OscEnd, '\x1b') => OscEnd,
            (Osc | OscEnd, _) => Osc,
            (Start | Intermediate, _) => Text,
        };
        false
    }
}

#[derive(Default)]
struct OutputStream {
    escape: Escape,
    continuing_entry: Option<u64>,
}

#[derive(Default)]
struct RowIndex {
    rows: VecDeque<(u64, usize)>,
    first: usize,
    // Each candidate is wider than all later candidates. Positions survive front eviction.
    widths: VecDeque<(usize, usize)>,
}

impl RowIndex {
    fn push(&mut self, seq: u64, sub_row: usize, width: usize) {
        self.rows.push_back((seq, sub_row));
        self.grow_last(width);
    }

    fn grow_last(&mut self, width: usize) {
        let position = self.first + self.rows.len() - 1;
        while self.widths.back().is_some_and(|&(_, old)| old <= width) {
            self.widths.pop_back();
        }
        self.widths.push_back((position, width));
    }

    fn grow_entry_last(&mut self, seq: u64, width: usize) {
        if self.rows.back().is_some_and(|&(tail, _)| tail == seq) {
            self.grow_last(width);
            return;
        }
        let position = self.first + self.rows.partition_point(|&(entry, _)| entry <= seq) - 1;
        let after = self.widths.partition_point(|&(index, _)| index <= position);
        if self
            .widths
            .get(after)
            .is_some_and(|&(_, later)| later >= width)
        {
            return;
        }
        // A growing row can now cover earlier, narrower rows.
        let start = self.widths.partition_point(|&(_, old)| old > width);
        self.widths.drain(start..after);
        self.widths.insert(start, (position, width));
    }

    fn drop_front(&mut self, count: usize) {
        self.rows.drain(..count);
        self.first += count;
        while self
            .widths
            .front()
            .is_some_and(|&(index, _)| index < self.first)
        {
            self.widths.pop_front();
        }
    }
}

#[derive(Default)]
pub(crate) struct Console {
    entries: VecDeque<Entry>,
    index: RowIndex,
    next_seq: u64,
    streams: HashMap<(SessionId, OutputCategory), OutputStream>,
    index_rebuilds: usize,
}

impl Console {
    pub(crate) fn push_output(
        &mut self,
        category: OutputCategory,
        text: &str,
        reference: i64,
        scope: Scope,
    ) -> Option<u64> {
        if reference > 0 {
            let seq = self.next_seq;
            self.push_entry(Kind::Object(ConsoleValue::new(scope, seq)));
            return Some(seq);
        }

        let session = match scope {
            Scope::Session { session, .. } => session,
            Scope::Stop { ticket, .. } => ticket.session,
        };
        let stream_key = (session, category);
        let mut stream = self.streams.remove(&stream_key).unwrap_or_default();
        let mut chars = text.chars().filter(|&ch| stream.escape.keep(ch)).peekable();
        if chars.peek().is_some() {
            let mut line_break = None;
            let mut appending = false;
            let mut extending = stream.continuing_entry.take().and_then(|seq| {
                let Entry {
                    kind: Kind::Text(tail),
                    ..
                } = self.entry_mut(seq)?
                else {
                    return None;
                };
                debug_assert_eq!((tail.session, &tail.category), (session, &stream_key.1));
                if std::mem::take(&mut tail.after_cr) {
                    // A CR at the end of the preceding chunk already broke the line.
                    chars.next_if_eq(&'\n');
                }
                tail.open
                    .then(|| (seq, std::mem::take(tail.lines.back_mut().unwrap())))
            });
            while chars.peek().is_some() {
                let (continuation, mut line) = extending.take().map_or_else(
                    || (None, DisplayLine::default()),
                    |(seq, line)| (Some(seq), line),
                );
                line.extend(chars.by_ref().take_while(|&ch| {
                    if matches!(ch, '\r' | '\n') {
                        line_break = Some(ch);
                        false
                    } else {
                        true
                    }
                }));
                let ended = line_break.take();
                let after_cr = ended == Some('\r') && chars.next_if_eq(&'\n').is_none();
                let open = ended.is_none();
                let width = line.width();
                let seq = if let Some(seq) = continuation {
                    let Kind::Text(tail) = &mut self.entry_mut(seq).unwrap().kind else {
                        unreachable!()
                    };
                    tail.open = open;
                    tail.after_cr = after_cr;
                    *tail.lines.back_mut().unwrap() = line;
                    self.index.grow_entry_last(seq, width);
                    seq
                } else if let Some(Entry {
                    seq,
                    kind: Kind::Text(tail),
                }) = self.entries.back_mut()
                    && appending
                {
                    let seq = *seq;
                    tail.open = open;
                    tail.after_cr = after_cr;
                    self.index
                        .push(seq, tail.first_line + tail.lines.len(), width);
                    tail.lines.push_back(line);
                    self.evict();
                    seq
                } else {
                    self.push_entry(Kind::Text(Text {
                        session,
                        category: stream_key.1.clone(),
                        lines: VecDeque::from([line]),
                        first_line: 0,
                        open,
                        after_cr,
                    }))
                };
                appending = self.entries.back().is_some_and(|entry| entry.seq == seq);
                stream.continuing_entry = (open || after_cr).then_some(seq);
            }
        }
        if stream.continuing_entry.is_some() || !matches!(stream.escape, Escape::Text) {
            self.streams.insert(stream_key, stream);
        }
        None
    }

    pub(crate) fn push_input(&mut self, text: &str, scope: Scope) -> u64 {
        let mut lines: Vec<_> = text
            .rsplit('\n')
            .take(MAX_OUTPUT_ENTRIES)
            .map(|text| {
                let mut line = DisplayLine::default();
                line.extend(text.trim_end_matches('\r').chars());
                line
            })
            .collect();
        lines.reverse();
        self.push_entry(Kind::Input {
            lines,
            pending: Some(scope),
        })
    }

    // The input's identity pairs the reply with its pending mark. The result's own
    // sequence records when the reply arrived, after any output emitted by evaluation.
    pub(crate) fn push_result(
        &mut self,
        input: u64,
        scope: Scope,
        result: Result<EvaluateResult, String>,
    ) {
        let Some(Entry {
            kind: Kind::Input { pending, .. },
            ..
        }) = self.entry_mut(input)
        else {
            return;
        };
        if pending.take().is_none() {
            return;
        }
        let mut value = ConsoleValue::new(scope, self.next_seq);
        value.value.complete(
            result
                .map(|mut result| {
                    result.result = bounded_inline(&result.result);
                    result.type_name = result.type_name.as_deref().map(bounded_inline);
                    result
                })
                .map_err(|error| bounded_inline(&error)),
        );
        self.push_entry(Kind::Result(value));
    }

    pub(crate) fn finish_session(&mut self) {
        const ERROR: &str = "The debug session ended";
        let mut pending_inputs = Vec::new();
        for entry in &mut self.entries {
            match &mut entry.kind {
                Kind::Input {
                    pending: Some(scope),
                    ..
                } => {
                    pending_inputs.push((entry.seq, *scope));
                }
                Kind::Object(value) if value.value.pending => {
                    value.value.complete(Err(ERROR.into()));
                    self.index.grow_entry_last(entry.seq, ERROR.chars().count());
                }
                _ => {}
            }
        }
        for (seq, scope) in pending_inputs {
            self.push_result(seq, scope, Err(ERROR.into()));
        }
    }

    pub(crate) fn object_children(&mut self, seq: u64, result: Result<Vec<Variable>, String>) {
        let Some(Entry {
            kind: Kind::Object(value),
            ..
        }) = self.entry_mut(seq)
        else {
            return;
        };
        if !value.value.pending {
            return;
        }
        match result {
            Ok(variables) if variables.is_empty() => value.value.complete(Ok(EvaluateResult {
                result: "{}".into(),
                type_name: None,
                variables_reference: 0,
            })),
            Ok(variables) => {
                let skip = variables.len().saturating_sub(MAX_OUTPUT_ENTRIES);
                value.value.tree.set_roots(
                    variables
                        .into_iter()
                        .skip(skip)
                        .map(|mut variable| {
                            bound_variable(&mut variable);
                            Node {
                                part: variable.name.clone(),
                                expandable: variable.variables_reference > 0,
                                value: VariableRow {
                                    name: variable.name,
                                    value: variable.value,
                                    type_name: variable.type_name,
                                    reference: variable.variables_reference,
                                },
                                children: None,
                            }
                        })
                        .collect(),
                );
                value.value.pending = false;
            }
            Err(error) => value.value.complete(Err(bounded_inline(&error))),
        }
        self.rebuild();
    }

    pub(crate) fn children(&mut self, seq: u64, key: &Key, result: Result<Vec<Variable>, String>) {
        let Some(value) = self.entry_mut(seq).and_then(Entry::value_mut) else {
            return;
        };
        if !value
            .value
            .tree
            .get(key)
            .is_some_and(|row| row.reference > 0)
            || value.loaded.contains(key)
        {
            return;
        }
        let result = result
            .map(|mut variables| {
                value.loaded.insert(key.clone());
                value.value.error = None;
                for variable in &mut variables {
                    bound_variable(variable);
                }
                variables
            })
            .map_err(|error| bounded_inline(&error));
        value.value.children(key, result);
        self.rebuild();
    }

    pub(crate) fn toggle_node(&mut self, seq: u64, key: &Key, live: bool) -> Option<i64> {
        let value = self.entry_mut(seq)?.value_mut()?;
        let reference = value.value.tree.get(key)?.reference;
        if reference <= 0 || (!live && !value.loaded.contains(key)) {
            return None;
        }
        let request = value.value.tree.toggle(key).map(|_| reference);
        self.rebuild();
        request
    }

    pub(crate) fn len(&self) -> usize {
        self.index.rows.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.index.rows.is_empty()
    }

    #[cfg(test)]
    fn row(&self, index: usize) -> Option<RowView<'_>> {
        self.row_with_scope(index, |_| true)
    }

    pub(crate) fn row_with_scope(
        &self,
        index: usize,
        live: impl FnOnce(Scope) -> bool,
    ) -> Option<RowView<'_>> {
        let &(seq, sub_row) = self.index.rows.get(index)?;
        Some(self.entry(seq)?.row(sub_row, live))
    }

    pub(crate) fn scope(&self, seq: u64) -> Option<Scope> {
        match &self.entry(seq)?.kind {
            Kind::Result(value) | Kind::Object(value) => Some(value.scope),
            _ => None,
        }
    }

    pub(crate) fn widest(&self) -> Option<usize> {
        self.index
            .widths
            .front()
            .map(|&(index, _)| index - self.index.first)
    }

    pub(crate) fn index_rebuilds(&self) -> usize {
        self.index_rebuilds
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.index = RowIndex::default();
        self.streams.clear();
        self.index_rebuilds = 0;
    }

    fn offset(&self, seq: u64) -> Option<usize> {
        usize::try_from(seq.checked_sub(self.entries.front()?.seq)?).ok()
    }

    fn entry(&self, seq: u64) -> Option<&Entry> {
        self.entries.get(self.offset(seq)?)
    }

    fn entry_mut(&mut self, seq: u64) -> Option<&mut Entry> {
        let offset = self.offset(seq)?;
        self.entries.get_mut(offset)
    }

    fn push_entry(&mut self, kind: Kind) -> u64 {
        if !matches!(kind, Kind::Text(_)) {
            // Structured entries separate text rows so subsequent output stays in arrival order.
            self.streams.retain(|_, stream| {
                stream.continuing_entry = None;
                !matches!(stream.escape, Escape::Text)
            });
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let entry = Entry { seq, kind };
        for sub_row in entry.rows() {
            self.index.push(seq, sub_row, entry.width(sub_row));
        }
        self.entries.push_back(entry);
        self.evict();
        seq
    }

    fn evict(&mut self) {
        while self.len() > MAX_OUTPUT_ENTRIES {
            let oldest = self.entries.front_mut().unwrap();
            if let Kind::Text(text) = &mut oldest.kind {
                text.lines.pop_front();
                text.first_line += 1;
                self.index.drop_front(1);
                if !text.lines.is_empty() {
                    continue;
                }
            } else {
                self.index.drop_front(oldest.rows().len());
            }
            self.entries.pop_front();
        }
    }

    fn rebuild(&mut self) {
        self.index = RowIndex::default();
        for entry in &self.entries {
            for sub_row in entry.rows() {
                self.index.push(entry.seq, sub_row, entry.width(sub_row));
            }
        }
        self.evict();
        self.index_rebuilds += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope::Session {
            launch: 1,
            session: SessionId(1),
        }
    }

    fn output(console: &mut Console, text: &str) {
        console.push_output(OutputCategory::Stdout, text, 0, scope());
    }

    fn evaluated(text: &str, reference: i64) -> EvaluateResult {
        EvaluateResult {
            result: text.into(),
            type_name: None,
            variables_reference: reference,
        }
    }

    fn variable(name: &str, value: &str, reference: i64) -> Variable {
        Variable {
            name: name.into(),
            value: value.into(),
            type_name: None,
            variables_reference: reference,
        }
    }

    fn text_rows(console: &Console) -> Vec<String> {
        (0..console.len())
            .map(|index| match console.row(index).unwrap() {
                RowView::Text { text, .. } | RowView::Input { text, .. } => text.into_owned(),
                RowView::Value { value, .. } => value.into(),
                other => panic!("expected text or value, got {other:?}"),
            })
            .collect()
    }

    #[test]
    fn output_lines_become_rows_in_arrival_order() {
        let mut console = Console::default();
        output(&mut console, "one\ntwo\n");
        output(&mut console, "three\n");
        assert_eq!(text_rows(&console), ["one", "two", "three"]);
    }

    #[test]
    fn a_chunk_without_a_newline_is_extended_by_the_next_chunk_of_the_same_category() {
        let mut console = Console::default();
        output(&mut console, "hel");
        output(&mut console, "lo\nworld");
        output(&mut console, "!");
        assert_eq!(text_rows(&console), ["hello", "world!"]);
    }

    #[test]
    fn a_different_category_starts_a_new_row() {
        let mut console = Console::default();
        output(&mut console, "one");
        console.push_output(OutputCategory::Stderr, "two", 0, scope());
        assert_eq!(text_rows(&console), ["one", "two"]);
        assert!(matches!(
            console.row(1),
            Some(RowView::Text {
                category: OutputCategory::Stderr,
                ..
            })
        ));
    }

    #[test]
    fn ansi_and_osc_escapes_are_stripped_across_chunk_splits() {
        let mut console = Console::default();
        output(&mut console, "\x1b[3");
        output(&mut console, "1mred\x1b[0m \x1b]8;;https://example");
        output(&mut console, ".com\x1b");
        output(&mut console, "\\link\x1b]8;;\x07\n");
        assert_eq!(text_rows(&console), ["red link"]);
    }

    #[test]
    fn a_split_stdout_escape_preserves_interleaved_stderr() {
        let mut console = Console::default();
        output(&mut console, "begin\x1b]8;;x");
        console.push_output(OutputCategory::Stderr, "important error\n", 0, scope());
        output(&mut console, "\x07done\n");
        assert_eq!(text_rows(&console), ["begindone", "important error"]);
        assert!(matches!(
            console.row(1),
            Some(RowView::Text {
                category: OutputCategory::Stderr,
                ..
            })
        ));
    }

    #[test]
    fn partial_stdout_lines_from_different_sessions_stay_separate() {
        let mut console = Console::default();
        let other = Scope::Session {
            launch: 1,
            session: SessionId(2),
        };
        output(&mut console, "one");
        console.push_output(OutputCategory::Stdout, "two", 0, other);
        output(&mut console, "\n");
        console.push_output(OutputCategory::Stdout, "\n", 0, other);
        assert_eq!(text_rows(&console), ["one", "two"]);
    }

    #[test]
    fn a_split_csi_stays_with_its_session_and_updates_the_widest_row() {
        let mut console = Console::default();
        let other = Scope::Session {
            launch: 1,
            session: SessionId(2),
        };
        output(&mut console, "one\x1b[3");
        console.push_output(OutputCategory::Stdout, "two!\n", 0, other);
        assert_eq!(console.widest(), Some(1));
        output(&mut console, "1m continued\nnext\n");
        assert_eq!(text_rows(&console), ["one continued", "two!", "next"]);
        assert_eq!(console.widest(), Some(0));
        assert_eq!(console.index_rebuilds(), 0);
    }

    #[test]
    fn crlf_is_one_line_break() {
        let mut console = Console::default();
        output(&mut console, "one\r");
        output(&mut console, "\ntwo\r\n\r\nthree\n");
        assert_eq!(text_rows(&console), ["one", "two", "", "three"]);
    }

    #[test]
    fn the_cap_trims_oldest_text_lines_and_rows_stay_consistent() {
        let mut console = Console::default();
        output(&mut console, "first\nsecond\n");
        output(&mut console, &"recent\n".repeat(MAX_OUTPUT_ENTRIES - 1));
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES);
        let rows = text_rows(&console);
        assert_eq!(rows[0], "second");
        assert!(rows[1..].iter().all(|row| row == "recent"));
    }

    #[test]
    fn a_large_oldest_text_entry_loses_only_the_lines_over_the_cap() {
        use std::fmt::Write as _;

        let mut console = Console::default();
        let mut large = String::new();
        for i in 1..=9_000 {
            writeln!(large, "line {i}").unwrap();
        }
        output(&mut console, &large);
        for _ in 0..1_001 {
            output(&mut console, "recent\n");
        }
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES);
        assert_eq!(text_rows(&console)[0], "line 2");

        for _ in 0..1_000 {
            output(&mut console, "recent\n");
        }
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES);
        assert_eq!(text_rows(&console)[0], "line 1002");
        assert_eq!(console.index_rebuilds(), 0);
    }

    #[test]
    fn the_cap_evicts_each_structured_entry_whole() {
        let mut input = Console::default();
        input.push_input("first\nsecond", scope());

        let mut result = Console::default();
        let submission = result.push_input("foo()", scope());
        result.push_result(submission, scope(), Ok(evaluated("Object", 3)));
        let (seq, key) = value_key(&result, 1);
        assert_eq!(result.toggle_node(seq, &key, true), Some(3));
        result.children(seq, &key, Ok(vec![variable("a", "1", 0)]));

        let mut object = Console::default();
        let seq = object
            .push_output(OutputCategory::Console, "", 1, scope())
            .unwrap();
        object.object_children(seq, Ok(vec![variable("a", "1", 0), variable("b", "2", 0)]));

        for mut console in [input, result, object] {
            output(&mut console, &"recent\n".repeat(MAX_OUTPUT_ENTRIES - 1));
            assert_eq!(console.len(), MAX_OUTPUT_ENTRIES - 1);
            assert!(text_rows(&console).iter().all(|row| row == "recent"));
        }
    }

    #[test]
    fn one_oversized_entry_keeps_only_its_newest_lines() {
        let mut console = Console::default();
        output(&mut console, "first\n");
        output(
            &mut console,
            &format!("discard\n{}last", "recent\n".repeat(MAX_OUTPUT_ENTRIES - 1)),
        );
        output(&mut console, " line");
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES);
        let rows = text_rows(&console);
        assert_eq!(rows.first().unwrap(), "recent");
        assert_eq!(rows.last().unwrap(), "last line");
    }

    #[test]
    fn input_and_result_rows_interleave_with_output_by_sequence() {
        let mut console = Console::default();
        output(&mut console, "before");
        let input = console.push_input("1 +\n2", scope());
        assert!(matches!(
            console.row(2),
            Some(RowView::Input {
                first: false,
                pending: true,
                ..
            })
        ));
        console.push_result(input, scope(), Ok(evaluated("3", 0)));
        output(&mut console, "after");
        assert_eq!(text_rows(&console), ["before", "1 +", "2", "3", "after"]);
        assert!(matches!(
            console.row(2),
            Some(RowView::Input {
                first: false,
                pending: false,
                ..
            })
        ));
    }

    #[test]
    fn output_logged_during_an_evaluation_precedes_its_result() {
        let mut console = Console::default();
        let input = console.push_input("foo()", scope());
        output(&mut console, "log line printed by foo\n");
        console.push_result(input, scope(), Ok(evaluated("42", 0)));
        assert_eq!(
            text_rows(&console),
            ["foo()", "log line printed by foo", "42"]
        );
    }

    #[test]
    fn an_object_entry_shows_its_children_as_top_level_rows() {
        let mut console = Console::default();
        let seq = console
            .push_output(OutputCategory::Console, "", 1, scope())
            .unwrap();
        assert!(matches!(console.row(0), Some(RowView::Pending)));
        console.object_children(seq, Ok(vec![variable("arg0", "Object", 2)]));
        assert!(matches!(
            console.row(0),
            Some(RowView::Value {
                name: None,
                depth: 0,
                value: "Object",
                expandable: true,
                ..
            })
        ));
    }

    fn value_key(console: &Console, index: usize) -> (u64, Key) {
        match console.row(index).unwrap() {
            RowView::Value { seq, key, .. } => (seq, key.clone()),
            row => panic!("expected value, got {row:?}"),
        }
    }

    #[test]
    fn expanding_a_value_splices_its_children_into_the_rows() {
        let mut console = Console::default();
        let input = console.push_input("foo()", scope());
        console.push_result(input, scope(), Ok(evaluated("Object", 3)));
        output(&mut console, "after");
        let (seq, key) = value_key(&console, 1);
        assert_eq!(console.toggle_node(seq, &key, true), Some(3));
        assert!(matches!(
            console.row(1),
            Some(RowView::Value { loading: true, .. })
        ));
        console.children(seq, &key, Ok(vec![variable("a", "1", 0)]));
        assert!(matches!(
            console.row(2),
            Some(RowView::Value {
                depth: 1,
                name: Some("a"),
                value: "1",
                ..
            })
        ));
        assert_eq!(text_rows(&console), ["foo()", "Object", "1", "after"]);
        assert_eq!(console.toggle_node(seq, &key, true), None);
        assert_eq!(text_rows(&console), ["foo()", "Object", "after"]);
    }

    #[test]
    fn a_value_tree_larger_than_the_cap_keeps_its_collapse_control() {
        let mut console = Console::default();
        let input = console.push_input("foo()", scope());
        console.push_result(input, scope(), Ok(evaluated("Object", 3)));
        let (seq, key) = value_key(&console, 1);
        assert_eq!(console.toggle_node(seq, &key, true), Some(3));
        let children = (0..=MAX_OUTPUT_ENTRIES)
            .map(|i| variable(&format!("child {i}"), "child", 0))
            .collect();
        console.children(seq, &key, Ok(children));
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES);
        let root = console.row(0);
        assert!(
            matches!(root, Some(RowView::Value {
                depth: 0, value: "Object", expanded: true, key: root_key, ..
            }) if *root_key == key),
            "expected the expanded root at row 0, got {root:?}"
        );
        assert_eq!(console.toggle_node(seq, &key, true), None);
        assert_eq!(text_rows(&console), ["Object"]);
    }

    #[test]
    fn an_expired_scope_hides_chevrons_of_unloaded_nodes_and_keeps_loaded_rows() {
        let mut console = Console::default();
        let seq = console
            .push_output(OutputCategory::Console, "", 1, scope())
            .unwrap();
        console.object_children(seq, Ok(vec![variable("arg0", "Object", 2)]));
        let (_, key) = value_key(&console, 0);
        assert_eq!(console.toggle_node(seq, &key, false), None);
        assert!(matches!(
            console.row_with_scope(0, |_| false),
            Some(RowView::Value {
                expandable: false,
                ..
            })
        ));
        assert_eq!(console.toggle_node(seq, &key, true), Some(2));
        console.children(seq, &key, Ok(vec![variable("child", "Other Object", 3)]));
        assert!(matches!(
            console.row_with_scope(0, |_| false),
            Some(RowView::Value {
                expandable: true,
                expanded: true,
                ..
            })
        ));
        assert!(matches!(
            console.row_with_scope(1, |_| false),
            Some(RowView::Value {
                value: "Other Object",
                expandable: false,
                ..
            })
        ));
        assert_eq!(console.toggle_node(seq, &key, false), None);
        assert_eq!(console.len(), 1);
        assert_eq!(console.toggle_node(seq, &key, false), None);
        assert_eq!(console.len(), 2);
    }

    #[test]
    fn a_late_result_still_lands_in_its_entry() {
        let mut console = Console::default();
        let first = console.push_input("first()", scope());
        let second = console.push_input("second()", scope());
        console.push_result(second, scope(), Ok(evaluated("second result", 0)));
        console.push_result(first, scope(), Ok(evaluated("first result", 0)));
        assert_eq!(
            text_rows(&console),
            ["first()", "second()", "second result", "first result"]
        );
        assert_eq!(console.scope(value_key(&console, 3).0), Some(scope()));
    }

    #[test]
    fn a_reply_for_an_evicted_entry_is_ignored() {
        let mut console = Console::default();
        let input = console.push_input("foo()", scope());
        let object = console
            .push_output(OutputCategory::Console, "", 1, scope())
            .unwrap();
        let ready = console
            .push_output(OutputCategory::Console, "", 1, scope())
            .unwrap();
        console.object_children(ready, Ok(vec![variable("arg0", "Object", 2)]));
        let (_, key) = value_key(&console, 2);
        assert_eq!(console.toggle_node(ready, &key, true), Some(2));
        output(&mut console, &"recent\n".repeat(MAX_OUTPUT_ENTRIES));
        console.push_result(input, scope(), Ok(evaluated("late result", 0)));
        console.object_children(object, Ok(vec![variable("arg0", "late object", 0)]));
        console.children(ready, &key, Ok(vec![variable("a", "late child", 0)]));
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES);
        assert!(text_rows(&console).iter().all(|row| row == "recent"));
    }

    #[test]
    fn appending_and_evicting_never_rebuild_the_index() {
        let mut console = Console::default();
        for i in 0..MAX_OUTPUT_ENTRIES + 5 {
            output(&mut console, &format!("{i}\n"));
        }
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES);
        assert_eq!(text_rows(&console)[0], "5");
        assert_eq!(console.index_rebuilds(), 0);
    }

    #[test]
    fn the_widest_line_follows_appends_and_evictions() {
        let mut console = Console::default();
        output(&mut console, "longer\n");
        output(&mut console, "short");
        assert_eq!(console.widest(), Some(0));
        output(&mut console, " but growing\n");
        assert_eq!(console.widest(), Some(1));
        for _ in 0..MAX_OUTPUT_ENTRIES - 1 {
            output(&mut console, "x\n");
        }
        assert_eq!(console.widest(), Some(0));
        output(&mut console, "next widest\n");
        assert_eq!(console.widest(), Some(MAX_OUTPUT_ENTRIES - 1));
        assert_eq!(console.index_rebuilds(), 0);
    }

    #[test]
    fn an_overlong_line_is_truncated_with_a_count() {
        let mut console = Console::default();
        let prefix = "ế".repeat(MAX_LINE_CHARS);
        output(&mut console, &format!("{prefix}ab"));
        output(&mut console, "c\nnext");
        assert_eq!(
            text_rows(&console),
            [format!("{prefix}… (3 more characters)"), "next".into()]
        );
    }

    #[test]
    fn clear_empties_the_rows_and_sequences_keep_increasing() {
        let mut console = Console::default();
        let old = console.push_input("old", scope());
        output(&mut console, "\x1b[");
        console.clear();
        assert!(console.is_empty());
        assert_eq!(console.widest(), None);
        output(&mut console, "ready");
        let new = console.push_input("new", scope());
        assert!(new > old);
        console.push_result(old, scope(), Ok(evaluated("stale", 0)));
        assert_eq!(text_rows(&console), ["ready", "new"]);
    }
}
