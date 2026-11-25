use std::{fs, path::Path};

use tempest_json::{Draft, Mode, Node, NodeKind, SchemaSet, Severity, parse, validate};

struct Exclusion {
    draft: Draft,
    file: &'static str,
    case: &'static str,
    reason: &'static str,
}

const EXCLUDED: &[Exclusion] = &[
    Exclusion {
        draft: Draft::Draft2020,
        file: "unevaluatedItems.json",
        case: "unevaluatedItems with $dynamicRef (2020-12)",
        reason: "$dynamicRef and $dynamicAnchor are out of scope",
    },
    Exclusion {
        draft: Draft::Draft2020,
        file: "unevaluatedProperties.json",
        case: "unevaluatedProperties with $dynamicRef (2020)",
        reason: "$dynamicRef and $dynamicAnchor are out of scope",
    },
];

#[test]
fn draft_07_matches_the_official_validation_suite() {
    run(Draft::Draft7);
}

#[test]
fn draft_2020_12_matches_the_official_validation_suite() {
    run(Draft::Draft2020);
}

fn run(draft: Draft) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite/validation");
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    assert!(!files.is_empty());
    let mut matched_exclusions = vec![false; EXCLUDED.len()];
    let mut count = 0;
    let mut failures = Vec::new();
    for path in files {
        let file = path.file_name().unwrap().to_str().unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let data = parse(&text, Mode::Json);
        assert!(
            data.diagnostics().is_empty(),
            "{file}: {:?}",
            data.diagnostics()
        );
        for case in member(data.root().unwrap(), "tests").items() {
            if !compatible(case, draft) {
                continue;
            }
            let case_name = member(case, "description").string().unwrap();
            if let Some((index, exclusion)) = EXCLUDED.iter().enumerate().find(|(_, entry)| {
                entry.draft == draft && entry.file == file && entry.case == case_name
            }) {
                assert!(
                    !matched_exclusions[index],
                    "duplicate exclusion for {file}: {case_name}"
                );
                assert!(!exclusion.reason.is_empty());
                matched_exclusions[index] = true;
                continue;
            }
            let mut set = SchemaSet::new();
            if let Some(externals) = case.get("externalSchemas") {
                for external in externals.value().properties() {
                    let schema = schema_text(&text, external.value(), draft);
                    set.add(&external.key(), &schema)
                        .unwrap_or_else(|error| panic!("{file}: {case_name}: {error}"));
                }
            }
            let schema = schema_text(&text, member(case, "schema"), draft);
            let id = match set.add("https://tempest.test/schema", &schema) {
                Ok(id) => id,
                Err(error) => {
                    failures.push(format!("{file}: {case_name}: {error}"));
                    continue;
                }
            };
            for test in member(case, "tests").items() {
                let test_name = member(test, "description").string().unwrap();
                let instance = parse(&text[member(test, "data").range()], Mode::Json);
                let expected = member(test, "valid").boolean().unwrap();
                let diagnostics = validate(&set, id, &instance);
                let actual = diagnostics.iter().all(|d| d.severity != Severity::Error);
                count += 1;
                if actual != expected || !instance.diagnostics().is_empty() {
                    failures.push(format!(
                        "{file}: {case_name}: {test_name}: expected valid={expected}, got {diagnostics:?} and syntax diagnostics {:?}",
                        instance.diagnostics()
                    ));
                }
            }
        }
    }
    assert!(count > 0, "empty suite for {draft:?}");
    for (index, exclusion) in EXCLUDED.iter().enumerate() {
        if exclusion.draft == draft {
            assert!(
                matched_exclusions[index],
                "stale exclusion: {}: {}",
                exclusion.file, exclusion.case
            );
        }
    }
    assert!(
        failures.is_empty(),
        "{draft:?}, {} failures across {count} examples:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let excluded = matched_exclusions
        .iter()
        .filter(|&&matched| matched)
        .count();
    eprintln!("{draft:?}: {count} suite examples passed, {excluded} cases excluded");
}

fn member<'a>(node: Node<'a>, name: &str) -> Node<'a> {
    node.get(name).unwrap().value()
}

fn compatible(case: Node<'_>, draft: Draft) -> bool {
    let version = match draft {
        Draft::Draft7 => 7,
        Draft::Draft2020 => 2020,
    };
    let Some(rule) = case.get("compatibility") else {
        return true;
    };
    // Constraints are ordered. Apply the first one at or above the dialect,
    // or the last constraint if all of them are older.
    let rule = rule.value().string().unwrap();
    let mut matches = false;
    for constraint in rule.split(',') {
        let number = constraint.trim_start_matches(['<', '=']).parse().unwrap();
        matches = match constraint.as_bytes()[0] {
            b'<' => version <= number,
            b'=' => version == number,
            _ => version >= number,
        };
        if version <= number {
            break;
        }
    }
    matches
}

fn schema_text(source: &str, schema: Node<'_>, draft: Draft) -> String {
    let raw = &source[schema.range()];
    if draft == Draft::Draft7
        || schema.kind() != NodeKind::Object
        || schema.get("$schema").is_some()
    {
        return raw.to_owned();
    }
    let separator = if schema.properties().next().is_some() {
        ","
    } else {
        ""
    };
    format!(
        r#"{{"$schema":"https://json-schema.org/draft/2020-12/schema"{separator}{}"#,
        &raw[1..]
    )
}
