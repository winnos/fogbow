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
    UPDATE `audit;log` SET end = 'written;';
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

#[test]
fn postgres_dollar_quoted_bodies_stay_whole() {
    let body = "DO $$ BEGIN PERFORM 1; PERFORM 2; END $$;";
    let input = format!("{body} SELECT identifier$part FROM example;");
    assert_eq!(
        texts(&input, Dialect::Postgres),
        [body, "SELECT identifier$part FROM example;"]
    );
}

#[test]
fn postgres_tagged_dollar_quotes_nest_by_tag() {
    let body = "SELECT $outer$inner $é_2$; nested quote $é_2$; $$; $outer$;";
    assert_eq!(
        texts(&format!("{body} SELECT 2;"), Dialect::Postgres),
        [body, "SELECT 2;"]
    );
}

#[test]
fn postgres_a_numbered_parameter_is_not_a_dollar_quote() {
    assert_eq!(
        texts("SELECT $1, $2; SELECT $1$; SELECT 3;", Dialect::Postgres),
        ["SELECT $1, $2;", "SELECT $1$;", "SELECT 3;"]
    );
}

#[test]
fn postgres_block_comments_nest() {
    let first = "SELECT /* outer /* inner ; */ still outer ; */ 1;";
    assert_eq!(
        texts(&format!("{first} SELECT 2;"), Dialect::Postgres),
        [first, "SELECT 2;"]
    );
}

#[test]
fn postgres_escape_strings_honour_backslashes() {
    let first = r"SELECT E'it\'; escaped', e'also\'; escaped';";
    let second = r"SELECT 'ordinary\';";
    assert_eq!(
        texts(&format!("{first} {second} SELECT 3;"), Dialect::Postgres),
        [first, second, "SELECT 3;"]
    );
}

#[test]
fn postgres_begin_atomic_bodies_stay_whole() {
    let first = "CREATE OR REPLACE FUNCTION f(x integer) RETURNS integer LANGUAGE SQL BEGIN /* note */ ATOMIC
        SELECT CASE x WHEN 1 THEN 2 ELSE 3 END;
        SELECT x;
    END;";
    assert_eq!(
        texts(
            &format!("{first} BEGIN; SELECT begin atomic; COMMIT;"),
            Dialect::Postgres
        ),
        [first, "BEGIN;", "SELECT begin atomic;", "COMMIT;"]
    );
    let quoted = "CREATE PROCEDURE p(begin atomic) LANGUAGE SQL AS $$SELECT 1;$$;";
    assert_eq!(
        texts(&format!("{quoted} SELECT 2;"), Dialect::Postgres),
        [quoted, "SELECT 2;"]
    );
}

#[test]
fn mysql_delimiter_directive_changes_the_terminator_and_is_not_sent() {
    let input = "  delimiter XX\r\nSELECT 'XX'XX\r\n\tDELIMITER ;\nSELECT 2;";
    let statements = split(input, Dialect::Mysql);
    assert_eq!(texts(input, Dialect::Mysql), ["SELECT 'XX'", "SELECT 2;"]);
    for statement in statements {
        assert_eq!(&input[statement.span], statement.text);
    }
    assert_eq!(
        texts("SELECT delimiter FROM example;", Dialect::Mysql),
        ["SELECT delimiter FROM example;"]
    );
}

#[test]
fn mysql_procedure_bodies_stay_whole_under_a_custom_delimiter() {
    let procedure = "CREATE PROCEDURE p() BEGIN SELECT 1; SELECT `a//;``b`; END";
    let input = format!("DELIMITER //\n{procedure}//\nDELIMITER ;\nCALL p();");
    assert_eq!(texts(&input, Dialect::Mysql), [procedure, "CALL p();"]);
}

#[test]
fn mysql_backslash_escapes_do_not_end_a_string() {
    let first = r#"SELECT 'it\'; escaped', "also\"; escaped";"#;
    assert_eq!(
        texts(&format!("{first} SELECT 2;"), Dialect::Mysql),
        [first, "SELECT 2;"]
    );
}

#[test]
fn mysql_hash_starts_a_comment() {
    assert_eq!(
        texts("# ;\n; SELECT 1 # ;\r\n; SELECT 2;", Dialect::Mysql),
        ["SELECT 1 # ;\r\n;", "SELECT 2;"]
    );
}

#[test]
fn mysql_double_dash_needs_following_whitespace() {
    assert_eq!(
        texts("SELECT 1--2; -- ;\nSELECT 3;", Dialect::Mysql),
        ["SELECT 1--2;", "-- ;\nSELECT 3;"]
    );
}

#[test]
fn mysql_versioned_comments_do_not_split() {
    assert_eq!(
        texts(
            "/*!40101 SET @message = ';' */; /*M!100100 SET @message = ';' */; /* ignored ; */;",
            Dialect::Mysql
        ),
        [
            "/*!40101 SET @message = ';' */;",
            "/*M!100100 SET @message = ';' */;"
        ]
    );
}

#[test]
fn sqlite_backslashes_do_not_escape_quotes() {
    let first = r"SELECT 'C:\', [a\], `b\`;";
    assert_eq!(
        texts(&format!("{first} SELECT 2;"), Dialect::Sqlite),
        [first, "SELECT 2;"]
    );
}

#[test]
fn mysql_backslashes_do_not_escape_backticks() {
    let first = r"SELECT `a\`;";
    assert_eq!(
        texts(&format!("{first} SELECT 2;"), Dialect::Mysql),
        [first, "SELECT 2;"]
    );
}

#[test]
fn sqlite_and_mysql_block_comments_do_not_nest() {
    for dialect in [Dialect::Sqlite, Dialect::Mysql] {
        assert_eq!(
            texts("SELECT /* /* */ 1; SELECT 2;", dialect),
            ["SELECT /* /* */ 1;", "SELECT 2;"]
        );
    }
}

#[test]
fn hash_and_unspaced_double_dash_comment_rules_belong_to_their_dialects() {
    for dialect in [Dialect::Sqlite, Dialect::Postgres] {
        assert_eq!(
            texts("SELECT 1 # 2; SELECT 3;", dialect),
            ["SELECT 1 # 2;", "SELECT 3;"]
        );
        assert_eq!(
            texts("SELECT 1--2; ;\nSELECT 3;", dialect),
            ["SELECT 1--2; ;\nSELECT 3;"]
        );
    }
}

#[test]
fn sqlite_trigger_identifier_with_dollar_keeps_following_statement_separate() {
    let trigger = "CREATE TRIGGER audit AFTER INSERT ON source BEGIN INSERT INTO audit$case VALUES (new.id); END;";
    let input = format!("{trigger} SELECT 1;");
    assert!(sqlite_complete(trigger));
    assert!(sqlite_complete("SELECT 1;"));
    assert_eq!(texts(&input, Dialect::Sqlite), [trigger, "SELECT 1;"]);
}
