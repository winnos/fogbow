use std::{
    ops::Range,
    time::{Duration, Instant},
};

use similar::{Algorithm, ChangeTag, DiffOp, capture_diff_slices_deadline, group_diff_ops};

use crate::{Hunk, Line, LineKind};

/// Compare two byte sequences as lines, with three lines of context per hunk.
pub fn diff_lines(old: &[u8], new: &[u8]) -> Vec<Hunk> {
    let old: Vec<_> = old.split_inclusive(|&byte| byte == b'\n').collect();
    let new: Vec<_> = new.split_inclusive(|&byte| byte == b'\n').collect();
    let deadline = Instant::now() + Duration::from_secs(1);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(deadline));
    group_diff_ops(ops, 3)
        .iter()
        .map(|group| hunk(group, &old, &new))
        .collect()
}

fn hunk(ops: &[DiffOp], old: &[&[u8]], new: &[&[u8]]) -> Hunk {
    let first = ops.first().expect("diff group contains an operation");
    let last = ops.last().expect("diff group contains an operation");
    let (old_start, old_lines) = hunk_range(first.old_range().start..last.old_range().end);
    let (new_start, new_lines) = hunk_range(first.new_range().start..last.new_range().end);
    let lines = ops
        .iter()
        .flat_map(|op| op.iter_changes(old, new))
        .map(|change| {
            let content = change.value();
            let kind = match change.tag() {
                ChangeTag::Equal => LineKind::Context,
                ChangeTag::Insert => LineKind::Added,
                ChangeTag::Delete => LineKind::Removed,
            };
            Line {
                kind,
                content: content.to_vec(),
                no_newline: !content.ends_with(b"\n"),
            }
        })
        .collect();
    Hunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
        section: vec![],
        lines,
    }
}

fn hunk_range(range: Range<usize>) -> (u32, u32) {
    let start = range.start + usize::from(!range.is_empty());
    (
        start.try_into().expect("diff line number fits u32"),
        range.len().try_into().expect("diff line count fits u32"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_inputs_have_no_hunks() {
        assert!(diff_lines(b"", b"").is_empty());
        assert!(diff_lines(b"a\nb\n", b"a\nb\n").is_empty());
    }

    #[test]
    fn middle_edit_has_three_context_lines_each_side() {
        let old = b"0\n1\n2\n3\nold\n5\n6\n7\n8\n";
        let new = b"0\n1\n2\n3\nnew\n5\n6\n7\n8\n";
        let hunks = diff_lines(old, new);
        let [hunk] = hunks.as_slice() else {
            panic!("expected one hunk");
        };
        assert_eq!((hunk.old_start, hunk.old_lines), (2, 7));
        assert_eq!((hunk.new_start, hunk.new_lines), (2, 7));
        assert_eq!(hunk.lines[0].content, b"1\n");
        assert_eq!(hunk.lines[7].content, b"7\n");
        assert_eq!(
            hunk.lines
                .iter()
                .filter(|line| line.kind == LineKind::Context)
                .count(),
            6
        );
    }

    #[test]
    fn distant_edits_are_separate_hunks() {
        let old = b"old\n1\n2\n3\n4\n5\n6\n7\nold\n";
        let new = b"new\n1\n2\n3\n4\n5\n6\n7\nnew\n";
        let hunks = diff_lines(old, new);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].old_start, 1);
        assert_eq!(hunks[1].old_start, 6);
    }

    #[test]
    fn empty_ranges_name_the_preceding_line() {
        let insertion = &diff_lines(b"", b"first\n")[0];
        assert_eq!((insertion.old_start, insertion.old_lines), (0, 0));
        assert_eq!((insertion.new_start, insertion.new_lines), (1, 1));

        let deletion = &diff_lines(b"last\n", b"")[0];
        assert_eq!((deletion.old_start, deletion.old_lines), (1, 1));
        assert_eq!((deletion.new_start, deletion.new_lines), (0, 0));
        assert_eq!(hunk_range(9..9), (9, 0));
    }

    #[test]
    fn marks_missing_terminators_and_preserves_crlf_and_non_utf8() {
        for (old, new) in [
            (&b"old\r\n"[..], &b"new\xff"[..]),
            (&b"old\xff"[..], &b"new\r\n"[..]),
        ] {
            let hunks = diff_lines(old, new);
            assert_eq!(
                hunks[0].lines,
                [
                    Line {
                        kind: LineKind::Removed,
                        content: old.to_vec(),
                        no_newline: !old.ends_with(b"\n"),
                    },
                    Line {
                        kind: LineKind::Added,
                        content: new.to_vec(),
                        no_newline: !new.ends_with(b"\n"),
                    },
                ]
            );
        }
    }

    #[test]
    fn applying_hunks_reproduces_the_new_bytes() {
        let inputs: &[(&[u8], &[u8])] = &[
            (b"a\nb\nc\n", b"a\nb\nx\nc\n"),
            (b"", b"first\n"),
            (b"last\n", b""),
            (b"a\r\nb", b"a\r\n"),
            (b"a\nb\n", b"a\nb"),
            (
                b"drop\n1\n2\n3\n4\n5\n6\n7\nkeep\n",
                b"1\n2\n3\n4\n5\n6\n7\nkeep\nend\xff",
            ),
        ];
        for &(old, new) in inputs {
            let hunks = diff_lines(old, new);
            let old: Vec<_> = old.split_inclusive(|&byte| byte == b'\n').collect();
            let mut result = Vec::new();
            let mut cursor = 0;
            for hunk in hunks {
                let start = hunk.old_start as usize - usize::from(hunk.old_lines != 0);
                result.extend(old[cursor..start].iter().copied().flatten());
                cursor = start;
                for line in hunk.lines {
                    if line.kind != LineKind::Added {
                        assert_eq!(line.content, old[cursor]);
                        cursor += 1;
                    }
                    if line.kind != LineKind::Removed {
                        result.extend(line.content);
                    }
                }
                assert_eq!(cursor, start + hunk.old_lines as usize);
            }
            result.extend(old[cursor..].iter().copied().flatten());
            assert_eq!(result, new);
        }
    }
}
