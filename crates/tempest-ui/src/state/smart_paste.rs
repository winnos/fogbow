//! Indent pasted text relative to its landing position.
use super::{documents::Indentation, indent};
use std::{borrow::Cow, cell::Cell, ops::Range};
use tempest_text::Buffer;

pub(crate) const MAX_INDENT_GROWTH: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landing {
    pub at: usize,
    pub linewise: bool,
}

pub struct PasteAdjustment<'a> {
    pub(crate) text: Cow<'a, str>,
    pub(crate) blank_indent: Option<Range<usize>>,
}

pub fn adjust<'a>(
    buffer: &Buffer,
    landing: Landing,
    text: &'a str,
    style: &Indentation,
    max_growth: usize,
) -> PasteAdjustment<'a> {
    adjust_with_search(
        buffer,
        landing,
        text,
        style,
        max_growth,
        &BlankLineSearch::default(),
    )
}

pub(crate) fn adjust_with_search<'a>(
    buffer: &Buffer,
    landing: Landing,
    text: &'a str,
    style: &Indentation,
    max_growth: usize,
    blank_search: &BlankLineSearch,
) -> PasteAdjustment<'a> {
    let unchanged = || PasteAdjustment {
        text: Cow::Borrowed(text),
        blank_indent: None,
    };
    if !landing.linewise && !text.contains('\n') {
        return unchanged();
    }

    let tab_width = style.tab_width.max(1);
    let lines = text.split_terminator('\n');
    let source_lines = || {
        lines
            .clone()
            .map(|line| (line, leading_indent(line.bytes(), tab_width)))
    };
    // A selection can start after the first line's indentation.
    let reference = source_lines()
        .enumerate()
        .filter(|&(index, (line, indent))| {
            !line[indent.bytes..].chars().all(char::is_whitespace)
                && (index > 0 || landing.linewise || indent.bytes > 0)
        })
        .map(|(_, (_, indent))| indent.columns)
        .min();

    let row = buffer.byte_to_line(landing.at);
    let row_start = buffer.line_to_byte(row);
    let offset = landing.at - row_start;
    let mut indent = Indent::default();
    let mut caret_column = 0;
    let mut blank = true;
    if let Some(line) = buffer.line(row) {
        for byte in line.chunks().flat_map(str::bytes) {
            if !indent.advance(byte, tab_width) {
                blank = byte == b'\n';
                break;
            }
            if indent.bytes == offset {
                caret_column = indent.columns;
            }
        }
    }
    let blank_indent = (blank && !landing.linewise).then_some(row_start..row_start + indent.bytes);
    if reference.is_none() && blank_indent.is_none() {
        return unchanged();
    }
    let reference = reference.unwrap_or(0);
    let in_indent = offset <= indent.bytes;
    let target = if blank {
        blank_search
            .indent_at(buffer, row, style, tab_width)
            .unwrap_or(indent.columns)
    } else if !landing.linewise && in_indent {
        caret_column
    } else {
        indent.columns
    };
    let insert_spaces = if indent.bytes == 0 {
        style.insert_spaces
    } else {
        !indent.has_tab
    };
    let trailing_newline = text.ends_with('\n');
    // A replacement can carry the landing indentation onto its final line.
    let trailing_indent = if trailing_newline && !landing.linewise && in_indent && !blank {
        target
    } else {
        0
    };

    let first_line_indent = if blank { target } else { 0 };
    let shifted_lines = || {
        source_lines().enumerate().map(|(index, (line, indent))| {
            let columns = if line[indent.bytes..].chars().all(char::is_whitespace) {
                None
            } else if landing.linewise || index > 0 {
                Some(target.saturating_add(indent.columns - reference))
            } else if in_indent {
                Some(first_line_indent.saturating_add(indent.columns.saturating_sub(reference)))
            } else {
                None
            };
            (line, indent, columns)
        })
    };
    // A zero shift should preserve even mixed source whitespace byte for byte.
    if trailing_indent == 0
        && shifted_lines().all(|(_, indent, columns)| columns.is_none_or(|n| n == indent.columns))
    {
        return PasteAdjustment {
            text: Cow::Borrowed(text),
            blank_indent,
        };
    }

    let indent_bytes = |columns| {
        if insert_spaces {
            columns
        } else {
            columns / tab_width + columns % tab_width
        }
    };
    let limit = text.len().saturating_add(max_growth);
    let projected = shifted_lines().enumerate().try_fold(
        usize::from(trailing_newline).saturating_add(indent_bytes(trailing_indent)),
        |size, (index, (line, indent, columns))| {
            let line_bytes = columns.map_or(line.len(), |columns| {
                indent_bytes(columns).saturating_add(line.len() - indent.bytes)
            });
            let size = size
                .saturating_add(line_bytes)
                .saturating_add(usize::from(index > 0));
            (size <= limit).then_some(size)
        },
    );
    let Some(projected) = projected else {
        return unchanged();
    };
    let mut result = String::with_capacity(projected);
    for (index, (line, indent, columns)) in shifted_lines().enumerate() {
        if index > 0 {
            result.push('\n');
        }
        if let Some(columns) = columns {
            write_indent(&mut result, columns, insert_spaces, tab_width);
            result.push_str(&line[indent.bytes..]);
        } else {
            result.push_str(line);
        }
    }
    if trailing_newline {
        result.push('\n');
        write_indent(&mut result, trailing_indent, insert_spaces, tab_width);
    }
    PasteAdjustment {
        text: Cow::Owned(result),
        blank_indent,
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static BLANK_ROWS_INSPECTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Default)]
pub(crate) struct BlankLineSearch(Cell<Option<(usize, Option<usize>)>>);

impl BlankLineSearch {
    fn indent_at(
        &self,
        buffer: &Buffer,
        row: usize,
        style: &Indentation,
        tab_width: usize,
    ) -> Option<usize> {
        const MAX_BLANK_SCAN_ROWS: usize = 10_000;
        let limit = row.saturating_sub(MAX_BLANK_SCAN_ROWS);
        let previous = self
            .0
            .get()
            .filter(|(row_seen, _)| (limit..=row).contains(row_seen));
        // Paste visits the carets in document order. Only inspect the gap
        // before reusing the result at the previous blank landing.
        let start = previous.map_or(limit, |(row_seen, _)| (row_seen + 1).min(row));
        let preceding = (start..row).rev().find_map(|row| {
            #[cfg(test)]
            BLANK_ROWS_INSPECTED.set(BLANK_ROWS_INSPECTED.get() + 1);
            let line = buffer.line(row)?;
            let last = line
                .chunks()
                .filter_map(|chunk| chunk.trim_end().chars().next_back())
                .last()?;
            let mut indent = leading_indent(line.chunks().flat_map(str::bytes), tab_width);
            if indent::opening_delimiter(Some(last)).is_some() {
                for byte in indent::newline_unit(style).bytes() {
                    indent.advance(byte, tab_width);
                }
            }
            Some(indent.columns)
        });
        let inferred = preceding.or_else(|| {
            previous.map_or_else(|| (limit > 0).then_some(0), |(_, inferred)| inferred)
        });
        self.0.set(Some((row, inferred)));
        inferred
    }
}

#[derive(Clone, Copy, Default)]
struct Indent {
    bytes: usize,
    columns: usize,
    has_tab: bool,
}

impl Indent {
    fn advance(&mut self, byte: u8, tab_width: usize) -> bool {
        match byte {
            b' ' => self.columns += 1,
            b'\t' => {
                self.columns += tab_width - self.columns % tab_width;
                self.has_tab = true;
            }
            _ => return false,
        }
        self.bytes += 1;
        true
    }
}

fn leading_indent(bytes: impl IntoIterator<Item = u8>, tab_width: usize) -> Indent {
    let mut indent = Indent::default();
    for byte in bytes {
        if !indent.advance(byte, tab_width) {
            break;
        }
    }
    indent
}

fn write_indent(output: &mut String, columns: usize, insert_spaces: bool, tab_width: usize) {
    let spaces = if insert_spaces {
        columns
    } else {
        output.extend(std::iter::repeat_n('\t', columns / tab_width));
        columns % tab_width
    };
    output.extend(std::iter::repeat_n(' ', spaces));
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
        insert_spaces: false,
        ..SPACES
    };

    fn paste<'a>(
        line: &str,
        at: usize,
        linewise: bool,
        text: &'a str,
        style: &Indentation,
    ) -> Cow<'a, str> {
        adjust(
            &Buffer::new(line),
            Landing { at, linewise },
            text,
            style,
            MAX_INDENT_GROWTH,
        )
        .text
    }

    fn assert_text(actual: Cow<'_, str>, expected: &str) {
        assert!(
            actual == expected,
            "unexpected paste text ({} bytes, expected {} bytes)",
            actual.len(),
            expected.len()
        );
    }

    #[test]
    fn caret_in_leading_whitespace_shifts_following_lines_to_the_caret_column() {
        assert_text(
            paste("        end", 4, false, "  one\n    two\n  three", &SPACES),
            "one\n      two\n    three",
        );
    }

    #[test]
    fn a_first_line_without_leading_whitespace_is_left_out_of_the_reference() {
        assert_text(
            paste("  end", 2, false, "one\n    two\n      three", &SPACES),
            "one\n  two\n    three",
        );
    }

    #[test]
    fn a_first_line_with_leading_whitespace_counts_toward_the_reference() {
        assert_text(
            paste("    end", 4, false, "  one\n    two", &SPACES),
            "one\n      two",
        );
    }

    #[test]
    fn mid_line_caret_keeps_line_one_and_indents_the_rest_to_the_line_indent() {
        assert_text(
            paste("    end", 6, false, "  one\n  two\n    three", &SPACES),
            "  one\n    two\n      three",
        );
    }

    #[test]
    fn a_blank_landing_line_takes_the_indent_enter_would_add_after_an_opener() {
        let before = "  function f() {\n";
        let doc = format!("{before}\n}}");
        for linewise in [false, true] {
            assert_text(
                paste(&doc, before.len(), linewise, "  one\n    two\n", &SPACES),
                "      one\n        two\n",
            );
        }
    }

    #[test]
    fn a_blank_landing_line_falls_back_to_the_nearest_nonblank_line() {
        let before = "\t\tone();\n\n";
        let doc = format!("{before}\n}}");
        assert_text(
            paste(&doc, before.len(), false, "one\n  two", &TABS),
            "\t\tone\n\t\ttwo",
        );
    }

    #[test]
    fn an_excessive_projected_paste_size_falls_back_to_verbatim_text() {
        let indent = " ".repeat(32 * 1024);
        let line = format!("{indent}end");
        let text = "x\n".repeat(256);
        let result = paste(&line, indent.len(), false, &text, &SPACES);
        assert!(
            matches!(result, Cow::Borrowed(_)),
            "projected paste produced {} bytes from a {}-byte input",
            result.len(),
            text.len()
        );
        assert_text(result, &text);
    }

    #[test]
    fn a_trailing_newline_carries_the_target_indent_only_from_leading_whitespace() {
        let text = "one\n  two\n";
        assert_text(
            paste("    end", 4, false, text, &SPACES),
            "one\n    two\n    ",
        );
        assert_text(paste("    end", 5, false, text, &SPACES), "one\n    two\n");
        assert_text(
            paste("    end", 0, true, text, &SPACES),
            "    one\n      two\n",
        );
    }

    #[test]
    fn blank_and_whitespace_only_lines_are_left_untouched() {
        assert_text(
            paste("    end", 4, false, "one\n \t \n\n\u{a0}\n  two", &SPACES),
            "one\n \t \n\n\u{a0}\n    two",
        );
        assert_text(paste("    end", 4, false, " \n\t\n", &SPACES), " \n\t\n");
    }

    #[test]
    fn single_line_text_is_adjusted_only_when_linewise() {
        assert_text(paste("    end", 4, false, "  one", &SPACES), "  one");
        assert_text(paste("    end", 0, true, "  one", &SPACES), "    one");
    }

    #[test]
    fn a_linewise_payload_takes_the_indent_of_the_line_it_lands_above() {
        assert_text(
            paste("    end", 0, true, "one\n  two\n", &SPACES),
            "    one\n      two\n",
        );
    }

    #[test]
    fn tab_documents_get_tabs_and_a_space_remainder() {
        assert_text(
            paste("end", 0, true, "  one\n       two\n", &TABS),
            "one\n\t two\n",
        );
    }

    #[test]
    fn mixed_tab_and_space_sources_are_measured_at_the_document_tab_width() {
        let style = Indentation {
            tab_width: 8,
            ..SPACES
        };
        assert_text(
            paste("  end", 2, false, " \tone\n         two", &style),
            "one\n   two",
        );
    }

    #[test]
    fn interior_whitespace_is_never_rewritten() {
        assert_text(
            paste("    end", 4, false, "one\t one\n  two \t two  ", &SPACES),
            "one\t one\n    two \t two  ",
        );
    }

    #[test]
    fn unchanged_text_is_returned_borrowed() {
        assert!(
            matches!(
                paste("end", 0, false, "one\ntwo", &SPACES),
                Cow::Borrowed(_)
            ),
            "an unchanged paste should borrow the source text"
        );
    }

    #[test]
    fn a_zero_shift_paste_keeps_the_source_whitespace() {
        let text = "\tone\n \t two\n";
        let result = paste("    end", 0, true, text, &SPACES);
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_text(result, text);
    }

    #[test]
    fn a_tab_indented_landing_line_gets_tabs_even_when_spaces_are_configured() {
        assert_text(
            paste("\t end", 0, true, "  one\n     two\n", &SPACES),
            "\t one\n\t\ttwo\n",
        );
        assert_text(paste("    end", 0, true, "one\n", &TABS), "    one\n");
    }
}
