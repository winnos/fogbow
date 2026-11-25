use tempest_json::{
    CompletionItem, CompletionKind, Documentation, LineIndex, Mode, SchemaSet, complete, parse,
};

const ROOT: &str = "https://example.test/root.json";

fn suggest(schema: &str, marked_source: &str) -> Vec<CompletionItem> {
    let mut set = SchemaSet::new();
    let id = set.add(ROOT, schema).unwrap();
    let offset = marked_source.find('|').unwrap();
    let source = marked_source.replacen('|', "", 1);
    complete(&set, id, &parse(&source, Mode::Json), offset)
}

fn labels(items: &[CompletionItem]) -> Vec<&str> {
    items.iter().map(|item| item.label.as_str()).collect()
}

fn doc(text: &str, markdown: bool) -> Option<Documentation> {
    Some(Documentation {
        text: text.into(),
        markdown,
    })
}

#[test]
fn keys_have_schema_order_metadata_and_safe_edit_ranges() {
    let schema = r#"{"properties":{"compilerOptions":{"properties":{
        "used":{},"strict":{"description":"Plain","markdownDescription":"**Strict**"},
        "old":{"deprecated":true},"hidden":{"doNotSuggest":true},"enabled":{}
    }}}}"#;
    let source = r#"{"compilerOptions":{"used":1,"st|rict":false}}"#;
    let items = suggest(schema, source);
    assert_eq!(labels(&items), ["strict", "old", "enabled"]);
    assert_eq!(items[0].documentation, doc("**Strict**", true));
    assert!(items[1].deprecated);
    assert_eq!(items[0].kind, CompletionKind::Property);
    assert_eq!(items[0].insert_text, r#""strict""#);
    let unmarked = source.replace('|', "");
    assert_eq!(&unmarked[items[0].replace.clone()], r#""strict""#);
    let source = r#"{"compilerOptions":{"|"#;
    assert_eq!(
        labels(&suggest(schema, source)),
        ["used", "strict", "old", "enabled"]
    );
}

#[test]
fn duplicate_existing_key_other_than_the_edited_occurrence_remains_excluded() {
    let schema = r#"{"properties":{"used":{},"next":{}}}"#;
    let items = suggest(schema, r#"{"used":1,"us|ed":2}"#);
    assert_eq!(labels(&items), ["next"]);
}

#[test]
fn unterminated_key_replacement_keeps_structure() {
    let schema = r#"{"properties":{"a":{"properties":{"strict":{}}}}}"#;
    let marked = r#"{"a": {"|}}"#;
    let mut source = marked.replace('|', "");
    let items = suggest(schema, marked);
    assert_eq!(labels(&items), ["strict"]);
    assert_eq!(&source[items[0].replace.clone()], "\"");
    source.replace_range(items[0].replace.clone(), &items[0].insert_text);
    assert_eq!(source, r#"{"a": {"strict"}}"#);

    for delim in ['}', ']', ',', ':'] {
        let marked = format!("{{\"a\": {{\"s|tr{delim}");
        let items = suggest(schema, &marked);
        let source = marked.replace('|', "");
        assert_eq!(&source[items[0].replace.clone()], "\"str");
        assert!(source[items[0].replace.end..].starts_with(delim));
    }
    let marked = r#"{"a":{"s|uffix"#;
    let items = suggest(schema, marked);
    assert_eq!(items[0].replace.end, marked.find('|').unwrap());
}

#[test]
fn cycles_terminate_and_visit_sets_reset_at_each_cursor_step() {
    let schema = r##"{
        "$ref":"#/definitions/node",
        "definitions":{"node":{"anyOf":[
            {"$ref":"#/definitions/node"},
            {"properties":{"child":{"$ref":"#/definitions/node"},"ready":{"type":"boolean"}}}
        ]}}
    }"##;
    let items = suggest(schema, r#"{"child":{"child": {|"#);
    assert_eq!(labels(&items), ["child", "ready"]);
    let items = suggest(schema, r#"{"child":{"ready": |"#);
    assert_eq!(labels(&items), ["true", "false"]);
}

#[test]
fn long_reference_chain_uses_a_bounded_stack() {
    use std::fmt::Write;

    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let mut schema = String::from(r##"{"$ref":"#/definitions/0","definitions":{"##);
            for index in 0..100_000 {
                write!(
                    schema,
                    "\"{index}\":{{\"$ref\":\"#/definitions/{}\"}},",
                    index + 1
                )
                .unwrap();
            }
            schema.push_str(r#""100000":{"properties":{"end":{}}}}}"#);
            assert_eq!(labels(&suggest(&schema, "{|")), ["end"]);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn draft_seven_ref_sibling_annotations_override_target_annotations() {
    let schema = r##"{
        "properties":{
            "strict":{"$ref":"#/definitions/boolean","markdownDescription":"**Local**","deprecated":false,"doNotSuggest":false},
            "pick":{"$ref":"#/definitions/choices","description":"Local","enumDescriptions":["Local enum"],
                "default":"local-default","examples":["local-example"],"const":"ignored"},
            "hidden":{"$ref":"#/definitions/boolean"}
        },
        "definitions":{
            "boolean":{"type":"boolean","markdownDescription":"**Target**","deprecated":true,"doNotSuggest":true},
            "choices":{"enum":["alpha"],"markdownEnumDescriptions":["**Target enum**"],
                "markdownDescription":"**Target**","default":"target-default","examples":["target-example"]}
        }
    }"##;
    let items = suggest(schema, "{|");
    assert_eq!(labels(&items), ["strict", "pick"]);
    assert_eq!(items[0].documentation, doc("**Local**", true));
    assert_eq!(items[1].documentation, doc("Local", false));
    assert!(!items[0].deprecated);
    let values = suggest(schema, r#"{"pick": |}"#);
    assert_eq!(
        labels(&values),
        [r#""alpha""#, r#""local-default""#, r#""local-example""#]
    );
    assert_eq!(values[0].documentation, doc("Local enum", false));
    assert_eq!(values[1].documentation, doc("Local", false));
}

#[test]
fn ref_sibling_default_keeps_fallback_target_documentation() {
    let schema = r##"{
        "$ref":"#/definitions/value","default":3,
        "definitions":{"value":{"default":4,"description":"The default value","deprecated":true}}
    }"##;
    let items = suggest(schema, "|");
    assert_eq!(labels(&items), ["3"]);
    assert_eq!(items[0].documentation, doc("The default value", false));
    assert!(items[0].deprecated);
}

#[test]
fn enum_const_default_examples_and_basic_type_values() {
    let schema = r#"{"properties":{"v":{
        "enum":["alpha", "beta", true],
        "const":{"s":"quote\" and newline\n","n":[2,null]},
        "default":true,"examples":["alpha",2],
        "enumDescriptions":["plain alpha","plain beta","Boolean"],
        "markdownEnumDescriptions":["**Alpha**"],
        "type":["boolean","null"]
    }}}"#;
    let source = r#"{"v": "b|e"}"#;
    let items = suggest(schema, source);
    assert_eq!(
        labels(&items),
        [
            r#""alpha""#,
            r#""beta""#,
            "true",
            r#"{"s":"quote\" and newline\n","n":[2,null]}"#,
            "2",
            "false",
            "null",
        ]
    );
    assert_eq!(items[0].documentation, doc("**Alpha**", true));
    assert_eq!(items[1].documentation, doc("plain beta", false));
    assert_eq!(items[2].documentation, doc("Boolean", false));
    let text = source.replace('|', "");
    for item in items {
        assert_eq!(item.kind, CompletionKind::Value);
        assert_eq!(&text[item.replace.clone()], "\"be\"");
        assert!(
            serde_json::from_str::<serde_json::Value>(&item.insert_text).is_ok(),
            "{item:?}"
        );
    }
}

#[test]
fn ref_and_combinator_paths_offer_declaration_ordered_union() {
    let schema = r##"{
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "$ref":"#/custom/root",
        "properties":{"own":{}},
        "allOf":[{"properties":{"z":{},"same":{}}},{"properties":{"a":{}}}],
        "anyOf":[{"properties":{"same":{},"any":{}}}],
        "oneOf":[{"properties":{"one":{}}}],
        "if":{"properties":{"condition":{}}},
        "then":{"properties":{"on":{}}},
        "else":{"properties":{"off":{}}},
        "custom":{"root":{"properties":{"referenced":{}}}}
    }"##;
    assert_eq!(
        labels(&suggest(schema, "{|}")),
        [
            "own",
            "referenced",
            "z",
            "same",
            "a",
            "any",
            "one",
            "condition",
            "on",
            "off"
        ]
    );
}

#[test]
fn property_paths_apply_exact_patterns_and_additional_fallbacks() {
    let schema = r#"{
        "properties":{"realm":{"enum":["exact"]}},
        "patternProperties":{"^r":{"enum":["pattern"]}},
        "additionalProperties":{"enum":["additional"]}
    }"#;
    assert_eq!(
        labels(&suggest(schema, r#"{"realm": |}"#)),
        [r#""exact""#, r#""pattern""#]
    );
    assert_eq!(
        labels(&suggest(schema, r#"{"other": |}"#)),
        [r#""additional""#]
    );

    let schema = r#"{
        "patternProperties":{"^(?![0-9]+$)[^.][\\s\\S]*$":{"enum":["unsupported"]},"^x":{"enum":["x"]}},
        "additionalProperties":{"enum":["additional"]}
    }"#;
    assert!(suggest(schema, r#"{"development": |}"#).is_empty());
    assert_eq!(labels(&suggest(schema, r#"{"xtra": |}"#)), [r#""x""#]);
}

#[test]
fn array_paths_use_homogeneous_tuple_and_prefix_schemas() {
    let schema = r#"{"items":{"properties":{"inside":{}}}}"#;
    assert_eq!(labels(&suggest(schema, "[{}, {|")), ["inside"]);

    let schema = r#"{"items":[{"const":1},{"const":2}],"additionalItems":{"const":3}}"#;
    assert_eq!(labels(&suggest(schema, "[|]")), ["1"]);
    assert_eq!(labels(&suggest(schema, "[1, |]")), ["2"]);
    assert_eq!(labels(&suggest(schema, "[1, 2, |]")), ["3"]);

    let schema = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema",
        "prefixItems":[{"const":false}],"items":{"type":"null"}}"#;
    assert_eq!(labels(&suggest(schema, "[|]")), ["false"]);
    assert_eq!(labels(&suggest(schema, "[false, |]")), ["null"]);
}

#[test]
fn completion_re_resolves_cross_document_refs_after_add_or_replace() {
    let mut set = SchemaSet::new();
    let id = set.add(ROOT, r#"{"$ref":"target.json"}"#).unwrap();
    let source = "{";
    let document = parse(source, Mode::Json);
    assert!(complete(&set, id, &document, 1).is_empty());
    let target = set
        .add(
            "https://example.test/target.json",
            r#"{"properties":{"first":{}}}"#,
        )
        .unwrap();
    assert_eq!(labels(&complete(&set, id, &document, 1)), ["first"]);
    set.add(
        "https://example.test/target.json",
        r#"{"properties":{"second":{}}}"#,
    )
    .unwrap();
    assert_eq!(labels(&complete(&set, id, &document, 1)), ["second"]);
    assert!(complete(&set, target, &document, 1).is_empty());
}

#[test]
fn byte_replacements_convert_to_utf16_through_line_index() {
    let schema = r#"{"properties":{"🎐":{},"escaped\"key":{}}}"#;
    let marked = r#"{"🎐":0,"|p":false}"#;
    let source = marked.replace('|', "");
    let items = suggest(schema, marked);
    let index = LineIndex::new(&source);
    let range = items[0].replace.clone();
    let start = index.position(range.start);
    let end = index.position(range.end);
    assert_eq!(start.utf16_column, 8);
    assert_eq!(end.utf16_column, 11);
    assert_eq!(
        index.offset(start.line, start.utf16_column),
        Some(range.start)
    );
    assert_eq!(index.offset(end.line, end.utf16_column), Some(range.end));
    assert_eq!(items[0].insert_text, r#""escaped\"key""#);
}

#[test]
fn comments_closed_containers_and_invalid_offsets_leave_no_completion_site() {
    let schema = r#"{"properties":{"next":{}}}"#;
    assert!(suggest(schema, "{}|").is_empty());
    assert!(suggest(schema, "{/* | */}").is_empty());
    assert!(suggest(schema, "{// |comment\n}").is_empty());
    let mut set = SchemaSet::new();
    let id = set.add(ROOT, schema).unwrap();
    let doc = parse(r#"{"🎐":0}"#, Mode::Json);
    assert!(complete(&set, id, &doc, 3).is_empty());
    assert!(complete(&set, id, &doc, usize::MAX).is_empty());
}
