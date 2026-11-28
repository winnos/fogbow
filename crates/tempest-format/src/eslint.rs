use std::{cell::OnceCell, ffi::OsStr, ops::Range, sync::atomic::AtomicBool, time::Duration};

use serde::Deserialize;
use tempest_text::Buffer;

use crate::{Document, Formatted, TextEdit, Tool, ToolError, process, trimmed_edit};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    pub rule: Option<String>,
    pub fatal: bool,
    /// Edit in LF-normalized byte coordinates, including the original BOM.
    pub fix: Option<TextEdit>,
    pub suggestions: Vec<Suggestion>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Suggestion {
    pub description: String,
    pub fix: TextEdit,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LintReport {
    pub diagnostics: Vec<Diagnostic>,
    pub ignored: bool,
}

#[derive(Debug)]
pub struct Fixed {
    pub formatted: Formatted,
    pub remaining: LintReport,
}

/// Lint on the calling thread. Run on a background executor.
pub fn eslint_lint(document: &Document<'_>, timeout: Duration) -> Result<LintReport, ToolError> {
    eslint_lint_cancellable(document, timeout, &AtomicBool::new(false))
}

/// Lint on the calling thread and stop the subprocess when cancelled.
pub fn eslint_lint_cancellable(
    document: &Document<'_>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<LintReport, ToolError> {
    let output = run_eslint(document, timeout, false, cancelled)?;
    parse_results(&output.stdout, document.text).map(|(report, _)| report)
}

/// Let ESLint fix the supplied snapshot and return one edit and remaining diagnostics.
pub fn eslint_fix(document: &Document<'_>, timeout: Duration) -> Result<Fixed, ToolError> {
    eslint_fix_cancellable(document, timeout, &AtomicBool::new(false))
}

/// Compute fixes on the calling thread and stop the subprocess when cancelled.
pub fn eslint_fix_cancellable(
    document: &Document<'_>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Fixed, ToolError> {
    let output = run_eslint(document, timeout, true, cancelled)?;
    fixed_result(&output.stdout, document.text)
}

fn fixed_result(json: &[u8], original: &str) -> Result<Fixed, ToolError> {
    let (remaining, output) = parse_results(json, original)?;
    let formatted = trimmed_edit(original, output.as_deref().unwrap_or(original));
    Ok(Fixed {
        formatted,
        remaining,
    })
}

fn run_eslint(
    document: &Document<'_>,
    timeout: Duration,
    fix: bool,
    cancelled: &AtomicBool,
) -> Result<process::Output, ToolError> {
    let (tool, path) = document.resolve(Tool::Eslint)?;
    let mut args = vec![
        OsStr::new("--stdin"),
        OsStr::new("--stdin-filename"),
        path.as_os_str(),
        OsStr::new("--format"),
        OsStr::new("json"),
        OsStr::new("--no-warn-ignored"),
    ];
    if fix {
        args.push(OsStr::new("--fix-dry-run"));
    }
    check_output(process::run_cancellable(
        &tool,
        &args,
        document.text.as_bytes(),
        timeout,
        cancelled,
    )?)
}

fn check_output(output: process::Output) -> Result<process::Output, ToolError> {
    match output.code {
        Some(0 | 1) => Ok(output),
        Some(2) if String::from_utf8_lossy(&output.stderr).contains("Invalid option") => {
            Err(ToolError::Unsupported("Unsupported ESLint version".into()))
        }
        _ => Err(output.failure()),
    }
}

#[derive(Deserialize)]
struct ResultFile {
    messages: Vec<Message>,
    output: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Message {
    severity: u8,
    message: String,
    rule_id: Option<String>,
    #[serde(default)]
    fatal: bool,
    line: Option<usize>,
    column: Option<usize>,
    end_line: Option<usize>,
    end_column: Option<usize>,
    fix: Option<Fix>,
    #[serde(default)]
    suggestions: Vec<SuggestedFix>,
}

#[derive(Debug, Deserialize)]
struct Fix {
    range: [i64; 2],
    text: String,
}

#[derive(Debug, Deserialize)]
struct SuggestedFix {
    desc: String,
    fix: Fix,
}

pub(crate) fn parse_results(
    json: &[u8],
    text: &str,
) -> Result<(LintReport, Option<String>), ToolError> {
    let results: Vec<ResultFile> =
        serde_json::from_slice(json).map_err(|error| ToolError::Output(error.to_string()))?;
    let Some(result) = results.into_iter().next() else {
        return Ok((
            LintReport {
                ignored: true,
                ..LintReport::default()
            },
            None,
        ));
    };
    let report = lint_report(result.messages, result.output.as_deref().unwrap_or(text))?;
    Ok((report, result.output))
}

pub(crate) fn lint_report(messages: Vec<Message>, text: &str) -> Result<LintReport, ToolError> {
    let lines = eslint_lines(text);
    let offsets = OnceCell::new();
    let edit = |fix| offsets.get_or_init(|| FixOffsets::new(text)).edit(fix);
    let diagnostics = messages
        .into_iter()
        .map(|message| {
            let severity = match message.severity {
                1 => Severity::Warning,
                2 => Severity::Error,
                other => {
                    return Err(ToolError::Output(format!(
                        "Unexpected ESLint severity {other}"
                    )));
                }
            };
            let start = position(
                &lines,
                message.line.unwrap_or(1),
                message.column.unwrap_or(1),
            );
            let end = message
                .end_line
                .zip(message.end_column)
                .map_or(start, |(line, column)| {
                    position(&lines, line, column).max(start)
                });
            Ok(Diagnostic {
                range: start..end,
                severity,
                message: message.message,
                rule: message.rule_id,
                fatal: message.fatal,
                fix: message.fix.and_then(edit),
                suggestions: message
                    .suggestions
                    .into_iter()
                    .filter_map(|suggestion| {
                        Some(Suggestion {
                            description: suggestion.desc,
                            fix: edit(suggestion.fix)?,
                        })
                    })
                    .collect(),
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(LintReport {
        diagnostics,
        ignored: false,
    })
}

struct FixOffsets {
    buffer: Buffer,
    bom: bool,
    crlfs: Vec<usize>,
}

impl FixOffsets {
    fn new(text: &str) -> Self {
        let source = text.strip_prefix('\u{feff}').unwrap_or(text);
        let crlfs = source
            .encode_utf16()
            .zip(source.encode_utf16().skip(1))
            .enumerate()
            .filter_map(|(index, pair)| (pair == (13, 10)).then_some(index))
            .collect();
        Self {
            buffer: Buffer::new(text),
            bom: source.len() != text.len(),
            crlfs,
        }
    }

    fn byte(&self, offset: i64) -> Option<usize> {
        let offset = usize::try_from(offset).ok()?;
        let crs = self.crlfs.partition_point(|&cr| cr < offset);
        // The position between CR and LF has no normalized counterpart.
        if crs > 0 && self.crlfs[crs - 1] + 1 == offset {
            return None;
        }
        let unit = (offset - crs).checked_add(usize::from(self.bom))?;
        let byte = self.buffer.utf16_offset_to_byte(unit);
        (self.buffer.byte_to_utf16_offset(byte) == unit).then_some(byte)
    }

    fn edit(&self, fix: Fix) -> Option<TextEdit> {
        let [start, end] = fix.range;
        if start > end {
            return None;
        }
        // ESLint uses -1 to remove the BOM, or starts replacement at zero
        // with another BOM in its text to replace it.
        let start = if self.bom && (start == -1 || start == 0 && fix.text.starts_with('\u{feff}')) {
            0
        } else {
            self.byte(start)?
        };
        let end = self.byte(end)?;
        let text = if fix.text.contains("\r\n") {
            fix.text.replace("\r\n", "\n")
        } else {
            fix.text
        };
        Some(TextEdit {
            range: start..end,
            text,
        })
    }
}

// Each line pairs its normalized byte start with the source ESLint indexes.
fn eslint_lines(source: &str) -> Vec<(usize, &str)> {
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut normalized_start = source.len() - text.len();
    let mut start = 0;
    let mut lines = Vec::new();
    for (end, separator) in text.match_indices(['\r', '\n', '\u{2028}', '\u{2029}']) {
        if end < start {
            continue; // The LF of a CRLF pair was already consumed.
        }
        lines.push((normalized_start, &text[start..end]));
        normalized_start += end - start + separator.len();
        start = end + separator.len();
        if separator == "\r" && text.as_bytes().get(start) == Some(&b'\n') {
            start += 1;
        }
    }
    lines.push((normalized_start, &text[start..]));
    lines
}

fn position(lines: &[(usize, &str)], line: usize, column: usize) -> usize {
    let Some(&(start, text)) = lines.get(line.saturating_sub(1)) else {
        let &(start, text) = lines.last().expect("source has at least one line");
        return start + text.len();
    };
    let mut remaining = column.saturating_sub(1);
    for (byte, ch) in text.char_indices() {
        if remaining < ch.len_utf16() {
            return start + byte;
        }
        remaining -= ch.len_utf16();
    }
    start + text.len()
}

#[cfg(all(test, unix))]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(test)]
mod tests {
    use super::*;

    const LINT: &[u8] = include_bytes!("../tests/fixtures/eslint-lint-output.json");
    const TEXT: &str = include_str!("../tests/fixtures/lint.js");
    const FIX: &[u8] = include_bytes!("../tests/fixtures/eslint-fix-output.json");
    const FIX_INPUT: &str = include_str!("../tests/fixtures/fixable.js");

    #[test]
    fn output_field_becomes_the_edit() {
        let fixed = fixed_result(FIX, FIX_INPUT).unwrap();
        let edit = fixed.formatted.edit.unwrap();
        let mut applied = FIX_INPUT.to_owned();
        applied.replace_range(edit.range, &edit.text);
        assert_eq!(applied, "const a = 1;\nconst b = a;\n");
        assert_eq!(applied, fixed.formatted.text);
    }

    #[test]
    fn missing_output_means_no_edit() {
        let fixed = fixed_result(LINT, TEXT).unwrap();
        assert_eq!(fixed.formatted.text, TEXT);
        assert_eq!(fixed.formatted.edit, None);
        assert_eq!(fixed.remaining.diagnostics.len(), 3);
    }

    #[test]
    fn remaining_diagnostics_are_positioned_in_the_fixed_text() {
        let fixed = fixed_result(FIX, FIX_INPUT).unwrap();
        let [warning] = fixed.remaining.diagnostics.as_slice() else {
            panic!("expected one diagnostic")
        };
        assert_eq!(warning.rule.as_deref(), Some("no-unused-vars"));
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(&fixed.formatted.text[warning.range.clone()], "b");
    }

    #[test]
    fn messages_become_diagnostics_with_rule_and_severity() {
        let (report, output) = parse_results(LINT, TEXT).unwrap();
        assert!(!report.ignored);
        assert!(output.is_none());
        let diagnostics: Vec<_> = report
            .diagnostics
            .iter()
            .map(|m| (m.rule.as_deref(), m.severity))
            .collect();
        assert_eq!(
            diagnostics,
            [
                (Some("no-unused-vars"), Severity::Warning),
                (Some("no-undef"), Severity::Error),
                (Some("semi"), Severity::Error),
            ]
        );
    }

    #[test]
    fn utf16_columns_map_to_bytes_after_astral_and_vietnamese_text() {
        let (report, _) = parse_results(LINT, TEXT).unwrap();
        let start = TEXT.find("missing").unwrap();
        assert_eq!(report.diagnostics[1].range, start..start + "missing".len());
    }

    #[test]
    fn crlf_document_maps_to_normalized_offsets() {
        let raw = b"[{\"messages\":[{\"severity\":2,\"message\":\"'missing' is not defined.\",\"ruleId\":\"no-undef\",\"line\":2,\"column\":1,\"endLine\":2,\"endColumn\":8}]}]";
        let (report, _) = parse_results(raw, "// comment\r\nmissing();\r\n").unwrap();
        assert_eq!(report.diagnostics[0].range, 11..18);
    }

    #[test]
    fn eslint_position_skips_the_leading_bom() {
        let raw = br#"[{"messages":[{"severity":2,"message":"x","line":1,"column":5,"endLine":1,"endColumn":6}]}]"#;
        let (report, _) = parse_results(raw, "\u{feff}\"🚀\"x").unwrap();
        assert_eq!(report.diagnostics[0].range, 9..10);
    }

    #[test]
    fn eslint_position_counts_lone_cr_as_a_line_break() {
        let raw = br#"[{"messages":[{"severity":2,"message":"x","line":3,"column":1,"endLine":3,"endColumn":2}]}]"#;
        let (report, _) = parse_results(raw, "a\r\nb\rx").unwrap();
        assert_eq!(report.diagnostics[0].range, 4..5);
    }

    #[test]
    fn eslint_position_counts_unicode_line_breaks_in_fixed_output() {
        let raw = br#"[{"output":"a\u2028x\u2029z","messages":[{"severity":2,"message":"x","line":2,"column":1,"endLine":3,"endColumn":2}]}]"#;
        let fixed = fixed_result(raw, "original").unwrap();
        assert_eq!(fixed.remaining.diagnostics[0].range, 4..9);
    }

    #[test]
    fn fatal_parse_error_has_an_empty_range_and_no_rule() {
        let raw = br#"[{"messages":[{"ruleId":null,"fatal":true,"severity":2,"message":"Parsing error: Unexpected token ;","line":1,"column":11}]}]"#;
        let (report, _) = parse_results(raw, "const x = ;\n").unwrap();
        let diagnostic = &report.diagnostics[0];
        assert_eq!(diagnostic.range, 10..10);
        assert!(diagnostic.fatal);
        assert_eq!(diagnostic.rule, None);
    }

    #[test]
    fn out_of_range_position_is_clamped() {
        let raw = br#"[{"messages":[{"severity":2,"message":"x","line":1,"column":99,"endLine":99,"endColumn":99}]}]"#;
        let (report, _) = parse_results(raw, "x\ny").unwrap();
        assert_eq!(report.diagnostics[0].range, 1..3);
    }

    #[test]
    fn empty_result_array_means_ignored() {
        let (report, output) = parse_results(b"[]", "anything").unwrap();
        assert!(report.ignored);
        assert!(report.diagnostics.is_empty());
        assert!(output.is_none());
    }

    #[test]
    fn malformed_json_is_an_output_error() {
        assert!(matches!(
            parse_results(b"not JSON", ""),
            Err(ToolError::Output(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn real_eslint_reports_the_designed_diagnostics() {
        let root = support::real_tool_project();
        let path = root.path().join("lint.js");
        let text = std::fs::read_to_string(&path).unwrap();
        let document = Document {
            project_root: root.path(),
            path: &path,
            text: &text,
            trusted: true,
            path_env: None,
        };
        let output = run_eslint(
            &document,
            support::REAL_TOOL_TIMEOUT,
            false,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(output.code, Some(1));
        let report = eslint_lint(&document, support::REAL_TOOL_TIMEOUT).unwrap();
        let start = text.find("missing").unwrap();
        let diagnostics: Vec<_> = report
            .diagnostics
            .into_iter()
            .map(|m| (m.rule.unwrap(), m.severity, m.range))
            .collect();
        assert_eq!(
            diagnostics,
            [
                ("no-unused-vars".into(), Severity::Warning, 6..12),
                ("no-undef".into(), Severity::Error, start..start + 7),
                ("semi".into(), Severity::Error, text.len() - 1..text.len()),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn real_invalid_option_is_unsupported() {
        let root = support::real_tool_project();
        let tool = crate::discover(
            Tool::Eslint,
            root.path(),
            &root.path().join("lint.js"),
            true,
            None,
        )
        .unwrap();
        let output = process::run(
            &tool,
            &[OsStr::new("--unrecognized-tempest-flag")],
            b"",
            support::REAL_TOOL_TIMEOUT,
        )
        .unwrap();
        assert_eq!(output.code, Some(2));
        assert!(matches!(
            check_output(output),
            Err(ToolError::Unsupported(_))
        ));
    }
}
