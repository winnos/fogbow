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

fn mode(owner: &Entity<Foundation>, v: &VisualTestContext) -> bool {
    owner.read_with(v, |view, _| {
        view.documents.active().unwrap().views.extras.column.mode
    })
}

fn active_block(
    owner: &Entity<Foundation>,
    v: &VisualTestContext,
) -> crate::state::column::ColumnBlock {
    owner.read_with(v, |view, _| {
        let doc = view.documents.active().unwrap();
        doc.views
            .extras
            .column
            .block_for(&doc.selections)
            .unwrap()
            .clone()
    })
}

#[gpui::test]
fn shift_cmd_8_toggles_the_mode(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd");
    assert!(!mode(&owner, &v));
    v.simulate_keystrokes("cmd-*");
    assert!(mode(&owner, &v));
    assert!(v.debug_bounds("status-column").is_some());
    v.simulate_keystrokes("cmd-*");
    assert!(!mode(&owner, &v));
    assert!(v.debug_bounds("status-column").is_none());
}

#[gpui::test]
fn shift_cmd_8_is_registered_as_cmd_star_not_shift_cmd_8(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd");
    assert_eq!(
        crate::state::actions::ActionId::ColumnSelectionMode
            .spec()
            .shortcut
            .unwrap()
            .keystroke(),
        "cmd-*"
    );
    v.simulate_keystrokes("shift-cmd-8");
    assert!(!mode(&owner, &v));
    v.simulate_keystrokes("cmd-*");
    assert!(mode(&owner, &v));
    v.simulate_keystrokes("shift-cmd-8");
    assert!(mode(&owner, &v));
}

#[gpui::test]
fn cmd_8_still_opens_services(cx: &mut TestAppContext) {
    use crate::state::dock::ToolWindowId;

    let (_t, owner, mut v) = setup(cx, b"abcd");
    assert!(!owner.read_with(&v, |view, _| view.dock.showing(ToolWindowId::Services)));
    v.simulate_keystrokes("cmd-8");
    assert!(owner.read_with(&v, |view, _| view.dock.showing(ToolWindowId::Services)));
    assert!(!mode(&owner, &v));
}

#[gpui::test]
fn the_status_bar_shows_column_only_while_the_mode_is_on(cx: &mut TestAppContext) {
    let (_t, _owner, mut v) = setup(cx, b"abcd");
    assert!(v.debug_bounds("status-column").is_none());
    v.simulate_keystrokes("cmd-*");
    let column = v.debug_bounds("status-column").unwrap();
    let indentation = v.debug_bounds("status-indentation").unwrap();
    assert!(column.left() >= indentation.right());
    assert_eq!(column.center().y, indentation.center().y);
    v.simulate_keystrokes("cmd-*");
    assert!(v.debug_bounds("status-column").is_none());
}

#[gpui::test]
fn the_mode_is_per_view_and_resets_when_the_tab_reopens(cx: &mut TestAppContext) {
    let (t, owner, mut v) = setup(cx, b"abcd");
    let a = t.path().join("a.ts");
    let b = t.path().join("b.ts");
    std::fs::write(&b, "other").unwrap();
    v.simulate_keystrokes("cmd-*");
    assert!(mode(&owner, &v));
    owner.update(&mut v, |view, cx| view.open_document(b, cx));
    v.run_until_parked();
    assert!(!mode(&owner, &v));
    owner.update(&mut v, |view, cx| view.open_document(a.clone(), cx));
    v.run_until_parked();
    assert!(mode(&owner, &v));
    v.simulate_keystrokes("cmd-w");
    assert_eq!(state(&owner, &v).0, "other");
    owner.update(&mut v, |view, cx| view.open_document(a, cx));
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "abcd");
    assert!(!mode(&owner, &v));
}

#[gpui::test]
fn shift_down_over_five_lines_gives_five_carets(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nabcd\nabcd\nabcd\nabcd");
    v.simulate_keystrokes("right right cmd-* shift-down shift-down shift-down shift-down");
    let block = active_block(&owner, &v);
    assert_eq!(block.anchor, (0, 2));
    assert_eq!(block.head, (4, 2));
    assert_eq!(
        block.set.selections,
        [22, 2, 7, 12, 17].map(Selection::caret)
    );
}

#[gpui::test]
fn shift_down_in_column_mode_over_a_cjk_line_lines_up_with_paint(cx: &mut TestAppContext) {
    let text = "abcdef\n𠀀𠀀𠀀𠀀";
    let (_t, owner, mut v) = setup(cx, text.as_bytes());
    let start = at(&owner, &mut v, 4);
    let advance = (at(&owner, &mut v, 11).x - at(&owner, &mut v, 7).x).as_f32();
    let (byte, expected) = (7..=text.len())
        .step_by('𠀀'.len_utf8())
        .map(|byte| (byte, at(&owner, &mut v, byte)))
        .min_by(|(_, a), (_, b)| {
            (a.x - start.x)
                .abs()
                .as_f32()
                .total_cmp(&(b.x - start.x).abs().as_f32())
        })
        .unwrap();
    assert_ne!(
        byte,
        text.len(),
        "the shaped line must differ from four ASCII cells"
    );
    v.simulate_click(start, Modifiers::default());
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.viewport.borrow().glyph_widths.is_empty());
    });
    v.simulate_keystrokes("cmd-* shift-down");
    let block = active_block(&owner, &v);
    assert_eq!(
        block.set.selections,
        [Selection::caret(byte), Selection::caret(4)]
    );
    assert_eq!(block.virtual_cells, [0, 0]);
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let viewport = doc.viewport.borrow();
        let measured = viewport
            .glyph_widths
            .get("𠀀")
            .expect("CJK width was shaped");
        assert!((measured - advance).abs() < 1.0);
    });
    let carets = quads(&mut v, &[|c| c.editor_caret]);
    assert_eq!(carets.len(), 1);
    let scale = v.update(|window, _| window.scale_factor());
    assert!((carets[0].bounds.left().as_f32() - expected.x.as_f32() * scale).abs() < 1.0);
}

#[gpui::test]
fn shift_right_enters_virtual_space(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd");
    let end = at(&owner, &mut v, 4);
    let cell = end.x - at(&owner, &mut v, 3).x;
    v.simulate_keystrokes("end cmd-* right");
    assert_eq!(state(&owner, &v).1, Selection::caret(4));
    v.simulate_keystrokes("shift-right");
    let block = active_block(&owner, &v);
    assert_eq!(block.head, (0, 5));
    assert_eq!(block.virtual_cells, [1]);
    let carets = quads(&mut v, &[|c| c.editor_caret]);
    assert_eq!(carets.len(), 1);
    let scale = v.update(|window, _| window.scale_factor());
    assert!((carets[0].bounds.left().as_f32() - (end.x + cell).as_f32() * scale).abs() < 1.0);
    v.simulate_keystrokes("shift-left");
    assert_eq!(active_block(&owner, &v).virtual_cells, [0]);
}

#[gpui::test]
fn a_plain_drag_in_the_mode_builds_a_block(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz");
    v.simulate_keystrokes("cmd-*");
    let start = at(&owner, &mut v, 1);
    let end = at(&owner, &mut v, 8);
    drag(&mut v, start, end, Modifiers::default());
    let block = active_block(&owner, &v);
    assert_eq!((block.anchor, block.head), ((0, 1), (1, 3)));
    assert_eq!(block.set.selections[0].range(), 6..8);
    assert_eq!(block.set.selections[1].range(), 1..3);
}

#[gpui::test]
fn shift_click_in_the_mode_builds_a_block_from_the_anchor(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz");
    v.simulate_keystrokes("right shift-right cmd-*");
    let end = at(&owner, &mut v, 8);
    v.simulate_click(end, Modifiers::shift());
    let block = active_block(&owner, &v);
    assert_eq!((block.anchor, block.head), ((0, 1), (1, 3)));
    assert_eq!(block.set.selections[0].range(), 6..8);
    assert_eq!(block.set.selections[1].range(), 1..3);
}

#[gpui::test]
fn plain_arrows_move_every_block_caret(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nx\nabcd");
    v.simulate_keystrokes("right right cmd-* shift-down shift-down right");
    let block = active_block(&owner, &v);
    assert_eq!(block.set.selections, [10, 3, 6].map(Selection::caret));
    assert_eq!(block.virtual_cells, [0, 0, 2]);
    v.simulate_keystrokes("left");
    let block = active_block(&owner, &v);
    assert_eq!(block.set.selections, [9, 2, 6].map(Selection::caret));
    assert_eq!(block.virtual_cells, [0, 0, 1]);
    v.simulate_keystrokes("down");
    let block = active_block(&owner, &v);
    assert_eq!(block.set.selections, [9, 6].map(Selection::caret));
    assert_eq!(block.virtual_cells, [0, 1]);
}

#[gpui::test]
fn select_all_in_the_mode_selects_normally(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz");
    v.simulate_keystrokes("cmd-* shift-down cmd-a");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.views.extras.column.mode);
        assert_eq!(doc.selections.selections.len(), 1);
        assert_eq!(doc.selections.selections[0].range(), 0..9);
        assert!(doc.views.extras.column.block_for(&doc.selections).is_none());
    });
}

#[gpui::test]
fn the_mode_in_one_pane_does_not_affect_the_other_pane(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz");
    v.dispatch_action(crate::actions::SplitRight);
    v.simulate_keystrokes("cmd-* alt-tab");
    assert!(!mode(&owner, &v));
    let start = at(&owner, &mut v, 1);
    let end = at(&owner, &mut v, 8);
    drag(&mut v, start, end, Modifiers::default());
    assert_eq!(state(&owner, &v).1.range(), 1..8);
    assert!(v.debug_bounds("status-column").is_none());
    v.simulate_keystrokes("alt-tab");
    assert!(mode(&owner, &v));
    assert!(v.debug_bounds("status-column").is_some());
}

#[gpui::test]
fn column_mode_leaves_command_click_and_double_click_to_the_editor(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz");
    v.simulate_keystrokes("cmd-*");
    let start = at(&owner, &mut v, 1);
    let end = at(&owner, &mut v, 8);
    drag(
        &mut v,
        start,
        end,
        Modifiers {
            platform: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(state(&owner, &v).1, Selection::caret(1));
    v.simulate_event(gpui::MouseDownEvent {
        position: end,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    v.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    assert_eq!(state(&owner, &v).1.range(), 5..9);
}

#[gpui::test]
fn extending_after_typing_uses_the_edited_caret_column(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nabcd\nabcd");
    v.simulate_keystrokes("right right cmd-* shift-down");
    v.simulate_input("z");
    v.simulate_keystrokes("shift-down");
    let block = active_block(&owner, &v);
    assert_eq!(state(&owner, &v).0, "abzcd\nabzcd\nabcd");
    assert_eq!((block.anchor, block.head), ((0, 3), (2, 3)));
    assert_eq!(block.set.selections, [15, 3, 9].map(Selection::caret));
}

fn mark_block(owner: &Entity<Foundation>, v: &mut VisualTestContext, text: &str) {
    use gpui::EntityInputHandler;
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
        });
    });
    v.run_until_parked();
}

#[gpui::test]
fn marked_text_previews_on_every_block_caret(cx: &mut TestAppContext) {
    use crate::theme_adapter::length;
    let original = "abcd\nwxyz\npqrs";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    let rows = [2, 7, 12].map(|byte| at(&owner, &mut v, byte));
    vertical_block(&owner, &mut v, 2, 12);
    mark_block(&owner, &mut v, "tiế");
    assert_eq!(state(&owner, &v).0, original);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.editor_snapshot().unwrap().0.serialize(),
            "abtiếcd\nwxtiếyz\npqtiếrs"
        );
    });
    v.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        let scale = window.scale_factor();
        let ink = color(a.theme.color.text_primary).into();
        let hairline = length(a.scales.border.hairline);
        let pixels = gpui::Bounds::new(point(hairline, hairline), gpui::size(hairline, hairline))
            .scale(scale)
            .size
            .height;
        let underlines: Vec<_> = window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == ink && quad.bounds.size.height == pixels)
            .collect();
        assert_eq!(underlines.len(), rows.len());
        for row in rows {
            let y = row.y + length(a.scales.typography.code_md.line) / 2. - hairline;
            let expected = window
                .pixel_snap_bounds(gpui::Bounds::new(
                    point(row.x, y),
                    gpui::size(hairline, hairline),
                ))
                .scale(scale);
            assert!(
                underlines
                    .iter()
                    .any(|quad| quad.bounds.origin == expected.origin)
            );
        }
    });
}

#[gpui::test]
fn the_os_sees_the_primary_only_snapshot_while_a_block_previews(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz\npqrs");
    vertical_block(&owner, &mut v, 2, 12);
    mark_block(&owner, &mut v, "tiế");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            assert_eq!(view.marked_text_range(window, cx), Some(12..15));
            let mut actual = None;
            assert_eq!(
                view.text_for_range(0..17, &mut actual, window, cx)
                    .as_deref(),
                Some("abcd\nwxyz\npqtiếrs")
            );
            assert_eq!(actual, Some(0..17));
            assert_eq!(view.text_length_utf16(window, cx), Some(17));
        });
    });
}

#[gpui::test]
fn candidate_bounds_follow_the_primary_when_carets_above_insert_text(cx: &mut TestAppContext) {
    use crate::theme_adapter::length;
    use gpui::EntityInputHandler;
    let (_t, owner, mut v) = setup(cx, b"abcd\nwxyz\npqrs");
    let primary = at(&owner, &mut v, 12);
    let secondary = at(&owner, &mut v, 2);
    let following = at(&owner, &mut v, 3);
    vertical_block(&owner, &mut v, 2, 12);
    mark_block(&owner, &mut v, "tiế");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            let editor = view.input.bounds.unwrap().1;
            let rect = view.bounds_for_range(12..15, editor, window, cx).unwrap();
            assert_eq!(point(rect.left(), rect.center().y), primary);
            let end = view.bounds_for_range(15..15, editor, window, cx).unwrap();
            assert_eq!(rect.right(), end.left());
            assert_eq!(
                view.character_index_for_point(point(end.left(), end.center().y), window, cx),
                Some(15)
            );
            assert_eq!(
                view.character_index_for_point(
                    point(secondary.x + rect.size.width, secondary.y),
                    window,
                    cx
                ),
                Some(2)
            );
            let next = view.bounds_for_range(3..3, editor, window, cx).unwrap();
            let tolerance = length(cx.global::<ThemeAdapter>().scales.border.hairline) / 2.;
            assert!(
                f32::from(next.left() - following.x - rect.size.width).abs() < f32::from(tolerance)
            );
            assert_eq!(
                view.character_index_for_point(
                    point(next.left() - tolerance, next.center().y),
                    window,
                    cx
                ),
                Some(3)
            );
        });
    });
}

#[gpui::test]
fn a_block_commit_reaches_every_caret_as_one_undo_step(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let original = "abcd\nwxyz\npqrs";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 12);
    mark_block(&owner, &mut v, "tie");
    mark_block(&owner, &mut v, "tiế");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(Some(12..15), "tiếng", window, cx)
        });
    });
    assert_eq!(state(&owner, &v).0, "abtiếngcd\nwxtiếngyz\npqtiếngrs");
    assert_eq!(active_block(&owner, &v).set.selections.len(), 3);
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
}

#[gpui::test]
fn composing_on_virtual_carets_pads_first_and_undoes_with_the_commit(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 9);
    mark_block(&owner, &mut v, "tiế");
    assert_eq!(state(&owner, &v).0, "abcd\nx \nabcd");
    assert!(!active_block(&owner, &v).has_virtual_carets());
    mark_block(&owner, &mut v, "tiếng");
    v.update(|window, app| {
        owner.update(app, |view, cx| view.unmark_text(window, cx));
    });
    assert_eq!(state(&owner, &v).0, "abtiếngcd\nx tiếng\nabtiếngcd");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "abtiếngcd\nx tiếng\nabtiếngcd");
}

#[gpui::test]
fn a_cancelled_block_composition_reverts_the_padding(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 9);
    let before = active_block(&owner, &v);
    for escape in [true, false] {
        mark_block(&owner, &mut v, "tiế");
        assert_eq!(state(&owner, &v).0, "abcd\nx \nabcd");
        if escape {
            v.simulate_keystrokes("escape");
        } else {
            mark_block(&owner, &mut v, "");
            v.update(|window, app| {
                owner.update(app, |view, cx| view.unmark_text(window, cx));
            });
        }
        assert_eq!(state(&owner, &v).0, original);
        let block = active_block(&owner, &v);
        assert_eq!(block.set, before.set);
        assert_eq!(block.virtual_cells, before.virtual_cells);
        owner.read_with(&v, |view, _| {
            let doc = view.documents.active().unwrap();
            assert!(view.composition().is_none());
            assert!(!doc.dirty);
            assert!(!doc.history.can_undo());
            assert!(!doc.history.can_redo());
        });
    }
}

#[gpui::test]
fn undo_during_a_block_composition_reverts_the_padding(cx: &mut TestAppContext) {
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 9);
    let before = active_block(&owner, &v);
    mark_block(&owner, &mut v, "tiế");
    assert_eq!(state(&owner, &v).0, "abcd\nx \nabcd");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
    let block = active_block(&owner, &v);
    assert_eq!(block.set, before.set);
    assert_eq!(block.virtual_cells, before.virtual_cells);
    owner.read_with(&v, |view, _| assert!(view.composition().is_none()));
}

#[gpui::test]
fn enter_escape_and_tab_while_composing_on_a_block_touch_only_the_composition(
    cx: &mut TestAppContext,
) {
    let original = "abcd\nwxyz\npqrs";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 12);
    let before = active_block(&owner, &v);
    mark_block(&owner, &mut v, "tiế");
    v.simulate_keystrokes("enter tab");
    assert_eq!(state(&owner, &v).0, original);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.composition().unwrap().text, "tiế")
    });
    v.simulate_keystrokes("escape");
    assert_eq!(state(&owner, &v).0, original);
    assert_eq!(active_block(&owner, &v).set, before.set);
    owner.read_with(&v, |view, _| assert!(view.composition().is_none()));
}

#[gpui::test]
fn an_explicit_replacement_on_a_virtual_fold_header_keeps_the_body_hidden(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let original = "//#region z\nbody();\n//#endregion\n01234567890123456";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    v.simulate_keystrokes("alt-cmd-[");
    v.run_until_parked();
    let start = at(&owner, &mut v, original.find("0123").unwrap() + 14);
    let header = at(&owner, &mut v, 0);
    drag(&mut v, start, point(start.x, header.y), Modifiers::alt());
    assert_eq!(active_block(&owner, &v).virtual_cells, [3, 0]);
    v.update(|w, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(Some(10..11), "tiếng", w, cx);
        });
    });
    v.run_until_parked();
    assert_eq!(
        state(&owner, &v).0,
        "//#region tiếng\nbody();\n//#endregion\n0123456789tiếng456"
    );
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.map().is_hidden(1));
        assert!(doc.folds.map().is_hidden(2));
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
}

#[gpui::test]
fn ordinary_multi_caret_preview_is_still_primary_only(cx: &mut TestAppContext) {
    let original = "abcd\nwxyz\npqrs";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    vertical_block(&owner, &mut v, 2, 12);
    crate::caret_tests::set_selections(
        &owner,
        &mut v,
        &[
            Selection::caret(11),
            Selection::caret(2),
            Selection::caret(7),
        ],
    );
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.views.extras.column.block.is_some());
        assert!(doc.views.extras.column.block_for(&doc.selections).is_none());
    });
    mark_block(&owner, &mut v, "tiế");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.editor_snapshot().unwrap().0.serialize(),
            "abcd\nwxyz\nptiếqrs"
        );
    });
}

#[gpui::test]
fn an_explicit_marked_range_starts_at_the_padded_primary_caret(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (_t, owner, mut v) = setup(cx, b"tie\nti");
    let start = at(&owner, &mut v, 3);
    let end = at(&owner, &mut v, 6);
    drag(&mut v, start, point(start.x, end.y), Modifiers::alt());
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(Some(4..6), "tiế", None, window, cx);
            assert_eq!(view.visible_snapshot().unwrap().0.serialize(), "tie\ntiế");
            assert_eq!(view.editor_snapshot().unwrap().0.serialize(), "tiế\ntiế");
            view.replace_text_in_range(None, "tiếng", window, cx);
        });
    });
    assert_eq!(state(&owner, &v).0, "tiếng\ntiếng");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "tie\nti");
}

#[gpui::test]
fn cancelling_padding_preserves_the_previous_redo(cx: &mut TestAppContext) {
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    v.simulate_input("Z");
    v.simulate_keystrokes("cmd-z");
    vertical_block(&owner, &mut v, 2, 9);
    mark_block(&owner, &mut v, "tiế");
    v.simulate_keystrokes("escape");
    assert_eq!(state(&owner, &v).0, original);
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&owner, &v).0, format!("Z{original}"));
}

fn type_at_top_of_other_pane(owner: &Entity<Foundation>, v: &mut VisualTestContext, text: &str) {
    v.dispatch_action(crate::actions::FocusNextSplit);
    owner.update(v, |view, cx| view.select_at(0, false, false, cx));
    v.simulate_input(text);
    v.dispatch_action(crate::actions::FocusPreviousSplit);
}

#[gpui::test]
fn a_parked_block_survives_an_edit_below_it_from_the_other_pane(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nx\nabcd\ntail");
    v.dispatch_action(crate::actions::SplitRight);
    v.dispatch_action(crate::actions::FocusPreviousSplit);
    vertical_block(&owner, &mut v, 2, 9);
    v.dispatch_action(crate::actions::FocusNextSplit);
    owner.update(&mut v, |view, cx| view.select_at(16, false, false, cx));
    v.simulate_input("!");
    v.dispatch_action(crate::actions::FocusPreviousSplit);
    assert!(active_block(&owner, &v).has_virtual_carets());
    v.simulate_input("Z");
    assert_eq!(state(&owner, &v).0, "abZcd\nx Z\nabZcd\ntail!");
}

#[gpui::test]
fn a_parked_block_survives_an_edit_above_it_from_the_other_pane(cx: &mut TestAppContext) {
    let (_t, owner, mut v) = setup(cx, b"abcd\nx\nabcd");
    v.dispatch_action(crate::actions::SplitRight);
    v.dispatch_action(crate::actions::FocusPreviousSplit);
    vertical_block(&owner, &mut v, 2, 9);
    type_at_top_of_other_pane(&owner, &mut v, "top ");
    assert_eq!(state(&owner, &v).0, "top abcd\nx\nabcd");
    v.simulate_input("Z");
    assert_eq!(state(&owner, &v).0, "top abZcd\nx Z\nabZcd");
}

#[gpui::test]
fn undoing_a_block_edit_from_the_other_pane_restores_both_panes(cx: &mut TestAppContext) {
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    v.dispatch_action(crate::actions::SplitRight);
    v.dispatch_action(crate::actions::FocusPreviousSplit);
    vertical_block(&owner, &mut v, 2, 9);
    v.simulate_input("Z");
    assert_eq!(state(&owner, &v).0, "abZcd\nx Z\nabZcd");
    v.dispatch_action(crate::actions::FocusNextSplit);
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
    v.dispatch_action(crate::actions::FocusPreviousSplit);
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let heads: Vec<_> = doc
            .selections
            .in_document_order()
            .map(|(_, s)| s.head)
            .collect();
        assert_eq!(heads, [2, 6, 9]);
    });
    v.simulate_input("Q");
    assert_eq!(state(&owner, &v).0, "abQcd\nxQ\nabQcd");
    v.dispatch_action(crate::actions::FocusNextSplit);
    v.simulate_keystrokes("cmd-z cmd-shift-z cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "abQcd\nxQ\nabQcd");
}

#[gpui::test]
fn a_column_edit_at_a_folded_header_keeps_the_fold_in_both_panes(cx: &mut TestAppContext) {
    let original = "//#region z\nbody();\n//#endregion\n01234567890123456";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    v.simulate_keystrokes("alt-cmd-[");
    v.run_until_parked();
    v.dispatch_action(crate::actions::SplitRight);
    let start = at(&owner, &mut v, original.find("0123").unwrap() + 14);
    let header = at(&owner, &mut v, 0);
    drag(&mut v, start, point(start.x, header.y), Modifiers::alt());
    v.simulate_input("X");
    assert_eq!(
        state(&owner, &v).0,
        "//#region z   X\nbody();\n//#endregion\n01234567890123X456"
    );
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        for group in view.documents.groups.order() {
            assert!(doc.view_of(group).folds.map().is_hidden(1), "{group}");
        }
    });
}

#[gpui::test]
fn clicking_the_other_split_while_composing_on_a_block_commits_with_its_padding(
    cx: &mut TestAppContext,
) {
    let original = "abcd\nx\nabcd";
    let (_t, owner, mut v) = setup(cx, original.as_bytes());
    v.dispatch_action(crate::actions::SplitRight);
    let [left, right]: [_; 2] = owner.read_with(&v, |view, _| {
        view.documents.groups.order().try_into().unwrap()
    });
    vertical_block(&owner, &mut v, 2, 9);
    mark_block(&owner, &mut v, "tiê");
    v.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    let pane = v
        .debug_bounds(format!("group-{left}-editor-region").leak())
        .unwrap();
    let row = at(&owner, &mut v, 0);
    v.simulate_click(point(pane.center().x, row.y), Modifiers::default());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.groups.focused(), left);
        assert!(view.input.composition.is_none());
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.buffer.as_ref().unwrap().serialize(),
            "abtiêcd\nx tiê\nabtiêcd"
        );
        let column = &doc.view_of(right).extras.column;
        assert!(column.composition_group.is_none());
        assert!(column.composition_before_padding.is_none());
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, original);
}
