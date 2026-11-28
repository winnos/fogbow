use tempest_diff::{LineKind, diff_lines};
use tempest_text::{Buffer, Change, LineEnding, SelectionSet, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditVersion {
    pub(crate) document: u64,
    pub(crate) composition: u64,
}

#[derive(Debug)]
pub(crate) struct ComputedEdit {
    pub(crate) version: EditVersion,
    pub(crate) changes: Vec<Change>,
    pub(crate) line_ending: Option<LineEnding>,
}

#[derive(Debug)]
pub(crate) enum StepFailure {
    Stale,
    Unavailable(String),
    Failed(String),
    NotApplicable(String),
}

impl ComputedEdit {
    pub(crate) fn new(version: EditVersion, changes: Vec<Change>) -> Self {
        Self {
            version,
            changes,
            line_ending: None,
        }
    }

    pub(crate) fn has_changes(&self) -> bool {
        !self.changes.is_empty() || self.line_ending.is_some()
    }
    pub(crate) fn transaction(self, before: SelectionSet) -> Transaction {
        let map = |byte| {
            let (mut old_end, mut new_end) = (0, 0);
            for change in &self.changes {
                let new_start = new_end + change.range.start - old_end;
                if byte <= change.range.start {
                    break;
                }
                new_end = new_start + change.text().len();
                if byte < change.range.end {
                    return new_start;
                }
                old_end = change.range.end;
            }
            new_end + byte - old_end
        };
        let mut after = before.clone();
        for selection in &mut after.selections {
            selection.anchor = map(selection.anchor);
            selection.head = map(selection.head);
        }
        after.normalize();
        Transaction::new(self.changes, before, after)
    }
}

pub(crate) fn language_request_notice(error: &tempest_lsp::rpc::Error) -> String {
    use tempest_lsp::rpc::Error;

    let message = match error {
        Error::Unsupported => "The language server does not support this request",
        Error::Closed => "The language server disconnected",
        Error::Transport(message) | Error::Protocol(message) => message.trim(),
        Error::Remote(error) => error.message.trim(),
    };
    if message.is_empty() {
        "The language request failed.".into()
    } else if message.ends_with(['.', '!', '?']) {
        message.into()
    } else {
        format!("{message}.")
    }
}

/// Leave the context lines in a diff hunk untouched, even between nearby edits.
pub(crate) fn changed_lines(original: &Buffer, output: &str) -> Vec<Change> {
    let before = original.to_string();
    let after = Buffer::new(output).to_string();
    let mut changes = Vec::new();
    for hunk in diff_lines(before.as_bytes(), after.as_bytes()) {
        let row = hunk.old_start as usize - usize::from(hunk.old_lines != 0);
        let mut end = original.line_to_byte(row);
        let mut start = end;
        let mut inserted = Vec::new();
        for line in hunk.lines {
            match line.kind {
                LineKind::Added => inserted.extend(line.content),
                LineKind::Removed => end += line.content.len(),
                LineKind::Context => {
                    push_change(&before, start, end, &mut inserted, &mut changes);
                    end += line.content.len();
                    start = end;
                }
            }
        }
        push_change(&before, start, end, &mut inserted, &mut changes);
    }
    changes
}

fn push_change(
    before: &str,
    start: usize,
    end: usize,
    inserted: &mut Vec<u8>,
    changes: &mut Vec<Change>,
) {
    if start == end && inserted.is_empty() {
        return;
    }
    let replacement = std::str::from_utf8(inserted).expect("diff of UTF-8 text");
    if let Some(edit) = tempest_format::trimmed_edit(&before[start..end], replacement).edit {
        changes.push(Change::new(
            start + edit.range.start..start + edit.range.end,
            edit.text,
        ));
    }
    inserted.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_file_changes_leave_context_lines_and_reproduce_the_output() {
        let old = "delete\ncontext\r\ncafé old\ntext\n";
        let new = "context\ncafé new\ntext\nadd\n";
        let mut buffer = Buffer::new(old);
        let mut selections = SelectionSet::caret(buffer.line_to_byte(1));
        let changes = changed_lines(&buffer, new);
        assert_eq!(changes.len(), 3);
        assert_eq!(
            changes[1].range,
            buffer.line_to_byte(2) + 6..buffer.line_to_byte(2) + 9
        );
        let edit = ComputedEdit {
            version: EditVersion {
                document: 0,
                composition: 0,
            },
            changes,
            line_ending: None,
        };
        edit.transaction(selections.clone())
            .apply(&mut buffer, &mut selections)
            .unwrap();
        assert_eq!(buffer.to_string(), new);
        assert_eq!(selections, SelectionSet::caret(0));
    }

    fn apply(old: &str, new: &str, caret: usize) -> (String, SelectionSet, usize) {
        let mut buffer = Buffer::new(old);
        let mut selections = SelectionSet::caret(caret);
        let changes = changed_lines(&buffer, new);
        let count = changes.len();
        let edit = ComputedEdit {
            version: EditVersion {
                document: 0,
                composition: 0,
            },
            changes,
            line_ending: None,
        };
        edit.transaction(selections.clone())
            .apply(&mut buffer, &mut selections)
            .unwrap();
        (buffer.to_string(), selections, count)
    }

    #[test]
    fn edge_texts_reproduce_the_output_exactly() {
        let cases = [
            ("", ""),
            ("same\ntext\n", "same\ntext\n"),
            ("", "let a = 1;\n"),
            ("let a = 1;\nlet b = 2;\n", ""),
            ("let a = 1", "let a = 1;\n"),
            ("let a = 1;\n", "let a = 1;"),
            ("a\r\nb\r\nc\r\n", "a\r\nB\r\nc\r\n"),
            ("\n\n\nx\n", "x\n"),
            ("x\n", "\n\n\nx\n"),
            (
                "const s = \"tiếng Việt 🦀\"\n",
                "const s = 'tiếng Việt 🦀';\n",
            ),
            ("one\ntwo\nthree\nfour\n", "zero\none\nthree\nfour\nfive\n"),
        ];
        for (old, new) in cases {
            let (text, _, count) = apply(old, new, 0);
            assert_eq!(text, Buffer::new(new).to_string(), "{old:?} -> {new:?}");
            if old == new {
                assert_eq!(count, 0, "identical output must make no change");
            }
        }
    }

    #[test]
    fn a_caret_on_an_unchanged_line_follows_its_line() {
        let old = "a\nkeep me\nb\n";
        let new = "x\ny\na\nkeep me\nB\n";
        let caret = old.find("me").unwrap();
        let (text, selections, _) = apply(old, new, caret);
        assert_eq!(text, new);
        assert_eq!(selections, SelectionSet::caret(new.find("me").unwrap()));
    }
}
