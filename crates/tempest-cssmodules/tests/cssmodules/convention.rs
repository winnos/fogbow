use tempest_cssmodules::{Convention, CssModule, Dialect};

use Convention::{AsIs, CamelCase, CamelCaseOnly, Dashes, DashesOnly};

fn parse(text: &str) -> CssModule {
    CssModule::parse(text, Dialect::Css)
}

#[test]
fn five_modes_map_originals_and_variants() {
    let text = ".foo-bar {} .foo_bar {}";
    let module = parse(text);
    for (mode, dashed, underscored, camel) in [
        (AsIs, true, true, &[][..]),
        (CamelCase, true, true, &[".foo-bar", ".foo_bar"][..]),
        (CamelCaseOnly, false, false, &[".foo-bar", ".foo_bar"][..]),
        (Dashes, true, true, &[".foo-bar"][..]),
        (DashesOnly, false, true, &[".foo-bar"][..]),
    ] {
        assert_eq!(!module.definitions("foo-bar", mode).is_empty(), dashed);
        assert_eq!(!module.definitions("foo_bar", mode).is_empty(), underscored);
        let actual: Vec<_> = module
            .definitions("fooBar", mode)
            .into_iter()
            .map(|location| &text[location.range])
            .collect();
        assert_eq!(actual, camel);
    }
}

#[test]
fn transforms_separator_runs_and_preserves_case_and_trailing_separators() {
    let module = parse(".foo--bar {} .foo- {} .FooBar-baz {} .fooBAR-baz {}");
    for label in ["fooBar", "foo-", "FooBarBaz", "fooBARBaz"] {
        assert_eq!(module.definitions(label, CamelCaseOnly).len(), 1, "{label}");
    }
    assert!(module.definitions("foo", CamelCaseOnly).is_empty());
}

#[test]
fn the_default_convention_resolves_dashed_classes() {
    let text = ".foo-bar {}";
    let module = parse(text);
    assert_eq!(Convention::default(), CamelCase);
    assert_eq!(
        &text[module.definitions("fooBar", Convention::default())[0]
            .range
            .clone()],
        ".foo-bar"
    );
}

#[test]
fn dotted_completion_requires_an_identifier() {
    let module =
        parse(r".foo-bar {} .café {} .foo‿bar {} .😀 {} .\31 no {} .\24 ok {} .default {}");
    let completions = module.completions(AsIs, "");
    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        ["café", "foo‿bar", "$ok", "default"]
    );
    for name in ["foo-bar", "1no", "😀"] {
        assert_eq!(module.definitions(name, AsIs).len(), 1);
    }
}

#[test]
fn colliding_labels_share_every_location_in_source_order() {
    let text = ".foo-bar {} .fooBar {} .foo-bar {}";
    let module = parse(text);
    let completions = module.completions(CamelCase, "foo");
    let [item] = completions.as_slice() else {
        panic!("expected one fooBar completion")
    };
    assert_eq!(item.label, "fooBar");
    assert_eq!(item.class, "foo-bar");
    assert_eq!(item.locations, module.definitions("fooBar", CamelCase));
    assert_eq!(
        item.locations
            .iter()
            .map(|location| &text[location.range.clone()])
            .collect::<Vec<_>>(),
        [".foo-bar", ".fooBar", ".foo-bar"]
    );
}

#[test]
fn identical_variants_only_appear_once() {
    let module = parse(".plain {}");
    assert_eq!(module.completions(CamelCase, "").len(), 1);
    assert_eq!(module.definitions("plain", CamelCase).len(), 1);
}

#[test]
fn completions_are_ordered_and_filtered_by_case_sensitive_prefix() {
    let module = parse(".zebra {} .foo_bar {} .FooBar {} .alfa {}");
    for (prefix, expected) in [
        ("", &["zebra", "foo_bar", "fooBar", "FooBar", "alfa"][..]),
        ("foo", &["foo_bar", "fooBar"][..]),
        ("Fo", &["FooBar"][..]),
    ] {
        let completions = module.completions(CamelCase, prefix);
        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn global_classes_do_not_supply_completions_or_definitions() {
    let module = parse(":global(.foo-bar) {} .fooBar {} :global(.gone) {}");
    let completions = module.completions(CamelCase, "");
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].class, "fooBar");
    assert_eq!(module.definitions("fooBar", CamelCase).len(), 1);
    assert!(module.definitions("gone", CamelCase).is_empty());
}
