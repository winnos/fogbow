use tempest_cssmodules::{ClassMode, CssModule, Dialect};

fn names(text: &str, dialect: Dialect) -> Vec<String> {
    CssModule::parse(text, dialect)
        .classes()
        .iter()
        .map(|class| class.name.clone())
        .collect()
}

#[test]
fn suffixes_have_raw_parent_reference_locations_in_scss_and_less() {
    let text = ".btn { &-primary {} &__icon {} &--big {} }";
    for dialect in [Dialect::Scss, Dialect::Less] {
        assert_eq!(
            names(text, dialect),
            ["btn", "btn-primary", "btn__icon", "btn--big"]
        );
        let module = CssModule::parse(text, dialect);
        for (class, token) in module.classes()[1..]
            .iter()
            .zip(["&-primary", "&__icon", "&--big"])
        {
            assert_eq!(&text[class.locations[0].range.clone()], token);
        }
    }
}

#[test]
fn suffixes_accumulate_across_nested_rules() {
    assert_eq!(
        names(".a { &-b { &-c {} } }", Dialect::Scss),
        ["a", "a-b", "a-b-c"]
    );
}

#[test]
fn suffixes_expand_the_classes_in_comma_parents() {
    assert_eq!(
        names(".a, .b, .child .a { &-x {} }", Dialect::Scss),
        ["a", "b", "child", "a-x", "b-x"]
    );
    let text = ".g :global, .l, div { &-x { &-y {} } }";
    let module = CssModule::parse(text, Dialect::Scss);
    let expanded: Vec<_> = module.classes()[2..]
        .iter()
        .map(|class| (&*class.name, class.mode))
        .collect();
    assert_eq!(
        expanded,
        [
            ("g-x", ClassMode::Global),
            ("l-x", ClassMode::Local),
            ("g-x-y", ClassMode::Global),
            ("l-x-y", ClassMode::Local),
        ]
    );
}

#[test]
fn suffixes_require_a_parent_ending_in_a_class() {
    for parent in ["div", ".a:hover", ".a:not(.b)", ".a[attr]", ".a#name"] {
        let text = format!("{parent} {{ &-x {{}} }}");
        assert!(
            names(&text, Dialect::Scss)
                .iter()
                .all(|name| !name.ends_with("-x")),
            "{parent}"
        );
    }
}

#[test]
fn ordinary_nested_and_parent_selectors_keep_written_classes() {
    assert_eq!(
        names(".a { .b {} &.c {} & > .d {} & { &-x {} } }", Dialect::Scss),
        ["a", "b", "c", "d", "a-x"]
    );
}

#[test]
fn parent_mode_is_inherited_after_the_parent_reference() {
    let text = ":global { .x {} } .a :global { .g {} } :global .b { .y & .z {} }";
    let module = CssModule::parse(text, Dialect::Less);
    let actual: Vec<_> = module
        .classes()
        .iter()
        .map(|class| (&*class.name, class.mode))
        .collect();
    assert_eq!(
        actual,
        [
            ("x", ClassMode::Global),
            ("a", ClassMode::Local),
            ("g", ClassMode::Global),
            ("b", ClassMode::Global),
            ("y", ClassMode::Local),
            ("z", ClassMode::Global),
        ]
    );
}

#[test]
fn plain_css_scans_nested_selectors_without_concatenating() {
    assert_eq!(
        names(".a { .b {} &.c {} &-x {} }", Dialect::Css),
        ["a", "b", "c"]
    );
}

#[test]
fn comma_nesting_deduplicates_tails_and_caps_suffix_expansion() {
    let text = format!(
        "{}&-x {{}}{}",
        ".a, .b, .c, .d { ".repeat(10),
        " }".repeat(10)
    );
    let module = CssModule::parse(&text, Dialect::Scss);
    assert_eq!(
        names(&text, Dialect::Scss),
        ["a", "b", "c", "d", "a-x", "b-x", "c-x", "d-x"]
    );
    assert!(
        module.classes()[4..]
            .iter()
            .all(|class| class.locations.len() == 1)
    );

    for count in [256, 257] {
        let parent = (0..count)
            .map(|i| format!(".p{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let text = format!("{parent} {{ &-x {{}} & {{ &-y {{}} }} .safe {{ &-z {{}} }} }}");
        let names = names(&text, Dialect::Scss);
        let expanded = names
            .iter()
            .filter(|name| name.ends_with("-x") || name.ends_with("-y"))
            .count();
        assert_eq!(expanded, if count == 256 { 512 } else { 0 });
        assert!(names.iter().any(|name| name == "safe-z"));
    }
}

#[test]
fn conditionals_keep_the_enclosing_parent() {
    for dialect in [Dialect::Scss, Dialect::Less] {
        for rule in [
            "@media (x)",
            "@supports (x:y)",
            "@container card (x)",
            "@layer components",
        ] {
            let text = format!(".card {{ {rule} {{ &--wide {{}} }} }}");
            let module = CssModule::parse(&text, dialect);
            let classes = module.classes();
            assert_eq!(classes[1].name, "card--wide", "{rule}");
            assert_eq!(&text[classes[1].locations[0].range.clone()], "&--wide");
        }
    }
}
