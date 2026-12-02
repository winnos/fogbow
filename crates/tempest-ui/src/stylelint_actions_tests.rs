use super::*;
use crate::state::{
    actions::ActionId,
    intentions::{Row, Section},
    save_actions::{Outcome, State, Step},
};
use std::os::unix::fs::PermissionsExt;

const CRLF_SOURCE: &str =
    "/* tiếng */\r\na { content: '🧪' !important; }\r\nb { color: red !important; }\r\n";

fn text(work: &Workbench, cx: &mut TestAppContext) -> String {
    work.owner.read_with(cx, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()
    })
}

fn open_actions(work: &Workbench, cx: &mut TestAppContext) -> VisualTestContext {
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    work.owner.update(cx, |view, cx| {
        let text = view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .to_string();
        view.select_at(text.find("!important").unwrap(), false, false, cx);
        assert!(
            ActionId::ShowContextActions
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    visual.simulate_keystrokes("alt-enter");
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.intentions
                .as_ref()
                .is_some_and(|popup| popup.list.loaded)
        })
    });
    work.owner.read_with(cx, |view, _| {
        let list = &view.intentions.as_ref().unwrap().list;
        assert!(matches!(
            list.rows.as_slice(),
            [
                Row::Section(Section::Stylelint),
                Row::Action(0),
                Row::Action(1)
            ]
        ));
        assert_eq!(
            list.entry(0).title,
            "Stylelint: Fix declaration-no-important"
        );
        assert_eq!(list.entry(1).title, "Stylelint: Fix current file");
    });
    visual
}

fn palette_fix(work: &Workbench, cx: &mut TestAppContext) {
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.dispatch_action(actions::CommandPalette);
    visual.run_until_parked();
    visual.simulate_input("Fix All Stylelint Problems");
    visual.run_until_parked();
    visual.simulate_keystrokes("enter");
    visual.update(|window, app| window.simulate_next_frame(app));
    visual.run_until_parked();
}

#[gpui::test]
fn stylelint_context_actions_apply_one_warning_or_the_whole_file_with_one_undo(
    cx: &mut TestAppContext,
) {
    let work = Workbench::with_fixture(cx, true, true, true, CRLF_SOURCE, |_| {});
    work.ready(cx);
    let mut visual = open_actions(&work, cx);
    visual.simulate_keystrokes("enter");
    assert_eq!(text(&work, cx), CRLF_SOURCE.replacen(" !important", "", 1));
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(text(&work, cx), CRLF_SOURCE);

    let mut visual = open_actions(&work, cx);
    visual.simulate_keystrokes("down enter");
    wait(cx, |cx| {
        text(&work, cx) == CRLF_SOURCE.replace(" !important", "")
    });
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(text(&work, cx), CRLF_SOURCE);
}

#[gpui::test]
fn stylelint_palette_fix_runs_under_power_save_and_rejects_stale_output(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    let hold = work.root.join("hold-stylelint");
    fs::write(&hold, "").unwrap();
    palette_fix(&work, cx);
    wait(cx, |_| {
        work.requests()
            .iter()
            .any(|request| request["mode"] == "fix")
    });
    work.type_text("/* newer */\n", cx);
    fs::remove_file(hold).unwrap();
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.code_quality
                .notice
                .as_ref()
                .is_some_and(|(message, _)| message.contains("file changed"))
        })
    });
    let newer = format!("/* newer */\n{SOURCE}");
    assert_eq!(text(&work, cx), newer);
    palette_fix(&work, cx);
    wait(cx, |cx| text(&work, cx) == newer.replace(" !important", ""));
}

#[gpui::test]
fn stylelint_save_is_opt_in_and_fixes_before_reformat(cx: &mut TestAppContext) {
    let work = Workbench::with_fixture(cx, true, true, true, SOURCE, |root| {
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"stylelint":"1","prettier":"1"}}"#,
        )
        .unwrap();
        let prettier = root.join("node_modules/.bin/prettier");
        fs::write(&prettier, "#!/bin/sh\n/usr/bin/tee formatter-input\n").unwrap();
        fs::set_permissions(&prettier, fs::Permissions::from_mode(0o755)).unwrap();
    });
    work.ready(cx);
    let path = work.root.join("a.css");
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    work.type_text("/* save me */\n", cx);
    visual.simulate_keystrokes("cmd-s");
    let unfixed = format!("/* save me */\n{SOURCE}");
    wait(cx, |_| fs::read_to_string(&path).unwrap() == unfixed);
    assert!(
        work.requests()
            .iter()
            .all(|request| request["mode"] == "lint")
    );

    work.owner.update(cx, |view, _| {
        view.settings.actions_on_save_stylelint_fix = true;
        view.settings.actions_on_save_reformat_web = true;
    });
    visual.simulate_keystrokes("cmd-s");
    let fixed = unfixed.replace(" !important", "");
    wait(cx, |_| fs::read_to_string(&path).unwrap() == fixed);
    assert_eq!(
        fs::read_to_string(work.root.join("formatter-input")).unwrap(),
        fixed
    );
    work.owner.read_with(cx, |view, _| {
        let id = view.documents.active.unwrap();
        let State::Done { reports } = &view.save_actions[&id] else {
            panic!("expected a completed save report");
        };
        assert_eq!(
            reports.iter().map(|row| row.step).collect::<Vec<_>>(),
            [Step::StylelintFix, Step::Reformat, Step::Cleanup]
        );
        assert_eq!(reports[0].outcome, Outcome::Applied);
        assert_eq!(reports[1].outcome, Outcome::Unchanged);
    });
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(text(&work, cx), unfixed);
}

#[gpui::test]
fn legacy_reformat_setting_still_trims_web_trailing_spaces(cx: &mut TestAppContext) {
    let source = "a { color: red; }   \n";
    let work = Workbench::with_fixture(cx, true, false, false, source, |root| {
        fs::write(
            root.join(".editorconfig"),
            "root = true\n[*]\ntrim_trailing_whitespace = true\n",
        )
        .unwrap();
    });
    work.owner.update(cx, |view, _| {
        view.settings.actions_on_save_reformat = true;
        assert!(!view.settings.actions_on_save_reformat_web);
    });
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    work.type_text("/* edited */\n", cx);
    visual.simulate_keystrokes("cmd-s");
    let path = work.root.join("a.css");
    wait(cx, |_| {
        fs::read_to_string(&path)
            .unwrap()
            .starts_with("/* edited */")
    });
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "/* edited */\na { color: red; }\n"
    );
    work.owner.read_with(cx, |view, _| {
        let id = view.documents.active.unwrap();
        let Some(State::Done { reports }) = view.save_actions.get(&id) else {
            panic!("the legacy setting did not schedule web Cleanup");
        };
        assert!(matches!(reports.as_slice(), [row] if row.step == Step::Cleanup && row.outcome == Outcome::Applied));
    });
}

#[gpui::test]
fn cancelled_save_releases_stylelint_for_fix_all(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    let original = work.pids()[0];
    fs::write(work.root.join(format!("hold-stylelint-{original}")), "").unwrap();
    work.owner.update(cx, |view, _| {
        view.settings.actions_on_save_stylelint_fix = true
    });
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    work.type_text("/* edited */\n", cx);
    visual.simulate_keystrokes("cmd-s");
    wait(cx, |_| {
        work.requests()
            .iter()
            .any(|request| request["mode"] == "fix")
    });
    work.owner.update(cx, |view, cx| {
        view.cancel_save_actions(view.documents.active.unwrap(), cx);
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            !view.saving_with_actions(view.documents.active.unwrap())
        })
    });
    palette_fix(&work, cx);
    let fixed = format!("/* edited */\n{}", SOURCE.replace(" !important", ""));
    wait(cx, |cx| text(&work, cx) == fixed);
    assert!(
        !process_group_alive(original),
        "the cancelled Stylelint worker was not reaped"
    );
}

#[gpui::test]
fn cancelling_a_stylelint_save_preserves_a_fix_queued_for_another_file(cx: &mut TestAppContext) {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    let work = Workbench::with_fixture(cx, true, true, true, SOURCE, |root| {
        fs::write(root.join("b.css"), SOURCE).unwrap();
    });
    work.ready(cx);
    let original = work.pids()[0];
    fs::write(work.root.join(format!("hold-stylelint-{original}")), "").unwrap();
    let saving = work.owner.update(cx, |view, _| {
        view.settings.actions_on_save_stylelint_fix = true;
        view.documents.active.unwrap()
    });
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    work.type_text("/* edited */\n", cx);
    visual.simulate_keystrokes("cmd-s");
    wait(cx, |_| {
        work.requests()
            .iter()
            .any(|request| request["mode"] == "fix")
    });

    let other = work.owner.update(cx, |view, cx| {
        view.open_document(work.root.join("b.css"), cx);
        view.documents.active.unwrap()
    });
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.stylelint_fix_target(other).is_some())
    });
    let queued = Rc::new(Cell::new(false));
    let result = Rc::new(RefCell::new(None));
    let _fix = work.owner.update(cx, |view, cx| {
        let target = view.stylelint_fix_target(other).unwrap();
        let queued = queued.clone();
        let task = view.stylelint_work(
            target,
            gpui::Task::ready(SOURCE.into()),
            move |worker, path, text, send| {
                worker.fix(path, text, |reply| {
                    let _ = send.send(reply);
                });
                queued.set(true);
            },
            cx,
        );
        let result = result.clone();
        cx.spawn(async move |_, _| *result.borrow_mut() = Some(task.await))
    });
    wait(cx, |_| queued.get());
    work.owner
        .update(cx, |view, cx| view.cancel_save_actions(saving, cx));
    wait(cx, |_| result.borrow().is_some());
    let fixed = result
        .borrow_mut()
        .take()
        .unwrap()
        .expect("the other file's queued fix should succeed");
    assert_eq!(fixed, Some(SOURCE.replace(" !important", "")));
    assert!(
        !process_group_alive(original),
        "the cancelled Stylelint worker was not reaped"
    );
}

#[gpui::test]
fn config_reload_invalidates_an_open_stylelint_quick_fix(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    let mut visual = open_actions(&work, cx);
    fs::write(work.root.join(".stylelintrc.json"), r#"{"rules":{}}"#).unwrap();
    work.owner
        .update(cx, |view, cx| view.stylelint_config_changed(cx));
    if work
        .owner
        .read_with(cx, |view, _| view.intentions.is_some())
    {
        visual.simulate_keystrokes("enter");
    }
    assert_eq!(
        text(&work, cx),
        SOURCE,
        "a fix from the old configuration was applied"
    );
}

#[gpui::test]
fn stylelint_fix_actions_require_a_project_config(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, false);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| view.stylelint_settled())
    });
    work.owner.read_with(cx, |view, _| {
        assert!(
            !ActionId::StylelintFixAll
                .spec()
                .enabled(&view.action_context(), true),
            "Fix All was offered without a Stylelint config"
        );
    });
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.simulate_keystrokes("alt-enter");
    work.owner.read_with(cx, |view, _| {
        assert!(view.intentions.as_ref().is_none_or(|popup| {
            !popup
                .list
                .rows
                .iter()
                .any(|row| matches!(row, Row::Section(Section::Stylelint)))
        }));
    });
}
