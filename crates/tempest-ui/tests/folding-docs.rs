use std::collections::BTreeSet;
use tempest_ui::state::actions::ACTIONS;

const GUIDE: &str = include_str!("../../../docs/code-folding.md");

#[test]
fn folding_doc_lists_every_fold_action() {
    let table = GUIDE
        .split_once("<!-- fold-actions -->")
        .expect("fold actions table start")
        .1
        .split_once("<!-- /fold-actions -->")
        .expect("fold actions table end")
        .0;
    let rows: Vec<_> = table
        .trim()
        .lines()
        .skip(2)
        .map(|line| {
            let cells: Vec<_> = line
                .trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().trim_matches('`'))
                .collect();
            assert_eq!(cells.len(), 4, "{line}");
            (cells[0], cells[1], cells[3].to_owned())
        })
        .collect();
    let documented: BTreeSet<_> = rows.iter().cloned().collect();
    let registered: BTreeSet<_> = ACTIONS
        .iter()
        .filter(|spec| spec.identifier.starts_with("Fold") || spec.identifier.starts_with("Unfold"))
        .map(|spec| {
            (
                spec.identifier,
                spec.title,
                spec.shortcut.as_ref().expect("fold shortcut").keystroke(),
            )
        })
        .collect();
    assert_eq!(documented, registered);
    assert_eq!(rows.len(), registered.len(), "one row per fold action");
}
