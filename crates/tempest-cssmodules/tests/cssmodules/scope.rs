use tempest_cssmodules::{ClassMode, CssModule, Dialect};

use ClassMode::{Global, Local};

fn modes(text: &str) -> Vec<(String, ClassMode)> {
    CssModule::parse(text, Dialect::Css)
        .classes()
        .iter()
        .map(|class| (class.name.clone(), class.mode))
        .collect()
}

#[test]
fn function_scope_is_nested_and_restored() {
    assert_eq!(
        modes(":global(.x, .g :local(.l) .h) :local(.y :global(.z) .v) .w {}"),
        [
            ("x".into(), Global),
            ("g".into(), Global),
            ("l".into(), Local),
            ("h".into(), Global),
            ("y".into(), Local),
            ("z".into(), Global),
            ("v".into(), Local),
            ("w".into(), Local),
        ]
    );
}

#[test]
fn bare_scope_applies_until_the_next_scope_keyword() {
    assert_eq!(
        modes(":global .a .b :local .c .d {}"),
        [
            ("a".into(), Global),
            ("b".into(), Global),
            ("c".into(), Local),
            ("d".into(), Local)
        ]
    );
}

#[test]
fn comma_resets_the_mode() {
    assert_eq!(
        modes(":global .a, .b {}"),
        [("a".into(), Global), ("b".into(), Local)]
    );
}

#[test]
fn global_uses_do_not_supply_local_locations() {
    let text = ".a {} :global(.a) {} .a {}";
    let module = CssModule::parse(text, Dialect::Css);
    let [local, global] = module.classes() else {
        panic!("expected two modes for a")
    };
    assert_eq!((&*local.name, local.mode), ("a", Local));
    assert_eq!((&*global.name, global.mode), ("a", Global));
    assert_eq!(
        local
            .locations
            .iter()
            .map(|location| location.range.clone())
            .collect::<Vec<_>>(),
        [0..2, 21..23]
    );
    assert_eq!(global.locations[0].range, 14..16);
}
