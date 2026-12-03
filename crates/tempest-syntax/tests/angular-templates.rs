use tempest_syntax::{SyntaxState, angular_templates, language_for_path};
use tempest_text::Buffer;

fn templates(source: &str) -> Vec<String> {
    let buffer = Buffer::new(source);
    let syntax = SyntaxState::new(language_for_path("app.component.ts").unwrap(), &buffer).unwrap();
    let tree = syntax.snapshot();
    angular_templates::ranges(&tree, &buffer)
        .into_iter()
        .map(|range| {
            assert!(angular_templates::contains(&tree, &buffer, range.start));
            assert!(angular_templates::contains(&tree, &buffer, range.end));
            assert!(!angular_templates::contains(
                &tree,
                &buffer,
                range.start - 1
            ));
            buffer.slice(range).unwrap().to_string()
        })
        .collect()
}

#[test]
fn finds_a_string_template() {
    assert_eq!(
        templates("@Component({template: '<h1>{{ title }}</h1>'}) class App {}"),
        ["<h1>{{ title }}</h1>"]
    );
}

#[test]
fn finds_a_backtick_template() {
    assert_eq!(
        templates("@Component({'template': `<p>\n  {{ title }}\n</p>`}) export class App {}"),
        ["<p>\n  {{ title }}\n</p>"]
    );
}

#[test]
fn ignores_a_template_with_a_substitution() {
    assert!(templates("@Component({template: `<p>${title}</p>`}) class App {}").is_empty());
}

#[test]
fn ignores_template_outside_component() {
    assert!(
        templates("@Other({template: '<p>'}) class App {}\nComponent({template: '<p>'});")
            .is_empty()
    );
}

#[test]
fn finds_templates_in_two_components_in_one_file() {
    assert_eq!(
        templates(
            "@Component({template: 'Một'}) class A {}\n@Component({template: `Hai`}) class B {}"
        ),
        ["Một", "Hai"]
    );
}
