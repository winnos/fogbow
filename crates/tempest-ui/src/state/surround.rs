//! Applicability and one-transaction edits for Surround With.
use std::ops::Range;

use tempest_syntax::{TreeSnapshot, surround as syntax};
use tempest_text::{Buffer, Change, Selection, SelectionSet, Transaction};

use super::{documents::Indentation, popup::Item};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrapper {
    If,
    IfElse,
    TryCatch,
    TryFinally,
    For,
    Block,
    Parens,
    Template,
    Region,
    Jsx,
}

impl Wrapper {
    pub const ALL: [Self; 10] = [
        Self::If,
        Self::IfElse,
        Self::TryCatch,
        Self::TryFinally,
        Self::For,
        Self::Block,
        Self::Parens,
        Self::Template,
        Self::Region,
        Self::Jsx,
    ];

    const TITLES: [&str; 10] = [
        "if",
        "if / else",
        "try / catch",
        "try / finally",
        "for",
        "Block { }",
        "Parentheses ( )",
        "Template literal",
        "Region",
        "JSX element",
    ];

    pub fn digit(index: usize) -> Option<char> {
        "1234567890".chars().nth(index)
    }
}

struct Site {
    range: Range<usize>,
    primary: bool,
}

pub struct Targets {
    lines: Vec<Site>,
    blocks_ok: bool,
    region_ok: bool,
    expressions: Vec<Site>,
    jsx: Option<Vec<Site>>,
}

impl Targets {
    pub fn new(
        buffer: &Buffer,
        selections: &SelectionSet,
        tree: &TreeSnapshot,
        is_jsx_file: bool,
    ) -> Self {
        let mut lines: Vec<Site> = Vec::new();
        let mut expressions = Vec::new();
        let mut jsx = Vec::new();
        let mut lines_outside_markup = true;
        for (index, selection) in selections.in_document_order() {
            let primary = index == 0;
            let range = selection.range();
            let line = whole_lines(buffer, &range);
            if let Some(previous) = lines.last_mut()
                && line.start <= previous.range.end
            {
                previous.range.end = previous.range.end.max(line.end);
                previous.primary |= primary;
            } else {
                lines.push(Site {
                    range: line.clone(),
                    primary,
                });
            }
            let expression_position = syntax::expression_position(tree, range.clone());
            lines_outside_markup &= expression_position;
            if syntax::complete_expression(tree, range.clone()) {
                expressions.push(Site {
                    range: range.clone(),
                    primary,
                });
            }
            if is_jsx_file {
                let range = if range.is_empty() {
                    trimmed(buffer, &line)
                } else {
                    range
                };
                if syntax::jsx_wrappable(tree, range.clone()) {
                    jsx.push(Site { range, primary });
                }
            }
        }
        let blocks_ok = lines_outside_markup
            && !lines.is_empty()
            && lines
                .iter()
                .all(|site| syntax::statements(tree, trimmed(buffer, &site.range), true));
        let region_ok = blocks_ok
            || (lines_outside_markup
                && !lines.is_empty()
                && lines
                    .iter()
                    .all(|site| syntax::statements(tree, trimmed(buffer, &site.range), false)));
        if expressions.len() != selections.selections.len() {
            expressions.clear();
        }
        if jsx.len() != selections.selections.len() {
            jsx.clear();
        } else {
            // Two carets on the same JSX line share the same tag pair.
            jsx.sort_by_key(|site| (site.range.start, site.range.end));
            let mut unique: Vec<Site> = Vec::with_capacity(jsx.len());
            for site in jsx {
                if let Some(previous) = unique.last_mut()
                    && previous.range.end > site.range.start
                {
                    if previous.range != site.range {
                        unique.clear();
                        break;
                    }
                    previous.primary |= site.primary;
                } else {
                    unique.push(site);
                }
            }
            jsx = unique;
            if jsx.len() * 2 > SelectionSet::MAX {
                jsx.clear();
            }
        }
        Self {
            lines,
            blocks_ok,
            region_ok,
            expressions,
            jsx: is_jsx_file.then_some(jsx),
        }
    }

    pub fn rows(&self) -> Vec<Item> {
        Wrapper::ALL
            .into_iter()
            .zip(Wrapper::TITLES)
            .filter(|(wrapper, _)| *wrapper != Wrapper::Jsx || self.jsx.is_some())
            .map(|(wrapper, title)| {
                let enabled = !self.sites(wrapper).is_empty();
                let text = if !enabled && matches!(wrapper, Wrapper::Parens | Wrapper::Template) {
                    format!("{title} · Select a complete expression")
                } else {
                    title.into()
                };
                Item { text, enabled }
            })
            .collect()
    }

    fn sites(&self, wrapper: Wrapper) -> &[Site] {
        match wrapper {
            Wrapper::Parens | Wrapper::Template => &self.expressions,
            Wrapper::Jsx => self.jsx.as_deref().unwrap_or_default(),
            Wrapper::Region if self.region_ok => &self.lines,
            Wrapper::If
            | Wrapper::IfElse
            | Wrapper::TryCatch
            | Wrapper::TryFinally
            | Wrapper::For
            | Wrapper::Block
                if self.blocks_ok =>
            {
                &self.lines
            }
            _ => &[],
        }
    }
}

// A selection ending at the next line's start does not include that line.
// Keep the last LF outside the replacement, including at the end of a CRLF file.
fn whole_lines(buffer: &Buffer, range: &Range<usize>) -> Range<usize> {
    let first = buffer.line_to_byte(buffer.byte_to_line(range.start));
    let last = buffer.byte_to_line(range.end - usize::from(!range.is_empty()));
    let line = buffer.line(last).unwrap().to_string();
    first..buffer.line_to_byte(last) + line.strip_suffix('\n').unwrap_or(&line).len()
}

fn trimmed(buffer: &Buffer, range: &Range<usize>) -> Range<usize> {
    let text = buffer.slice(range.clone()).unwrap().to_string();
    let head = range.start + text.len() - text.trim_start().len();
    head..head + text.trim().len()
}

pub struct SurroundPlan {
    pub transaction: Transaction,
    pub stops: Vec<Vec<Range<usize>>>,
}

pub fn plan(
    buffer: &Buffer,
    selections: &SelectionSet,
    tree: &TreeSnapshot,
    targets: &Targets,
    wrapper: Wrapper,
    indent: Indentation,
) -> Option<SurroundPlan> {
    let sites = targets.sites(wrapper);
    if sites.is_empty() {
        return None;
    }
    let unit = if indent.insert_spaces {
        " ".repeat(indent.size)
    } else {
        "\t".into()
    };
    let mut changes = Vec::with_capacity(sites.len());
    let (mut old_cursor, mut new_cursor) = (0, 0);
    let (mut first, mut last) = (Vec::new(), Vec::new());
    for site in sites {
        let source = buffer.slice(site.range.clone()).ok()?.to_string();
        let start = new_cursor + (site.range.start - old_cursor);
        let wrapped = wrap(&source, site.range.start, wrapper, &unit, tree);
        for range in wrapped.first {
            first.push((site.primary, start + range.start..start + range.end));
        }
        last.push((site.primary, start + wrapped.last..start + wrapped.last));
        old_cursor = site.range.end;
        new_cursor = start + wrapped.text.len();
        changes.push(Change::new(site.range.clone(), wrapped.text));
    }
    let mut stops: Vec<Vec<_>> = [first, last]
        .into_iter()
        .filter(|ranges| !ranges.is_empty())
        .map(|mut ranges| {
            ranges.sort_by_key(|(primary, _)| !primary);
            ranges.into_iter().map(|(_, range)| range).collect()
        })
        .collect();
    let mut after = SelectionSet {
        selections: stops[0]
            .iter()
            .map(|range| Selection {
                anchor: range.start,
                head: range.end,
            })
            .collect(),
    };
    after.normalize();
    if stops.len() == 1 {
        stops.clear();
    }
    Some(SurroundPlan {
        transaction: Transaction::new(changes, selections.clone(), after),
        stops,
    })
}

#[derive(Default)]
struct Wrapped {
    text: String,
    first: Vec<Range<usize>>,
    last: usize,
}

impl Wrapped {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn stop(&mut self, text: &str) {
        let start = self.text.len();
        self.push(text);
        self.first.push(start..self.text.len());
    }
}

fn wrap(source: &str, byte: usize, wrapper: Wrapper, unit: &str, tree: &TreeSnapshot) -> Wrapped {
    let mut out = Wrapped::default();
    match wrapper {
        Wrapper::Parens => {
            out.push("(");
            out.push(source);
            out.push(")");
        }
        Wrapper::Template => {
            out.push("`${");
            out.push(source);
            out.push("}`");
        }
        Wrapper::Jsx => {
            out.push("<");
            out.stop("div");
            out.push(">");
            out.push(source);
            out.push("</");
            out.stop("div");
            out.push(">");
        }
        _ => {
            let first = source.lines().find(|line| !line.trim().is_empty()).unwrap();
            let indent = &first[..first.len() - first.trim_start_matches([' ', '\t']).len()];
            out.push(indent);
            match wrapper {
                Wrapper::Region => {
                    out.push("//#region ");
                    out.stop("description");
                    out.push("\n");
                    out.push(source);
                    out.push("\n");
                    out.push(indent);
                    out.push("//#endregion");
                }
                _ => {
                    match wrapper {
                        Wrapper::If | Wrapper::IfElse | Wrapper::For => {
                            out.push(if wrapper == Wrapper::For {
                                "for ("
                            } else {
                                "if ("
                            });
                            out.stop("");
                            out.push(") ");
                        }
                        Wrapper::TryCatch | Wrapper::TryFinally => out.push("try "),
                        _ => {}
                    }
                    out.push("{\n");
                    let mut line_byte = byte;
                    for line in source.split_inclusive('\n') {
                        if !line.trim().is_empty() && syntax::can_indent_line(tree, line_byte) {
                            let content = line.trim_start_matches([' ', '\t']);
                            out.push(&line[..line.len() - content.len()]);
                            out.push(unit);
                            out.push(content);
                        } else {
                            out.push(line);
                        }
                        line_byte += line.len();
                    }
                    out.push("\n");
                    out.push(indent);
                    out.push("}");
                    match wrapper {
                        Wrapper::IfElse => out.push(" else"),
                        Wrapper::TryCatch => {
                            out.push(" catch (");
                            out.stop("error");
                            out.push(")");
                        }
                        Wrapper::TryFinally => out.push(" finally"),
                        _ => {}
                    }
                    if matches!(
                        wrapper,
                        Wrapper::IfElse | Wrapper::TryCatch | Wrapper::TryFinally
                    ) {
                        out.push(" {\n");
                        out.push(indent);
                        out.push(unit);
                        out.last = out.text.len();
                        out.push("\n");
                        out.push(indent);
                        out.push("}");
                        return out;
                    }
                }
            }
        }
    }
    out.last = out.text.len();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_syntax::{SyntaxState, language_for_path};

    fn selection(source: &str, text: &str) -> Selection {
        let start = source.find(text).unwrap();
        Selection {
            anchor: start,
            head: start + text.len(),
        }
    }

    fn indentation(size: usize, insert_spaces: bool) -> Indentation {
        Indentation {
            size,
            tab_width: size,
            insert_spaces,
        }
    }

    fn build(
        source: &str,
        selected: Vec<Selection>,
        wrapper: Wrapper,
        indent: Indentation,
        jsx: bool,
    ) -> (String, SurroundPlan) {
        let mut buffer = Buffer::new(source);
        let mut selections = SelectionSet {
            selections: selected,
        };
        let language = language_for_path(if jsx { "fixture.tsx" } else { "fixture.ts" }).unwrap();
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        let targets = Targets::new(&buffer, &selections, &tree, jsx);
        let plan = plan(&buffer, &selections, &tree, &targets, wrapper, indent).unwrap();
        plan.transaction
            .apply(&mut buffer, &mut selections)
            .unwrap();
        (buffer.serialize(), plan)
    }

    macro_rules! wrapper {
        ($test:ident, $wrapper:ident, $source:literal, $selection:literal, $expected:literal, $active:expr) => {
            #[test]
            fn $test() {
                let (text, plan) = build(
                    $source,
                    vec![selection($source, $selection)],
                    Wrapper::$wrapper,
                    indentation(2, true),
                    stringify!($wrapper) == "Jsx",
                );
                assert_eq!(text, $expected);
                let active = plan
                    .transaction
                    .selections_after
                    .selections
                    .iter()
                    .map(|selection| &text[selection.range()])
                    .collect::<Vec<_>>();
                assert_eq!(active, $active);
            }
        };
    }

    wrapper!(
        if_wraps_a_statement,
        If,
        "read();",
        "read",
        "if () {\n  read();\n}",
        [""]
    );
    wrapper!(
        if_else_adds_a_final_body_stop,
        IfElse,
        "read();",
        "read",
        "if () {\n  read();\n} else {\n  \n}",
        [""]
    );
    wrapper!(
        try_catch_selects_error,
        TryCatch,
        "read();",
        "read",
        "try {\n  read();\n} catch (error) {\n  \n}",
        ["error"]
    );
    wrapper!(
        try_finally_places_the_caret_in_the_finally_body,
        TryFinally,
        "read();",
        "read",
        "try {\n  read();\n} finally {\n  \n}",
        [""]
    );
    wrapper!(
        for_leaves_a_header_stop,
        For,
        "read();",
        "read",
        "for () {\n  read();\n}",
        [""]
    );
    wrapper!(
        block_wraps_a_statement,
        Block,
        "read();",
        "read",
        "{\n  read();\n}",
        [""]
    );
    wrapper!(
        parens_wrap_only_the_selection,
        Parens,
        "read(value);",
        "value",
        "read((value));",
        [""]
    );
    wrapper!(
        template_interpolates_the_exact_selection,
        Template,
        "read(value);",
        "value",
        "read(`${value}`);",
        [""]
    );
    wrapper!(
        region_selects_the_description,
        Region,
        "read();",
        "read",
        "//#region description\nread();\n//#endregion",
        ["description"]
    );
    wrapper!(
        jsx_selects_both_tag_names,
        Jsx,
        "const view = <section />;",
        "<section />",
        "const view = <div><section /></div>;",
        ["div", "div"]
    );

    #[test]
    fn block_reindents_each_line_with_tabs_or_two_spaces() {
        for (unit, style) in [("\t", indentation(4, false)), ("  ", indentation(2, true))] {
            let source = format!("function read() {{\n{unit}first();\n\n{unit}second();\n}}\n");
            let selected = selection(&source, &format!("first();\n\n{unit}second"));
            let (text, _) = build(&source, vec![selected], Wrapper::Block, style, false);
            assert_eq!(
                text,
                format!(
                    "function read() {{\n{unit}{{\n{unit}{unit}first();\n\n{unit}{unit}second();\n{unit}}}\n}}\n"
                )
            );
        }
    }

    #[test]
    fn content_inside_multiline_literals_keeps_its_indentation() {
        let source = "const value = `line one\n keep this space\n`;\n";
        let (text, _) = build(
            source,
            vec![selection(source, source)],
            Wrapper::Block,
            indentation(2, true),
            false,
        );
        assert_eq!(
            text,
            "{\n  const value = `line one\n keep this space\n`;\n}\n"
        );
    }

    #[test]
    fn three_sites_share_the_catch_stop_and_keep_the_primary_site() {
        let source = "first();\nsecond();\nthird();\n";
        let selected = ["third", "first", "second"]
            .map(|word| selection(source, word))
            .to_vec();
        let (text, plan) = build(
            source,
            selected,
            Wrapper::TryCatch,
            indentation(2, true),
            false,
        );
        assert_eq!(plan.transaction.changes.len(), 3);
        assert_eq!(plan.stops.len(), 2);
        assert_eq!(
            plan.stops[0]
                .iter()
                .map(|range| &text[range.clone()])
                .collect::<Vec<_>>(),
            ["error"; 3]
        );
        assert!(plan.stops[0][0].start > plan.stops[0][2].start);
        assert!(
            super::super::snippet::SnippetSession::start(
                plan.stops,
                &plan.transaction.selections_after
            )
            .is_some()
        );
    }

    #[test]
    fn two_carets_on_one_line_wrap_the_line_once() {
        let (text, plan) = build(
            "process(value);\n",
            vec![Selection::caret(8), Selection::caret(1)],
            Wrapper::If,
            indentation(2, true),
            false,
        );
        assert_eq!(text, "if () {\n  process(value);\n}\n");
        assert_eq!(plan.transaction.changes.len(), 1);
        assert_eq!(plan.stops[0].len(), 1);
    }

    fn rows(source: &str, selection: Selection, jsx: bool) -> Vec<Item> {
        let buffer = Buffer::new(source);
        let language = language_for_path(if jsx { "fixture.tsx" } else { "fixture.ts" }).unwrap();
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        Targets::new(
            &buffer,
            &SelectionSet {
                selections: vec![selection],
            },
            &tree,
            jsx,
        )
        .rows()
    }

    #[test]
    fn expression_wrappers_require_a_complete_value_expression() {
        for (source, selected) in [
            ("const amount = 1;", "amount"),
            ("const { amount } = data;", "amount"),
            ("function amount() {}", "amount"),
            ("function f(amount: number) {}", "amount"),
            ("const result: typeof settings.amount = 0;", "settings"),
            ("consume(amount);", "mount"),
            ("consume('amount');", "amount"),
        ] {
            let items = rows(source, selection(source, selected), false);
            assert!(!items[6].enabled && !items[7].enabled, "{source}");
            assert!(items[0].enabled, "{source}");
        }
        let source = "consume(amount);";
        let items = rows(source, selection(source, "amount"), false);
        assert!(items[6].enabled && items[7].enabled);
    }

    #[test]
    fn empty_selection_disables_expression_wrappers_without_hiding_them() {
        let items = rows("read(value);", Selection::caret(5), false);
        assert!(items[0].enabled);
        assert!(!items[6].enabled && !items[7].enabled);
        assert_eq!(items.len(), 9);
    }

    #[test]
    fn jsx_child_selection_offers_only_the_jsx_wrapper_even_on_a_full_statement_line() {
        let source = "const view = <section>content</section>;";
        let items = rows(source, selection(source, "content"), true);
        assert!(items[..9].iter().all(|item| !item.enabled));
        assert!(items[9].enabled);
    }

    #[test]
    fn line_inside_a_multiline_call_disables_all_statement_wrappers() {
        let source = "read(\n  value,\n  next\n);";
        let items = rows(source, selection(source, "value"), false);
        for index in [0, 1, 2, 3, 4, 5, 8] {
            assert!(!items[index].enabled);
        }
        assert!(items[6].enabled && items[7].enabled);
    }
}
