use crate::{
    python_lsp_tests::PythonWorkbench,
    reformat_tests::select,
    state::{
        actions::ActionId,
        documents::DocumentId,
        save_actions::{Outcome, State, Step},
    },
};
use gpui::TestAppContext;
use serde_json::{Value, json};
use std::fs;
use tempest_lsp::{lifecycle, web::ServerKind};
use tempest_text::{EditCommand, EditKind};

const SOURCE: &str = "import os\nx=1\n";
const FORMATTED: &str = "import os\nx = 1\n";
const COMMENT: &str = "# save\n";

fn open(fixture: &mut PythonWorkbench) -> DocumentId {
    fixture.work.write("main.py", SOURCE);
    fixture.open_main();
    fixture.work.read(|view, _| view.documents.active.unwrap())
}

fn project(cx: &mut TestAppContext) -> PythonWorkbench {
    let fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.install_ruff();
    fixture
}

fn formatting(message: &Value) -> bool {
    matches!(
        message["method"].as_str(),
        Some("textDocument/formatting" | "textDocument/rangeFormatting")
    )
}

fn reformat(fixture: &mut PythonWorkbench) {
    fixture.work.keys("alt-cmd-l");
}

fn save(fixture: &mut PythonWorkbench, id: DocumentId, expected: &str) {
    let end = fixture.work.text(id).len();
    select(&mut fixture.work, end, end);
    fixture.work.update(|view, _, cx| {
        view.edit(EditCommand::Insert(COMMENT), EditKind::Typing, cx);
    });
    fixture.work.keys("cmd-s");
    let expected = format!("{expected}{COMMENT}");
    fixture
        .work
        .until("the save did not write the expected Python text", |work| {
            fs::read_to_string(work.root.join("main.py")).unwrap() == expected
                && work.read(|view, _| !view.saving_with_actions(id))
        });
}

fn enable_format_on_save(fixture: &mut PythonWorkbench) {
    fixture.work.update(|view, _, _| {
        view.settings.actions_on_save_reformat_python = true;
        view.settings.actions_on_save_optimize_imports = true;
        view.settings.actions_on_save_eslint_fix = true;
    });
}

#[gpui::test]
fn reformat_code_asks_ruff_not_the_type_checker(cx: &mut TestAppContext) {
    let mut fixture = project(cx);
    let id = open(&mut fixture);
    fixture.ready();
    fixture.ruff_ready();
    reformat(&mut fixture);
    fixture
        .work
        .until("Ruff did not reformat the whole document", |work| {
            work.text(id) == FORMATTED
        });
    assert_eq!(
        fixture
            .ruff_traffic()
            .iter()
            .filter(|message| formatting(message))
            .count(),
        1
    );
    assert!(!fixture.traffic().iter().any(formatting));
    cx.quit();
}

#[gpui::test]
fn a_selection_uses_range_formatting(cx: &mut TestAppContext) {
    let mut fixture = project(cx);
    let id = open(&mut fixture);
    fixture.ruff_ready();
    let equal = SOURCE.find('=').unwrap();
    select(&mut fixture.work, equal, equal + 1);
    reformat(&mut fixture);
    fixture
        .work
        .until("Ruff did not reformat the selected expression", |work| {
            work.text(id) == FORMATTED
        });
    let request = fixture.ruff_traffic().into_iter().find(formatting).unwrap();
    assert_eq!(request["method"], "textDocument/rangeFormatting");
    assert_eq!(
        request["params"]["range"],
        json!({
            "start": {"line": 1, "character": 1}, "end": {"line": 1, "character": 2}
        })
    );
    cx.quit();
}

#[gpui::test]
fn reformat_is_disabled_without_ruff(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    let id = open(&mut fixture);
    fixture.ready();
    fixture.work.until("Ruff discovery did not settle", |work| {
        work.read(|view, _| {
            matches!(
                view.web_server_state(ServerKind::Ruff),
                Some(lifecycle::State::NotFound(_))
            )
        })
    });
    fixture.work.read(|view, _| {
        assert!(
            !ActionId::ReformatCode
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    enable_format_on_save(&mut fixture);
    save(&mut fixture, id, SOURCE);
    fixture.work.read(|view, _| {
        let Some(State::Done { reports }) = view.save_actions.get(&id) else {
            panic!("missing Python save actions");
        };
        assert_eq!(
            reports[0].outcome,
            Outcome::Skipped("Ruff is not running".into())
        );
    });
    cx.quit();
}

#[gpui::test]
fn format_on_save_runs_when_the_python_setting_is_on(cx: &mut TestAppContext) {
    let mut fixture = project(cx);
    enable_format_on_save(&mut fixture);
    let id = open(&mut fixture);
    fixture.ruff_ready();
    save(&mut fixture, id, FORMATTED);
    fixture.work.read(|view, _| {
        let Some(State::Done { reports }) = view.save_actions.get(&id) else {
            panic!("missing Python save actions");
        };
        assert_eq!(
            reports.iter().map(|report| report.step).collect::<Vec<_>>(),
            [Step::Reformat, Step::Cleanup]
        );
        assert_eq!(reports[0].outcome, Outcome::Applied);
    });
    cx.quit();
}

#[gpui::test]
fn format_on_save_is_off_by_default(cx: &mut TestAppContext) {
    let mut fixture = project(cx);
    let id = open(&mut fixture);
    fixture.ruff_ready();
    save(&mut fixture, id, SOURCE);
    assert!(!fixture.ruff_traffic().iter().any(formatting));
    assert!(fixture.work.read(|view, _| view.save_actions.is_empty()));
    cx.quit();
}

#[gpui::test]
fn format_on_save_under_power_save_formats(cx: &mut TestAppContext) {
    let mut fixture = project(cx);
    enable_format_on_save(&mut fixture);
    fixture
        .work
        .update(|view, _, cx| view.set_power_save(true, cx));
    let id = open(&mut fixture);
    assert!(
        fixture
            .work
            .read(|view, _| view.web_server_state(ServerKind::Ruff).is_none())
    );
    save(&mut fixture, id, FORMATTED);
    assert!(fixture.ruff_traffic().iter().any(formatting));
    fixture.work.read(|view, _| {
        assert!(view.power_save());
        assert!(view.active_diagnostic_codes().is_empty());
    });
    cx.quit();
}

#[gpui::test]
fn a_ruff_formatting_error_still_saves_the_file(cx: &mut TestAppContext) {
    let mut fixture = project(cx);
    fixture.work.write("format-error", "");
    enable_format_on_save(&mut fixture);
    let id = open(&mut fixture);
    fixture.ruff_ready();
    save(&mut fixture, id, SOURCE);
    fixture.work.read(|view, _| {
        let Some(State::Done { reports }) = view.save_actions.get(&id) else {
            panic!("missing Python save actions");
        };
        assert!(matches!(&reports[0].outcome, Outcome::Failed(reason)
            if reason.contains("Ruff fixture formatting failed")));
        assert_eq!(reports[1].step, Step::Cleanup);
    });
    cx.quit();
}

#[gpui::test]
fn a_stale_edit_is_dropped_after_typing(cx: &mut TestAppContext) {
    let mut fixture = project(cx);
    let id = open(&mut fixture);
    fixture.ruff_ready();
    let hold = fixture.work.write("format-hold", "");
    reformat(&mut fixture);
    let trace = fixture.work.root.join("ruff-traffic.jsonl");
    fixture.work.until("Ruff did not receive formatting", |_| {
        fs::read_to_string(&trace)
            .is_ok_and(|traffic| traffic.contains("\"textDocument/formatting\""))
    });
    select(&mut fixture.work, SOURCE.len(), SOURCE.len());
    fixture.work.update(|view, _, cx| {
        view.edit(EditCommand::Insert(COMMENT), EditKind::Typing, cx);
    });
    fs::remove_file(hold).unwrap();
    fixture
        .work
        .until("the stale formatter reply did not settle", |work| {
            work.read(|view, _| {
                view.code_quality
                    .notice
                    .as_ref()
                    .is_some_and(|(notice, _)| notice.contains("file changed"))
            })
        });
    assert_eq!(fixture.work.text(id), format!("{SOURCE}{COMMENT}"));
    cx.quit();
}
