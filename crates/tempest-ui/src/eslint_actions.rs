//! Project-local ESLint edits for the caret action pickers.
use std::{
    ops::RangeInclusive,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{eslint::FIX_LIMIT, state::intentions::EslintAction};
use tempest_format::EslintWorker;
use tempest_text::Buffer;

pub(crate) const FIX_ALL: &str = "ESLint: Fix all auto-fixable problems";

pub(crate) struct Actions(Vec<(Option<RangeInclusive<usize>>, EslintAction)>);

impl Actions {
    pub(crate) fn for_line(&self, line: usize) -> Vec<EslintAction> {
        self.0
            .iter()
            .filter(|(lines, _)| lines.as_ref().is_none_or(|lines| lines.contains(&line)))
            .map(|(_, action)| action.clone())
            .collect()
    }
}

pub(crate) fn load(
    worker: &EslintWorker,
    path: &Path,
    buffer: &Buffer,
    cancelled: &AtomicBool,
) -> Option<Actions> {
    if cancelled.load(Ordering::Relaxed) {
        return None;
    }
    let text = buffer.serialize();
    let report = worker.lint_actions(path, &text, FIX_LIMIT).ok()?;
    let has_fixes = report
        .diagnostics
        .iter()
        .any(|message| message.fix.is_some());
    let mut actions = Vec::new();
    let mut push = |lines, title, fix| {
        let action = EslintAction {
            identity: format!("eslint:{}", actions.len()),
            title,
            fix,
        };
        actions.push((lines, action));
    };
    for message in report.diagnostics {
        let start = buffer.byte_to_line(message.range.start);
        let end = buffer.byte_to_line(message.range.end.saturating_sub(1).max(message.range.start));
        if let Some(fix) = message.fix {
            let title = match message.rule {
                Some(rule) => format!("Fix {rule}: {}", message.message),
                None => format!("Fix: {}", message.message),
            };
            push(Some(start..=end), title, fix);
        }
        for suggestion in message.suggestions {
            push(Some(start..=end), suggestion.description, suggestion.fix);
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return None;
    }
    if has_fixes && let Some(edit) = worker.fix(path, &text, FIX_LIMIT).ok()?.formatted.edit {
        push(None, FIX_ALL.into(), edit);
    }
    Some(Actions(actions))
}

#[cfg(all(test, unix))]
#[path = "eslint_actions_tests.rs"]
mod eslint_actions_tests;
