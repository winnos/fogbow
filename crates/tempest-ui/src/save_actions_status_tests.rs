use super::{Outcome, RAW, SORTED, SaveTest, Step, TYPED, Workbench, legacy_text};
use crate::state::{diagnostics::Target, hover::WordKey, snippet::SnippetSession};
use crate::theme_adapter::length;
use gpui::{EntityInputHandler, TestAppContext};
use std::path::PathBuf;
use tempest_text::{Selection, SelectionSet};

fn hold_reformat(cx: &mut TestAppContext) -> (SaveTest, PathBuf) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");
    (test, hold)
}

fn assert_still_running(test: &SaveTest) {
    assert!(test.work.read(|view, _| view.saving_with_actions(test.id)));
    assert_eq!(test.disk(), RAW);
}

#[gpui::test]
fn the_running_status_names_the_current_step_and_position(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, super::ALL);
    let _hold = test.held("format");
    test.save();
    test.wait_for_request("format");
    test.work.settle();
    assert!(
        test.work.bounds("Save: Reformat (3/4)").is_some(),
        "the running status must show Save: Reformat (3/4)"
    );
    test.work.update(|view, _, cx| {
        view.settings.actions_on_save_eslint_fix = false;
        cx.notify();
    });
    test.work.settle();
    assert!(test.work.bounds("Save: Reformat (3/4)").is_some());
}

#[gpui::test]
fn the_running_status_keeps_cancel_inside_the_segment_at_narrow_widths(cx: &mut TestAppContext) {
    let (mut test, hold) = hold_reformat(cx);
    for width in [1440., 640., 320.] {
        test.work
            .visual
            .simulate_resize(gpui::size(length(width), length(900.)));
        test.work.settle();
        let statusbar = test.work.bounds("statusbar").unwrap();
        let segment = test.work.bounds("save-actions-running").unwrap();
        let cancel = test.work.bounds("save-actions-cancel").unwrap();
        assert!(
            cancel.size.width > gpui::Pixels::ZERO
                && cancel.left() >= segment.left()
                && cancel.right() <= segment.right(),
            "at {width} pt: cancel {cancel:?} overflows the segment {segment:?}"
        );
        assert!(cancel.right() <= statusbar.right(), "at {width} pt");
    }
    test.work.click("save-actions-cancel");
    test.saved(&legacy_text(false));
    std::fs::remove_file(hold).unwrap();
}

#[gpui::test]
fn escape_leaves_a_running_pipeline_alone_after_the_shortcut_fallback(cx: &mut TestAppContext) {
    let (mut test, _hold) = hold_reformat(cx);
    test.work.keys("escape");
    assert_still_running(&test);
    assert_eq!(test.work.text(test.id), RAW);
}

#[gpui::test]
fn escape_with_completion_open_closes_completion_and_the_pipeline_keeps_running(
    cx: &mut TestAppContext,
) {
    // This fake peer processes one request at a time. Hold ESLint, leaving LSP
    // free to answer the completion request.
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    let _hold = test.held("fix");
    test.save();
    test.wait_for_request("fix");
    super::select(&mut test.work, RAW.len(), RAW.len());
    test.work.update(|_, window, _| window.activate_window());
    test.work.settle();
    test.work
        .update(|view, _, cx| assert!(view.trigger_completion(cx)));
    test.work.until("completion did not open", |work| {
        work.read(|view, _| {
            view.documents
                .active()
                .unwrap()
                .completion
                .showing
                .as_ref()
                .is_some_and(|list| !list.view.is_empty())
        })
    });
    test.work.keys("escape");
    test.work.read(|view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .completion
                .showing
                .is_none()
        );
    });
    assert_still_running(&test);
}

#[gpui::test]
fn escape_with_a_hover_or_signature_card_closes_the_card_first(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    let _hold = test.held("fix");
    test.save();
    test.wait_for_request("fix");
    test.work
        .update(|view, _, cx| assert!(view.signature_help(cx)));
    test.work.until("signature did not open", |work| {
        work.read(|view, _| view.signature.showing.is_some())
    });
    test.work.keys("escape");
    assert!(test.work.read(|view, _| view.signature.showing.is_none()));
    assert_still_running(&test);

    test.work.update(|view, _, cx| {
        let doc = view.documents.active().unwrap();
        let word = WordKey {
            document: doc.id,
            version: doc.version,
            range: 0..6,
            selections: doc.selections.clone(),
        };
        let target = Target {
            document: doc.id,
            version: doc.version,
            diagnostic: doc.diagnostics.entries[0].clone(),
            related: vec![],
            bounds: Default::default(),
        };
        view.diagnostic_hover
            .show_at_caret(Some(target), Some(word), 0);
        cx.notify();
    });
    test.work.settle();
    assert!(test.work.read(|view, _| view.diagnostic_hover_visible()));
    test.work.keys("escape");
    assert!(!test.work.read(|view, _| view.diagnostic_hover_visible()));
    assert_still_running(&test);
}

#[gpui::test]
fn escape_with_several_carets_collapses_them_first(cx: &mut TestAppContext) {
    let (mut test, _hold) = hold_reformat(cx);
    test.work.update(|view, _, cx| {
        view.documents.get_mut(test.id).unwrap().selections = SelectionSet {
            selections: vec![Selection::caret(0), Selection::caret(1)],
        };
        cx.notify();
    });
    test.work.settle();
    test.work.keys("escape");
    test.work.read(|view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections,
            SelectionSet::caret(0)
        );
    });
    assert_still_running(&test);
}

#[gpui::test]
fn escape_in_a_snippet_session_ends_the_session_first(cx: &mut TestAppContext) {
    let (mut test, _hold) = hold_reformat(cx);
    test.work.update(|view, _, cx| {
        let doc = view.documents.get_mut(test.id).unwrap();
        doc.snippet = SnippetSession::start(vec![vec![0..0], vec![1..1]], &doc.selections);
        assert!(doc.snippet.is_some());
        cx.notify();
    });
    test.work.settle();
    test.work.keys("escape");
    assert!(
        test.work
            .read(|view, _| view.documents.active().unwrap().snippet.is_none())
    );
    assert_still_running(&test);
}

#[gpui::test]
fn escape_and_the_input_methods_mark_cancellation_leave_the_pipeline_running(
    cx: &mut TestAppContext,
) {
    let (mut test, _hold) = hold_reformat(cx);
    test.work.mark("tiếng");
    assert!(test.work.read(|view, _| view.composition().is_some()));
    test.work.keys("escape");
    // The test platform forwards Esc as a raw event. The native input method
    // can discard the mark through the text-input callbacks instead.
    assert!(test.work.read(|view, _| view.composition().is_some()));
    assert_still_running(&test);
    test.work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, "", None, window, cx);
        view.unmark_text(window, cx);
    });
    assert!(test.work.read(|view, _| view.composition().is_none()));
    assert_still_running(&test);
    assert_eq!(test.work.text(test.id), RAW);
}

#[gpui::test]
fn clicking_the_x_cancels_and_saves_what_is_applied(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::OptimizeImports, Step::Reformat]);
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");
    let applied = format!("{SORTED}{}", RAW.split_once('\n').unwrap().1);
    assert_eq!(test.work.text(test.id), applied);
    test.type_at_end();
    assert_still_running(&test);
    test.work.click("save-actions-cancel");
    test.saved(&applied);
    test.reports(|reports| {
        assert_eq!(
            reports.last().unwrap().outcome,
            Outcome::Stopped(super::StopReason::FileChanged),
        );
    });
    std::fs::remove_file(hold).unwrap();
    test.work.settle();
    assert_eq!(test.work.text(test.id), format!("{applied}{TYPED}"));
    assert!(
        test.work
            .read(|view, _| view.documents.get(test.id).unwrap().dirty)
    );
    assert!(test.work.bounds("save-actions-warning").is_some());
}

fn cancel_from_palette(test: &mut SaveTest) {
    test.work.keys("cmd-shift-p");
    test.work.update(|view, window, cx| {
        view.replace_text_in_range(None, "Cancel Actions on Save", window, cx);
    });
    test.work.settle();
    test.work.read(|view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        assert!(state.filtered.iter().any(|result| {
            let item = &state.items[result.index];
            item.enabled && item.text == "Cancel Actions on Save"
        }));
    });
    test.work.keys("enter");
    test.work.update(|_, window, cx| {
        window.defer(cx, |window, cx| {
            window.simulate_next_frame(cx);
        });
    });
}

#[gpui::test]
fn the_palette_action_cancels_and_saves_the_snapshot(cx: &mut TestAppContext) {
    let (mut test, hold) = hold_reformat(cx);
    cancel_from_palette(&mut test);
    test.saved(&legacy_text(false));
    std::fs::remove_file(hold).unwrap();
    assert_eq!(test.work.text(test.id), legacy_text(false));
    assert!(test.work.bounds("save-actions-warning").is_some());
}

fn fail_eslint(cx: &mut TestAppContext) -> SaveTest {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    test.work.write("invalid-config", "");
    test.save();
    test.saved(&legacy_text(false));
    test
}

#[gpui::test]
fn a_failed_step_leaves_a_warning_segment_and_opens_no_dialog(cx: &mut TestAppContext) {
    let mut test = fail_eslint(cx);
    assert!(test.work.bounds("save-actions-warning").is_some());
    assert!(test.work.read(|view, _| view.dialog.is_none()));
}

#[gpui::test]
fn a_skipped_step_leaves_a_warning_segment(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, false, &[Step::EslintFix]);
    test.save();
    test.saved(&legacy_text(false));
    assert!(test.work.bounds("save-actions-warning").is_some());
    assert!(test.work.read(|view, _| view.dialog.is_none()));
}

#[gpui::test]
fn an_unconfigured_step_leaves_no_warning(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::EslintFix]);
    std::fs::remove_file(test.work.root.join("eslint.config.mjs")).unwrap();
    test.save();
    test.saved(&legacy_text(false));
    test.reports(|reports| assert_eq!(reports[0].outcome, Outcome::Unchanged));
    assert!(test.work.bounds("save-actions-warning").is_none());
}

#[gpui::test]
fn clicking_the_warning_opens_the_step_reports(cx: &mut TestAppContext) {
    let mut test = fail_eslint(cx);
    test.work.click("save-actions-warning");
    test.work.read(|view, _| {
        let report = view.dialog.as_ref().expect("step reports did not open");
        assert_eq!(report.title, "Actions on Save");
        assert_eq!(report.body.lines().count(), 2);
        assert!(
            report
                .body
                .contains("ESLint Fix — Failed: Invalid ESLint config")
        );
        assert!(report.body.contains("EditorConfig Cleanup — Applied"));
        assert_eq!(report.body.matches(" ms)").count(), 2);
    });
}

#[gpui::test]
fn a_stop_on_edit_says_the_file_changed(cx: &mut TestAppContext) {
    let (mut test, hold) = hold_reformat(cx);
    test.type_at_end();
    std::fs::remove_file(hold).unwrap();
    test.saved(RAW);
    assert_eq!(test.work.text(test.id), format!("{RAW}{TYPED}"));
    test.work.click("save-actions-warning");
    assert!(test.work.read(|view, _| {
        view.dialog
            .as_ref()
            .unwrap()
            .body
            .contains("Stopped: the file changed")
    }));
}

#[gpui::test]
fn the_segment_clears_after_the_next_clean_save(cx: &mut TestAppContext) {
    let mut test = fail_eslint(cx);
    assert!(test.work.bounds("save-actions-warning").is_some());
    std::fs::remove_file(test.work.root.join("invalid-config")).unwrap();
    test.save();
    test.saved(&legacy_text(false).replace(" == ", " === "));
    assert!(test.work.bounds("save-actions-warning").is_none());
}

#[gpui::test]
fn the_segment_also_clears_when_all_steps_are_turned_off(cx: &mut TestAppContext) {
    let mut test = fail_eslint(cx);
    assert!(test.work.bounds("save-actions-warning").is_some());
    test.work
        .update(|view, _, _| view.settings.actions_on_save_eslint_fix = false);
    test.save();
    test.saved(&legacy_text(false));
    assert!(test.work.bounds("save-actions-warning").is_none());
}

#[gpui::test]
fn the_running_segment_presents_no_animation_frames(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let path = work.write("example.ts", RAW);
    let id = work.open(&path);
    work.update(|view, _, cx| view.inject_running_save_actions_scene(id, cx));
    work.settle();
    assert!(work.bounds("save-actions-cancel").is_some());
    // The fixture has no language server or other busy indicator. An animated
    // status element schedules another frame each time the window paints.
    work.update(|_, window, cx| {
        window.simulate_next_frame(cx);
    });
    work.settle();
    assert_eq!(
        work.update(|_, window, cx| window.simulate_next_frame(cx)),
        0
    );
}

#[gpui::test]
fn the_palette_action_cancels_a_multi_caret_save(cx: &mut TestAppContext) {
    let mut test = SaveTest::new(cx, true, &[Step::Reformat]);
    test.work.update(|view, _, cx| {
        view.documents.get_mut(test.id).unwrap().selections = SelectionSet {
            selections: vec![
                Selection { anchor: 0, head: 0 },
                Selection { anchor: 4, head: 4 },
            ],
        };
        cx.notify();
    });
    let hold = test.held("format");
    test.save();
    test.wait_for_request("format");
    cancel_from_palette(&mut test);
    test.saved(&legacy_text(false));
    std::fs::remove_file(hold).unwrap();
    assert!(test.work.bounds("save-actions-warning").is_some());
}
