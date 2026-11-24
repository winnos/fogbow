use std::ffi::CString;

use proptest::prelude::*;
use tempest_db::{Dialect, split};

fn texts(input: &str, dialect: Dialect) -> Vec<&str> {
    split(input, dialect)
        .into_iter()
        .map(|statement| statement.text)
        .collect()
}

#[test]
fn common_semicolons_inside_strings_comments_and_quoted_identifiers_do_not_split() {
    let first = "SELECT 'it''s; fine', \"an\"\";identifier\" /* ; */;";
    let second = "-- ; from here\nSELECT 2;";
    let input = format!("{first} \n {second}");
    for dialect in [Dialect::Sqlite, Dialect::Postgres, Dialect::Mysql] {
        assert_eq!(texts(&input, dialect), [first, second]);
    }
}

#[test]
fn common_empty_and_comment_only_chunks_are_dropped() {
    assert_eq!(
        texts(
            " ; /* comment */ ; -- ;\n ; SELECT 1; /* end */",
            Dialect::Sqlite
        ),
        ["SELECT 1;"]
    );
}

#[test]
fn common_spans_index_the_original_bytes() {
    let input = " \n  SELECT 'é';\tSELECT '雪' \r\n";
    let statements = split(input, Dialect::Sqlite);
    assert_eq!(statements[0].span, 4..16);
    assert_eq!(statements[1].span, 17..29);
    for statement in statements {
        assert_eq!(&input[statement.span], statement.text);
    }
}

#[test]
fn common_unterminated_input_yields_a_final_statement_without_panicking() {
    for tail in ["SELECT '雪;", "SELECT \"雪;", "SELECT 2 /* ;"] {
        let input = format!("SELECT 1; {tail}");
        assert_eq!(texts(&input, Dialect::Sqlite), ["SELECT 1;", tail]);
    }
}

proptest! {
    #[test]
    fn common_arbitrary_input_never_panics_and_spans_stay_ordered(input in any::<String>()) {
        for dialect in [Dialect::Sqlite, Dialect::Postgres, Dialect::Mysql] {
            let mut end = 0;
            for statement in split(&input, dialect) {
                let span = statement.span;
                prop_assert!(end <= span.start && span.start < span.end);
                prop_assert!(input.is_char_boundary(span.start));
                prop_assert!(input.is_char_boundary(span.end));
                end = span.end;
                prop_assert_eq!(&input[span], statement.text);
            }
        }
    }
}

const TRIGGER: &str = "CREATE TEMP TRIGGER log_insert AFTER INSERT ON [some;table]
BEGIN
    INSERT INTO `audit;log` VALUES (CASE WHEN NEW.x > 0 THEN CASE WHEN NEW.x > 1
        THEN 'large;' ELSE 'small;' END ELSE 'zero;' END);
    UPDATE `audit;log` SET label = 'written;';
END;";

#[test]
fn sqlite_trigger_bodies_stay_whole() {
    let input = format!("{TRIGGER}\nSELECT * FROM [some;table], `audit;``log`;");
    assert_eq!(
        texts(&input, Dialect::Sqlite),
        [TRIGGER, "SELECT * FROM [some;table], `audit;``log`;"]
    );
}

fn sqlite_complete(sql: &str) -> bool {
    let sql = CString::new(sql).unwrap();
    // SQLite reads the NUL-terminated string only during this call.
    unsafe { rusqlite::ffi::sqlite3_complete(sql.as_ptr()) != 0 }
}

#[test]
fn sqlite_every_chunk_is_complete_and_no_inner_prefix_is() {
    for input in [
        format!("-- setup\n{TRIGGER} SELECT 'another;statement';"),
        "CREATE TABLE [items;table] (x); INSERT INTO [items;table] VALUES ('x;');".into(),
    ] {
        let chunks = split(&input, Dialect::Sqlite);
        for chunk in &chunks {
            assert!(sqlite_complete(chunk.text), "{}", chunk.text);
            for (pos, _) in chunk.text.match_indices(';') {
                if pos + 1 < chunk.text.len() {
                    assert!(!sqlite_complete(&chunk.text[..=pos]), "{}", chunk.text);
                }
            }
        }
        assert_eq!(chunks.len(), 2);
    }
}
