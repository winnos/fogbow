use tempest_json::{Mode, Node, NodeKind, parse};

#[test]
fn missing_separator_and_value_are_recovered() {
    let source = r#"{"a": 1 "b": }"#;
    let doc = parse(source, Mode::Json);
    let root = doc.root().unwrap();
    assert_eq!(root.get("a").unwrap().value().number(), Some(1.0));
    let missing = root.get("b").unwrap().value();
    assert_eq!(missing.kind(), NodeKind::Missing);
    assert_eq!(missing.range(), 13..13);
    assert_eq!(doc.diagnostics().len(), 2);
    assert_eq!(doc.diagnostics()[0].range, 8..8);
    assert_eq!(doc.diagnostics()[1].range, 13..13);
    assert!(root.to_value().is_none());
}

#[test]
fn protects_structure_and_keeps_partial_keys() {
    let source = "{\"name\": \"x\", \"pa";
    let doc = parse(source, Mode::Json);
    let root = doc.root().unwrap();
    assert_eq!(root.range(), 0..source.len());
    assert_eq!(root.get("pa").unwrap().value().kind(), NodeKind::Missing);

    let source = r#"{"a" 1, "b": invalid value, "?": [1}, "ignored""#;
    let doc = parse(source, Mode::Json);
    let root = doc.root().unwrap();
    assert_eq!(root.get("a").unwrap().value().number(), Some(1.0));
    let first = root.get("b").unwrap().value();
    assert_eq!(first.kind(), NodeKind::Error);
    assert_eq!(&source[first.range()], "invalid value");
    assert_eq!(root.get("?").unwrap().value().items().len(), 1);
    assert_eq!(root.kind(), NodeKind::Object);
    assert!(
        doc.diagnostics()
            .last()
            .unwrap()
            .message
            .contains("after the root")
    );
}

#[test]
fn hundred_thousand_containers_are_bounded() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let source = "[".repeat(100_000) + &"]".repeat(100_000);
            let doc = parse(&source, Mode::Json);
            assert_eq!(doc.diagnostics().len(), 1);
            assert!(doc.diagnostics()[0].message.contains("nesting limit"));
            assert_eq!(doc.node_at(150_000).unwrap().kind(), NodeKind::Error);
            assert!(doc.root().unwrap().to_value().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn single_byte_edits_preserve_source_ranges_in_every_mode() {
    for &source in super::differential::CORPUS {
        for i in 0..=source.len() {
            for insert in [false, true] {
                let mut bytes = source.as_bytes().to_vec();
                if insert {
                    bytes.insert(i, b'}');
                } else if i < bytes.len() {
                    bytes.remove(i);
                }
                let edited = String::from_utf8_lossy(&bytes);
                for mode in [Mode::Json, Mode::Jsonc, Mode::Json5] {
                    let doc = parse(&edited, mode);
                    for token in doc.tokens() {
                        assert!(edited.get(token.range.clone()).is_some());
                    }
                    for diagnostic in doc.diagnostics() {
                        assert!(edited.get(diagnostic.range.clone()).is_some());
                    }
                    if let Some(root) = doc.root() {
                        check_ranges(&edited, root);
                    }
                }
            }
        }
    }
}

fn check_ranges(source: &str, node: Node<'_>) {
    let outer = node.range();
    assert!(source.get(outer.clone()).is_some());
    for property in node.properties() {
        let range = property.range();
        assert!(range.start >= outer.start && range.end <= outer.end);
        assert!(source.get(property.key_range()).is_some());
        check_ranges(source, property.value());
    }
    for child in node.items() {
        assert!(child.range().start >= outer.start && child.range().end <= outer.end);
        check_ranges(source, child);
    }
}
