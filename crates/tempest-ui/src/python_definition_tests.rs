use gpui::TestAppContext;
use tempest_lsp::{lifecycle::State, web::ServerKind};

use crate::{python_lsp_tests::PythonWorkbench, state::actions::ActionId};

fn fixture(cx: &mut TestAppContext, alias: bool) -> PythonWorkbench {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, alias);
    fixture.open_main();
    fixture.ready();
    fixture
}

fn invoke(fixture: &mut PythonWorkbench) {
    fixture.work.update(|view, _, cx| {
        assert!(
            ActionId::GoToDefinition
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(view.go_to_definition(cx));
    });
}

fn wait_for_model(fixture: &mut PythonWorkbench) {
    fixture
        .work
        .until("Python definition did not open models.py", |work| {
            work.read(|view, _| {
                view.documents.active().is_some_and(|doc| {
                    doc.name() == "models.py"
                        && doc.buffer.as_ref().is_some_and(|buffer| {
                            buffer.byte_to_line(doc.selections.selections[0].head) == 8
                        })
                })
            })
        });
}

fn wait_for_chooser(fixture: &mut PythonWorkbench) {
    fixture.work.until(
        "the definition chooser did not show both relative targets",
        |work| {
            work.read(|view, _| {
                view.popup
                    .as_ref()
                    .and_then(|popup| popup.symbols.as_ref())
                    .is_some_and(|symbols| {
                        symbols
                            .rows
                            .iter()
                            .map(|row| row.name.as_str())
                            .eq(["models.py:9", "models.py:23"])
                    })
            })
        },
    );
}

#[gpui::test]
fn python_definition_opens_the_target(cx: &mut TestAppContext) {
    let mut fixture = fixture(cx, false);
    fixture.work.keys("f12");
    wait_for_model(&mut fixture);
    assert!(
        fixture
            .traffic()
            .iter()
            .any(|message| message["method"] == "textDocument/definition")
    );
    cx.quit();
}

#[gpui::test]
fn two_targets_open_the_chooser_with_relative_paths(cx: &mut TestAppContext) {
    let mut fixture = fixture(cx, false);
    fixture.work.write("two-definitions", "");
    invoke(&mut fixture);
    wait_for_chooser(&mut fixture);
    cx.quit();
}

#[gpui::test]
fn no_answer_leaves_the_caret_alone(cx: &mut TestAppContext) {
    let mut fixture = fixture(cx, false);
    fixture.work.write("no-definitions", "");
    let location = fixture.work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        (doc.id, doc.selections.selections[0].head)
    });
    invoke(&mut fixture);
    fixture
        .work
        .until("the definition request remained pending", |work| {
            work.read(|view, _| !view.definition_pending())
        });
    fixture.work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(location, (doc.id, doc.selections.selections[0].head));
        assert!(view.popup.is_none());
    });
    assert!(
        fixture
            .traffic()
            .iter()
            .any(|message| message["method"] == "textDocument/definition")
    );
    cx.quit();
}

#[gpui::test]
fn definition_is_disabled_without_a_ready_server(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, None, true, false);
    fixture.open_main();
    fixture
        .work
        .until("the missing Python server did not settle", |work| {
            work.read(|view, _| {
                matches!(
                    view.web_server_state(ServerKind::Python),
                    Some(State::NotFound(_))
                )
            })
        });
    fixture.work.update(|view, _, cx| {
        assert!(
            !ActionId::GoToDefinition
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(!view.go_to_definition(cx));
    });
    cx.quit();
}

#[gpui::test]
fn relative_paths_under_a_symlinked_root(cx: &mut TestAppContext) {
    let mut fixture = fixture(cx, true);
    fixture
        .work
        .read(|view, _| assert!(view.project_root.as_ref().unwrap().ends_with("linked")));
    fixture.work.write("two-definitions", "");
    invoke(&mut fixture);
    wait_for_chooser(&mut fixture);
    cx.quit();
}

#[gpui::test]
fn definition_works_under_power_save(cx: &mut TestAppContext) {
    let mut fixture = fixture(cx, false);
    fixture
        .work
        .update(|view, _, cx| view.set_power_save(true, cx));
    fixture
        .work
        .write("paused.py", "from models import Model\nvalue = Model\n");
    fixture.open("paused.py");
    let opened = |fixture: &PythonWorkbench| {
        fixture.traffic().iter().any(|message| {
            message["method"] == "textDocument/didOpen"
                && message["params"]["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with("paused.py"))
        })
    };
    assert!(!opened(&fixture));
    invoke(&mut fixture);
    wait_for_model(&mut fixture);
    assert!(opened(&fixture));
    cx.quit();
}
