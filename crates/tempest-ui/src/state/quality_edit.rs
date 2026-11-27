use tempest_diff::{LineKind, diff_lines};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditVersion {
    pub(crate) document: u64,
    pub(crate) composition: u64,
}

#[derive(Debug)]
pub(crate) struct ComputedEdit {
    pub(crate) version: EditVersion,
    pub(crate) changes: Vec<Change>,
}

#[derive(Debug)]
pub(crate) enum StepFailure {
    Stale,
    Unavailable(String),
    Failed(String),
}

impl ComputedEdit {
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
        };
        edit.transaction(selections.clone())
            .apply(&mut buffer, &mut selections)
            .unwrap();
        assert_eq!(buffer.to_string(), new);
        assert_eq!(selections, SelectionSet::caret(0));
    }
}
