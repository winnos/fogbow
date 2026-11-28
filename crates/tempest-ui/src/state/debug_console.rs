use std::{
    borrow::Cow,
    collections::{BTreeSet, VecDeque},
    ops::Range,
};

use tempest_dap::{
    MAX_OUTPUT_ENTRIES, OutputCategory, SessionId,
    protocol::{EvaluateResult, Variable},
};

use super::{
    debug::{EvaluatePurpose, FrameSelection, Ticket, VariableRow},
    evaluate::{Evaluation, ValueResult},
    virtual_tree::{Key, Node},
};

const MAX_LINE_CHARS: usize = 10_000;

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
        pending: bool,
    },
    Result(ConsoleValue),
    Object(ConsoleValue),
}

struct Text {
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
        count.saturating_sub(MAX_OUTPUT_ENTRIES)..count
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
                pending: *pending && sub_row + 1 == lines.len(),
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
    escape: Escape,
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

        let mut escape = std::mem::take(&mut self.escape);
        let mut chars = text.chars().filter(|&ch| escape.keep(ch)).peekable();
        if chars.peek().is_some() {
            let mut category = Some(category);
            let mut line_break = None;
            let mut extending = false;
            if let Some(Entry {
                kind: Kind::Text(tail),
                ..
            }) = self.entries.back_mut()
                && Some(&tail.category) == category.as_ref()
            {
                if std::mem::take(&mut tail.after_cr) && chars.next_if_eq(&'\n').is_some() {
                    // A CR at the end of the preceding chunk already broke the line.
                }
                extending = tail.open;
            }
            while chars.peek().is_some() {
                let mut line = if extending {
                    let Some(Entry {
                        kind: Kind::Text(tail),
                        ..
                    }) = self.entries.back_mut()
                    else {
                        unreachable!()
                    };
                    std::mem::take(tail.lines.back_mut().unwrap())
                } else {
                    DisplayLine::default()
                };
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
                if let Some(Entry {
                    seq,
                    kind: Kind::Text(tail),
                }) = self.entries.back_mut()
                    && (extending || category.is_none())
                {
                    tail.open = open;
                    tail.after_cr = after_cr;
                    if extending {
                        *tail.lines.back_mut().unwrap() = line;
                        self.index.grow_last(width);
                    } else {
                        self.index
                            .push(*seq, tail.first_line + tail.lines.len(), width);
                        tail.lines.push_back(line);
                        self.evict();
                    }
                    category = None;
                } else {
                    self.push_entry(Kind::Text(Text {
                        category: category.take().unwrap(),
                        lines: VecDeque::from([line]),
                        first_line: 0,
                        open,
                        after_cr,
                    }));
                }
                extending = false;
            }
        }
        self.escape = escape;
        None
    }

    pub(crate) fn push_input(&mut self, text: &str) -> u64 {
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
            pending: true,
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
        if !std::mem::take(pending) {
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
        self.escape = Escape::default();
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
            if self.entries.len() == 1 {
                // Only a streaming text entry can grow beyond its own cap.
                let Kind::Text(text) = &mut self.entries.front_mut().unwrap().kind else {
                    unreachable!()
                };
                text.lines.pop_front();
                text.first_line += 1;
                self.index.drop_front(1);
            } else {
                let entry = self.entries.pop_front().unwrap();
                self.index.drop_front(entry.rows().len());
            }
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
    fn crlf_is_one_line_break() {
        let mut console = Console::default();
        output(&mut console, "one\r");
        output(&mut console, "\ntwo\r\n\r\nthree\n");
        assert_eq!(text_rows(&console), ["one", "two", "", "three"]);
    }

    #[test]
    fn the_cap_evicts_whole_oldest_entries_and_rows_stay_consistent() {
        let mut console = Console::default();
        output(&mut console, "first\nsecond\n");
        output(&mut console, &"recent\n".repeat(MAX_OUTPUT_ENTRIES - 1));
        assert_eq!(console.len(), MAX_OUTPUT_ENTRIES - 1);
        assert!(text_rows(&console).iter().all(|row| row == "recent"));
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
        let input = console.push_input("1 +\n2");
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
        let input = console.push_input("foo()");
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
        let input = console.push_input("foo()");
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
        let first = console.push_input("first()");
        let second = console.push_input("second()");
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
        let input = console.push_input("foo()");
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
        let old = console.push_input("old");
        output(&mut console, "\x1b[");
        console.clear();
        assert!(console.is_empty());
        assert_eq!(console.widest(), None);
        output(&mut console, "ready");
        let new = console.push_input("new");
        assert!(new > old);
        console.push_result(old, scope(), Ok(evaluated("stale", 0)));
        assert_eq!(text_rows(&console), ["ready", "new"]);
    }
}
