use std::collections::BTreeSet;
use tempest_ui::state::{actions::ACTIONS, settings::SETTINGS};

const GUIDE: &str = include_str!("../../../docs/settings.md");

fn rows(section: &str) -> Vec<Vec<String>> {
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
        .map(cells)
        .collect()
}

fn cells(line: &str) -> Vec<String> {
    // Double-backtick code spans pad a literal backtick with spaces.
    let cell_text = |cell: &str| cell.trim().trim_matches('`').trim().to_owned();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.trim_matches('|').chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&'|') => cell.push(chars.next().unwrap()),
            '|' => {
                cells.push(cell_text(&cell));
                cell.clear();
            }
            _ => cell.push(ch),
        }
    }
    cells.push(cell_text(&cell));
    cells
}

#[test]
fn escaped_pipe_in_a_shortcut_is_one_table_cell() {
    assert_eq!(
        cells(r"| `MoveToMatchingBracket` | Go to Matching Bracket | `cmd-\|` | Built |"),
        [
            "MoveToMatchingBracket",
            "Go to Matching Bracket",
            "cmd-|",
            "Built"
        ]
    );
}

#[test]
fn documented_setting_keys_equal_the_registry() {
    let rows = rows("settings");
    let documented = rows
        .iter()
        .map(|row| row[0].as_str())
        .collect::<BTreeSet<_>>();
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
    let documented = rows
        .iter()
        .map(|row| row[0].as_str())
        .collect::<BTreeSet<_>>();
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
            .or_else(|| {
                tempest_ui::state::keymap::CHORD_DEFAULTS
                    .iter()
                    .find_map(|(action, strokes)| {
                        (*action == spec.id).then(|| {
                            strokes
                                .iter()
                                .map(|stroke| stroke.keystroke())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                    })
            })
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

#[test]
fn every_setting_row_belongs_to_the_single_markdown_table() {
    let section = GUIDE
        .split_once("<!-- settings -->")
        .unwrap()
        .1
        .split_once("<!-- /settings -->")
        .unwrap()
        .0
        .trim();
    let table: Vec<_> = section
        .lines()
        .take_while(|line| line.starts_with('|'))
        .collect();
    assert_eq!(
        table.len(),
        SETTINGS.len() + 2,
        "all settings must follow one header and separator without a blank line"
    );
    for row in &table[2..] {
        assert_eq!(cells(row).len(), 3, "{row}");
    }
}

#[test]
fn every_action_row_belongs_to_the_single_markdown_table() {
    let section = GUIDE
        .split_once("<!-- actions -->")
        .unwrap()
        .1
        .split_once("<!-- /actions -->")
        .unwrap()
        .0
        .trim();
    for line in section.lines() {
        assert!(line.starts_with('|'), "the actions table ends at {line:?}");
    }
}
