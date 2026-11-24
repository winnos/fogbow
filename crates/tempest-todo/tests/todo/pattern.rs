use super::{scan, texts};
use std::path::Path;
use tempest_todo::{Pattern, Patterns, scan_text};

#[test]
fn todo_and_fixme_match_case_insensitively() {
    let items = scan("a.ts", "// tOdO: clean up\n// fixme: fix it");
    assert_eq!(texts(&items), ["tOdO: clean up", "fixme: fix it"]);
    assert_eq!(items[0].pattern, "TODO");
    assert_eq!(items[1].pattern, "FIXME");
}

#[test]
fn todo_must_be_a_whole_word() {
    let items = scan(
        "a.ts",
        "// TODOing fooTODO TODO_ todoé (TODO): valid\n// FIXME2",
    );
    assert_eq!(texts(&items), ["TODO): valid"]);
}

#[test]
fn user_pattern_respects_its_case_flag() {
    let patterns = Patterns::new(&[
        Pattern {
            name: "Strict".into(),
            regex: "STRICT".into(),
            case_sensitive: true,
        },
        Pattern {
            name: "Flexible".into(),
            regex: "FLEXIBLE".into(),
            case_sensitive: false,
        },
    ])
    .unwrap();
    let source = "// strict: skip\n// STRICT: keep\n// flexible: keep";
    let items = scan_text(Path::new("a.js"), source, &patterns).unwrap();
    assert_eq!(texts(&items), ["STRICT: keep", "flexible: keep"]);
    assert_eq!(patterns.names(), ["TODO", "FIXME", "Strict", "Flexible"]);
}

#[test]
fn user_pattern_optimize_example_from_the_spec_matches() {
    let patterns = Patterns::new(&[Pattern {
        name: "Optimize".into(),
        regex: r"\boptimize\b.*".into(),
        case_sensitive: false,
    }])
    .unwrap();
    let source = "const s = 'optimize this';\n// please optimize this next\n// optimizer skip";
    let items = scan_text(Path::new("a.js"), source, &patterns).unwrap();
    assert_eq!(texts(&items), ["optimize this next"]);
    assert_eq!(items[0].pattern, "Optimize");
}

#[test]
fn invalid_user_regex_is_reported_by_name() {
    let Err(error) = Patterns::new(&[Pattern {
        name: "Broken".into(),
        regex: "[".into(),
        case_sensitive: false,
    }]) else {
        panic!("invalid pattern was accepted");
    };
    assert_eq!(error.name, "Broken");
    assert!(!error.message.is_empty());
    assert!(error.to_string().contains("Broken"));
}

#[test]
fn leftmost_match_decides_the_pattern() {
    let patterns = Patterns::new(&[
        Pattern {
            name: "Review".into(),
            regex: "REVIEW|TODO".into(),
            case_sensitive: true,
        },
        Pattern {
            name: "Second review".into(),
            regex: "REVIEW".into(),
            case_sensitive: true,
        },
    ])
    .unwrap();
    let source = "// FIXME then TODO\n// REVIEW then TODO\n// TODO shares the beginning\n\
                  /* no marker */ /* FIXME: first */ /* TODO: later */";
    let items = scan_text(Path::new("a.js"), source, &patterns).unwrap();
    let names: Vec<_> = items.iter().map(|item| item.pattern.as_str()).collect();
    assert_eq!(names, ["FIXME", "Review", "TODO", "FIXME"]);
    assert_eq!(items[0].text, "FIXME then TODO");
    assert_eq!(items[3].text, "FIXME: first");
}
