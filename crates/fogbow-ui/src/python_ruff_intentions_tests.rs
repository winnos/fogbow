use crate::{
    python_lsp_tests::PythonWorkbench,
    state::{actions::ActionId, dialog::Dialog, documents::DocumentId, intentions::Row},
};
use gpui::TestAppContext;
use serde_json::json;

const MAIN: &str = "import os\nx=1\n";
const FIXED: &str = "x=1\n";

fn ready(cx: &mut TestAppContext, marker: Option<&str>) -> (PythonWorkbench, DocumentId) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.install_ruff();
    fixture.work.write("main.py", MAIN);
    if let Some(marker) = marker {
        fixture.work.write(marker, "");
    }
    fixture.open_main();
    fixture.ruff_ready();
    let id = fixture.work.update(|view, _, cx| {
        view.select_at(8, false, false, cx);
        assert!(
            ActionId::ShowContextActions
                .spec()
                .enabled(&view.action_context(), true)
        );
        view.documents.active.unwrap()
    });
    (fixture, id)
}

fn open_popup(fixture: &mut PythonWorkbench) {
    fixture.work.keys("alt-enter");
    fixture
        .work
        .until("Ruff did not list the F401 quick fix", |work| {
            work.read(|view, _| {
                view.intentions.as_ref().is_some_and(|popup| {
                    popup.list.rows.iter().any(|row| match row {
                        Row::Action(index) => {
                            popup.list.entry(*index).title == "Remove unused import"
                        }
                        _ => false,
                    })
                })
            })
        });
}

fn accept_fix(fixture: &mut PythonWorkbench, id: DocumentId) {
    fixture.work.keys("enter");
    fixture
        .work
        .until("Ruff's edit was not applied", |work| work.text(id) == FIXED);
}

#[gpui::test]
fn ruff_fixes_are_listed_for_the_caret_diagnostic(cx: &mut TestAppContext) {
    let (mut fixture, _) = ready(cx, None);
    open_popup(&mut fixture);
    let request = fixture
        .ruff_traffic()
        .into_iter()
        .find(|message| message["method"] == "textDocument/codeAction")
        .unwrap();
    let params = &request["params"];
    assert_eq!(params["range"]["start"], json!({"line": 0, "character": 8}));
    assert_eq!(params["context"]["only"], json!(["quickfix"]));
    assert_eq!(params["context"]["diagnostics"][0]["code"], "F401");
    assert_eq!(params["context"]["diagnostics"][0]["source"], "Ruff");
    assert!(
        !fixture
            .traffic()
            .iter()
            .any(|message| message["method"] == "textDocument/codeAction")
    );
    cx.quit();
}

#[gpui::test]
fn accepting_a_fix_applies_one_undo_step(cx: &mut TestAppContext) {
    let (mut fixture, id) = ready(cx, None);
    open_popup(&mut fixture);
    accept_fix(&mut fixture, id);
    assert!(
        !fixture
            .ruff_traffic()
            .iter()
            .any(|message| message["method"] == "codeAction/resolve")
    );
    fixture.work.keys("cmd-z");
    assert_eq!(fixture.work.text(id), MAIN);
    cx.quit();
}

#[gpui::test]
fn a_fix_that_needs_resolve_is_resolved_before_applying(cx: &mut TestAppContext) {
    let (mut fixture, id) = ready(cx, Some("resolve-fixes"));
    open_popup(&mut fixture);
    accept_fix(&mut fixture, id);
    let messages = fixture.ruff_traffic();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message["method"] == "codeAction/resolve")
            .count(),
        1
    );
    cx.quit();
}

#[gpui::test]
fn an_edit_outside_the_document_is_refused(cx: &mut TestAppContext) {
    let (mut fixture, id) = ready(cx, Some("cross-file-fixes"));
    let other = fixture.work.write("other.py", "unchanged = True\n");
    open_popup(&mut fixture);
    fixture.work.keys("enter");
    fixture.work.until("Ruff did not report the cross-file refusal", |work| {
        work.read(|view, _| {
            matches!(&view.dialog, Some(Dialog { title, body, .. })
                if title == "Context action failed" && body == "This action would change other files")
        })
    });
    assert_eq!(fixture.work.text(id), MAIN);
    assert_eq!(
        std::fs::read_to_string(other).unwrap(),
        "unchanged = True\n"
    );
    cx.quit();
}

#[gpui::test]
fn the_popup_closes_when_the_document_changes(cx: &mut TestAppContext) {
    let (mut fixture, _) = ready(cx, None);
    open_popup(&mut fixture);
    fixture
        .work
        .update(|view, _, cx| view.select_at(1, false, false, cx));
    fixture
        .work
        .until("Ruff's popup survived a caret move", |work| {
            work.read(|view, _| view.intentions.is_none())
        });
    open_popup(&mut fixture);
    fixture.work.write("other.py", "y = 2\n");
    fixture.open("other.py");
    assert!(fixture.work.read(|view, _| view.intentions.is_none()));
    cx.quit();
}

#[gpui::test]
fn no_ruff_session_falls_through_to_the_existing_path(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.open_main();
    fixture.ready();
    fixture.work.update(|view, window, cx| {
        assert!(
            !ActionId::ShowContextActions
                .spec()
                .enabled(&view.action_context(), true)
        );
        view.open_intentions(window, cx);
        assert!(view.intentions.is_none());
    });
    cx.quit();
}
