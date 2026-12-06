//! Bounded, quote-aware indentation for Python edits.
use super::{brackets::SCAN_LIMIT, documents::Indentation, indent};
use std::path::Path;
use tempest_text::{Buffer, Replacement, Selection, SelectionSet, Transaction, replace_each};

pub(crate) fn supports(path: &Path) -> bool {
    tempest_syntax::language_for_path(path).is_some_and(|language| language.id == "python")
}

pub(crate) fn newline(
    buffer: &Buffer,
    selections: &SelectionSet,
    indentation: &Indentation,
) -> Option<Transaction> {
    let unit = indent::newline_unit(indentation);
    let mut adjustments = Vec::with_capacity(selections.selections.len());
    for selection in &selections.selections {
        let range = selection.range();
        let row = buffer.byte_to_line(range.start);
        let start = buffer.line_to_byte(row);
        let replacement = (|| {
            if buffer.line_to_byte(row + 1) - start > SCAN_LIMIT {
                return None;
            }
            let prefix = buffer.slice(start..range.start).ok()?.to_string();
            let code = line_code(&prefix)?;
            let leading = indent::leading(buffer, row);
            let text = if code.ends_with(':') {
                format!("\n{leading}{unit}")
            } else if exits_suite(code) && blank_or_comment_suffix(buffer, row, range.end) {
                let shorter = if let Some(shorter) = leading.strip_suffix('\t') {
                    shorter
                } else {
                    let spaces = leading.len() - leading.trim_end_matches(' ').len();
                    &leading[..leading.len() - spaces.min(indentation.size)]
                };
                format!("\n{shorter}")
            } else {
                return None;
            };
            Some(replacement(range, text))
        })();
        adjustments.push(replacement);
    }
    if adjustments.iter().all(Option::is_none) {
        return None;
    }
    let replacements = selections
        .selections
        .iter()
        .zip(adjustments)
        .map(|(&selection, adjustment)| {
            if let Some(adjustment) = adjustment {
                return Some(adjustment);
            }
            // Reuse the generic delimiter behavior for each other caret.
            let single = SelectionSet {
                selections: vec![selection],
            };
            let generic = indent::newline(buffer, &single, indentation)?;
            let change = generic.changes.first()?;
            let caret = generic.selections_after.selections[0].head - change.range.start;
            Some(Replacement {
                range: change.range.clone(),
                text: change.text().to_owned(),
                selection_in_text: Selection::caret(caret),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    replace_each(buffer, selections, &replacements).ok()
}

pub(crate) fn colon(
    buffer: &Buffer,
    selections: &SelectionSet,
    indentation: &Indentation,
) -> Option<Transaction> {
    let mut adjusted = false;
    let replacements: Vec<_> = selections
        .selections
        .iter()
        .map(|selection| {
            let range = selection.range();
            let aligned = selection
                .is_empty()
                .then(|| align_clause(buffer, selection.head, indentation.tab_width.max(1)))
                .flatten();
            if let Some(aligned) = aligned
                && !selections.selections.iter().any(|other| {
                    other != selection
                        && other.range().start <= aligned.range.end
                        && other.range().end >= aligned.range.start
                })
            {
                adjusted = true;
                return aligned;
            }
            replacement(range, ":".to_owned())
        })
        .collect();
    adjusted
        .then(|| replace_each(buffer, selections, &replacements).ok())
        .flatten()
}

fn replacement(range: std::ops::Range<usize>, text: String) -> Replacement {
    let selection_in_text = Selection::caret(text.len());
    Replacement {
        range,
        text,
        selection_in_text,
    }
}

fn align_clause(buffer: &Buffer, caret: usize, tab_width: usize) -> Option<Replacement> {
    let row = buffer.byte_to_line(caret);
    let start = buffer.line_to_byte(row);
    if buffer.line_to_byte(row + 1) - start > SCAN_LIMIT
        || !blank_or_comment_suffix(buffer, row, caret)
    {
        return None;
    }
    let prefix = buffer.slice(start..caret).ok()?.to_string();
    let code = line_code(&prefix)?;
    if code != prefix.trim() || code.ends_with(':') {
        return None;
    }
    let (word, tail) = first_word(code);
    let header_matches: fn(&str) -> bool = match word {
        "elif" if !tail.trim().is_empty() => |header| matches!(header, "if" | "elif"),
        "else" if tail.trim().is_empty() => {
            |header| matches!(header, "if" | "elif" | "for" | "while" | "try" | "except")
        }
        "except" => |header| matches!(header, "try" | "except"),
        "finally" if tail.trim().is_empty() => |header| matches!(header, "try" | "except"),
        _ => return None,
    };
    let indent = indent_prefix(&prefix);
    let width = columns(indent, tab_width);
    let mut ceiling = width;
    let limit = caret.saturating_sub(SCAN_LIMIT);
    for preceding in (0..row).rev() {
        let line_start = buffer.line_to_byte(preceding);
        if line_start < limit {
            break;
        }
        let line = buffer.line(preceding)?.to_string();
        let Some(code) = line_code(&line).filter(|code| !code.is_empty()) else {
            continue;
        };
        let header_indent = indent_prefix(&line);
        let header_width = columns(header_indent, tab_width);
        if header_width > ceiling {
            continue;
        }
        let (keyword, tail) = first_word(code);
        let keyword = if keyword == "async" {
            first_word(tail.trim_start()).0
        } else {
            keyword
        };
        if code.ends_with(':') && header_matches(keyword) {
            return (header_width < width).then(|| {
                replacement(
                    start..caret,
                    format!("{header_indent}{}:", &prefix[indent.len()..]),
                )
            });
        }
        ceiling = header_width;
    }
    None
}

fn indent_prefix(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn columns(indent: &str, tab_width: usize) -> usize {
    indent.bytes().fold(0, |width, byte| {
        width
            + if byte == b'\t' {
                tab_width - width % tab_width
            } else {
                1
            }
    })
}

fn blank_or_comment_suffix(buffer: &Buffer, row: usize, start: usize) -> bool {
    let end = buffer.line_to_byte(row + 1);
    start <= end
        && end - start <= SCAN_LIMIT
        && buffer.slice(start..end).is_ok_and(|suffix| {
            let suffix = suffix.to_string();
            let suffix = suffix.trim();
            suffix.is_empty() || suffix.starts_with('#')
        })
}

fn first_word(code: &str) -> (&str, &str) {
    code.split_at(
        code.find(|ch: char| !(ch == '_' || ch.is_alphanumeric()))
            .unwrap_or(code.len()),
    )
}

fn exits_suite(code: &str) -> bool {
    let (keyword, rest) = first_word(code);
    match keyword {
        "return" | "raise" => {
            let expr = rest.trim();
            expr.ends_with("...")
                || !expr.ends_with([
                    '\\', '+', '-', '*', '/', '%', '&', '|', '^', '=', '<', '>', '.', '@', '~',
                ])
        }
        "pass" | "break" | "continue" => rest.trim().is_empty(),
        _ => false,
    }
}

fn line_code(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut quote = None;
    let mut brackets = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if let Some((kind, width)) = quote {
            if byte == b'\\' {
                cursor += 2;
                continue;
            }
            if byte == kind
                && bytes
                    .get(cursor..cursor + width)
                    .is_some_and(|tail| tail.iter().all(|&b| b == kind))
            {
                quote = None;
                cursor += width;
                continue;
            }
        } else {
            match byte {
                b'#' => break,
                b'\'' | b'"' => {
                    let width = if bytes.get(cursor + 1..cursor + 3) == Some(&[byte, byte]) {
                        3
                    } else {
                        1
                    };
                    quote = Some((byte, width));
                    cursor += width;
                    continue;
                }
                b'(' => brackets.push(b')'),
                b'[' => brackets.push(b']'),
                b'{' => brackets.push(b'}'),
                b')' | b']' | b'}' => {
                    if brackets.pop().is_some_and(|close| close != byte) {
                        return None;
                    }
                }
                _ => {}
            }
        }
        cursor += 1;
    }
    (quote.is_none() && brackets.is_empty()).then(|| line[..cursor].trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACES: Indentation = Indentation {
        size: 4,
        tab_width: 4,
        insert_spaces: true,
    };
    const TABS: Indentation = Indentation {
        size: 4,
        tab_width: 4,
        insert_spaces: false,
    };

    fn edit(input: &str, indentation: &Indentation, typed_colon: bool) -> String {
        let mut source = String::new();
        let mut carets = Vec::new();
        for part in input.split_inclusive('|') {
            if let Some(text) = part.strip_suffix('|') {
                source.push_str(text);
                carets.push(Selection::caret(source.len()));
            } else {
                source.push_str(part);
            }
        }
        let mut buffer = Buffer::new(&source);
        let mut selections = SelectionSet { selections: carets };
        let tx = if typed_colon {
            colon(&buffer, &selections, indentation).or_else(|| {
                let replacements = selections
                    .selections
                    .iter()
                    .map(|s| replacement(s.range(), ":".into()))
                    .collect::<Vec<_>>();
                replace_each(&buffer, &selections, &replacements).ok()
            })
        } else {
            newline(&buffer, &selections, indentation)
                .or_else(|| indent::newline(&buffer, &selections, indentation))
        }
        .unwrap();
        tx.apply(&mut buffer, &mut selections).unwrap();
        let mut output = buffer.serialize();
        for (_, caret) in selections
            .in_document_order()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            output.insert(caret.head, '|');
        }
        output
    }

    #[test]
    fn enter_after_a_colon_adds_one_unit() {
        assert_eq!(edit("def f():|", &SPACES, false), "def f():\n    |");
        assert_eq!(
            edit("def f(\n    arg\n):|", &SPACES, false),
            "def f(\n    arg\n):\n    |"
        );
        assert_eq!(
            edit("    if item == '#': # check|", &SPACES, false),
            "    if item == '#': # check\n        |"
        );
    }

    #[test]
    fn a_colon_inside_a_string_or_comment_does_not_indent() {
        for input in [
            "    text = 'a:'",
            "    text = \"a\\\":#",
            "    # comment:",
            "    note = '''text:'''",
        ] {
            assert_eq!(
                edit(&format!("{input}|"), &SPACES, false),
                format!("{input}\n    |")
            );
        }
    }

    #[test]
    fn an_open_bracket_keeps_the_bracket_rule() {
        assert_eq!(
            edit("    items = {|}", &SPACES, false),
            "    items = {\n        |\n    }"
        );
        assert_eq!(
            edit("    things = {item:|", &SPACES, false),
            "    things = {item:\n    |"
        );
        assert_eq!(
            edit("    return call(|)", &SPACES, false),
            "    return call(\n        |\n    )"
        );
    }

    #[test]
    fn enter_after_return_pass_raise_break_continue_dedents() {
        for line in [
            "return thing",
            "pass",
            "raise Error(':') # comment",
            "break",
            "continue",
        ] {
            assert_eq!(
                edit(&format!("        {line}|"), &SPACES, false),
                format!("        {line}\n    |")
            );
        }
        assert_eq!(
            edit("    return| result", &SPACES, false),
            "    return\n    | result"
        );
        assert_eq!(
            edit("    return result +|", &SPACES, false),
            "    return result +\n    |"
        );
    }

    #[test]
    fn dedent_never_goes_below_zero() {
        assert_eq!(edit("return x|", &SPACES, false), "return x\n|");
        assert_eq!(edit("  pass|", &SPACES, false), "  pass\n|");
    }

    #[test]
    fn typing_a_colon_dedents_else_elif_except_finally_to_their_header() {
        for (header, clause) in [
            ("if x:", "else"),
            ("if x:", "elif y == '#'"),
            ("async for x in xs:", "else"),
            ("try:", "except* OSError"),
            ("try:", "finally"),
        ] {
            let input = format!("    {header}\n        run()\n        {clause}|");
            assert_eq!(
                edit(&input, &SPACES, true),
                format!("    {header}\n        run()\n    {clause}:|")
            );
        }
        assert_eq!(
            edit("if x:\n    else # prose|", &SPACES, true),
            "if x:\n    else # prose:|"
        );
    }

    #[test]
    fn an_else_already_at_header_level_is_left_alone() {
        let input = "if x:\n    if y:\n        run()\n    else|";
        assert_eq!(
            edit(input, &SPACES, true),
            "if x:\n    if y:\n        run()\n    else:|"
        );
    }

    #[test]
    fn tabs_and_spaces_follow_the_document_setting() {
        assert_eq!(edit("\tif x:|", &TABS, false), "\tif x:\n\t\t|");
        assert_eq!(edit("\t\tcontinue|", &TABS, false), "\t\tcontinue\n\t|");
        assert_eq!(
            edit("\ttry:\n\t\twork()\n\t\tfinally|", &TABS, true),
            "\ttry:\n\t\twork()\n\tfinally:|"
        );
    }

    #[test]
    fn each_caret_gets_its_own_rule() {
        assert_eq!(
            edit("def f():|\n    values = [|]\n    return 0|", &SPACES, false),
            "def f():\n    |\n    values = [\n        |\n    ]\n    return 0\n|"
        );
        assert_eq!(
            edit("if x:\n    else|\n    value|", &SPACES, true),
            "if x:\nelse:|\n    value:|"
        );
    }

    #[test]
    fn a_clause_never_searches_beyond_the_byte_budget() {
        let padding = "é".repeat(SCAN_LIMIT / 2);
        let input = format!("if x:\n    # {padding}\n    else|");
        assert_eq!(
            edit(&input, &SPACES, true),
            format!("if x:\n    # {padding}\n    else:|")
        );
    }
}
