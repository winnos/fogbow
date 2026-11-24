use tempest_cssmodules::{CssModule, Dialect};

use Dialect::{Css, Less, Scss};

fn names(text: &str, dialect: Dialect) -> Vec<String> {
    CssModule::parse(text, dialect)
        .classes()
        .iter()
        .map(|class| class.name.clone())
        .collect()
}

#[test]
fn line_comments_are_dialect_specific_and_respect_unquoted_urls() {
    let text = "// .hidden {}\na { background: url(//x.y/z.png) } .after {}";
    for dialect in [Scss, Less] {
        assert_eq!(names(text, dialect), ["after"]);
    }
    assert_eq!(names(text, Css), ["hidden", "after"]);
}

#[test]
fn scss_control_and_include_blocks_keep_the_enclosing_rule() {
    let text = ".parent {
      @include breakpoint { .a {} &-a {} }
      @if $wide { .b {} } @else if $small { .c {} } @else { .d {} }
      @each $thing in $things { .e {} }
      @for $i from 0 through 2 { .f {} }
      @while $i > 0 { .g {} }
    }";
    assert_eq!(
        names(text, Scss),
        ["parent", "a", "parent-a", "b", "c", "d", "e", "f", "g"]
    );
}

#[test]
fn at_root_resets_parent_for_both_selector_and_block_forms() {
    let text = ".a { @at-root .b { &-x {} } @at-root { &-y {} .c {} } @at-root (without: media) { .d {} } }";
    assert_eq!(names(text, Scss), ["a", "b", "b-x", "c", "d"]);
}

#[test]
fn skips_mixin_functions_detached_rulesets_and_placeholders() {
    let scss = "@mixin m { .hidden {} } @function f { .hidden {} } %ph { .hidden {} } .after {}";
    assert_eq!(names(scss, Scss), ["after"]);
    assert_eq!(
        names(".concrete, %ph { &-x {} }", Scss),
        ["concrete", "concrete-x"]
    );

    let less = ".m() { .hidden {} } #m(@a) when (@a > 0) { .hidden {} } @rules: { .hidden {} } .url() { .hidden-by-url-mixin {} } .after {}";
    assert_eq!(names(less, Less), ["after"]);
}

#[test]
fn mixin_calls_do_not_create_style_rules() {
    assert_eq!(names(".m; .m(); .actual { .m(); }", Less), ["actual"]);
    assert_eq!(
        names("@include m; .actual { @include m() }", Scss),
        ["actual"]
    );
}

#[test]
fn skips_interpolated_preludes_and_recovers_for_the_next_rule() {
    let scss = ".static, .icon-#{map.get($name, \"{.ignored}\")} { .hidden {} } .after {}";
    let less = ".icon-@{name} { .hidden {} } .after {}";
    assert_eq!(names(scss, Scss), ["after"]);
    assert_eq!(names(less, Less), ["after"]);
}

#[test]
fn imports_extends_values_and_ids_do_not_make_class_exports() {
    assert_eq!(
        names(
            r#"@import ".foo"; @use ".bar"; @forward ".baz"; @value color: .v;
           #id { @extend .incoming; } .real { --value: { .literal {} }; }"#,
            Scss
        ),
        ["real"]
    );
    assert_eq!(
        names(
            ".owned { &:extend(.incoming all); } .other:extend(.incoming) {}",
            Less
        ),
        ["owned", "other"]
    );
}
