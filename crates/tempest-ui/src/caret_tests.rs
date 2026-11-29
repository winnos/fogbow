use crate::{
    actions,
    foundation::Foundation,
    input::tests::{setup, state},
    state::theme::Appearance,
    theme_adapter::ThemeAdapter,
};
use gpui::{AppContext, Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use tempest_text::Selection;

#[gpui::test]
fn every_former_editor_key_keeps_its_effect(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"one two\nabc\nx");
    for (key, from, to) in [
        ("left", 2, 1),
        ("right", 2, 3),
        ("up", 10, 2),
        ("down", 2, 10),
        ("home", 5, 0),
        ("end", 3, 7),
        ("cmd-left", 5, 0),
        ("cmd-right", 3, 7),
        ("alt-left", 7, 4),
        ("alt-right", 0, 3),
        ("cmd-up", 10, 0),
        ("cmd-down", 2, 13),
    ] {
        for shift in [false, true] {
            owner.update(&mut v, |view, cx| view.select_at(from, false, false, cx));
            v.run_until_parked();
            let key = if shift {
                format!("shift-{key}")
            } else {
                key.into()
            };
            v.simulate_keystrokes(&key);
            assert_eq!(
                state(&owner, &v).1,
                Selection {
                    anchor: if shift { from } else { to },
                    head: to
                },
                "{key}"
            );
        }
    }
    for (key, expected) in [
        ("backspace", "one tw\nabc\nx"),
        ("delete", "one twoabc\nx"),
        ("alt-backspace", "one \nabc\nx"),
        ("cmd-backspace", "\nabc\nx"),
        ("enter", "one two\n\nabc\nx"),
        ("tab", "one two    \nabc\nx"),
    ] {
        for shift in [false, true] {
            if shift && matches!(key, "cmd-backspace" | "tab") {
                continue;
            }
            owner.update(&mut v, |view, cx| view.select_at(7, false, false, cx));
            v.run_until_parked();
            let key = if shift {
                format!("shift-{key}")
            } else {
                key.into()
            };
            v.simulate_keystrokes(&key);
            assert_eq!(state(&owner, &v).0, expected, "{key}");
            v.simulate_keystrokes("cmd-z");
            assert_eq!(state(&owner, &v).0, "one two\nabc\nx");
        }
    }
}
#[gpui::test]
fn alt_cmd_arrows_no_longer_move_the_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"one two\nabc\nx");
    o.update(&mut v, |s, cx| s.select_at(5, false, false, cx));
    v.run_until_parked();
    for key in [
        "alt-cmd-left",
        "alt-cmd-right",
        "alt-cmd-backspace",
        "shift-cmd-backspace",
    ] {
        v.simulate_keystrokes(key);
        assert_eq!(
            state(&o, &v),
            ("one two\nabc\nx".into(), Selection::caret(5)),
            "{key}"
        );
    }
}
fn composition_key(cx: &mut TestAppContext, key: &str, commit: bool, head: usize) {
    let (_t, o, mut v) = setup(cx, b"");
    v.simulate_input("abc");
    assert_eq!(state(&o, &v).0, "abc");
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.replace_and_mark_text_in_range(None, "ế", None, w, cx)
        })
    });
    v.run_until_parked();
    v.simulate_keystrokes(key);
    o.read_with(&v, |s, _| assert_eq!(s.composition().is_none(), commit));
    assert_eq!(state(&o, &v).0, if commit { "abcế" } else { "abc" });
    if commit {
        assert_eq!(state(&o, &v).1.head, head);
    } else {
        o.read_with(&v, |s, _| {
            assert_eq!(s.visible_snapshot().unwrap().1.selections[0].head, 6)
        });
    }
}
#[gpui::test]
fn home_during_composition_commits_then_moves(cx: &mut TestAppContext) {
    composition_key(cx, "home", true, 0);
}
#[gpui::test]
fn cmd_left_during_composition_commits_then_moves(cx: &mut TestAppContext) {
    composition_key(cx, "cmd-left", true, 0);
}
#[gpui::test]
fn arrow_key_during_composition_changes_nothing(cx: &mut TestAppContext) {
    composition_key(cx, "left", false, 0);
}
#[gpui::test]
fn rebound_move_left_moves_the_caret_and_the_old_key_does_not(cx: &mut TestAppContext) {
    let (t, o, mut v) = setup(cx, b"abc");
    let path = t.path().join("keymap.json");
    std::fs::write(
        &path,
        r#"[{"key":"ctrl-b","action":"MoveLeft"},{"key":"left","action":null}]"#,
    )
    .unwrap();
    let source = std::fs::read_to_string(path).unwrap();
    v.update(|_, app| {
        app.clear_key_bindings();
        actions::install_keymap(
            crate::state::keymap::load(&Default::default(), Some(&source)),
            |_| {},
            app,
        )
    });
    o.update(&mut v, |s, cx| s.select_at(2, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("ctrl-b");
    assert_eq!(state(&o, &v).1.head, 1);
    v.simulate_keystrokes("left");
    assert_eq!(state(&o, &v).1.head, 1);
}
struct FocusNeighbour {
    shell: Entity<Foundation>,
    neighbour: gpui::FocusHandle,
}
impl gpui::Render for FocusNeighbour {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement, Styled};
        gpui::div().child(self.shell.clone()).child(
            gpui::div().track_focus(&self.neighbour).tab_index(0).size(
                crate::theme_adapter::length(cx.global::<ThemeAdapter>().scales.border.hairline),
            ),
        )
    }
}
fn rooted(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("a.ts");
    std::fs::write(&path, "abc").unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(actions::key_bindings(app));
    });
    let mut owner = None;
    let w = cx.add_window(|w, cx| {
        let view = cx.new(|cx| {
            let mut s = Foundation::new(w, cx);
            s.open_document(path, cx);
            s.focus_editor(w, cx);
            s
        });
        owner = Some(view.clone());
        let content = cx.new(|cx| FocusNeighbour {
            shell: view,
            neighbour: cx.focus_handle().tab_stop(true),
        });
        gpui_component::Root::new(content, w, cx)
    });
    cx.run_until_parked();
    (
        t,
        owner.unwrap(),
        VisualTestContext::from_window(w.into(), cx),
    )
}
fn focused(o: &Entity<Foundation>, v: &mut VisualTestContext) {
    v.update(|w, app| assert!(o.read(app).focus_handle.is_focused(w)));
}
#[gpui::test]
fn tab_runs_indent_through_the_keymap(cx: &mut TestAppContext) {
    let (_t, o, mut v) = rooted(cx);
    v.simulate_keystrokes("tab Q");
    assert_eq!(state(&o, &v).0, "    Qabc");
    focused(&o, &mut v);
}
#[gpui::test]
fn tab_in_the_palette_does_not_move_focus(cx: &mut TestAppContext) {
    let (_t, o, mut v) = rooted(cx);
    v.simulate_keystrokes("shift-cmd-p tab");
    focused(&o, &mut v);
    v.simulate_input("q");
    o.read_with(&v, |s, _| {
        assert_eq!(s.line_input.as_ref().unwrap().text(), "q")
    });
}
#[gpui::test]
fn tab_with_the_tree_focused_does_not_move_focus(cx: &mut TestAppContext) {
    let (_t, o, mut v) = rooted(cx);
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.focus_region(crate::state::focus::FocusRegion::Tree, w, cx)
        })
    });
    v.run_until_parked();
    v.simulate_keystrokes("tab");
    focused(&o, &mut v);
    v.simulate_keystrokes("left");
    o.read_with(&v, |s, _| assert!(!s.editor_focused()));
    assert_eq!(state(&o, &v).1.head, 0);
}
#[gpui::test]
fn tab_in_a_read_only_document_does_not_move_focus(cx: &mut TestAppContext) {
    let (_t, o, mut v) = rooted(cx);
    o.update(&mut v, |s, cx| {
        s.documents.get_mut(1).unwrap().read_only_reason = Some("read only".into());
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("tab");
    focused(&o, &mut v);
    v.simulate_keystrokes("right");
    assert_eq!(state(&o, &v).1.head, 1);
    assert_eq!(state(&o, &v).0, "abc");
}
#[gpui::test]
fn shift_tab_in_go_to_line_does_not_move_focus(cx: &mut TestAppContext) {
    let (_t, o, mut v) = rooted(cx);
    v.simulate_keystrokes("ctrl-g shift-tab");
    focused(&o, &mut v);
    v.simulate_input("1");
    o.read_with(&v, |s, _| {
        assert_eq!(s.line_input.as_ref().unwrap().text(), "1")
    });
}

#[gpui::test]
fn key_handled_as_an_action_records_its_input_time(cx: &mut TestAppContext) {
    // A fresh process enables the real collector without mutating the test runner's environment.
    if std::env::var_os("TEMPEST_ACTION_MEASUREMENT_TEST").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "caret_tests::key_handled_as_an_action_records_its_input_time",
                "--nocapture",
            ])
            .env("TEMPEST_MEASURE", "1")
            .env("TEMPEST_ACTION_MEASUREMENT_TEST", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    crate::measurement::init(std::time::Instant::now());
    let (_t, o, mut v) = setup(cx, b"abc");
    o.update(&mut v, |s, cx| s.select_at(3, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "ab");
    // Headless GPUI has no Present callback; count the actual input and painted edit awaiting submission.
    assert_eq!(
        crate::measurement::record(|m| m.staged_inputs()),
        Some((1, 1))
    );
}
#[gpui::test]
fn moved_key_hides_the_tooltip_and_the_diagnostic_hover(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    o.update(&mut v, |s, cx| {
        s.tooltips = crate::tooltip::TooltipHost::new(0.);
        cx.notify();
    });
    v.run_until_parked();
    o.update(&mut v, |s, cx| {
        s.hover_tooltip(Some("toolbar-settings"), cx)
    });
    v.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    v.run_until_parked();
    o.update(&mut v, |s, _| {
        s.diagnostic_hover.point(
            Some(crate::state::diagnostics::Target {
                document: 1,
                version: 0,
                diagnostic: crate::state::diagnostics::Diagnostic {
                    server: tempest_lsp::lifecycle::ServerId(1),
                    range: 0..1,
                    severity: crate::state::diagnostics::Severity::Error,
                    unnecessary: false,
                    deprecated: false,
                    source: None,
                    code: None,
                    message: "test error".into(),
                },
                related: vec![],
                bounds: Default::default(),
            }),
            false,
            0,
        );
        s.diagnostic_hover.tick(1, 0, 0);
        assert!(s.tooltip_visible());
        assert!(s.diagnostic_hover_visible());
    });
    v.simulate_keystrokes("right");
    o.read_with(&v, |s, _| {
        assert!(!s.tooltip_visible());
        assert!(!s.diagnostic_hover_visible());
    });
}
#[gpui::test]
fn arrow_keys_reach_the_palette_the_tree_and_an_open_context_menu_unchanged(
    cx: &mut TestAppContext,
) {
    let (t, o, mut v) = setup(cx, b"abc");
    v.simulate_keystrokes("shift-cmd-p");
    let before = o.read_with(&v, |s, _| s.popup.as_ref().unwrap().state.selected);
    v.simulate_keystrokes("down");
    o.read_with(&v, |s, _| {
        assert_ne!(s.popup.as_ref().unwrap().state.selected, before)
    });
    assert_eq!(state(&o, &v).1.head, 0);
    v.simulate_keystrokes("escape");
    o.update(&mut v, |s, cx| s.open_project(t.path().into(), cx));
    v.run_until_parked();
    v.update(|w, app| {
        o.update(app, |s, cx| {
            s.focus_region(crate::state::focus::FocusRegion::Tree, w, cx)
        })
    });
    v.run_until_parked();
    v.simulate_keystrokes("down right");
    assert_eq!(state(&o, &v).1.head, 0);
    v.update(|w, app| o.update(app, |s, cx| s.focus_editor(w, cx)));
    v.run_until_parked();
    let at = v.update(|w, app| {
        let s = o.read(app);
        s.input_range_bounds(0..0, s.input.bounds.unwrap().1, w, app)
            .unwrap()
            .center()
    });
    v.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
    v.run_until_parked();
    o.read_with(&v, |s, _| assert!(s.menu.is_some()));
    v.simulate_keystrokes("down");
    o.read_with(&v, |s, _| {
        assert!(
            s.menu.as_ref().unwrap().state.levels[0]
                .highlighted
                .is_some()
        )
    });
    assert_eq!(state(&o, &v).1.head, 0);
}

pub(crate) fn set_selections(
    o: &Entity<Foundation>,
    v: &mut VisualTestContext,
    selections: &[Selection],
) {
    o.update(v, |s, cx| {
        let id = s.documents.active.unwrap();
        s.documents.get_mut(id).unwrap().selections = tempest_text::SelectionSet {
            selections: selections.to_vec(),
        };
        s.input.goal = None;
        cx.notify();
    });
    v.run_until_parked();
}
fn three(o: &Entity<Foundation>, v: &mut VisualTestContext) {
    set_selections(
        o,
        v,
        &[
            Selection::caret(1),
            Selection::caret(4),
            Selection::caret(7),
        ],
    );
}
#[gpui::test]
fn backspace_deletes_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    three(&o, &mut v);
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "b\nd\nf");
}
#[gpui::test]
fn backspace_with_the_primary_last_in_document_order_deletes_at_every_caret(
    cx: &mut TestAppContext,
) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    set_selections(
        &o,
        &mut v,
        &[
            Selection::caret(7),
            Selection::caret(1),
            Selection::caret(4),
        ],
    );
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&o, &v).0, "b\nd\nf");
    assert_eq!(state(&o, &v).1.head, 4);
}
#[gpui::test]
fn enter_breaks_the_line_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    three(&o, &mut v);
    v.simulate_keystrokes("enter");
    assert_eq!(state(&o, &v).0, "a\nb\nc\nd\ne\nf");
}
#[gpui::test]
fn paste_action_inserts_at_every_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    three(&o, &mut v);
    v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("X".into())));
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&o, &v).0, "aXb\ncXd\neXf");
}
#[gpui::test]
fn shift_right_extends_every_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    three(&o, &mut v);
    v.simulate_keystrokes("shift-right");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![
                Selection { anchor: 1, head: 2 },
                Selection { anchor: 4, head: 5 },
                Selection { anchor: 7, head: 8 }
            ]
        )
    });
}
#[gpui::test]
fn one_undo_reverts_a_multi_caret_edit(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    three(&o, &mut v);
    let before = o.read_with(&v, |s, _| s.documents.active().unwrap().selections.clone());
    v.simulate_keystrokes("backspace cmd-z");
    assert_eq!(state(&o, &v).0, "ab\ncd\nef");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().selections, before)
    });
}
#[gpui::test]
fn read_only_document_rejects_a_multi_caret_edit(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    three(&o, &mut v);
    o.update(&mut v, |s, cx| {
        s.documents.get_mut(1).unwrap().read_only_reason = Some("read only".into());
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("backspace enter cmd-v cmd-x");
    assert_eq!(state(&o, &v).0, "ab\ncd\nef");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 0)
    });
}
#[gpui::test]
fn multi_caret_edit_is_one_document_version_step(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    three(&o, &mut v);
    v.simulate_keystrokes("backspace");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 1)
    });
}
#[gpui::test]
fn cut_removes_every_selection_when_the_primary_is_empty(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd\nef");
    set_selections(
        &o,
        &mut v,
        &[
            Selection::caret(1),
            Selection { anchor: 3, head: 4 },
            Selection { anchor: 6, head: 7 },
        ],
    );
    o.read_with(&v, |s, _| assert!(s.action_context().has_selection));
    v.simulate_keystrokes("cmd-x");
    assert_eq!(state(&o, &v).0, "ab\nd\nf");
}
#[gpui::test]
fn vertical_movement_retains_each_carets_goal_column(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcdef\nx\nabcdef\ny\nabcdef");
    set_selections(&o, &mut v, &[Selection::caret(5), Selection::caret(11)]);
    v.simulate_keystrokes("down down");
    o.read_with(&v, |s, _| {
        assert_eq!(
            s.documents.active().unwrap().selections.selections,
            vec![Selection::caret(14), Selection::caret(20)]
        )
    });
}

fn caret_set(owner: &Entity<Foundation>, v: &VisualTestContext) -> Vec<Selection> {
    owner.read_with(v, |s, _| {
        s.documents.active().unwrap().selections.selections.clone()
    })
}
fn pointer_at(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    byte: usize,
) -> gpui::Point<gpui::Pixels> {
    v.update(|window, cx| {
        let view = owner.read(cx);
        let doc = view.documents.active().unwrap();
        let offset = doc.buffer.as_ref().unwrap().byte_to_utf16_offset(byte);
        let bounds = view
            .input_range_bounds(offset..offset, view.input.bounds.unwrap().1, window, cx)
            .unwrap();
        let point = gpui::point(bounds.left(), bounds.center().y);
        assert_eq!(view.input_index_at(point, window, cx), Some(byte));
        point
    })
}
fn click_at(owner: &Entity<Foundation>, v: &mut VisualTestContext, byte: usize, alt: bool) {
    let p = pointer_at(owner, v, byte);
    let modifiers = gpui::Modifiers {
        alt,
        ..Default::default()
    };
    v.simulate_mouse_down(p, gpui::MouseButton::Left, modifiers);
    v.simulate_mouse_up(p, gpui::MouseButton::Left, modifiers);
    v.run_until_parked();
}
#[gpui::test]
fn alt_click_adds_a_caret_and_makes_it_primary(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcd");
    click_at(&o, &mut v, 2, true);
    assert_eq!(
        caret_set(&o, &v),
        vec![Selection::caret(2), Selection::caret(0)]
    );
}
#[gpui::test]
fn alt_click_on_a_caret_removes_it_but_not_the_last(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcd");
    click_at(&o, &mut v, 2, true);
    click_at(&o, &mut v, 2, true);
    assert_eq!(caret_set(&o, &v), vec![Selection::caret(0)]);
    click_at(&o, &mut v, 0, true);
    assert_eq!(caret_set(&o, &v), vec![Selection::caret(0)]);
}
#[gpui::test]
fn alt_drag_builds_a_block_replacing_other_carets(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcdef\nabcdef\nabcdef");
    click_at(&o, &mut v, 8, true);
    let start = pointer_at(&o, &mut v, 2);
    let end = pointer_at(&o, &mut v, 19);
    let modifiers = gpui::Modifiers {
        alt: true,
        ..Default::default()
    };
    v.simulate_mouse_down(start, gpui::MouseButton::Left, modifiers);
    v.simulate_mouse_move(end, gpui::MouseButton::Left, modifiers);
    v.simulate_mouse_up(end, gpui::MouseButton::Left, modifiers);
    v.run_until_parked();
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection {
                anchor: 16,
                head: 19
            },
            Selection { anchor: 2, head: 5 },
            Selection {
                anchor: 9,
                head: 12
            },
        ]
    );
}
#[gpui::test]
fn add_caret_below_three_times_gives_four_carets_in_one_column(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcd\nabcd\nabcd\nabcd");
    o.update(&mut v, |s, cx| s.select_at(2, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("alt-cmd-down alt-cmd-down alt-cmd-down");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection::caret(17),
            Selection::caret(2),
            Selection::caret(7),
            Selection::caret(12)
        ]
    );
    v.simulate_keystrokes("escape alt-cmd-up");
    assert_eq!(
        caret_set(&o, &v),
        vec![Selection::caret(12), Selection::caret(17)]
    );
}
#[gpui::test]
fn add_caret_below_on_a_short_line_lands_at_its_end(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcd\nx\nabcd");
    o.update(&mut v, |s, cx| s.select_at(3, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("alt-cmd-down");
    assert_eq!(caret_set(&o, &v)[0], Selection::caret(6));
    v.simulate_keystrokes("alt-cmd-down");
    assert_eq!(caret_set(&o, &v)[0], Selection::caret(10));
}
#[gpui::test]
fn add_caret_below_on_the_last_line_adds_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcd");
    v.simulate_keystrokes("alt-cmd-down");
    assert_eq!(caret_set(&o, &v), vec![Selection::caret(0)]);
}
#[gpui::test]
fn add_carets_to_line_ends_of_a_three_line_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncde\nfghi");
    o.update(&mut v, |s, cx| {
        s.select_at(1, false, false, cx);
        s.select_at(9, true, false, cx);
    });
    v.run_until_parked();
    v.simulate_keystrokes("alt-shift-i");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection::caret(11),
            Selection::caret(2),
            Selection::caret(6)
        ]
    );
}
#[gpui::test]
fn escape_collapses_to_the_primary_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab\ncd");
    v.simulate_keystrokes("alt-cmd-down escape");
    assert_eq!(caret_set(&o, &v), vec![Selection::caret(3)]);
}
#[gpui::test]
fn escape_with_one_caret_still_closes_the_palette(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"ab");
    v.simulate_keystrokes("shift-cmd-p escape");
    o.read_with(&v, |s, _| assert!(s.popup.is_none()));
    assert_eq!(caret_set(&o, &v), vec![Selection::caret(0)]);
}
#[gpui::test]
fn plain_click_collapses_to_one_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcdef");
    click_at(&o, &mut v, 2, true);
    click_at(&o, &mut v, 4, false);
    assert_eq!(caret_set(&o, &v), vec![Selection::caret(4)]);
}
#[gpui::test]
fn right_click_inside_a_secondary_selection_keeps_the_set(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abcdef");
    o.update(&mut v, |s, cx| {
        s.documents.get_mut(1).unwrap().selections = tempest_text::SelectionSet {
            selections: vec![
                Selection { anchor: 0, head: 2 },
                Selection { anchor: 3, head: 5 },
            ],
        };
        cx.notify();
    });
    v.run_until_parked();
    let before = caret_set(&o, &v);
    let p = pointer_at(&o, &mut v, 4);
    v.simulate_mouse_down(p, gpui::MouseButton::Right, Default::default());
    v.run_until_parked();
    assert_eq!(caret_set(&o, &v), before);
}
fn at_cap(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (t, o, mut v) = setup(cx, "abcd\n".repeat(1002).as_bytes());
    o.update(&mut v, |s, cx| {
        let d = s.documents.get_mut(1).unwrap();
        d.selections.selections = (0..1000).map(|i| Selection::caret(i * 5)).collect();
        d.selections.normalize();
        cx.notify();
    });
    v.run_until_parked();
    (t, o, v)
}
#[gpui::test]
fn adding_carets_stops_at_the_cap_and_reports_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = at_cap(cx);
    v.simulate_keystrokes("alt-cmd-down");
    assert_eq!(caret_set(&o, &v).len(), 1000);
    assert!(v.debug_bounds("selection-cap-note").is_some());
}
#[gpui::test]
fn cap_note_clears_on_the_next_selection_change(cx: &mut TestAppContext) {
    let (_t, _o, mut v) = at_cap(cx);
    v.simulate_keystrokes("alt-cmd-down");
    assert!(v.debug_bounds("selection-cap-note").is_some());
    v.simulate_keystrokes("escape");
    assert!(v.debug_bounds("selection-cap-note").is_none());
}

#[gpui::test]
fn first_cmd_d_selects_the_word_under_the_caret(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id id xid");
    v.simulate_keystrokes("cmd-d");
    assert_eq!(caret_set(&o, &v), vec![Selection { anchor: 0, head: 2 }]);
}
#[gpui::test]
fn second_cmd_d_adds_the_next_whole_word_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id xid id");
    v.simulate_keystrokes("cmd-d cmd-d");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection { anchor: 7, head: 9 },
            Selection { anchor: 0, head: 2 }
        ]
    );
}
#[gpui::test]
fn cmd_d_from_a_selection_matches_inside_words(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id xid id");
    o.update(&mut v, |s, cx| {
        s.select_at(0, false, false, cx);
        s.select_at(2, true, false, cx);
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-d");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection { anchor: 4, head: 6 },
            Selection { anchor: 0, head: 2 }
        ]
    );
}
#[gpui::test]
fn cmd_d_wraps_and_stops_when_every_match_is_selected(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id id id");
    o.update(&mut v, |s, cx| s.select_at(3, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-d cmd-d cmd-d");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection { anchor: 0, head: 2 },
            Selection { anchor: 3, head: 5 },
            Selection { anchor: 6, head: 8 }
        ]
    );
    let before = caret_set(&o, &v);
    v.simulate_keystrokes("cmd-d");
    assert_eq!(caret_set(&o, &v), before);
}
#[gpui::test]
fn skip_moves_the_newest_selection_to_the_next_match(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id id id");
    v.simulate_keystrokes("cmd-d cmd-d");
    v.dispatch_action(actions::SkipOccurrence);
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection { anchor: 6, head: 8 },
            Selection { anchor: 0, head: 2 }
        ]
    );
}
#[gpui::test]
fn unselect_last_removes_the_newest_selection(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id id id");
    o.update(&mut v, |s, cx| s.select_at(3, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-d cmd-d cmd-d cmd-u");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection { anchor: 6, head: 8 },
            Selection { anchor: 3, head: 5 }
        ]
    );
}
#[gpui::test]
fn select_all_occurrences_at_the_cap_reports_it(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "id ".repeat(1002).as_bytes());
    v.simulate_keystrokes("shift-cmd-l");
    assert_eq!(caret_set(&o, &v).len(), 1000);
    assert!(v.debug_bounds("selection-cap-note").is_some());
}
#[gpui::test]
fn typing_after_three_cmd_d_renames_all_three(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id id id");
    v.simulate_keystrokes("cmd-d cmd-d cmd-d");
    v.simulate_input("name");
    assert_eq!(state(&o, &v).0, "name name name");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "n n n");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&o, &v).0, "id id id");
}
#[test]
fn match_across_a_rope_chunk_border_is_found() {
    let buffer = tempest_text::Buffer::new(&"a".repeat(5000));
    let seam = buffer
        .chunks(0..buffer.len_bytes())
        .unwrap()
        .next()
        .unwrap()
        .len();
    assert!(seam < buffer.len_bytes());
    let mut set = tempest_text::SelectionSet {
        selections: vec![Selection {
            anchor: 0,
            head: seam + 1,
        }],
    };
    let session = crate::state::occurrences::Session::start(&buffer, &mut set).unwrap();
    let first = session
        .matches(&buffer, 0..buffer.len_bytes())
        .next()
        .unwrap();
    assert!(first.start < seam && first.end > seam);
    assert_eq!(first, 0..seam + 1);
}
#[test]
fn vietnamese_word_tiếng_is_matched_by_grapheme() {
    let text = "tiếng tiếngViệt tiếng tiếng tiếng";
    let buffer = tempest_text::Buffer::new(text);
    let mut set = tempest_text::SelectionSet::caret(0);
    let session = crate::state::occurrences::Session::start(&buffer, &mut set).unwrap();
    let matches: Vec<_> = session.matches(&buffer, 0..buffer.len_bytes()).collect();
    assert_eq!(
        matches,
        vec![
            0.."tiếng".len(),
            "tiếng tiếngViệt ".len().."tiếng tiếngViệt tiếng".len()
        ]
    );
    let mut set = tempest_text::SelectionSet::caret("tiếng tiếngViệt tiếng ".len());
    let session = crate::state::occurrences::Session::start(&buffer, &mut set).unwrap();
    assert_eq!(session.matches(&buffer, 0..buffer.len_bytes()).count(), 2);
}
#[gpui::test]
fn occurrence_highlight_covers_unselected_matches_in_view_only(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(
        cx,
        format!("id xid id\n{}id", "other\n".repeat(1000)).as_bytes(),
    );
    v.simulate_keystrokes("cmd-d");
    v.update(|window, app| {
        let ink =
            crate::theme_adapter::color(app.global::<ThemeAdapter>().theme.color.editor_occurrence);
        assert_eq!(
            window
                .painted_quads()
                .iter()
                .filter(|q| q.background == ink.into())
                .count(),
            1
        );
    });
    o.read_with(&v, |s, _| assert!(s.occurrence_session().is_some()));
}
#[gpui::test]
fn occurrence_box_uses_the_fill_and_border_tokens(cx: &mut TestAppContext) {
    let (_t, _o, mut v) = setup(cx, b"id id");
    v.simulate_keystrokes("cmd-d");
    v.update(|window, app| {
        let a = app.global::<ThemeAdapter>();
        let ink = crate::theme_adapter::color(a.theme.color.editor_occurrence);
        let boxes: Vec<_> = window
            .painted_quads()
            .into_iter()
            .filter(|q| q.background == ink.into())
            .collect();
        assert_eq!(boxes.len(), 1);
        assert_eq!(
            boxes[0].border_color,
            crate::theme_adapter::color(a.theme.color.editor_occurrence_border)
        );
        assert_eq!(
            boxes[0].border_widths.top,
            (a.scales.border.hairline * window.scale_factor()).into()
        );
        assert_eq!(
            boxes[0].corner_radii.top_left,
            (a.scales.radius.xs * window.scale_factor()).into()
        );
    });
}
#[gpui::test]
fn moving_the_caret_ends_the_occurrence_session(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id id");
    v.simulate_keystrokes("cmd-d left right");
    o.read_with(&v, |s, _| assert!(s.occurrence_session().is_none()));
    v.update(|window, app| {
        let ink =
            crate::theme_adapter::color(app.global::<ThemeAdapter>().theme.color.editor_occurrence);
        assert!(
            window
                .painted_quads()
                .iter()
                .all(|q| q.background != ink.into())
        );
    });
}
#[gpui::test]
fn typing_ends_the_occurrence_session(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id id");
    v.simulate_keystrokes("cmd-d");
    v.simulate_input("name");
    o.read_with(&v, |s, _| {
        assert!(s.occurrences.is_none());
        assert!(s.occurrence_session().is_none());
    });
}
#[gpui::test]
fn cmd_d_is_case_sensitive(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id ID Id id");
    v.simulate_keystrokes("cmd-d cmd-d");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection {
                anchor: 9,
                head: 11
            },
            Selection { anchor: 0, head: 2 }
        ]
    );
}
#[gpui::test]
fn cmd_d_from_the_last_match_wraps_to_the_first(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id x id");
    o.update(&mut v, |s, cx| s.select_at(6, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-d cmd-d");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection { anchor: 0, head: 2 },
            Selection { anchor: 5, head: 7 }
        ]
    );
}
#[gpui::test]
fn cmd_d_on_a_word_with_a_longer_neighbour_skips_the_longer_word(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"id_x id idx id");
    o.update(&mut v, |s, cx| s.select_at(5, false, false, cx));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-d cmd-d cmd-d");
    assert_eq!(
        caret_set(&o, &v),
        vec![
            Selection {
                anchor: 12,
                head: 14
            },
            Selection { anchor: 5, head: 7 }
        ]
    );
}
#[gpui::test]
fn adding_a_caret_below_up_to_exactly_the_cap_reports_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "abcd\n".repeat(1002).as_bytes());
    o.update(&mut v, |s, cx| {
        let d = s.documents.get_mut(1).unwrap();
        d.selections.selections = (0..999).map(|i| Selection::caret(i * 5)).collect();
        d.selections.normalize();
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("alt-cmd-down");
    assert_eq!(caret_set(&o, &v).len(), 1000);
    assert_eq!(caret_set(&o, &v)[0], Selection::caret(999 * 5));
    assert!(v.debug_bounds("selection-cap-note").is_none());
    v.simulate_keystrokes("alt-cmd-down");
    assert_eq!(caret_set(&o, &v).len(), 1000);
    assert!(v.debug_bounds("selection-cap-note").is_some());
}
#[gpui::test]
fn select_all_occurrences_with_exactly_the_cap_reports_nothing(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, "id ".repeat(1000).as_bytes());
    v.simulate_keystrokes("shift-cmd-l");
    assert_eq!(caret_set(&o, &v).len(), 1000);
    assert!(v.debug_bounds("selection-cap-note").is_none());
}
#[gpui::test]
fn select_all_occurrences_counts_carets_already_added_toward_the_cap(cx: &mut TestAppContext) {
    let text = format!("{}{}", "x\n".repeat(10), "id ".repeat(995));
    let (_t, o, mut v) = setup(cx, text.as_bytes());
    let first = 20;
    o.update(&mut v, |s, cx| {
        let d = s.documents.get_mut(1).unwrap();
        d.selections.selections = std::iter::once(Selection::caret(first))
            .chain((0..9).map(|i| Selection::caret(i * 2)))
            .collect();
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("shift-cmd-l");
    assert_eq!(caret_set(&o, &v).len(), 1000);
    assert!(v.debug_bounds("selection-cap-note").is_some());
}
#[gpui::test]
fn tab_with_the_context_menu_open_does_not_edit_the_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    let p = pointer_at(&o, &mut v, 1);
    v.simulate_mouse_down(p, gpui::MouseButton::Right, Default::default());
    v.run_until_parked();
    o.read_with(&v, |s, _| assert!(s.menu.is_some()));
    v.simulate_keystrokes("tab shift-tab");
    assert_eq!(state(&o, &v).0, "abc");
    o.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().version, 0)
    });
}
#[gpui::test]
fn tab_with_the_palette_open_does_not_edit_the_document(cx: &mut TestAppContext) {
    let (_t, o, mut v) = setup(cx, b"abc");
    v.simulate_keystrokes("shift-cmd-p tab shift-tab");
    assert_eq!(state(&o, &v).0, "abc");
}
