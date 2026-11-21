use std::{cell::Cell, ops::Range};

use tempest_text::{Buffer, SearchOptions, SearchQuery, Seek, escape};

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
