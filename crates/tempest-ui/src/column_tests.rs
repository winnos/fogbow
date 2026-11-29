use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::theme::{Color, Colors},
    theme_adapter::{ThemeAdapter, color},
};
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, Quad, TestAppContext, VisualTestContext, point,
};
use tempest_text::{Selection, SelectionSet};

fn at(owner: &Entity<Foundation>, v: &mut VisualTestContext, byte: usize) -> Point<Pixels> {
    v.update(|window, cx| {
        let view = owner.read(cx);
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        let offset = buffer.byte_to_utf16_offset(byte);
        let bounds = view
            .input_range_bounds(offset..offset, view.input.bounds.unwrap().1, window, cx)
            .unwrap();
        point(bounds.left(), bounds.center().y)
    })
}

fn drag(v: &mut VisualTestContext, start: Point<Pixels>, end: Point<Pixels>, modifiers: Modifiers) {
    v.simulate_mouse_down(start, MouseButton::Left, modifiers);
    v.simulate_mouse_move(end, MouseButton::Left, modifiers);
    v.simulate_mouse_up(end, MouseButton::Left, modifiers);
    v.run_until_parked();
}

fn quads(v: &mut VisualTestContext, tokens: &[fn(&Colors) -> Color]) -> Vec<Quad> {
    v.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        window
            .painted_quads()
            .into_iter()
            .filter(|q| {
                q.bounds.size.height
                    == (a.scales.typography.code_md.line * window.scale_factor()).into()
                    && tokens
                        .iter()
                        .any(|token| q.background == color(token(&a.theme.color)).into())
            })
            .collect()
    })
}

#[gpui::test]
fn alt_click_still_toggles_one_caret(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd");
    let caret = at(&owner, &mut v, 2);
    for expected in [
        vec![Selection::caret(2), Selection::caret(0)],
        vec![Selection::caret(0)],
    ] {
        drag(&mut v, caret, caret, Modifiers::alt());
        owner.read_with(&v, |view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.selections.selections, expected);
            assert!(doc.views.extras.column.block_for(&doc.selections).is_none());
        });
    }
}

#[gpui::test]
fn option_drag_on_an_existing_caret_toggles_it_off(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz");
    let start = at(&owner, &mut v, 2);
    let end = at(&owner, &mut v, 8);
    drag(&mut v, start, start, Modifiers::alt());
    drag(&mut v, start, end, Modifiers::alt());
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.selections, SelectionSet::caret(0));
        assert!(doc.views.extras.column.block_for(&doc.selections).is_none());
    });
}

#[gpui::test]
fn cmd_alt_shift_drag_adds_a_block_to_the_existing_carets(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nx\nabcd");
    let start = at(&owner, &mut v, 2);
    let end = at(&owner, &mut v, 9);
    drag(
        &mut v,
        start,
        end,
        Modifiers {
            platform: true,
            shift: true,
            ..Modifiers::alt()
        },
    );
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let block = doc.views.extras.column.block_for(&doc.selections).unwrap();
        assert_eq!(
            block.set.selections,
            [
                Selection::caret(9),
                Selection::caret(0),
                Selection::caret(2),
                Selection::caret(6)
            ]
        );
        assert_eq!(block.virtual_cells, [0, 0, 0, 1]);
    });
}

#[gpui::test]
fn a_block_over_short_tab_and_wide_lines_lines_up_with_paint(cx: &mut TestAppContext) {
    let text = "abcded\n\t界界\nx\nabcded";
    let (_t, owner, mut v) = setup(cx, text.as_bytes());
    let start = at(&owner, &mut v, 4);
    let end = at(&owner, &mut v, text.len());
    let cell = start.x - at(&owner, &mut v, 3).x;
    drag(&mut v, start, end, Modifiers::alt());
    let selections = quads(
        &mut v,
        &[|c| c.editor_selection, |c| c.editor_selection_secondary],
    );
    assert_eq!(selections.len(), 3);
    let scale = v.update(|window, _| window.scale_factor());
    for quad in selections {
        assert!(
            (quad.bounds.origin.x.as_f32() - f32::from(start.x) * scale).abs()
                <= f32::from(cell) * scale / 2.0,
            "{quad:?}"
        );
    }
    let short_line = at(&owner, &mut v, text.find("x\n").unwrap() + 1);
    assert!(
        quads(&mut v, &[|c| c.editor_caret_secondary])
            .iter()
            .any(|quad| {
                (quad.bounds.origin.x.as_f32() - f32::from(start.x) * scale).abs()
                    <= f32::from(cell) * scale / 2.0
                    && quad.bounds.origin.y.as_f32() < f32::from(short_line.y) * scale
                    && quad.bounds.bottom().as_f32() > f32::from(short_line.y) * scale
            })
    );
}

#[gpui::test]
fn virtual_carets_are_painted_past_the_line_end(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nx\nabcd");
    let start = at(&owner, &mut v, 2);
    let end = at(&owner, &mut v, 9);
    let line_end = at(&owner, &mut v, 6);
    assert!(line_end.x < start.x);
    drag(&mut v, start, end, Modifiers::alt());
    let carets = quads(&mut v, &[|c| c.editor_caret_secondary]);
    assert_eq!(carets.len(), 2, "{carets:?}");
    let wanted = v.update(|window, _| f32::from(start.x) * window.scale_factor());
    for caret in carets {
        assert!((caret.bounds.left().as_f32() - wanted).abs() < 1.0);
    }
}

#[gpui::test]
fn escape_returns_to_one_caret_at_its_real_position(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nx");
    let start = at(&owner, &mut v, 2);
    let real = at(&owner, &mut v, 6);
    drag(&mut v, start, point(start.x, real.y), Modifiers::alt());
    let scale = v.update(|window, _| window.scale_factor());
    let primary = quads(&mut v, &[|c| c.editor_caret]);
    assert_eq!(primary.len(), 1);
    assert!((primary[0].bounds.left().as_f32() - f32::from(start.x) * scale).abs() < 1.0);
    v.simulate_keystrokes("escape");
    assert_eq!(state(&owner, &v).1, Selection::caret(6));
    let primary = quads(&mut v, &[|c| c.editor_caret]);
    assert_eq!(primary.len(), 1);
    assert!((primary[0].bounds.left().as_f32() - f32::from(real.x) * scale).abs() < 1.0);
    assert!(quads(&mut v, &[|c| c.editor_caret_secondary]).is_empty());
}

#[gpui::test]
fn a_block_larger_than_the_limit_shows_the_cap_notice(cx: &mut TestAppContext) {
    let text = "abc\n".repeat(SelectionSet::MAX + 1);
    let (_t, owner, mut v) = setup(cx, text.as_bytes());
    let start = at(&owner, &mut v, 2);
    v.simulate_mouse_down(start, MouseButton::Left, Modifiers::alt());
    owner.update(&mut v, |view, cx| view.scroll_editor(0.0, f32::MAX, cx));
    v.run_until_parked();
    let end = at(&owner, &mut v, text.len() - 2);
    v.simulate_mouse_move(end, MouseButton::Left, Modifiers::alt());
    v.simulate_mouse_up(end, MouseButton::Left, Modifiers::alt());
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.selections.selections.len(), SelectionSet::MAX);
        assert_eq!(
            view.input.selection_cap,
            Some((doc.id, doc.version, doc.selections.clone()))
        );
    });
    let start = at(&owner, &mut v, text.len() - 3);
    let end = at(&owner, &mut v, text.len() - 7);
    drag(&mut v, start, end, Modifiers::alt());
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.selections.selections.len(), 2);
        assert!(view.input.selection_cap.is_none());
    });
}

fn vertical_block(owner: &Entity<Foundation>, v: &mut VisualTestContext, start: usize, end: usize) {
    let start = at(owner, v, start);
    let end = at(owner, v, end);
    drag(v, start, end, Modifiers::alt());
}

#[gpui::test]
fn typing_in_a_block_pads_and_is_one_undo_step(cx: &mut TestAppContext) {
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 9);
    v.simulate_input("Z");
    assert_eq!(state(&owner, &v).0, "abZcd\nx Z\nabZcd");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().version, 1)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "abZcd\nx Z\nabZcd");
}

#[gpui::test]
fn dragging_across_a_fold_skips_hidden_lines_and_pads_its_header(cx: &mut TestAppContext) {
    let original = "//#region z\nbody();\n//#endregion\n01234567890123456";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    v.simulate_keystrokes("alt-cmd-[");
    v.run_until_parked();
    let start = at(&owner, &mut v, original.find("0123").unwrap() + 14);
    let header = at(&owner, &mut v, 0);
    drag(&mut v, start, point(start.x, header.y), Modifiers::alt());
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.map().is_hidden(1));
        let block = doc.views.extras.column.block_for(&doc.selections).unwrap();
        assert_eq!(block.virtual_cells, [3, 0]);
    });
    v.simulate_input("X");
    assert_eq!(
        state(&owner, &v).0,
        "//#region z   X\nbody();\n//#endregion\n01234567890123X456"
    );
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.map().is_hidden(1));
        assert!(doc.folds.map().is_hidden(2));
    });
}

#[gpui::test]
fn backspace_and_delete_act_on_every_line(cx: &mut TestAppContext) {
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 3, 10);
    v.simulate_keystrokes("delete");
    assert_eq!(state(&owner, &v).0, "abc\nx\nabc");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.views
                .extras
                .column
                .block_for(&doc.selections)
                .unwrap()
                .virtual_cells,
            [0, 0, 2]
        );
    });
    v.simulate_keystrokes("backspace");
    assert_eq!(state(&owner, &v).0, "ab\nx\nab");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.views
                .extras
                .column
                .block_for(&doc.selections)
                .unwrap()
                .virtual_cells,
            [0, 0, 1]
        );
    });
    v.simulate_input("z");
    assert_eq!(state(&owner, &v).0, "abz\nx z\nabz");
}

#[gpui::test]
fn backspace_and_retyping_coalesce_for_real_block_carets(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"ab\nab");
    vertical_block(&owner, &mut v, 2, 5);
    v.simulate_keystrokes("backspace");
    v.simulate_input("X");
    assert_eq!(state(&owner, &v).0, "aX\naX");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "ab\nab");
}

#[gpui::test]
fn paste_into_a_block_spreads_matching_lines(cx: &mut TestAppContext) {
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 9);
    v.update(|_, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("ONE\nTWO\nTHREE".into()))
    });
    v.simulate_keystrokes("cmd-v");
    assert_eq!(state(&owner, &v).0, "abONEcd\nx TWO\nabTHREEcd");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().version, 1)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
}

#[gpui::test]
fn select_next_occurrence_after_a_block_uses_ordinary_carets(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nx\nabcd");
    vertical_block(&owner, &mut v, 2, 9);
    v.simulate_keystrokes("cmd-d");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.views.extras.column.block_for(&doc.selections).is_none());
        assert!(doc.selections.selections.iter().any(|s| !s.is_empty()));
    });
    v.simulate_input("Z");
    assert!(!state(&owner, &v).0.contains("x Z"));
}

#[gpui::test]
fn typing_a_paren_in_a_block_without_virtual_space_pairs_on_every_line(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"ab\nab\nab");
    vertical_block(&owner, &mut v, 2, 8);
    v.simulate_input("(");
    assert_eq!(state(&owner, &v).0, "ab()\nab()\nab()");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let block = doc.views.extras.column.block_for(&doc.selections).unwrap();
        assert_eq!(
            block.set.selections,
            [
                Selection::caret(13),
                Selection::caret(3),
                Selection::caret(8)
            ]
        );
        assert!(!block.has_virtual_carets());
    });
}

#[gpui::test]
fn typing_a_paren_on_a_padded_block_inserts_it_once_per_line(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"ab\nx\nab");
    vertical_block(&owner, &mut v, 2, 7);
    v.simulate_input("(");
    assert_eq!(state(&owner, &v).0, "ab(\nx (\nab(");
}

#[gpui::test]
fn a_mirrored_replacement_range_rewrites_every_block_line(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let original = "tie\nti\ntie";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 3, original.len());
    v.update(|w, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(Some(original.len() - 3..original.len()), "tiếng", w, cx);
        });
    });
    assert_eq!(state(&owner, &v).0, "tiếng\ntiếng\ntiếng");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
}

#[gpui::test]
fn an_invalid_mirrored_range_leaves_a_virtual_line_unchanged(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let original = "tieng\n\t\ntieng";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 5, original.len());
    v.update(|w, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(Some(original.len() - 5..original.len()), "tiếng", w, cx);
        });
    });
    assert_eq!(state(&owner, &v).0, "tiếng\n\t\ntiếng");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let block = doc.views.extras.column.block_for(&doc.selections).unwrap();
        assert_eq!(block.virtual_cells, [0, 0, 1]);
    });
}

#[gpui::test]
fn explicit_replacement_preserves_the_primary_range_at_a_virtual_caret(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (_t, owner, mut v) = setup(cx, b"tie\nti");
    let start = at(&owner, &mut v, 3);
    let end = at(&owner, &mut v, 6);
    drag(&mut v, start, point(start.x, end.y), Modifiers::alt());
    v.update(|w, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(Some(4..6), "tiếng", w, cx);
        });
    });
    assert_eq!(state(&owner, &v).0, "tiếng\ntiếng");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "tie\nti");
}
