use std::{cell::Cell, ops::Range};

use tempest_text::{
    Buffer, EditKind, ReplaceTemplate, SearchOptions, SearchQuery, Seek, Selection, SelectionSet,
    UndoHistory, escape, replace_transaction,
};

fn query(pattern: &str, options: SearchOptions) -> SearchQuery {
    SearchQuery::new(pattern, options).unwrap().unwrap()
}

fn regex(pattern: &str) -> SearchQuery {
    query(
        pattern,
        SearchOptions {
            regex: true,
            ..Default::default()
        },
    )
}

fn ranges(query: &SearchQuery, text: &str) -> Vec<Range<usize>> {
    query
        .find(&Buffer::new(text), &[], usize::MAX, &|| false)
        .unwrap()
        .ranges
}

fn literal(pattern: &str) -> SearchQuery {
    query(pattern, SearchOptions::default())
}

fn whole(pattern: &str) -> SearchQuery {
    query(
        pattern,
        SearchOptions {
            whole_word: true,
            ..Default::default()
        },
    )
}

#[test]
fn literal_query_finds_every_match_in_order() {
    fn send_sync_clone<T: Send + Sync + Clone>() {}
    send_sync_clone::<SearchQuery>();
    assert_eq!(ranges(&literal("aa"), "aaaaa aa"), vec![0..2, 2..4, 6..8]);
}

#[test]
fn special_characters_in_a_literal_query_match_themselves() {
    let text = "a.*[x]$\\b";
    assert_eq!(ranges(&literal(text), text), vec![0..text.len()]);
    assert_eq!(ranges(&regex(&escape(text)), text), vec![0..text.len()]);
}

#[test]
fn case_insensitive_matches_vietnamese_capitals() {
    assert_eq!(ranges(&literal("ế"), "ế Ế e"), vec![0..3, 4..7]);
    assert_eq!(
        ranges(
            &query(
                "ế",
                SearchOptions {
                    case_sensitive: true,
                    ..Default::default()
                }
            ),
            "ế Ế"
        ),
        vec![0..3]
    );
}

#[test]
fn whole_word_skips_matches_inside_words() {
    assert_eq!(
        ranges(&whole("cat"), "cat cats scat _cat cat!"),
        vec![0..3, 19..22]
    );
    // The rejected leftmost candidate overlaps the later accepted one.
    let query = query(
        "a\\W|!",
        SearchOptions {
            whole_word: true,
            regex: true,
            ..Default::default()
        },
    );
    assert_eq!(ranges(&query, "ba!"), vec![2..3]);
}

#[test]
fn whole_word_query_ending_in_punctuation_matches() {
    assert_eq!(ranges(&whole("foo("), "foo(bar xfoo("), vec![0..4]);
}

#[test]
fn whole_word_treats_decomposed_vietnamese_as_one_word() {
    assert!(ranges(&whole("ng"), "tie\u{302}\u{301}ng").is_empty());
    assert_eq!(ranges(&whole("ng"), "ng"), vec![0..2]);
}

#[test]
fn match_inside_a_grapheme_cluster_is_dropped() {
    let text = "e\u{302}\u{301}";
    assert!(ranges(&literal("e"), text).is_empty());
    assert!(ranges(&regex("\\u{302}"), text).is_empty());
    assert_eq!(
        ranges(&regex("a*"), text),
        vec![0..0, text.len()..text.len()]
    );
    assert!(ranges(&literal("👩"), "👩‍💻").is_empty());
}

#[test]
fn nfc_query_does_not_match_nfd_text() {
    assert!(ranges(&literal("ế"), "e\u{302}\u{301}").is_empty());
    assert!(ranges(&literal("e"), "ế").is_empty());
}

#[test]
fn regex_anchors_are_line_anchors() {
    assert_eq!(ranges(&regex("^a$"), "a\nba\na"), vec![0..1, 5..6]);
}

#[test]
fn dot_does_not_cross_a_line_break() {
    assert!(ranges(&regex("a.b"), "a\nb").is_empty());
}

#[test]
fn pattern_with_a_line_break_escape_matches_across_lines() {
    assert_eq!(ranges(&regex("a\\nb"), "a\nb"), vec![0..3]);
}

#[test]
fn empty_matches_are_reported_once_per_position() {
    assert_eq!(ranges(&regex("a*"), "ba"), vec![0..0, 1..2, 2..2]);
    assert_eq!(ranges(&regex("^"), "a\nb\n"), vec![0..0, 2..2, 4..4]);
    assert_eq!(ranges(&regex("a*"), ""), vec![0..0]);
}

#[test]
fn lookaround_is_reported_as_unsupported() {
    for pattern in ["(?=a)", "(?<=a)", "(?!a)", "(?<!a)"] {
        assert_eq!(
            SearchQuery::new(
                pattern,
                SearchOptions {
                    regex: true,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .message,
            "Look-around is not supported"
        );
    }
}

#[test]
fn backreference_is_reported_as_unsupported() {
    assert_eq!(
        SearchQuery::new(
            r"(a)\1",
            SearchOptions {
                regex: true,
                ..Default::default()
            }
        )
        .unwrap_err()
        .message,
        "Backreferences are not supported"
    );
}

#[test]
fn unbalanced_pattern_is_an_error_not_a_panic() {
    let error = SearchQuery::new(
        "[",
        SearchOptions {
            regex: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(!error.message.is_empty());
    assert!(!error.message.contains('\n'));
}

#[test]
fn empty_pattern_is_no_query() {
    assert!(
        SearchQuery::new("", SearchOptions::default())
            .unwrap()
            .is_none()
    );
}

#[test]
fn matches_are_kept_only_inside_a_scope_range() {
    let buffer = Buffer::new("cat cat cat");
    assert_eq!(
        literal("cat")
            .find(&buffer, &[0..2, 4..7, 8..11], 100, &|| false)
            .unwrap()
            .ranges,
        vec![4..7, 8..11]
    );
    assert_eq!(
        regex("^cat")
            .find(&buffer, &[4..7], 100, &|| false)
            .unwrap()
            .ranges,
        Vec::<Range<usize>>::new()
    );
}

#[test]
fn word_boundary_at_a_scope_edge_sees_the_text_outside() {
    assert!(
        regex(r"\bcat\b")
            .find(&Buffer::new("scats"), &[1..4], 100, &|| false)
            .unwrap()
            .ranges
            .is_empty()
    );
}

#[test]
fn find_stops_at_the_limit_and_says_so() {
    let buffer = Buffer::new("aaaa");
    let query = literal("a");
    let matches = query.find(&buffer, &[], 2, &|| false).unwrap();
    assert_eq!(matches.ranges, vec![0..1, 1..2]);
    assert!(matches.capped);
    assert!(!query.find(&buffer, &[], 4, &|| false).unwrap().capped);
    assert!(query.find(&buffer, &[], 0, &|| false).unwrap().capped);
}

#[test]
fn cancelled_search_returns_nothing() {
    let query = literal("a");
    let buffer = Buffer::new(&"a".repeat(4096));
    for stop in [1, 2, 3, 4] {
        let calls = Cell::new(0);
        assert!(
            query
                .find(&buffer, &[], usize::MAX, &|| {
                    calls.set(calls.get() + 1);
                    calls.get() == stop
                })
                .is_none()
        );
        assert_eq!(calls.get(), stop);
    }
}

#[test]
fn match_across_a_rope_chunk_border_is_found() {
    let text = "a".repeat(5000);
    let buffer = Buffer::new(&text);
    let border = buffer.chunks(0..text.len()).unwrap().next().unwrap().len();
    assert!(border < text.len());
    let pattern = "a".repeat(5000);
    assert_eq!(
        literal(&pattern)
            .find(&buffer, &[], 100, &|| false)
            .unwrap()
            .ranges,
        vec![0..5000]
    );
}

#[test]
fn crlf_file_reports_the_same_offsets_as_its_lf_twin() {
    let query = regex("b$");
    assert_eq!(ranges(&query, "a\r\nb\r\nb"), ranges(&query, "a\nb\nb"));
}

#[test]
fn carriage_return_in_a_pattern_matches_only_lone_carriage_returns() {
    assert_eq!(ranges(&regex(r"\r"), "a\r\nb\rc"), vec![3..4]);
}

#[test]
fn crlf_pair_in_a_pattern_matches_a_line_break() {
    assert_eq!(ranges(&regex(r"a\r\nb"), "a\r\nb"), vec![0..3]);
    assert_eq!(ranges(&regex(r"\\r\n"), "\\r\n"), vec![0..3]);
}

#[test]
fn seek_wraps_forward_and_backward() {
    let buffer = Buffer::new("a a");
    let query = literal("a");
    assert_eq!(query.seek(&buffer, &[], 2, Seek::After), Some(0..1));
    assert_eq!(query.seek(&buffer, &[], 0, Seek::Before), Some(2..3));
    assert_eq!(query.seek(&buffer, &[], 2, Seek::AtOrAfter), Some(2..3));
    assert_eq!(query.seek(&buffer, &[0..1], 2, Seek::After), Some(0..1));
    assert_eq!(literal("z").seek(&buffer, &[], 0, Seek::After), None);
}

#[test]
fn seek_lands_only_on_matches_find_reports() {
    let buffer = Buffer::new("aaaaa");
    let query = literal("aa");
    let found = query.find(&buffer, &[], 100, &|| false).unwrap().ranges;
    for from in 0..=6 {
        for seek in [Seek::AtOrAfter, Seek::After, Seek::Before] {
            assert!(found.contains(&query.seek(&buffer, &[], from, seek).unwrap()));
        }
    }
}

#[test]
fn seek_after_an_empty_match_moves_to_the_next_position() {
    let buffer = Buffer::new("a\nb\n");
    assert_eq!(regex("^").seek(&buffer, &[], 0, Seek::After), Some(2..2));
    assert_eq!(regex("^").seek(&buffer, &[], 2, Seek::After), Some(4..4));
}

#[test]
fn seek_before_from_inside_a_match_lands_on_the_one_before() {
    assert_eq!(
        literal("aa").seek(&Buffer::new("aa aa"), &[], 4, Seek::Before),
        Some(3..5)
    );
}

fn expanded(query: &SearchQuery, text: &str, replacement: &str) -> String {
    let buffer = Buffer::new(text);
    let range = query.find(&buffer, &[], 1, &|| false).unwrap().ranges[0].clone();
    query
        .replacement(
            &buffer,
            &[],
            range,
            &ReplaceTemplate::parse(replacement, query).unwrap(),
        )
        .unwrap()
}

#[test]
fn literal_replacement_keeps_dollar_signs_and_backslashes() {
    assert_eq!(
        expanded(&literal("a"), "a", r"$1 ${name} $$ \u\n\r\n\\"),
        r"$1 ${name} $$ \u\n\r\n\\"
    );
}

#[test]
fn numbered_group_is_inserted() {
    assert_eq!(expanded(&regex("(a)(b)"), "ab", "$2:$1:$0"), "b:a:ab");
}

#[test]
fn two_digit_group_is_used_only_when_it_exists() {
    assert_eq!(expanded(&regex("(a)"), "a", "$12 $1a"), "a2 aa");
    assert_eq!(
        expanded(
            &regex("(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)"),
            "abcdefghijkl",
            "$12 ${12} $1a"
        ),
        "l l aa"
    );
}

#[test]
fn named_group_is_inserted() {
    assert_eq!(expanded(&regex("(?P<name>ế)"), "ế", "${name}"), "ế");
}

#[test]
fn doubled_dollar_is_one_dollar() {
    assert_eq!(expanded(&regex("a"), "a", "$$ $$$0"), "$ $a");
}

#[test]
fn unknown_group_is_an_error() {
    let query = regex("(a)");
    for text in [
        "$2",
        "${2}",
        "${missing}",
        "${}",
        "${99999999999999999999999999999}",
    ] {
        let error = ReplaceTemplate::parse(text, &query).unwrap_err();
        assert!(error.message.starts_with("Unknown group "));
        assert!(!error.message.contains('\n'));
    }
    assert_eq!(
        ReplaceTemplate::parse("$3", &query).unwrap_err().message,
        "Unknown group $3 in the replacement"
    );
}

#[test]
fn unterminated_brace_is_an_error() {
    assert!(ReplaceTemplate::parse("${name", &regex("a")).is_err());
}

#[test]
fn group_that_did_not_match_expands_to_nothing() {
    assert_eq!(expanded(&regex("(a)?b"), "b", "x$1y"), "xy");
}

#[test]
fn backslash_n_inserts_a_line_break() {
    assert_eq!(expanded(&regex("a"), "a", r"\n\t\\\$"), "\n\t\\$");
}

#[test]
fn crlf_escape_in_a_replacement_is_one_line_break() {
    assert_eq!(expanded(&regex("a"), "a", r"x\r\ny"), "x\ny");
    assert_eq!(expanded(&regex("a"), "a", r"\\r\n"), "\\r\n");
}

#[test]
fn unknown_escape_in_a_replacement_is_kept_as_written() {
    assert_eq!(expanded(&regex("a"), "a", "\\q\\r\\"), "\\q\\r\\");
}

#[test]
fn upper_and_lower_change_the_next_character_only() {
    assert_eq!(expanded(&regex("(ab)(CD)"), "abCD", r"\u$1\l$2"), "AbcD");
    assert_eq!(expanded(&regex("(a)?b"), "b", r"\u$1cd"), "Cd");
}

#[test]
fn upper_run_ends_at_the_end_marker() {
    assert_eq!(expanded(&regex("(ab)"), "ab", r"\U$1cd\Eef"), "ABCDef");
    assert_eq!(expanded(&regex("a"), "a", r"\LAB\uCD\EEF"), "abCdEF");
    assert_eq!(expanded(&regex("a"), "a", r"\Uab"), "AB");
}

#[test]
fn case_operators_handle_vietnamese_letters() {
    assert_eq!(
        expanded(&regex("(ế)(Ế)"), "ếẾ", r"\u$1\l$2 \Uế\E \LẾ\E"),
        "Ếế Ế ế"
    );
    assert_eq!(expanded(&regex("a"), "a", r"\ußx"), "SSx");
}

#[test]
fn trusted_match_expansion_preserves_capture_context() {
    for (pattern, text, replacement) in [
        (r"(a)$|(a)", "ab", "$1<$2>"),
        (r"\A(a)|(a)", "ba", "$1<$2>"),
        (r"(a.*\z)|(a)", "ab\ncd", "$1<$2>"),
        (r"(ế)\b", "ế Ế", r"\U$1\E"),
        (r"^|$|\b", "ab\ncd", "<$0>"),
        (r"(a*)", "baac", "$1"),
    ] {
        let query = regex(pattern);
        let buffer = Buffer::new(text);
        let template = ReplaceTemplate::parse(replacement, &query).unwrap();
        for range in query.find(&buffer, &[], 100, &|| false).unwrap().ranges {
            assert_eq!(
                query.replacement_for_match(&buffer, range.clone(), &template),
                query.replacement(&buffer, &[], range.clone(), &template),
                "{pattern} in {text:?} at {range:?}",
            );
        }
    }
}

#[test]
fn replacement_uses_the_scoped_canonical_sequence() {
    let query = literal("aa");
    let buffer = Buffer::new("aaa");
    let template = ReplaceTemplate::parse("X", &query).unwrap();
    let scope = std::iter::once(1..3).collect::<Vec<_>>();
    assert_eq!(
        query.replacement(&buffer, &scope, 1..3, &template),
        Some("X".into())
    );
    assert_eq!(query.replacement(&buffer, &scope, 0..2, &template), None);
    assert_eq!(query.replacement(&buffer, &[], 1..3, &template), None);
}

#[test]
fn replacement_for_a_range_that_is_not_a_match_is_none() {
    let query = literal("aa");
    let template = ReplaceTemplate::parse("b", &query).unwrap();
    let buffer = Buffer::new("aaaaa");
    assert_eq!(
        query.replacement(&buffer, &[], 0..2, &template),
        Some("b".into())
    );
    for range in [1..3, 0..1, 0..99, 5..5] {
        assert_eq!(query.replacement(&buffer, &[], range, &template), None);
    }
    assert_eq!(
        query.replacement(&Buffer::new("baaaa"), &[], 0..2, &template),
        None
    );
}

#[test]
fn replacements_expand_each_match_from_its_own_text() {
    let query = regex("([a-z]+)=([0-9]+)");
    let template = ReplaceTemplate::parse("$2:$1", &query).unwrap();
    assert_eq!(
        query
            .replacements(&Buffer::new("a=1 bb=22"), &[], &template, 100)
            .edits,
        vec![(0..3, "1:a".into()), (4..9, "22:bb".into())]
    );
}

#[test]
fn replacements_stop_at_the_limit_and_say_so() {
    let query = literal("a");
    let template = ReplaceTemplate::parse("b", &query).unwrap();
    let buffer = Buffer::new("aaa");
    let replacements = query.replacements(&buffer, &[], &template, 2);
    assert_eq!(
        replacements.edits,
        vec![(0..1, "b".into()), (1..2, "b".into())]
    );
    assert!(replacements.capped);
    assert!(!query.replacements(&buffer, &[], &template, 3).capped);
    assert!(query.replacements(&buffer, &[], &template, 0).capped);
}

#[test]
fn replacements_honour_the_scope() {
    let query = literal("aa");
    let template = ReplaceTemplate::parse("b", &query).unwrap();
    assert_eq!(
        query
            .replacements(
                &Buffer::new("aa aa aa"),
                &[0..1, 3..5, 6..8],
                &template,
                100
            )
            .edits,
        vec![(3..5, "b".into()), (6..8, "b".into())]
    );
}

#[test]
fn replacements_equal_find_plus_replacement_for_every_match() {
    for (pattern, text, replacement) in [
        ("(a+)", "aa a aaaa", "<$1>"),
        ("^", "a\nb\n", "// "),
        ("a*", "a e\u{302}\u{301} b", "x"),
        ("(ế)", "ế Ế", r"\U$1\E"),
    ] {
        let query = regex(pattern);
        let buffer = Buffer::new(text);
        let template = ReplaceTemplate::parse(replacement, &query).unwrap();
        let found = query.find(&buffer, &[], 100, &|| false).unwrap();
        let expected: Vec<_> = found
            .ranges
            .into_iter()
            .map(|range| {
                let replacement = query
                    .replacement(&buffer, &[], range.clone(), &template)
                    .unwrap();
                (range, replacement)
            })
            .collect();
        let actual = query.replacements(&buffer, &[], &template, 100);
        assert_eq!(actual.edits, expected);
        assert!(!actual.capped);
    }
}

#[test]
fn replace_transaction_applies_all_edits_in_one_step() {
    use std::time::Duration;
    let mut buffer = Buffer::new("cat cat");
    let mut selections = SelectionSet::caret(0);
    let before = selections.clone();
    let transaction = replace_transaction(
        &buffer,
        &selections,
        &[(0..3, "dog".into()), (4..7, "fox".into())],
    )
    .unwrap();
    let mut history = UndoHistory::new(Duration::from_millis(500));
    let applied = history
        .apply(
            &transaction,
            &mut buffer,
            &mut selections,
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    assert_eq!(applied.edits.len(), 2);
    assert_eq!(buffer.to_string(), "dog fox");
    assert_eq!(history.version(), 1);
    assert_eq!(history.undo(&mut buffer, &mut selections).unwrap().len(), 1);
    assert_eq!(buffer.to_string(), "cat cat");
    assert_eq!(selections, before);
    assert!(!history.can_undo());
}

fn apply_edits(
    text: &str,
    selections: SelectionSet,
    edits: &[(Range<usize>, String)],
) -> (Buffer, SelectionSet) {
    let mut buffer = Buffer::new(text);
    let transaction = replace_transaction(&buffer, &selections, edits).unwrap();
    let mut selections = selections;
    transaction.apply(&mut buffer, &mut selections).unwrap();
    (buffer, selections)
}

#[test]
fn replace_transaction_keeps_the_primary_at_index_zero() {
    let before = SelectionSet {
        selections: vec![
            Selection::caret(8),
            Selection::caret(0),
            Selection { anchor: 6, head: 4 },
        ],
    };
    let (_, after) = apply_edits("ab cd ef", before, &[(0..2, "longer".into())]);
    assert_eq!(
        after.selections,
        vec![
            Selection::caret(12),
            Selection::caret(6),
            Selection {
                anchor: 10,
                head: 8
            }
        ]
    );
    let (_, merged) = apply_edits(
        "abc",
        SelectionSet {
            selections: vec![Selection::caret(2), Selection::caret(1)],
        },
        &[(0..3, "x".into())],
    );
    assert_eq!(merged, SelectionSet::caret(1));
}

#[test]
fn caret_inside_a_replaced_match_moves_to_its_end() {
    let (_, after) = apply_edits("abcdef", SelectionSet::caret(2), &[(1..4, "Ế".into())]);
    assert_eq!(after, SelectionSet::caret(4));
    let (_, after) = apply_edits("abc", SelectionSet::caret(1), &[(1..1, "xy".into())]);
    assert_eq!(after, SelectionSet::caret(3));
}

#[test]
fn carets_after_a_replacement_shift_by_the_length_change() {
    let (_, after) = apply_edits(
        "abcdefghi",
        SelectionSet {
            selections: vec![Selection::caret(9), Selection::caret(3)],
        },
        &[(4..6, "".into()), (0..2, "long".into())],
    );
    assert_eq!(
        after.selections,
        vec![Selection::caret(9), Selection::caret(5)]
    );
}

#[test]
fn replacement_with_crlf_is_stored_as_lf() {
    let (buffer, after) = apply_edits("abc", SelectionSet::caret(3), &[(1..2, "x\r\ny".into())]);
    assert_eq!(buffer.to_string(), "ax\nyc");
    assert_eq!(after, SelectionSet::caret(5));
}

#[test]
fn replace_transaction_rejects_invalid_and_overlapping_ranges() {
    let buffer = Buffer::new("ếabc");
    for edits in [
        vec![(1..2, "x".into())],
        vec![(0..4, "x".into()), (3..5, "x".into())],
        vec![(7..8, "x".into())],
    ] {
        assert!(replace_transaction(&buffer, &SelectionSet::caret(0), &edits).is_err());
    }
}

#[test]
fn matches_at_the_very_start_and_end_of_the_text_are_found() {
    assert_eq!(ranges(&literal("ab"), "ab x ab"), vec![0..2, 5..7]);
    assert_eq!(ranges(&whole("ab"), "ab x ab"), vec![0..2, 5..7]);
    assert_eq!(ranges(&regex("b$"), "ab\nab"), vec![1..2, 4..5]);
    let buffer = Buffer::new("ab x ab");
    assert_eq!(
        literal("ab").seek(&buffer, &[], 0, Seek::Before),
        Some(5..7)
    );
    assert_eq!(literal("ab").seek(&buffer, &[], 5, Seek::After), Some(0..2));
    assert_eq!(
        literal("ab").seek(&buffer, &[], 7, Seek::AtOrAfter),
        Some(0..2)
    );
}

#[test]
fn zero_width_patterns_report_every_boundary_once() {
    assert_eq!(ranges(&regex(r"\b"), "ab cd"), vec![0..0, 2..2, 3..3, 5..5]);
    assert_eq!(ranges(&regex("$"), "a\nb"), vec![1..1, 3..3]);
    assert_eq!(ranges(&regex("$"), "a\n"), vec![1..1, 2..2]);
    let buffer = Buffer::new("ab cd");
    assert_eq!(regex(r"\b").seek(&buffer, &[], 2, Seek::After), Some(3..3));
    assert_eq!(regex(r"\b").seek(&buffer, &[], 5, Seek::After), Some(0..0));
    assert_eq!(regex(r"\b").seek(&buffer, &[], 0, Seek::Before), Some(5..5));
}

#[test]
fn replacements_of_zero_width_matches_insert_at_each_position() {
    let applied = |query: &SearchQuery, text: &str, replacement: &str| {
        let buffer = Buffer::new(text);
        let template = ReplaceTemplate::parse(replacement, query).unwrap();
        let edits = query
            .replacements(&buffer, &[], &template, usize::MAX)
            .edits;
        apply_edits(text, SelectionSet::caret(0), &edits)
            .0
            .to_string()
    };
    assert_eq!(applied(&regex("$"), "one\ntwo", ";"), "one;\ntwo;");
    assert_eq!(applied(&regex(r"\b"), "ab cd", "|"), "|ab| |cd|");
    assert_eq!(applied(&regex("a*"), "baac", "-"), "-b--c-");
    assert_eq!(expanded(&regex("^"), "abc", "[$0]"), "[]");
}

#[test]
fn regex_replacement_mixes_groups_with_literal_dollars() {
    let query = regex(r"(\d+) (\w+)");
    assert_eq!(expanded(&query, "12 cats", "$2=$1$"), "cats=12$");
    assert_eq!(expanded(&query, "12 cats", "$ $x"), "$ $x");
    assert_eq!(expanded(&query, "12 cats", "${1}0"), "120");
    assert_eq!(expanded(&query, "12 cats", "$10"), "120");
    assert_eq!(expanded(&query, "12 cats", "\\$1 $$1"), "$1 $1");
}

#[test]
fn case_insensitive_matching_covers_non_ascii_and_combining_marks() {
    assert_eq!(ranges(&literal("đ"), "Đ đ"), vec![0..2, 3..5]);
    assert_eq!(ranges(&literal("ƯỜNG"), "trường"), vec![2..9]);
    let nfd = "e\u{302}\u{301} E\u{302}\u{301}";
    assert_eq!(ranges(&literal("E\u{302}\u{301}"), nfd), vec![0..5, 6..11]);
    // Case folding never bridges normalisation forms.
    assert!(ranges(&literal("Ế"), nfd).is_empty());
    assert!(ranges(&literal("E\u{302}\u{301}"), "ế Ế").is_empty());
}

#[test]
fn whole_word_treats_digits_underscores_and_letters_as_word_characters() {
    assert_eq!(
        ranges(&whole("x"), "x1 1x x_ _x x. (x) x-y"),
        vec![12..13, 16..17, 19..20]
    );
    assert_eq!(ranges(&whole("v2"), "v2 v22 v2.0"), vec![0..2, 7..9]);
    assert_eq!(ranges(&whole("n"), "ăn n"), vec![4..5]);
}

#[test]
fn overlapping_candidates_yield_non_overlapping_matches() {
    assert_eq!(ranges(&literal("aba"), "ababa"), vec![0..3]);
    assert_eq!(ranges(&literal("aa"), "aaa"), vec![0..2]);
    let buffer = Buffer::new("ababa");
    for from in 0..=5 {
        assert_eq!(
            literal("aba").seek(&buffer, &[], from, Seek::After),
            Some(0..3)
        );
    }
}

#[test]
fn match_at_the_end_of_a_very_long_line_is_found() {
    let text = format!("{} Needle", "ế".repeat(400_000));
    let start = text.len() - "Needle".len();
    assert_eq!(ranges(&whole("needle"), &text), vec![start..text.len()]);
    let buffer = Buffer::new(&text);
    assert_eq!(
        literal("needle").seek(&buffer, &[], 0, Seek::AtOrAfter),
        Some(start..text.len())
    );
    assert_eq!(
        literal("needle").seek(&buffer, &[], 0, Seek::Before),
        Some(start..text.len())
    );
}

#[test]
fn scope_made_of_several_ranges_keeps_matches_in_each() {
    let buffer = Buffer::new("aa aa aa aa");
    let query = literal("aa");
    let found = query.find(&buffer, &[0..2, 6..11], 100, &|| false).unwrap();
    assert_eq!(found.ranges, vec![0..2, 6..8, 9..11]);
    assert!(
        query
            .find(&buffer, &[1..4], 100, &|| false)
            .unwrap()
            .ranges
            .is_empty()
    );
}
