//! Bounded, iterative completion-snippet parsing and mirror expansion.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
};

pub const INPUT_LIMIT: usize = 65_536;
const WORK_LIMIT: usize = 65_536;
const DEPTH_LIMIT: usize = 16;

#[cfg(test)]
thread_local! {
    static EXPANSION_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub index: u32,
    pub ranges: Vec<Range<usize>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    pub stops: Vec<Stop>,
}

/// Local placeholder state; the last stop is always the final caret stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetSession {
    pub stops: Vec<Vec<Range<usize>>>,
    pub current: usize,
}
impl SnippetSession {
    pub fn start(
        stops: Vec<Vec<Range<usize>>>,
        selections: &tempest_text::SelectionSet,
    ) -> Option<Self> {
        let session = Self { stops, current: 0 };
        (session.stops.len() > 1 && session.mirror_complete(selections)).then_some(session)
    }

    pub fn mirror_complete(&self, selections: &tempest_text::SelectionSet) -> bool {
        let ranges = &self.stops[self.current];
        if ranges.len() != selections.selections.len() {
            return false;
        }
        let mut ranges = ranges.iter().collect::<Vec<_>>();
        ranges.sort_by_key(|range| (range.start, range.end));
        ranges
            .iter()
            .zip(selections.in_document_order())
            .all(|(range, (_, selection))| {
                let selected = selection.range();
                range.start <= selected.start && selected.end <= range.end
            })
    }

    pub fn step(&mut self, backwards: bool) -> tempest_text::SelectionSet {
        self.current = if backwards {
            self.current.saturating_sub(1)
        } else {
            (self.current + 1).min(self.stops.len() - 1)
        };
        let mut selections = tempest_text::SelectionSet {
            selections: self.stops[self.current]
                .iter()
                .map(|range| tempest_text::Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect(),
        };
        selections.normalize();
        selections
    }

    pub fn finished(&self) -> bool {
        self.current + 1 == self.stops.len()
    }

    /// Applied edits are sequential coordinates, including within one transaction.
    pub fn edited(&mut self, records: &[tempest_text::AppliedTransaction]) -> bool {
        for record in records {
            let mut active_order: Vec<_> = self.stops[self.current].iter().enumerate().collect();
            active_order.sort_by_key(|(_, range)| (range.start, range.end));
            // A caret at a shared edge belongs to the mirror paired with it in
            // document order. Subsequent edits still refer back to that caret.
            let caret_owners: Vec<_> = active_order
                .into_iter()
                .zip(record.selections_before.in_document_order())
                .filter_map(|((index, _), (_, selection))| {
                    selection.is_empty().then_some((selection.head, index))
                })
                .collect();
            let mut shift = 0isize;
            for edit in &record.edits {
                let old = &edit.old_range;
                let contains =
                    |range: &Range<usize>| range.start <= old.start && old.end <= range.end;
                let active = &self.stops[self.current];
                let caret_owner = old
                    .is_empty()
                    .then(|| {
                        let byte = old.start.checked_add_signed(-shift).unwrap();
                        caret_owners
                            .binary_search_by_key(&byte, |&(caret, _)| caret)
                            .ok()
                            .map(|index| caret_owners[index].1)
                    })
                    .flatten()
                    .filter(|&index| contains(&active[index]));
                let Some(owner) = caret_owner.or_else(|| active.iter().position(contains)) else {
                    return false;
                };
                let delta = edit.new_range.len() as isize - old.len() as isize;
                shift += delta;
                let current = self.current;
                let last = self.stops.len() - 1;
                let mut removed_before = 0;
                let mut index = 0;
                self.stops.retain_mut(|ranges| {
                    let active = index == current;
                    let final_stop = index == last;
                    index += 1;
                    let intersects = |range: &Range<usize>| {
                        if old.is_empty() {
                            range.start < old.start && old.start < range.end
                        } else {
                            old.start < range.end && range.start < old.end
                                || (range.is_empty()
                                    && old.start <= range.start
                                    && range.start < old.end)
                        }
                    };
                    if !active && !final_stop && ranges.iter().any(intersects) {
                        removed_before += usize::from(index - 1 < current);
                        return false;
                    }
                    let map = |byte: usize, right: bool| {
                        if byte < old.start || (byte == old.start && !right) {
                            byte
                        } else if byte > old.end || (byte == old.end && right) {
                            byte.checked_add_signed(delta).unwrap()
                        } else {
                            edit.new_range.start + if right { edit.new_range.len() } else { 0 }
                        }
                    };
                    for (range_index, range) in ranges.iter_mut().enumerate() {
                        let owns_edit = active && range_index == owner;
                        let empty = Range::is_empty(range);
                        range.start = map(range.start, !owns_edit);
                        range.end = map(range.end, owns_edit || empty);
                    }
                    true
                });
                self.current -= removed_before;
            }
        }
        true
    }
}
enum Node {
    Text(String),
    Stop(u32, Option<Vec<usize>>),
    Variable(Vec<usize>),
}
struct Frame {
    index: Option<u32>,
    children: Vec<usize>,
}
fn add(nodes: &mut Vec<Node>, frames: &mut [Frame], node: Node) {
    let id = nodes.len();
    nodes.push(node);
    frames.last_mut().unwrap().children.push(id);
}
fn choice(input: &str, at: &mut usize) -> Option<String> {
    let mut first = String::new();
    let mut keeping = true;
    while *at < input.len() {
        let ch = input[*at..].chars().next()?;
        *at += ch.len_utf8();
        match ch {
            '\\' => {
                let escaped = input[*at..].chars().next()?;
                if matches!(escaped, ',' | '|' | '\\' | '$' | '}') {
                    *at += escaped.len_utf8();
                    if keeping {
                        first.push(escaped);
                    }
                } else if keeping {
                    first.push('\\');
                }
            }
            ',' => keeping = false,
            '|' if input[*at..].starts_with('}') => {
                *at += 1;
                return Some(first);
            }
            '|' => return None,
            _ if keeping => first.push(ch),
            _ => (),
        }
    }
    None
}
fn syntax(input: &str) -> Option<(Vec<Node>, Vec<usize>)> {
    let mut nodes = Vec::new();
    let mut frames = vec![Frame {
        index: None,
        children: Vec::new(),
    }];
    let mut at = 0;
    while at < input.len() {
        let ch = input[at..].chars().next()?;
        at += ch.len_utf8();
        match ch {
            '\\' => {
                let escaped = input[at..].chars().next();
                if escaped.is_some_and(|ch| matches!(ch, '$' | '}' | '\\')) {
                    let escaped = escaped.unwrap();
                    at += escaped.len_utf8();
                    add(&mut nodes, &mut frames, Node::Text(escaped.to_string()));
                } else {
                    add(&mut nodes, &mut frames, Node::Text("\\".into()));
                }
            }
            '}' if frames.len() > 1 => {
                let frame = frames.pop()?;
                let node = match frame.index {
                    Some(index) => Node::Stop(index, Some(frame.children)),
                    None => Node::Variable(frame.children),
                };
                add(&mut nodes, &mut frames, node);
            }
            '$' => {
                let braced = input[at..].starts_with('{');
                if braced {
                    at += 1;
                }
                let start = at;
                let numeric = input[at..].starts_with(|ch: char| ch.is_ascii_digit());
                if numeric {
                    while at < input.len() && input.as_bytes()[at].is_ascii_digit() {
                        at += 1;
                    }
                } else if input[at..].starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
                {
                    while at < input.len()
                        && (input.as_bytes()[at].is_ascii_alphanumeric()
                            || input.as_bytes()[at] == b'_')
                    {
                        at += 1;
                    }
                } else if braced {
                    return None;
                } else {
                    add(&mut nodes, &mut frames, Node::Text("$".into()));
                    continue;
                }
                let index = if numeric {
                    Some(input[start..at].parse::<u32>().ok()?)
                } else {
                    None
                };
                if !braced {
                    let node = index.map_or_else(
                        || Node::Variable(Vec::new()),
                        |index| Node::Stop(index, None),
                    );
                    add(&mut nodes, &mut frames, node);
                    continue;
                }
                match input.as_bytes().get(at).copied()? {
                    b'}' => {
                        at += 1;
                        let node = index.map_or_else(
                            || Node::Variable(Vec::new()),
                            |index| Node::Stop(index, None),
                        );
                        add(&mut nodes, &mut frames, node);
                    }
                    b':' => {
                        at += 1;
                        if frames.len() > DEPTH_LIMIT {
                            return None;
                        }
                        frames.push(Frame {
                            index,
                            children: Vec::new(),
                        });
                    }
                    b'|' if index.is_some() => {
                        at += 1;
                        let text = choice(input, &mut at)?;
                        let child = nodes.len();
                        nodes.push(Node::Text(text));
                        add(
                            &mut nodes,
                            &mut frames,
                            Node::Stop(index.unwrap(), Some(vec![child])),
                        );
                    }
                    _ => return None,
                }
            }
            _ => {
                let start = at - ch.len_utf8();
                while at < input.len() && !matches!(input.as_bytes()[at], b'$' | b'\\' | b'}') {
                    at += input[at..].chars().next()?.len_utf8();
                }
                add(&mut nodes, &mut frames, Node::Text(input[start..at].into()));
            }
        }
    }
    (frames.len() == 1).then(|| (nodes, frames.pop().unwrap().children))
}
enum Task {
    Visit(usize, bool),
    Finish(u32, usize, bool),
}
fn expand(nodes: &[Node], roots: &[usize]) -> Option<Snippet> {
    let mut defaults = HashMap::new();
    let mut pending: Vec<_> = roots.iter().rev().copied().collect();
    while let Some(id) = pending.pop() {
        match &nodes[id] {
            Node::Stop(index, Some(children)) if !defaults.contains_key(index) => {
                defaults.insert(*index, id);
                pending.extend(children.iter().rev().copied());
            }
            Node::Variable(children) => pending.extend(children.iter().rev().copied()),
            _ => (),
        }
    }
    let mut text = String::new();
    let mut stops: BTreeMap<u32, Vec<Range<usize>>> = BTreeMap::new();
    let mut active = HashSet::new();
    let mut pending: Vec<_> = roots
        .iter()
        .rev()
        .map(|id| Task::Visit(*id, true))
        .collect();
    let mut steps = 0;
    while let Some(task) = pending.pop() {
        steps += 1;
        #[cfg(test)]
        EXPANSION_STEPS.with(|count| count.set(count.get() + 1));
        if steps > WORK_LIMIT {
            return None;
        }
        match task {
            Task::Visit(id, record) => match &nodes[id] {
                Node::Text(value) => {
                    if value.len() > INPUT_LIMIT - text.len() {
                        return None;
                    }
                    text.push_str(value);
                }
                Node::Variable(children) => {
                    pending.extend(children.iter().rev().map(|id| Task::Visit(*id, record)))
                }
                Node::Stop(index, _) => {
                    if !active.insert(*index) {
                        return None;
                    }
                    pending.push(Task::Finish(*index, text.len(), record));
                    if let Some(&default) = defaults.get(index)
                        && let Node::Stop(_, Some(children)) = &nodes[default]
                    {
                        let nested = record && default == id;
                        pending.extend(children.iter().rev().map(|id| Task::Visit(*id, nested)));
                    }
                }
            },
            Task::Finish(index, start, record) => {
                active.remove(&index);
                if record {
                    let start = if index == 0 { text.len() } else { start };
                    stops.entry(index).or_default().push(start..text.len());
                }
            }
        }
    }
    let final_stop = stops
        .remove(&0)
        .unwrap_or_else(|| vec![text.len()..text.len()]);
    let mut stops: Vec<_> = stops
        .into_iter()
        .map(|(index, ranges)| Stop { index, ranges })
        .collect();
    stops.push(Stop {
        index: 0,
        ranges: final_stop,
    });
    Some(Snippet { text, stops })
}
pub fn parse(input: &str) -> Snippet {
    if input.len() <= INPUT_LIMIT
        && let Some((nodes, roots)) = syntax(input)
        && let Some(snippet) = expand(&nodes, &roots)
    {
        return snippet;
    }
    Snippet {
        text: input.into(),
        stops: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_mirrors_stop_before_expanding_past_the_output_limit() {
        let input = format!("${{1:{}}}$1$1", "x".repeat(30_000));
        EXPANSION_STEPS.with(|count| count.set(0));
        let result = parse(&input);
        let steps = EXPANSION_STEPS.with(|count| count.get());
        eprintln!(
            "expansion steps={steps}, output bytes={}",
            result.text.len()
        );
        assert_eq!(
            steps, 8,
            "expansion must stop before finishing the third mirror"
        );
        assert_eq!(result.text, input, "the whole input stays literal");
        assert!(result.stops.is_empty());
    }
    #[test]
    fn empty_defaults_stop_at_the_expansion_work_limit() {
        for (end, expected_steps) in [(8, 1_004), (12, 16_356), (16, WORK_LIMIT + 1)] {
            let input = (1..end)
                .map(|i| format!("${{{i}:${}${}}}", i + 1, i + 1))
                .collect::<String>()
                + &format!("${{{end}:}}");
            EXPANSION_STEPS.with(|count| count.set(0));
            let result = parse(&input);
            let steps = EXPANSION_STEPS.with(|count| count.get());
            eprintln!("last default={end}, expansion steps={steps}");
            assert_eq!(
                steps, expected_steps,
                "expansion must stop at the work limit"
            );
            if end == 16 {
                assert_eq!(
                    result,
                    Snippet {
                        text: input,
                        stops: vec![]
                    }
                );
            } else {
                assert_eq!(result.text, "");
                assert!(!result.stops.is_empty());
            }
        }
    }
    #[test]
    fn amplified_defaults_over_the_output_limit_are_literal_text() {
        let input = (1..20)
            .map(|i| format!("${{{i}:${}${}}}", i + 1, i + 1))
            .collect::<String>()
            + "${20:x}";
        let result = parse(&input);
        assert_eq!(
            result.text.len(),
            input.len(),
            "the whole input stays literal"
        );
        assert_eq!(
            result,
            Snippet {
                text: input,
                stops: vec![]
            }
        );
        let input = format!("${{1:{}}}$1", "ế".repeat(INPUT_LIMIT / 6));
        assert_eq!(parse(&input).text.len(), INPUT_LIMIT - INPUT_LIMIT % 6);
    }
    #[test]
    fn tab_stops_and_placeholders_are_parsed() {
        let result = parse("f(${2:arg}, $1, ${3})$0");
        assert_eq!(result.text, "f(arg, , )");
        assert_eq!(
            result.stops,
            vec![
                Stop {
                    index: 1,
                    ranges: vec![7..7]
                },
                Stop {
                    index: 2,
                    ranges: vec![2..5]
                },
                Stop {
                    index: 3,
                    ranges: vec![9..9]
                },
                Stop {
                    index: 0,
                    ranges: vec![10..10]
                }
            ]
        );
    }
    #[test]
    fn zero_is_last_and_added_when_absent() {
        for input in ["$0${1:a}", "${1:a}"] {
            let result = parse(input);
            assert_eq!(
                result.stops.iter().map(|s| s.index).collect::<Vec<_>>(),
                [1, 0]
            );
            assert!(result.stops[1].ranges.iter().all(Range::is_empty));
        }
        assert_eq!(parse("abc").stops[0].ranges, vec![3..3]);
    }
    #[test]
    fn a_choice_becomes_its_first_option() {
        let result = parse(r"${1|a\,b\|c,d|}");
        assert_eq!(result.text, "a,b|c");
        assert_eq!(result.stops[0].ranges, vec![0..5]);
    }
    #[test]
    fn variables_become_their_default_or_nothing() {
        let result = parse("$NAME:${NAME}:${NAME:default}");
        assert_eq!(result.text, "::default");
        assert_eq!(result.stops.len(), 1);
    }
    #[test]
    fn a_variable_default_may_hold_a_stop() {
        let result = parse("${NAME:${1:value}}");
        assert_eq!(result.text, "value");
        assert_eq!(result.stops[0].ranges, vec![0..5]);
    }
    #[test]
    fn escapes_are_literal() {
        assert_eq!(parse(r"\$1 \} \\").text, "$1 } \\");
    }
    #[test]
    fn a_transformation_makes_the_input_literal() {
        let input = "${1/a/b/}";
        assert_eq!(
            parse(input),
            Snippet {
                text: input.into(),
                stops: vec![]
            }
        );
    }
    #[test]
    fn a_repeated_index_expands_every_mirror_to_its_default() {
        let result = parse("${1:name} = $1");
        assert_eq!(result.text, "name = name");
        assert_eq!(result.stops[0].ranges, vec![0..4, 7..11]);
    }
    #[test]
    fn a_forward_reference_takes_the_later_default() {
        let result = parse("$1 = ${1:name}");
        assert_eq!(result.text, "name = name");
        assert_eq!(result.stops[0].ranges, vec![0..4, 7..11]);
    }
    #[test]
    fn a_conflicting_later_default_is_ignored_with_its_nested_stops() {
        let result = parse("${1:a${2:b}} $1 ${1:wrong${3:dropped}}");
        assert_eq!(result.text, "ab ab ab");
        assert_eq!(
            result.stops.iter().map(|s| s.index).collect::<Vec<_>>(),
            [1, 2, 0]
        );
        assert_eq!(result.stops[1].ranges, vec![1..2]);
        assert_eq!(result.stops[0].ranges, vec![0..2, 3..5, 6..8]);
    }
    #[test]
    fn nested_placeholders_give_an_inner_range_inside_the_outer() {
        let result = parse("${1:outer ${2:inner}}");
        assert_eq!(result.text, "outer inner");
        assert_eq!(result.stops[0].ranges, vec![0..11]);
        assert_eq!(result.stops[1].ranges, vec![6..11]);
    }
    #[test]
    fn an_unclosed_placeholder_is_literal_text() {
        let result = parse("${1:unfinished");
        assert_eq!(result.text, "${1:unfinished");
        assert!(result.stops.is_empty());
    }
    #[test]
    fn seventeen_levels_of_nesting_are_literal_text() {
        // Distinct indices avoid cyclic mirror defaults while testing the grammar limit.
        let allowed =
            (1..=16).map(|i| format!("${{{i}:")).collect::<String>() + "x" + &"}".repeat(16);
        assert_eq!(parse(&allowed).text, "x");
        let input =
            (1..=17).map(|i| format!("${{{i}:")).collect::<String>() + "x" + &"}".repeat(17);
        assert_eq!(
            parse(&input),
            Snippet {
                text: input,
                stops: vec![]
            }
        );
    }
    #[test]
    fn ten_thousand_nested_placeholders_parse_without_overflow() {
        let input = "${1:".repeat(10_000) + &"}".repeat(10_000);
        assert_eq!(
            parse(&input),
            Snippet {
                text: input,
                stops: vec![]
            }
        );
    }
    #[test]
    fn input_over_the_limit_is_literal_text() {
        let input = "a".repeat(INPUT_LIMIT + 1);
        assert_eq!(
            parse(&input),
            Snippet {
                text: input,
                stops: vec![]
            }
        );
        assert_eq!(parse(&"a".repeat(INPUT_LIMIT)).stops.len(), 1);
    }
    #[test]
    fn ranges_land_on_character_boundaries() {
        let result = parse("${1:tiếng} $1");
        assert_eq!(result.text, "tiếng tiếng");
        for range in result.stops.iter().flat_map(|s| &s.ranges) {
            assert!(result.text.is_char_boundary(range.start));
            assert!(result.text.is_char_boundary(range.end));
        }
    }
}
