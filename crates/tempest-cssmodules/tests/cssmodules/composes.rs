use tempest_cssmodules::{ComposesFrom, Composition, CssModule, Dialect};

fn parse(text: &str) -> CssModule {
    CssModule::parse(text, Dialect::Css)
}

#[test]
fn records_local_names_in_order() {
    let module = parse(".x { composes: a /* separate */ b }");
    assert_eq!(
        module.classes()[0].compositions,
        [Composition {
            names: vec!["a".into(), "b".into()],
            from: ComposesFrom::Local
        }]
    );
}

#[test]
fn records_global_and_file_sources() {
    for (value, from) in [
        ("a from global", ComposesFrom::Global),
        (
            "a from './x.module.css'",
            ComposesFrom::File("./x.module.css".into()),
        ),
        (
            "a from \"./x.module.css\"",
            ComposesFrom::File("./x.module.css".into()),
        ),
    ] {
        let module = parse(&format!(".x {{ composes: {value}; }}"));
        assert_eq!(
            module.classes()[0].compositions,
            [Composition {
                names: vec!["a".into()],
                from
            }]
        );
    }
}

#[test]
fn attaches_a_declaration_to_each_selector_class_once() {
    let module = parse(".x, .y .x { composes: a; } .z {}");
    assert_eq!(module.classes()[0].compositions.len(), 1);
    assert_eq!(
        module.classes()[0].compositions,
        module.classes()[1].compositions
    );
    assert!(module.classes()[2].compositions.is_empty());
}

#[test]
fn composing_a_name_does_not_create_a_class() {
    let module = parse(".x { composes: missing from \"./another.module.css\"; }");
    assert_eq!(module.classes().len(), 1);
    assert_eq!(module.classes()[0].name, "x");
    assert_eq!(module.classes()[0].compositions[0].names, ["missing"]);
}

#[test]
fn keeps_multiple_declarations_in_source_order() {
    let module = parse(".x { composes: a; composes: b from global;");
    let compositions = &module.classes()[0].compositions;
    assert_eq!(compositions.len(), 2);
    assert_eq!(compositions[0].names, ["a"]);
    assert_eq!(compositions[1].names, ["b"]);
}

#[test]
fn local_scope_and_nested_suffix_rules_carry_their_compositions() {
    let module = parse(
        ":local(.x) { composes: a b from \"./o.module.css\"; } :global(.g) .y { composes: c; }",
    );
    let x = &module.classes()[0];
    assert_eq!(
        (x.name.as_str(), x.mode),
        ("x", tempest_cssmodules::ClassMode::Local)
    );
    assert_eq!(
        x.compositions,
        [Composition {
            names: vec!["a".into(), "b".into()],
            from: ComposesFrom::File("./o.module.css".into())
        }]
    );
    let y = module
        .classes()
        .iter()
        .find(|class| class.name == "y")
        .unwrap();
    assert_eq!(y.compositions[0].names, ["c"]);

    let module = CssModule::parse(".btn { &-primary { composes: base; } }", Dialect::Scss);
    let primary = &module.classes()[1];
    assert_eq!(primary.name, "btn-primary");
    assert_eq!(primary.compositions[0].names, ["base"]);
    assert!(module.classes()[0].compositions.is_empty());
}

#[test]
fn bare_parent_rules_compose_onto_the_enclosing_classes() {
    for dialect in [Dialect::Scss, Dialect::Less] {
        let module = CssModule::parse(
            ".a, .b { & /* parent */ { composes: shared; & { composes: extra; } } .child { composes: own; } }",
            dialect,
        );
        assert_eq!(module.classes().len(), 3);
        for class in &module.classes()[..2] {
            let names: Vec<_> = class
                .compositions
                .iter()
                .flat_map(|item| &item.names)
                .collect();
            assert_eq!(names, &["shared", "extra"], "{dialect:?}: {}", class.name);
        }
        let child = &module.classes()[2];
        assert_eq!(child.name, "child");
        assert_eq!(child.compositions[0].names, ["own"]);
    }
}
