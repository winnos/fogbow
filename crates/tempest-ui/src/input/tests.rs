use crate::{actions, state::theme::Appearance};
use crate::{foundation::Foundation, state::actions::ActionId, theme_adapter::ThemeAdapter};
use gpui::{AppContext, ClipboardItem, Entity};
use gpui::{TestAppContext, VisualTestContext};
use tempest_text::Selection;

pub(crate) fn setup(
    cx: &mut TestAppContext,
    text: &[u8],
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    setup_document(cx, "a.ts", text)
}

pub(crate) fn setup_document(
    cx: &mut TestAppContext,
    file: &str,
    text: &[u8],
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let temp = tempfile::Builder::new()
        .prefix("Dự án thử ")
        .tempdir()
        .unwrap();
    let path = temp.path().join(file);
    std::fs::write(&path, text).unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.open_document(path, cx);
        view.focus_editor(window, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    cx.run_until_parked();
    let visual = VisualTestContext::from_window(window.into(), cx);
    (temp, owner, visual)
}
pub(crate) fn state(owner: &Entity<Foundation>, visual: &VisualTestContext) -> (String, Selection) {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        (
            doc.buffer.as_ref().unwrap().serialize(),
            doc.selections.selections[0],
        )
    })
}
#[gpui::test]
fn dispatched_editor_keys_cover_movement_and_shift_anchors(cx: &mut TestAppContext) {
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
        for extend in [false, true] {
            owner.update(&mut v, |view, cx| {
                view.select_at(from, false, false, cx);
            });
            v.run_until_parked();
            let key = if extend {
                format!("shift-{key}")
            } else {
                key.into()
            };
            v.simulate_keystrokes(&key);
            assert_eq!(
                state(&owner, &v).1,
                Selection {
                    anchor: if extend { from } else { to },
                    head: to
                },
                "{key}"
            );
        }
    }
    v.simulate_keystrokes("cmd-up down down up");
    assert_eq!(state(&owner, &v).1.head, 8);
}
#[gpui::test]
fn dispatched_typing_deletion_and_history_use_the_document_boundary(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    v.simulate_keystrokes("h e l l o space w o r l d enter tab x backspace");
    assert_eq!(state(&owner, &v).0, "hello world\n    ");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "hello world\n    ");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "hello world\n");
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "hello world\n    ");
    v.simulate_keystrokes("cmd-up alt-right alt-backspace");
    assert_eq!(state(&owner, &v).0, " world\n    ");
    v.simulate_keystrokes("end cmd-backspace delete");
    assert_eq!(state(&owner, &v).0, "    ");
    v.simulate_keystrokes("cmd-a backspace");
    assert_eq!(state(&owner, &v).0, "");
    owner.read_with(&v, |view, _| {
        assert!(view.documents.active().unwrap().dirty)
    });
}
#[gpui::test]
fn paste_is_one_transaction(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"hello");
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("Tiếng Việt\n👩‍💻".into())));
    v.simulate_keystrokes("cmd-a cmd-v");
    assert_eq!(state(&owner, &v).0, "Tiếng Việt\n👩‍💻");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().version, 1)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "hello");
    v.simulate_keystrokes("cmd-shift-z cmd-a");
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into())));
    v.simulate_keystrokes("cmd-c");
    assert_eq!(
        v.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        "Tiếng Việt\n👩‍💻"
    );
    v.simulate_keystrokes("cmd-x");
    assert_eq!(state(&owner, &v).0, "");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "Tiếng Việt\n👩‍💻");
    v.update(|window, cx| {
        for id in [
            ActionId::Undo,
            ActionId::Cut,
            ActionId::Copy,
            ActionId::Paste,
            ActionId::SelectAll,
        ] {
            assert!(
                window.is_action_available(actions::action(id).as_ref(), cx),
                "{id:?}"
            );
        }
        window.dispatch_action(Box::new(actions::Copy), cx);
    });
}
#[gpui::test]
fn read_only_tabs_reject_keys_paste_cut_and_history(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, &[255, b'x']);
    let before = state(&owner, &v).0;
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("replacement".into())));
    v.simulate_keystrokes("cmd-a x enter tab backspace delete alt-backspace cmd-backspace cmd-v cmd-x cmd-z cmd-shift-z");
    assert_eq!(state(&owner, &v).0, before);
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.version, 0);
        let c = view.action_context();
        for id in [
            ActionId::Cut,
            ActionId::Paste,
            ActionId::Undo,
            ActionId::Redo,
        ] {
            assert!(!id.spec().enabled(&c, true));
        }
    });
}

#[gpui::test]
fn real_mouse_drag_double_click_and_modal_focus_paint(cx: &mut TestAppContext) {
    use crate::theme_adapter::{color, length};
    use gpui::{Modifiers, MouseButton, MouseDownEvent, point};
    let (_temp, owner, mut v) = setup(cx, b"hello world");
    let column = v.debug_bounds("editor-column").unwrap();
    let (start, cell) = v.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let cell = f32::from(
            window
                .text_system()
                .shape_line(
                    "0".into(),
                    length(s.typography.code_md.size),
                    &[gpui::TextRun {
                        len: 1,
                        font: a.font(true, &s.typography.code_md, false),
                        color: color(a.theme.color.text_primary),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                )
                .width(),
        );
        let lanes = owner.read_with(cx, |view, _| {
            view.gutter_lanes(view.documents.active(), 1, cell, a)
        });
        (
            column.origin
                + point(
                    length(lanes.width),
                    length(
                        s.metric.tabstrip_height + s.space.step_1 + s.typography.code_md.line / 2.,
                    ),
                ),
            cell,
        )
    });
    let at = |column: f32| start + point(length(cell * column), length(0.));
    v.simulate_mouse_down(at(1.), MouseButton::Left, Modifiers::default());
    v.simulate_mouse_move(at(4.), MouseButton::Left, Modifiers::default());
    v.simulate_mouse_up(at(4.), MouseButton::Left, Modifiers::default());
    assert_eq!(state(&owner, &v).1, Selection { anchor: 1, head: 4 });
    v.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: at(8.),
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    v.simulate_mouse_up(at(8.), MouseButton::Left, Modifiers::default());
    assert_eq!(
        state(&owner, &v).1,
        Selection {
            anchor: 6,
            head: 11
        }
    );
    let project = v.debug_bounds("project-region").unwrap();
    v.simulate_mouse_down(project.center(), MouseButton::Left, Modifiers::default());
    v.simulate_mouse_up(project.center(), MouseButton::Left, Modifiers::default());
    v.run_until_parked();
    v.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        let quads = window.painted_quads();
        assert!(
            quads
                .iter()
                .any(|q| q.background == color(a.theme.color.editor_selection_inactive).into())
        );
        assert!(
            !quads
                .iter()
                .any(|q| q.background == color(a.theme.color.editor_caret).into()
                    && q.bounds.size.width
                        == (a.scales.border.indicator * window.scale_factor()).into()
                    && q.bounds.size.height
                        == (a.scales.typography.code_md.line * window.scale_factor()).into())
        );
    });
    owner.update(&mut v, |view, cx| {
        let id = view.documents.active.unwrap();
        view.edit(
            tempest_text::EditCommand::Insert("replacement"),
            tempest_text::EditKind::Isolated,
            cx,
        );
        view.close_document(id, cx);
    });
    v.run_until_parked();
    v.update(|window, cx| {
        assert!(!window.painted_quads().iter().any(|q| {
            q.background == color(cx.global::<ThemeAdapter>().theme.color.editor_caret).into()
                && q.bounds.size.width
                    == (cx.global::<ThemeAdapter>().scales.border.indicator * window.scale_factor())
                        .into()
                && q.bounds.size.height
                    == (cx.global::<ThemeAdapter>().scales.typography.code_md.line
                        * window.scale_factor())
                    .into()
        }))
    });
    v.simulate_keystrokes("escape");
    owner.read_with(&v, |view, _| {
        assert!(view.dialog.is_none() && view.documents.active().unwrap().dirty)
    });
}

#[gpui::test]
fn tab_and_shift_tab_reach_editor_inside_the_application_root(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "").unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(actions::key_bindings(app));
    });
    let mut owner = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        owner = Some(view.clone());
        gpui_component::Root::new(view, window, cx)
    });
    cx.run_until_parked();
    let owner = owner.unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.simulate_keystrokes("tab Q shift-tab R");
    assert_eq!(state(&owner, &v).0, "QR");
    owner.update(&mut v, |view, cx| {
        view.close_document(view.documents.active.unwrap(), cx);
    });
    v.run_until_parked();
    v.simulate_keystrokes("tab");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().focused, 0)
    });
    v.simulate_keystrokes("shift-tab");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().focused, 2)
    });
}
