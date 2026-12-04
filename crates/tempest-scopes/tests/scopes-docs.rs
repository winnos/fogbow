use tempest_scopes::Matcher;

const GUIDE: &str = include_str!("../../../docs/scopes.md");
const SETTINGS: &str = include_str!("../../../docs/settings.md");

#[test]
fn the_problems_link_points_to_its_documentation() {
    let (_, link) = GUIDE.split_once("[Problems](settings.md#").unwrap();
    let (anchor, _) = link.split_once(')').unwrap();
    let (heading, section) = SETTINGS
        .split("\n## ")
        .filter_map(|section| section.split_once('\n'))
        .find(|(heading, _)| heading.to_lowercase().replace(' ', "-") == anchor)
        .unwrap();
    assert!(
        section.contains("Problems tool window"),
        "linked to {heading}"
    );
}

#[test]
fn every_documented_scope_pattern_compiles() {
    let examples = GUIDE
        .split_once("<!-- scope-pattern-examples -->")
        .expect("documented pattern examples start")
        .1
        .split_once("<!-- /scope-pattern-examples -->")
        .expect("documented pattern examples end")
        .0;
    let mut count = 0;
    for line in examples.lines().filter(|line| line.starts_with("- ")) {
        let (_, spans) = line.split_once('`').expect("example pattern code span");
        let mut parts = spans.split('`');
        while let Some(pattern) = parts.next() {
            assert!(parts.next().is_some(), "unclosed code span: {line}");
            Matcher::new(pattern).unwrap_or_else(|error| panic!("{pattern}: {error}"));
            count += 1;
        }
    }
    assert_eq!(count, 10, "all pattern examples must be checked");
}
