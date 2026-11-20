use std::collections::BTreeSet;
use tempest_ui::state::{actions::ACTIONS, settings::SETTINGS};

const GUIDE: &str = include_str!("../../../docs/settings.md");

fn rows(section: &str) -> Vec<Vec<&str>> {
    let start = format!("<!-- {section} -->");
    let end = format!("<!-- /{section} -->");
    GUIDE
        .split_once(&start)
        .expect("documented table start")
        .1
        .split_once(&end)
        .expect("documented table end")
        .0
        .lines()
        .filter(|line| line.starts_with("| `"))
        .map(|line| {
            line.trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().trim_matches('`'))
                .collect()
        })
        .collect()
}

#[test]
fn documented_setting_keys_equal_the_registry() {
    let rows = rows("settings");
    let documented = rows.iter().map(|row| row[0]).collect::<BTreeSet<_>>();
    let registered = SETTINGS
        .iter()
        .map(|spec| spec.key)
        .collect::<BTreeSet<_>>();
    assert_eq!(documented, registered);
    assert_eq!(
        rows.len(),
        SETTINGS.len(),
        "each key must appear exactly once"
    );
    for row in rows {
        let spec = SETTINGS.iter().find(|spec| spec.key == row[0]).unwrap();
        assert_eq!(row[1], (spec.default)().to_string(), "{} default", spec.key);
    }
}

#[test]
fn documented_action_identifiers_equal_the_table() {
    let rows = rows("actions");
    let documented = rows.iter().map(|row| row[0]).collect::<BTreeSet<_>>();
    let registered = ACTIONS
        .iter()
        .map(|spec| spec.identifier)
        .collect::<BTreeSet<_>>();
    assert_eq!(documented, registered);
    assert_eq!(
        rows.len(),
        ACTIONS.len(),
        "each identifier must appear exactly once"
    );
}

#[test]
fn documented_action_titles_bindings_and_availability_match_the_table() {
    for row in rows("actions") {
        let spec = ACTIONS
            .iter()
            .find(|spec| spec.identifier == row[0])
            .unwrap();
        assert_eq!(row.len(), 4, "{} row", spec.identifier);
        assert_eq!(row[1], spec.title, "{} title", spec.identifier);
        let binding = spec
            .shortcut
            .as_ref()
            .map(|key| key.keystroke())
            .unwrap_or_else(|| "Unbound".into());
        assert_eq!(row[2], binding, "{} default key", spec.identifier);
        assert_eq!(
            row[3],
            if spec.is_built() {
                "Built"
            } else {
                "Not built"
            },
            "{} availability",
            spec.identifier
        );
    }
}
