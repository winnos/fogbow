//! Formatter selection and text transforms shared by the edit and save paths.
use std::{ops::Range, path::Path};
use tempest_project::editorconfig::EditorConfig;
use tempest_text::{Buffer, Change, SelectionSet, Transaction, TransactionError};

use super::{documents::Document, settings::Settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Formatter {
    Tsserver,
    Prettier,
}

pub(crate) fn formatter(
    doc: &Document,
    project_root: Option<&Path>,
    settings: &Settings,
) -> Formatter {
    if settings.prettier_enabled
        && project_root.is_some_and(|root| tempest_format::prettier_declared(root, &doc.path))
    {
        Formatter::Prettier
    } else {
        Formatter::Tsserver
    }
}

pub(crate) fn cleanup_text(source: &str, config: &EditorConfig) -> String {
    let mut text = String::with_capacity(source.len());
    let mut start = 0;
    for change in cleanup_changes(source, config) {
        text.push_str(&source[start..change.range.start]);
        text.push_str(change.text());
        start = change.range.end;
    }
    text.push_str(&source[start..]);
    text
}

// Save uses the individual deletions to preserve its existing caret mapping.
pub(crate) fn cleanup_changes(source: &str, config: &EditorConfig) -> Vec<Change> {
    let trim = config.trim_trailing_whitespace == Some(true);
    if !trim && config.insert_final_newline.is_none() {
        return Vec::new();
    }
    let end = if config.insert_final_newline == Some(false) {
        source
            .trim_end_matches(|ch: char| ch == '\n' || trim && ch.is_whitespace())
            .len()
    } else {
        source.len()
    };
    let mut changes = Vec::new();
    if trim {
        let mut offset = 0;
        for line in source[..end].split_inclusive('\n') {
            let content = line.strip_suffix('\n').unwrap_or(line);
            let trimmed = content.trim_end().len();
            if trimmed < content.len() {
                changes.push(Change::new(offset + trimmed..offset + content.len(), ""));
            }
            offset += line.len();
        }
    }
    if end < source.len() {
        changes.push(Change::new(end..source.len(), ""));
    }
    let final_content = if trim {
        source.trim_end_matches(|ch: char| ch != '\n' && ch.is_whitespace())
    } else {
        source
    };
    if config.insert_final_newline == Some(true)
        && !final_content.is_empty()
        && !final_content.ends_with('\n')
    {
        changes.push(Change::new(source.len()..source.len(), "\n"));
    }
    changes
}

pub(crate) fn apply_text_edits(
    original: &Buffer,
    changes: &[Change],
) -> Result<Buffer, TransactionError> {
    let mut buffer = original.snapshot();
    let mut caret = SelectionSet::caret(0);
    Transaction::new(changes.to_vec(), caret.clone(), caret.clone())
        .apply(&mut buffer, &mut caret)?;
    Ok(buffer)
}

pub(crate) fn format_changes(
    original: &Buffer,
    mut edits: Vec<Change>,
    selection: Option<Range<usize>>,
    config: Option<&EditorConfig>,
) -> Result<Vec<Change>, TransactionError> {
    // Extensions of the selection returned by tsserver must not reach the buffer.
    if let Some(range) = &selection {
        edits.retain(|edit| range.start <= edit.range.start && edit.range.end <= range.end);
    }
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    if selection.is_some() {
        if edits
            .windows(2)
            .any(|pair| pair[0].range.end > pair[1].range.start)
        {
            return Err(TransactionError::UnorderedOrOverlappingChanges);
        }
        return Ok(edits);
    }
    let formatted = apply_text_edits(original, &edits)?.to_string();
    let formatted = match config {
        Some(config) => cleanup_text(&formatted, config),
        None => formatted,
    };
    Ok(super::quality_edit::changed_lines(original, &formatted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_cleanup_still_matches_cleanup_text() {
        for config in [
            EditorConfig::default(),
            EditorConfig {
                trim_trailing_whitespace: Some(true),
                insert_final_newline: Some(true),
                ..Default::default()
            },
            EditorConfig {
                trim_trailing_whitespace: Some(true),
                insert_final_newline: Some(false),
                ..Default::default()
            },
            EditorConfig {
                insert_final_newline: Some(false),
                ..Default::default()
            },
        ] {
            for source in [
                "tiếng \t\nsecond\t \u{2003}",
                "text \n\n ",
                "\n\t",
                "",
                "text \n",
            ] {
                let original = Buffer::new(source);
                let applied =
                    apply_text_edits(&original, &cleanup_changes(source, &config)).unwrap();
                assert_eq!(applied.to_string(), cleanup_text(source, &config));
            }
        }
        assert_eq!(
            cleanup_text(
                "one \t\ntwo  ",
                &EditorConfig {
                    trim_trailing_whitespace: Some(true),
                    insert_final_newline: Some(true),
                    ..Default::default()
                }
            ),
            "one\ntwo\n"
        );
    }
}
