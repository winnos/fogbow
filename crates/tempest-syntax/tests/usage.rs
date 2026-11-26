use std::{ops::Range, path::Path};

use tempest_syntax::{SyntaxState, UsageKind, language_for_path, usage_kind, usage_kinds};
use tempest_text::Buffer;

use UsageKind::{Import, Read, Write};

fn bytes(source: &str, name: &str) -> Range<usize> {
    let start = source.find(name).unwrap();
    start..start + name.len()
}

fn classify(path: &str, source: &str, names: &[&str]) -> Vec<Option<UsageKind>> {
    let ranges: Vec<_> = names.iter().map(|name| bytes(source, name)).collect();
    usage_kinds(Path::new(path), &Buffer::new(source), &ranges)
}

#[test]
fn default_named_and_namespace_imports_are_imports() {
    let source = "import Default, { Named as Alias } from 'lib'; import * as Namespace from 'lib';";
    assert_eq!(
        classify("a.ts", source, &["Default", "Named", "Alias", "Namespace"]),
        [Some(Import); 4]
    );
}

#[test]
fn a_re_export_with_a_source_is_an_import_and_a_local_export_is_a_read() {
    let source = "export { Remote as Public } from 'lib'; export { Local as Renamed };";
    assert_eq!(
        classify("a.ts", source, &["Remote", "Public", "Local", "Renamed"]),
        [Some(Import), Some(Import), Some(Read), Some(Read)]
    );
}

#[test]
fn assignment_compound_assignment_and_update_are_writes() {
    let source = "plain = rhs; compound += amount; ++prefix; postfix--;";
    assert_eq!(
        classify(
            "a.ts",
            source,
            &["plain", "compound", "prefix", "postfix", "rhs", "amount"]
        ),
        [
            Some(Write),
            Some(Write),
            Some(Write),
            Some(Write),
            Some(Read),
            Some(Read)
        ]
    );
}

#[test]
fn for_in_and_for_of_targets_are_writes() {
    let source = "for (item of values) {} for ({ key: bound } in object) {}";
    for path in ["a.js", "a.jsx", "a.ts", "a.tsx"] {
        assert_eq!(
            classify(path, source, &["item", "values", "key", "bound", "object"]),
            [Some(Write), Some(Read), Some(Read), Some(Write), Some(Read)],
            "{path}"
        );
    }
}

#[test]
fn a_declarator_with_a_value_is_a_write_and_one_without_is_a_read() {
    let source = "let initialized: ValueType = seed; let pending;";
    assert_eq!(
        classify(
            "a.ts",
            source,
            &["initialized", "ValueType", "seed", "pending"]
        ),
        [Some(Write), Some(Read), Some(Read), Some(Read)]
    );
}

#[test]
fn a_destructuring_target_is_a_write() {
    let source = "({ short, key: [bound = fallback], ...rest } = source); const { assigned = init } = input;";
    assert_eq!(
        classify(
            "a.ts",
            source,
            &[
                "short", "key", "bound", "fallback", "rest", "source", "assigned", "init"
            ]
        ),
        [
            Some(Write),
            Some(Read),
            Some(Write),
            Some(Read),
            Some(Write),
            Some(Read),
            Some(Write),
            Some(Read)
        ]
    );
}

#[test]
fn a_member_property_on_the_left_is_a_write_and_its_object_is_a_read() {
    let source = "receiver.middle.finalProp = value; updateObject.counter++;";
    assert_eq!(
        classify(
            "a.ts",
            source,
            &[
                "receiver",
                "middle",
                "finalProp",
                "value",
                "updateObject",
                "counter"
            ]
        ),
        [
            Some(Read),
            Some(Read),
            Some(Write),
            Some(Read),
            Some(Read),
            Some(Write)
        ]
    );
}

#[test]
fn call_arguments_type_positions_and_jsx_names_are_reads() {
    let source = "render(arg); type Alias = Model; const view = <Widget {...props}/>; const obj = { shorthand };";
    assert_eq!(
        classify(
            "a.tsx",
            source,
            &["arg", "Model", "Widget", "props", "shorthand"]
        ),
        [Some(Read); 5]
    );
}

#[test]
fn the_same_rules_hold_in_js_jsx_ts_and_tsx() {
    let source = "import dependency from 'lib'; written = dependency; use(readable);";
    for path in ["a.js", "a.jsx", "a.ts", "a.tsx"] {
        assert_eq!(
            classify(path, source, &["dependency", "written", "readable"]),
            [Some(Import), Some(Write), Some(Read)],
            "{path}"
        );
    }
}

#[test]
fn a_json_file_and_an_unknown_extension_have_no_kind() {
    let source = r#"{"alpha":"beta"}"#;
    for path in ["a.json", "a.unknown"] {
        assert_eq!(classify(path, source, &["alpha", "beta"]), [None, None]);
    }
    let tree = SyntaxState::new(language_for_path("a.json").unwrap(), &Buffer::new(source))
        .unwrap()
        .snapshot();
    assert_eq!(usage_kind(&tree, bytes(source, "alpha")), None);
}

#[test]
fn a_range_in_a_string_or_comment_or_out_of_bounds_has_no_kind() {
    let source = "let useful = 'string'; // comment\n";
    let tree = SyntaxState::new(language_for_path("a.ts").unwrap(), &Buffer::new(source))
        .unwrap()
        .snapshot();
    for range in [
        bytes(source, "string"),
        bytes(source, "comment"),
        source.len()..source.len() + 1,
        Range { start: 6, end: 5 },
        0..source.len(),
    ] {
        assert_eq!(usage_kind(&tree, range), None);
    }
}

#[test]
fn ranges_are_bytes_of_the_normalized_buffer_in_a_crlf_file() {
    let buffer = Buffer::new("// tiếng\r\nlet tên = 값;\r\n");
    let normalized = "// tiếng\nlet tên = 값;\n";
    assert_eq!(
        usage_kinds(
            Path::new("a.ts"),
            &buffer,
            &[bytes(normalized, "tên"), bytes(normalized, "값")]
        ),
        [Some(Write), Some(Read)]
    );
}

#[test]
fn classifier_node_kinds_exist_in_their_grammars() {
    let common = [
        "identifier",
        "property_identifier",
        "shorthand_property_identifier",
        "shorthand_property_identifier_pattern",
        "import_statement",
        "import_clause",
        "import_specifier",
        "namespace_import",
        "export_specifier",
        "export_statement",
        "member_expression",
        "assignment_expression",
        "augmented_assignment_expression",
        "update_expression",
        "for_in_statement",
        "variable_declarator",
        "array_pattern",
        "object_pattern",
        "rest_pattern",
        "pair_pattern",
        "assignment_pattern",
        "object_assignment_pattern",
    ];
    for (path, specific) in [
        ("guard.js", &[][..]),
        ("guard.jsx", &[][..]),
        ("guard.ts", &["type_identifier"][..]),
        ("guard.tsx", &["type_identifier"][..]),
    ] {
        let grammar = &language_for_path(path).unwrap().grammar;
        for kind in common.into_iter().chain(specific.iter().copied()) {
            let id = grammar.id_for_node_kind(kind, true);
            assert_ne!(id, 0, "{path} is missing node kind {kind}");
            assert_eq!(grammar.node_kind_for_id(id), Some(kind), "{path}");
        }
        for field in ["argument", "left", "name", "property", "source", "value"] {
            assert!(
                grammar.field_id_for_name(field).is_some(),
                "{path} is missing field {field}"
            );
        }
    }
}
