use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::{actions::ActionId, focus::FocusRegion, navigation::Direction},
};
use crate::{
    state::{
        problems::{Cache, Counts},
        theme::Appearance,
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use gpui::{Modifiers, point};
use tempest_lsp::{
    diagnostics::Batch,
    lifecycle::{Encoding, ServerId},
};
use tempest_text::{Selection, SelectionSet};

fn receive(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    rows: &[(usize, usize, usize, usize, u32)],
) {
    owner.update(v, |view, cx| {
        let doc = view.documents.get_mut(view.documents.active.unwrap()).unwrap();
        let batch = Batch {server: ServerId(1), uri: "file:///a.ts".into(), version: None,
            diagnostics: rows.iter().map(|(line, start, end_line, end, severity)| serde_json::from_value(serde_json::json!({
                "range":{"start":{"line":line,"character":start},"end":{"line":end_line,"character":end}},
                "severity":severity,"message":format!("problem on line {line}")
            })).unwrap()).collect()};
        doc.diagnostics.receive(batch, doc.version, doc.version, doc.buffer.as_ref().unwrap(), Encoding::Utf8);
        cx.notify();
    });
    v.run_until_parked();
}

#[gpui::test]
fn next_problem_moves_the_caret_reveals_it_and_shows_its_message(cx: &mut TestAppContext) {
    let text = "abc\n".repeat(200);
    let (_t, owner, mut v) = setup(cx, text.as_bytes());
    receive(&owner, &mut v, &[(150, 0, 150, 1, 1)]);
    v.simulate_keystrokes("f8");
    v.run_until_parked();
    assert_eq!(state(&owner, &v).1.head, 600);
    owner.read_with(&v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .visible
                .contains(&150)
        );
        assert!(view.diagnostic_hover.caret_anchored());
        assert_eq!(
            view.diagnostic_hover.visible().unwrap().diagnostic.message,
            "problem on line 150"
        );
        assert!(view.hover_request.is_none());
        assert_eq!(
            view.hover_documentation.requested.as_ref(),
            view.diagnostic_hover.word()
        );
    });
    assert!(v.debug_bounds("diagnostic-hover").is_some());
}
#[gpui::test]
fn next_problem_collapses_three_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().selections = SelectionSet {
            selections: vec![
                Selection::caret(0),
                Selection::caret(1),
                Selection::caret(2),
            ],
        }
    });
    v.simulate_keystrokes("f8");
    o.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections,
            SelectionSet::caret(4)
        )
    });
}
#[gpui::test]
fn next_problem_adds_no_back_forward_entry(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.simulate_keystrokes("f8 shift-f8 f8");
    o.read_with(&v, |view, _| {
        assert!(view.history.target(Direction::Back).is_none());
        assert!(view.history.target(Direction::Forward).is_none());
    });
}
#[gpui::test]
fn next_problem_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().syntax.pending_command =
            Some(crate::state::syntax::PendingCommand {
                id: ActionId::DuplicateLine.try_into().unwrap(),
                version: 0,
                deadline: std::time::Duration::MAX,
            })
    });
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v), ("abc\nabc\ndef".into(), Selection::caret(8)));
    o.read_with(&v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        )
    });
}
#[gpui::test]
fn next_problem_during_a_composition_commits_it_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.simulate_input("Q");
    assert_eq!(state(&o, &v).0, "Qabc\ndef");
    v.update(|w, app| {
        o.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    assert_eq!(state(&o, &v).0, "Qabc\ndef");
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v), ("Qếabc\ndef".into(), Selection::caret(8)));
    o.read_with(&v, |view, _| assert!(view.composition().is_none()));
}
#[gpui::test]
fn next_problem_from_the_find_field_commits_its_marked_text(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.simulate_keystrokes("cmd-f");
    v.simulate_input("Q");
    o.read_with(&v, |view, _| {
        assert_eq!(view.find.as_ref().unwrap().query.text(), "Q")
    });
    v.update(|w, app| {
        o.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.simulate_keystrokes("f8");
    v.run_until_parked();
    assert_eq!(state(&o, &v), ("abc\ndef".into(), Selection::caret(4)));
    o.read_with(&v, |view, _| {
        assert_eq!(view.find.as_ref().unwrap().query.text(), "Qế");
        assert!(view.find.as_ref().unwrap().query.composition().is_none());
        assert!(view.action_context().editor_focused);
    });
}
#[gpui::test]
fn next_problem_hides_tooltips_and_notifies_the_platform_once(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, cx| {
        view.tooltips = crate::tooltip::TooltipHost::new(0.);
        cx.notify();
    });
    v.run_until_parked();
    o.update(&mut v, |view, cx| {
        view.hover_tooltip(Some("toolbar-settings"), cx);
        view.tooltips.tick();
        cx.notify();
    });
    v.run_until_parked();
    assert!(o.read_with(&v, |view, _| view.tooltips.visible()));
    crate::language::SELECTION_NOTIFICATIONS.with(|n| n.set(0));
    o.update(&mut v, |view, cx| assert!(view.next_problem(cx)));
    v.run_until_parked();
    o.read_with(&v, |view, _| {
        assert!(!view.tooltips.visible());
        assert!(view.signature.showing.is_none());
    });
    assert_eq!(
        crate::language::SELECTION_NOTIFICATIONS.with(|n| n.get()),
        1
    );
}
#[gpui::test]
fn next_problem_from_the_project_tree_focuses_the_editor(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    v.update(|w, app| {
        o.update(app, |view, cx| {
            view.open_project(t.path().to_path_buf(), cx);
            view.focus_region(FocusRegion::Tree, w, cx);
        })
    });
    v.simulate_keystrokes("f8");
    v.run_until_parked();
    assert_eq!(state(&o, &v).1.head, 4);
    o.read_with(&v, |view, _| assert!(view.action_context().editor_focused));
}
#[gpui::test]
fn both_actions_are_disabled_without_problems(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    o.update(&mut v, |view, cx| {
        for id in [ActionId::NextProblem, ActionId::PreviousProblem] {
            assert!(!id.spec().enabled(&view.action_context(), true));
        }
        assert!(!view.next_problem(cx));
        assert!(!view.previous_problem(cx));
    });
    v.simulate_keystrokes("f8 shift-f8");
    assert_eq!(state(&o, &v).1.head, 0);
}
#[gpui::test]
fn next_problem_works_in_a_read_only_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().read_only_reason = Some("dependency".into())
    });
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v), ("abc\ndef".into(), Selection::caret(4)));
}
#[gpui::test]
fn the_jump_lands_on_a_grapheme_boundary(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "a👩‍💻e\u{301}z".as_bytes());
    receive(&o, &mut v, &[(0, 5, 0, 8, 1)]);
    v.simulate_keystrokes("f8");
    assert_eq!(state(&o, &v).1.head, 1);
}
#[gpui::test]
fn f8_and_shift_f8_are_bound(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1), (2, 0, 2, 1, 1)]);
    v.simulate_keystrokes("f8 f8");
    assert_eq!(state(&o, &v).1.head, 8);
    v.simulate_keystrokes("shift-f8");
    assert_eq!(state(&o, &v).1.head, 4);
    assert_eq!(
        ActionId::NextProblem
            .spec()
            .shortcut
            .as_ref()
            .unwrap()
            .text(),
        "F8"
    );
    assert_eq!(
        ActionId::PreviousProblem
            .spec()
            .shortcut
            .as_ref()
            .unwrap()
            .text(),
        "⇧F8"
    );
}

#[gpui::test]
fn widget_shows_error_and_warning_counts_of_the_active_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        receive(
            &o,
            &mut v,
            &[(0, 0, 0, 1, 1), (1, 0, 1, 1, 1), (2, 0, 2, 1, 2)],
        );
        assert_eq!(
            o.read_with(&v, |view, _| view.problem_counts()),
            Counts {
                errors: 2,
                warnings: 1
            }
        );
        assert!(v.debug_bounds("problems-error-count").is_some());
        assert!(v.debug_bounds("problems-warning-count").is_some());
        let widget = v.debug_bounds("problems-widget").unwrap();
        let region = v.debug_bounds("editor-region").unwrap();
        let a = ThemeAdapter::new(appearance);
        assert_eq!(widget.top(), region.top() + length(a.scales.space.step_2));
        assert_eq!(
            widget.right(),
            region.right() - length(a.scales.metric.scrollbar_width + a.scales.space.step_2)
        );
        assert_eq!(
            widget.size.height,
            length(a.scales.metric.problems_widget_height)
        );
        v.update(|window, _| {
            assert!(window.painted_quads().iter().any(|q| {
                q.background == color(a.theme.color.surface_raised).into()
                    && q.bounds
                        == window
                            .pixel_snap_bounds(widget)
                            .scale(window.scale_factor())
            }))
        });
    }
}
#[gpui::test]
fn hints_and_information_are_not_counted(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(0, 0, 0, 1, 3), (1, 0, 1, 1, 4)]);
    assert_eq!(
        o.read_with(&v, |view, _| view.problem_counts()),
        Counts::default()
    );
    assert!(v.debug_bounds("problems-widget").is_none());
}
#[gpui::test]
fn widget_is_hidden_without_errors_or_warnings(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    assert!(v.debug_bounds("problems-widget").is_none());
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    assert!(v.debug_bounds("problems-widget").is_some());
    receive(&o, &mut v, &[]);
    assert!(v.debug_bounds("problems-widget").is_none());
}
#[gpui::test]
fn a_zero_count_stays_visible_beside_a_nonzero_one(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    for severity in [1, 2] {
        receive(&o, &mut v, &[(0, 0, 0, 1, severity)]);
        assert!(v.debug_bounds("problems-error-count").is_some());
        assert!(v.debug_bounds("problems-warning-count").is_some());
        let count = o.read_with(&v, |view, _| view.problem_counts());
        assert_eq!(
            count,
            Counts {
                errors: usize::from(severity == 1),
                warnings: usize::from(severity == 2)
            }
        );
    }
}
#[gpui::test]
fn counts_follow_a_new_diagnostics_batch_and_a_tab_switch(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"abc");
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    receive(&o, &mut v, &[(0, 0, 0, 1, 2)]);
    assert_eq!(
        o.read_with(&v, |view, _| view.problem_counts()),
        Counts {
            errors: 0,
            warnings: 1
        }
    );
    let path = t.path().join("b.ts");
    std::fs::write(&path, "abc").unwrap();
    o.update(&mut v, |view, cx| view.open_document(path, cx));
    v.run_until_parked();
    assert!(v.debug_bounds("problems-widget").is_none());
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    assert_eq!(
        o.read_with(&v, |view, _| view.problem_counts()),
        Counts {
            errors: 1,
            warnings: 0
        }
    );
    v.update(|w, app| o.update(app, |view, cx| view.switch_document(1, w, cx)));
    v.run_until_parked();
    assert_eq!(
        o.read_with(&v, |view, _| view.problem_counts()),
        Counts {
            errors: 0,
            warnings: 1
        }
    );
}
#[gpui::test]
fn counts_are_computed_once_per_revision(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    o.update(&mut v, |view, _| {
        *view.problems.borrow_mut() = Cache::default()
    });
    for _ in 0..100 {
        o.update(&mut v, |_, cx| cx.notify());
        v.run_until_parked();
    }
    assert_eq!(
        o.read_with(&v, |view, _| view.problems.borrow().counts_computations),
        1
    );
    receive(&o, &mut v, &[(0, 0, 0, 1, 2)]);
    assert_eq!(
        o.read_with(&v, |view, _| view.problems.borrow().counts_computations),
        2
    );
}
#[gpui::test]
fn clicking_next_goes_to_the_next_problem(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1), (2, 0, 2, 1, 1)]);
    let button = v.debug_bounds("problems-next").unwrap();
    v.simulate_click(button.center(), Modifiers::default());
    assert_eq!(state(&o, &v).1.head, 4);
}
#[gpui::test]
fn clicking_previous_goes_to_the_previous_problem(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1), (2, 0, 2, 1, 1)]);
    o.update(&mut v, |view, cx| view.select_at(8, false, false, cx));
    v.run_until_parked();
    let button = v.debug_bounds("problems-previous").unwrap();
    v.simulate_click(button.center(), Modifiers::default());
    assert_eq!(state(&o, &v).1.head, 4);
}
#[gpui::test]
fn clicking_a_count_goes_to_the_next_problem(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1), (2, 0, 2, 1, 1)]);
    for (id, expected) in [("problems-error-count", 4), ("problems-warning-count", 8)] {
        let button = v.debug_bounds(id).unwrap();
        v.simulate_click(button.center(), Modifiers::default());
        assert_eq!(state(&o, &v).1.head, expected);
    }
}
#[gpui::test]
fn a_click_on_the_widget_does_not_move_the_caret_to_the_click(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    let widget = v.debug_bounds("problems-widget").unwrap();
    let padding = ThemeAdapter::new(Appearance::Dark).scales.space.step_0_5;
    v.simulate_click(
        point(widget.left() + length(padding), widget.center().y),
        Modifiers::default(),
    );
    assert_eq!(state(&o, &v).1.head, 0);
}
#[gpui::test]
fn buttons_show_their_action_tooltips(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    o.read_with(&v, |view, _| {
        for (id, action, text) in [
            (
                "problems-previous",
                ActionId::PreviousProblem,
                "Previous Problem (⇧F8)",
            ),
            ("problems-next", ActionId::NextProblem, "Next Problem (F8)"),
        ] {
            let content = view.tooltips.content_for(id).unwrap();
            assert_eq!(content, Content::Action(action));
            assert_eq!(content.lines(), [text]);
        }
    });
}
#[gpui::test]
fn widget_stays_inside_the_editor_region_with_the_find_bar_open(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    v.simulate_keystrokes("cmd-f");
    v.run_until_parked();
    let widget = v.debug_bounds("problems-widget").unwrap();
    let region = v.debug_bounds("editor-region").unwrap();
    let find = v.debug_bounds("find-bar").unwrap();
    assert!(widget.top() >= find.bottom());
    assert!(region.contains(&widget.origin) && region.contains(&widget.bottom_right()));
}
#[gpui::test]
fn server_stop_hides_the_widget(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    assert!(v.debug_bounds("problems-widget").is_some());
    o.update(&mut v, |view, cx| {
        view.receive_language_event(
            view.lsp_epoch,
            crate::state::lsp::Event::State {
                server: ServerId(1),
                state: tempest_lsp::lifecycle::State::Stopped("stopped".into()),
                connection: None,
            },
            cx,
        )
    });
    v.run_until_parked();
    assert!(v.debug_bounds("problems-widget").is_none());
}

fn painted_marks(
    v: &mut VisualTestContext,
    severity: crate::state::diagnostics::Severity,
) -> Vec<gpui::Quad> {
    v.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        window
            .painted_quads()
            .into_iter()
            .filter(|q| {
                q.background == color(severity.color(&a.theme.color)).into()
                    && q.bounds.size.width
                        == (a.scales.metric.scrollbar_mark_width * window.scale_factor()).into()
                    && q.bounds.size.height
                        == (a.scales.metric.scrollbar_mark_height * window.scale_factor()).into()
            })
            .collect()
    })
}
#[gpui::test]
fn marks_move_after_an_edit_shifts_a_problem_to_another_line(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, "abc\n".repeat(10).as_bytes());
    receive(&o, &mut v, &[(3, 0, 3, 1, 1)]);
    let before = painted_marks(&mut v, Severity::Error)[0].bounds.origin.y;
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    let after = painted_marks(&mut v, Severity::Error)[0].bounds.origin.y;
    assert!(
        after > before,
        "the next frame must paint the problem one line lower"
    );
    let pointer = o.read_with(&v, |view, _| {
        std::sync::Arc::as_ptr(&view.documents.active().unwrap().diagnostics.entries)
    });
    let lines = o.read_with(&v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .line_count()
    });
    // A second line break above the problem replaces the last line break, so
    // the line count stays fixed and only the diagnostics revision invalidates.
    v.update(|w, app| {
        o.update(app, |view, cx| {
            let last = view
                .documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .len_bytes()
                - 1;
            view.replace_text_in_range(Some(last..last + 1), "", w, cx);
            view.replace_text_in_range(Some(0..0), "\n", w, cx);
        })
    });
    v.run_until_parked();
    o.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            std::sync::Arc::as_ptr(&doc.diagnostics.entries),
            pointer,
            "exercise an in-place diagnostics edit"
        );
        assert_eq!(doc.buffer.as_ref().unwrap().line_count(), lines);
        assert_eq!(
            doc.buffer
                .as_ref()
                .unwrap()
                .byte_to_line(doc.diagnostics.entries[0].range.start),
            5
        );
    });
    assert!(painted_marks(&mut v, Severity::Error)[0].bounds.origin.y > after);
}
#[gpui::test]
fn marks_are_painted_while_the_thumb_is_hidden(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, "abc\n".repeat(100).as_bytes());
    receive(&o, &mut v, &[(50, 0, 50, 1, 1)]);
    o.update(&mut v, |view, cx| {
        let mut viewport = view.documents.active().unwrap().viewport.borrow_mut();
        viewport.hovered = false;
        viewport.scrolling = false;
        cx.notify();
    });
    v.run_until_parked();
    assert_eq!(painted_marks(&mut v, Severity::Error).len(), 1);
    v.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        assert!(!window.painted_quads().iter().any(|q| q.background
            == color(a.theme.color.scrollbar_thumb).into()
            || q.background == color(a.theme.color.scrollbar_thumb_hover).into()));
    });
}
#[gpui::test]
fn marks_use_their_severity_tokens(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi\njkl");
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        receive(
            &o,
            &mut v,
            &[
                (0, 0, 0, 1, 1),
                (1, 0, 1, 1, 2),
                (2, 0, 2, 1, 3),
                (3, 0, 3, 1, 4),
            ],
        );
        for severity in [Severity::Error, Severity::Warning, Severity::Info] {
            let marks = painted_marks(&mut v, severity);
            assert_eq!(marks.len(), 1);
            let area = o.read_with(&v, |view, _| view.input.bounds.unwrap().1);
            v.update(|window, cx| {
                let a = cx.global::<ThemeAdapter>();
                let expected = (f32::from(area.right()) - a.scales.metric.scrollbar_inset)
                    * window.scale_factor();
                assert_eq!(marks[0].bounds.right(), expected.into());
            });
        }
        assert!(painted_marks(&mut v, Severity::Hint).is_empty());
    }
}
#[gpui::test]
fn the_thumb_is_painted_above_the_marks(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, "abc\n".repeat(200).as_bytes());
    receive(&o, &mut v, &[(0, 0, 0, 1, 1)]);
    o.update(&mut v, |view, cx| {
        view.documents
            .active()
            .unwrap()
            .viewport
            .borrow_mut()
            .hovered = true;
        cx.notify();
    });
    v.run_until_parked();
    let mark = painted_marks(&mut v, Severity::Error).remove(0);
    v.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        let thumb = window
            .painted_quads()
            .into_iter()
            .find(|q| {
                q.background == color(a.theme.color.scrollbar_thumb_hover).into()
                    && q.bounds.intersect(&mark.bounds).size.width > 0.0.into()
            })
            .expect("thumb overlaps the first problem mark");
        assert!(
            thumb.order > mark.order,
            "the thumb must paint above an overlapping mark"
        );
    });
}
#[gpui::test]
fn marks_disappear_when_the_diagnostics_clear(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    assert_eq!(painted_marks(&mut v, Severity::Error).len(), 1);
    o.update(&mut v, |view, cx| {
        view.documents.get_mut(1).unwrap().diagnostics.clear();
        cx.notify();
    });
    v.run_until_parked();
    assert!(painted_marks(&mut v, Severity::Error).is_empty());
}
#[gpui::test]
fn marks_disappear_after_a_restart(cx: &mut TestAppContext) {
    use crate::state::{
        diagnostics::Severity,
        lsp::tests::{Fixture, runtime},
    };
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let script = std::fs::read_to_string(&fixture.server)
        .unwrap()
        .replace("diagnostics=[diagnostic]", "diagnostics=[]");
    std::fs::write(&fixture.server, script).unwrap();
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    o.update(&mut v, |view, cx| {
        view.lsp_environment = fixture.environment.clone();
        view.open_project(fixture.root.clone(), cx);
        view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
    });
    v.run_until_parked();
    assert!(o.read_with(&v, |view, _| view.trust_dialog_visible()));
    o.update(&mut v, |view, cx| view.answer_folder_trust(true, cx));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !o.read_with(&v, |view, _| {
        matches!(
            view.lsp_status.state,
            Some(tempest_lsp::lifecycle::State::Ready { .. })
        )
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "server never became ready"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        v.run_until_parked();
    }
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    assert_eq!(painted_marks(&mut v, Severity::Error).len(), 1);
    o.update(&mut v, |view, cx| {
        assert!(
            matches!(
                view.lsp_status.state,
                Some(tempest_lsp::lifecycle::State::Ready { .. })
            ),
            "the restart stops a ready server, not one that is still starting"
        );
        assert!(view.restart_language_server(cx))
    });
    v.run_until_parked();
    assert!(painted_marks(&mut v, Severity::Error).is_empty());
    let session = o
        .update(&mut v, |view, _| view.take_language_server_for_shutdown())
        .unwrap();
    runtime().block_on(session.shutdown());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while o.read_with(&v, |view, _| view.lsp_restart_running) {
        v.run_until_parked();
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
#[gpui::test]
fn marks_follow_a_composition_preview_and_restore_on_cancel(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi");
    v.simulate_input("Q");
    assert_eq!(state(&o, &v).0, "Qabc\ndef\nghi");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    let before = painted_marks(&mut v, Severity::Error)[0].bounds;
    v.update(|w, app| {
        o.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "\n", None, w, cx)
        })
    });
    v.run_until_parked();
    let preview = painted_marks(&mut v, Severity::Error)[0].bounds;
    let preview_y = v.update(|window, app| {
        let view = o.read(app);
        let (_, bounds) = view.input.bounds.unwrap();
        let height = view.documents.active().unwrap().viewport.borrow().height;
        let scales = &app.global::<ThemeAdapter>().scales;
        let inset = scales.metric.scrollbar_inset;
        // The newline moves the problem from row 1 of 3 to row 2 of 4.
        let lane_midpoint = ((height - 2. * inset) / 2.).floor();
        let y = bounds.origin.y + length(scales.space.step_1 + inset + lane_midpoint);
        window
            .pixel_snap_bounds(gpui::Bounds::new(
                point(bounds.origin.x, y),
                gpui::size(
                    length(scales.metric.scrollbar_mark_width),
                    length(scales.metric.scrollbar_mark_height),
                ),
            ))
            .scale(window.scale_factor())
            .origin
            .y
    });
    assert_eq!(preview.origin.y, preview_y);
    assert!(preview.origin.y > before.origin.y);
    assert_eq!(preview.origin.x, before.origin.x);
    assert_eq!(preview.size, before.size);
    assert_eq!(state(&o, &v).0, "Qabc\ndef\nghi");
    o.read_with(&v, |view, _| assert!(view.composition().is_some()));
    v.simulate_keystrokes("cmd-z");
    v.run_until_parked();
    assert_eq!(painted_marks(&mut v, Severity::Error)[0].bounds, before);
    assert_eq!(state(&o, &v).0, "Qabc\ndef\nghi");
    o.read_with(&v, |view, _| assert!(view.composition().is_none()));
}

#[gpui::test]
fn marks_are_reused_over_one_hundred_painted_frames(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc\ndef");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    o.update(&mut v, |view, _| {
        *view.problems.borrow_mut() = Cache::default()
    });
    for _ in 0..100 {
        o.update(&mut v, |_, cx| cx.notify());
        v.run_until_parked();
    }
    assert_eq!(
        o.read_with(&v, |view, _| view.problems.borrow().marks_computations),
        1
    );
}

#[gpui::test]
fn moving_a_newline_keeps_marks_fresh_with_unchanged_byte_ranges_and_line_count(
    cx: &mut TestAppContext,
) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, b"abc\ndef\nghi\n");
    receive(&o, &mut v, &[(1, 0, 1, 1, 1)]);
    let before = painted_marks(&mut v, Severity::Error)[0].bounds.origin.y;
    let (revision, range, lines) = o.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        (
            doc.diagnostics.revision,
            doc.diagnostics.entries[0].range.clone(),
            doc.buffer.as_ref().unwrap().line_count(),
        )
    });
    v.update(|w, app| {
        o.update(app, |view, cx| {
            // Both replacements preserve byte length; the newline moves from after
            // the problem to before it, with the total line count unchanged.
            view.replace_text_in_range(Some(11..12), "x", w, cx);
            view.replace_text_in_range(Some(0..1), "\n", w, cx);
        })
    });
    v.run_until_parked();
    o.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().line_count(), lines);
        assert_eq!(doc.diagnostics.entries[0].range, range);
        assert_ne!(doc.diagnostics.revision, revision);
    });
    assert!(painted_marks(&mut v, Severity::Error)[0].bounds.origin.y > before);
}
#[gpui::test]
fn f8_advances_after_a_landing_rounded_to_a_grapheme_start(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, "a👩‍💻z\nnext".as_bytes());
    receive(&owner, &mut v, &[(0, 5, 0, 8, 1), (1, 0, 1, 1, 1)]);
    v.simulate_keystrokes("f8");
    assert_eq!(state(&owner, &v).1.head, 1);
    v.simulate_keystrokes("f8");
    assert_eq!(state(&owner, &v).1.head, "a👩‍💻z\n".len());
    v.simulate_keystrokes("shift-f8");
    assert_eq!(state(&owner, &v).1.head, 1);
}
#[gpui::test]
fn an_error_mark_paints_over_an_overlapping_lower_severity_mark(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    let (_t, o, mut v) = setup(cx, "a\n".repeat(3000).as_bytes());
    let mut rows = vec![(1000, 0, 1000, 1, 1)];
    rows.extend((1001..1040).map(|line| (line, 0, line, 1, 3)));
    receive(&o, &mut v, &rows);
    let errors = painted_marks(&mut v, Severity::Error);
    let infos = painted_marks(&mut v, Severity::Info);
    assert_eq!(errors.len(), 1);
    let overlapping: Vec<_> = infos
        .iter()
        .filter(|info| info.bounds.intersect(&errors[0].bounds).size.height > 0.0.into())
        .collect();
    assert!(
        !overlapping.is_empty(),
        "an information mark shares pixels with the error"
    );
    for info in overlapping {
        assert!(
            info.order < errors[0].order,
            "the error must keep the shared pixels"
        );
    }
}
