use std::ops::Range;

use tempest_text::{Buffer, LineEnding};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Formatted {
    pub edit: Option<TextEdit>,
    pub line_ending: Option<LineEnding>,
    pub text: String,
}

/// Compute one edit in LF-normalized byte coordinates.
pub fn trimmed_edit(before: &str, after: &str) -> Formatted {
    let before_buffer = Buffer::new(before);
    let after_buffer = Buffer::new(after);
    let previous = before_buffer.to_string();
    let next = after_buffer.to_string();
    let line_ending = (before_buffer.line_ending() != after_buffer.line_ending())
        .then(|| after_buffer.line_ending());

    let edit = (previous != next).then(|| {
        let prefix: usize = previous
            .chars()
            .zip(next.chars())
            .take_while(|(a, b)| a == b)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        let suffix: usize = previous[prefix..]
            .chars()
            .rev()
            .zip(next[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        TextEdit {
            range: prefix..previous.len() - suffix,
            text: next[prefix..next.len() - suffix].into(),
        }
    });
    Formatted {
        edit,
        line_ending,
        text: after.into(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn identical_text_has_no_edit() {
        let result = trimmed_edit("const x = 1;\n", "const x = 1;\n");
        assert_eq!(result.edit, None);
        assert_eq!(result.line_ending, None);
        assert_eq!(result.text, "const x = 1;\n");
    }

    #[test]
    fn change_in_the_middle_keeps_prefix_and_suffix() {
        let result = trimmed_edit("let old = 1;", "let new = 1;");
        assert_eq!(
            result.edit,
            Some(TextEdit {
                range: 4..7,
                text: "new".into()
            })
        );
    }

    #[test]
    fn pure_insertion_and_pure_deletion_are_single_edits() {
        assert_eq!(
            trimmed_edit("ac", "abc").edit,
            Some(TextEdit {
                range: 1..1,
                text: "b".into()
            })
        );
        assert_eq!(
            trimmed_edit("abc", "ac").edit,
            Some(TextEdit {
                range: 1..2,
                text: "".into()
            })
        );
    }

    #[test]
    fn repeated_text_does_not_overlap_prefix_and_suffix() {
        assert_eq!(
            trimmed_edit("aa", "aaa").edit,
            Some(TextEdit {
                range: 2..2,
                text: "a".into()
            })
        );
    }

    #[test]
    fn multibyte_boundaries_are_respected() {
        assert_eq!(
            trimmed_edit("café!", "cafè!").edit,
            Some(TextEdit {
                range: 3..5,
                text: "è".into()
            })
        );
    }

    #[test]
    fn crlf_input_reports_normalized_ranges() {
        assert_eq!(
            trimmed_edit("one\r\nold\r\n", "one\r\nNEW\r\n").edit,
            Some(TextEdit {
                range: 4..7,
                text: "NEW".into()
            })
        );
    }

    #[test]
    fn line_ending_change_is_reported_without_a_text_edit() {
        let result = trimmed_edit("one\n", "one\r\n");
        assert_eq!(result.edit, None);
        assert_eq!(result.line_ending, Some(LineEnding::Crlf));
        assert_eq!(result.text, "one\r\n");
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
        #[test]
        fn applying_the_edit_reproduces_the_output(before in any::<String>(), after in any::<String>()) {
            let mut applied = Buffer::new(&before).to_string();
            let result = trimmed_edit(&before, &after);
            if let Some(edit) = result.edit {
                applied.replace_range(edit.range, &edit.text);
            }
            prop_assert_eq!(applied, Buffer::new(&after).to_string());
            prop_assert_eq!(result.text, after);
        }
    }
}
