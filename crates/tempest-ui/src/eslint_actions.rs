//! Project-local ESLint edits for the caret action pickers.
use std::time::Duration;

use tempest_format::{Document, TextEdit, eslint_fix, eslint_lint};
use tempest_text::Buffer;

pub(crate) const FIX_ALL: &str = "ESLint: Fix all auto-fixable problems";
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub(crate) struct EslintAction {
    pub identity: String,
    pub title: String,
    pub fix: TextEdit,
}

pub(crate) fn load(
    document: &Document<'_>,
    buffer: &Buffer,
    caret: usize,
    cancelled: impl Fn() -> bool,
) -> Vec<EslintAction> {
    if cancelled() {
        return Vec::new();
    }
    let Ok(report) = eslint_lint(document, TIMEOUT) else {
        return Vec::new();
    };
    if cancelled() {
        return Vec::new();
    }
    let has_fixes = report
        .diagnostics
        .iter()
        .any(|message| message.fix.is_some());
    let line = buffer.byte_to_line(caret);
    let mut actions = Vec::new();
    let mut push = |title, fix| {
        actions.push(EslintAction {
            identity: format!("eslint:{}", actions.len()),
            title,
            fix,
        });
    };
    for message in report.diagnostics {
        let start = buffer.byte_to_line(message.range.start);
        let end = buffer.byte_to_line(message.range.end.saturating_sub(1).max(message.range.start));
        if !(start..=end).contains(&line) {
            continue;
        }
        if let Some(fix) = message.fix {
            let title = match message.rule {
                Some(rule) => format!("Fix {rule}: {}", message.message),
                None => format!("Fix: {}", message.message),
            };
            push(title, fix);
        }
        for suggestion in message.suggestions {
            push(suggestion.description, suggestion.fix);
        }
    }
    if has_fixes
        && let Ok(fixed) = eslint_fix(document, TIMEOUT)
        && let Some(edit) = fixed.formatted.edit
    {
        push(FIX_ALL.into(), edit);
    }
    actions
}

#[cfg(all(test, unix))]
#[path = "eslint_actions_tests.rs"]
mod eslint_actions_tests;
