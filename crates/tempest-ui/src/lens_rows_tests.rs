use super::{
    draw, line_height, paint, primary, quads, scaled_geometry, select, set_wrap, setup_wrap,
};
use crate::{
    foundation::Foundation,
    git_gutter_tests::click,
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{
    Entity, EntityInputHandler, Modifiers, MouseButton, MouseDownEvent, Pixels, Point,
    TestAppContext, VisualTestContext, point,
};
use tempest_text::Selection;

fn set_lenses(owner: &Entity<Foundation>, visual: &mut VisualTestContext, lines: &[usize]) {
    owner.update(visual, |view, cx| {
        let group = view.documents.groups.focused();
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        if doc.set_view_lens_lines(group, lines.to_vec()) {
            cx.notify();
        }
    });
}

#[gpui::test]
fn a_lens_opens_a_gap_in_text_selection_and_gutter_paint(cx: &mut TestAppContext) {
    let text = format!("{}\nsecond row\nthird row", "first row ".repeat(30));
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    for wrapped in [false, true] {
        set_wrap(&owner, &mut visual, wrapped);
        set_lenses(&owner, &mut visual, &[]);
        let before = paint(&mut visual);
        set_lenses(&owner, &mut visual, &[1]);
        owner.update(&mut visual, |view, cx| {
            view.select_at(0, false, false, cx);
            view.select_at(text.len(), true, false, cx);
        });
        let after = paint(&mut visual);
        let text_rows = |frame: &super::Paint| {
            frame.panes[0]
                .1
                .iter()
                .map(|row| (row.index, row.display))
                .collect::<Vec<_>>()
        };
        let before_rows = text_rows(&before);
        let lens = before_rows.iter().find(|(line, _)| *line == 1).unwrap().1;
        assert_eq!(
            lens > 1,
            wrapped,
            "the preceding line must wrap in wrapped mode"
        );
        assert_eq!(
            text_rows(&after),
            before_rows
                .into_iter()
                .map(|(line, display)| (line, display + usize::from(line >= 1)))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            after
                .numbers
                .iter()
                .map(|&(_, line, display)| (line, display))
                .collect::<Vec<_>>(),
            [(0, 0), (1, lens + 1), (2, lens + 2)]
        );
        assert!(after.lanes.iter().all(|lane| lane.display != lens));
        let line = owner.read_with(&visual, |_, cx| {
            cx.global::<ThemeAdapter>().scales.typography.code_md.line
        });
        for (before, after) in before.lanes.iter().zip(after.lanes.iter()) {
            assert_eq!(before.index, after.index);
            assert_eq!(
                after.numbers.top() - before.numbers.top(),
                length(if after.index < 1 { 0. } else { line })
            );
        }

        let (_, top, height) = scaled_geometry(&owner, &mut visual);
        let selection = quads(&mut visual, |colors| colors.editor_selection);
        assert!(!selection.is_empty());
        let lens_center = top + (lens as f32 + 0.5) * height;
        assert!(selection.iter().all(|quad| {
            !(quad.bounds.top().as_f32()..quad.bounds.bottom().as_f32()).contains(&lens_center)
        }));
    }
}

#[gpui::test]
fn a_lens_has_no_text_hit_and_up_and_down_skip_it(cx: &mut TestAppContext) {
    let text = format!("{}\ndeclaration\nafter", "preceding text ".repeat(24));
    let declaration = text.find("declaration").unwrap();
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    for wrapped in [false, true] {
        set_wrap(&owner, &mut visual, wrapped);
        set_lenses(&owner, &mut visual, &[1]);
        let frame = paint(&mut visual);
        let prev = frame.panes[0]
            .1
            .iter()
            .rfind(|row| row.index == 0)
            .unwrap()
            .bytes
            .start;
        select(&owner, &mut visual, prev);
        visual.simulate_keystrokes("down");
        assert_eq!(primary(&owner, &visual).head, declaration);
        visual.simulate_keystrokes("up");
        assert_eq!(primary(&owner, &visual).head, prev);
        draw(&mut visual);

        let (lens, text_point) = visual.update(|window, cx| {
            let view = owner.read(cx);
            let (_, bounds) = view.input.bounds.unwrap();
            let byte = declaration + 1;
            let text = view
                .input_range_bounds(byte..byte + 1, bounds, window, cx)
                .unwrap();
            let x = text.left() + text.size.width * 0.25;
            let text_point = point(x, text.center().y);
            let lens = point(x, text.center().y - text.size.height);
            assert_eq!(view.editor_hit_at(lens, window, cx), None);
            assert_eq!(
                view.editor_hit_at(text_point, window, cx),
                Some((byte, false))
            );
            (lens, text_point)
        });
        click(&mut visual, lens);
        assert_eq!(primary(&owner, &visual).head, prev);
        click(&mut visual, text_point);
        assert_eq!(primary(&owner, &visual).head, declaration + 1);
    }
}

#[gpui::test]
fn inserting_and_removing_lenses_above_the_view_keeps_its_top_text(cx: &mut TestAppContext) {
    let text = format!("{}\n{}", "first row ".repeat(30), "tail\n".repeat(100));
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    for wrapped in [false, true] {
        set_wrap(&owner, &mut visual, wrapped);
        draw(&mut visual);
        owner.update(&mut visual, |view, cx| view.scroll_editor(0., 0., cx));
        draw(&mut visual);
        set_lenses(&owner, &mut visual, &[0]);
        let first = paint(&mut visual);
        assert_eq!(first.panes[0].1[0].display, 1);
        assert_eq!(
            owner.read_with(&visual, |view, _| {
                view.documents.active().unwrap().viewport.borrow().y
            }),
            0.
        );
        set_lenses(&owner, &mut visual, &[]);
        draw(&mut visual);
        let (line_height, byte, start_y) = owner.read_with(&visual, |view, cx| {
            let doc = view.documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let viewport = doc.viewport.borrow();
            let line = 35;
            let display = viewport
                .wrap
                .as_ref()
                .map_or(line, |map| map.first_display(line));
            let line_height = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
            (
                line_height,
                buffer.line_to_byte(line),
                display as f32 * line_height - 3.,
            )
        });
        owner.update(&mut visual, |view, cx| view.scroll_editor(0., start_y, cx));
        draw(&mut visual);
        for (lines, added) in [(&[0, 4][..], 2.), (&[][..], 0.)] {
            set_lenses(&owner, &mut visual, lines);
            draw(&mut visual);
            owner.read_with(&visual, |view, _| {
                let doc = view.documents.active().unwrap();
                let viewport = doc.viewport.borrow();
                assert_eq!(viewport.top_text, Some((byte, -3.)));
                assert_eq!(viewport.y, start_y + added * line_height);
            });
        }
    }
}

fn glyph_at(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    byte: usize,
) -> Point<Pixels> {
    visual.update(|window, cx| {
        let view = owner.read(cx);
        let (_, bounds) = view.input.bounds.unwrap();
        let glyph = view
            .input_range_bounds(byte..byte + 1, bounds, window, cx)
            .unwrap();
        point(glyph.left() + glyph.size.width * 0.25, glyph.center().y)
    })
}

#[gpui::test]
fn drag_and_double_click_do_not_treat_a_lens_as_text(cx: &mut TestAppContext) {
    let text = format!("{}\ndeclaration\nafter", "preceding ".repeat(20));
    let declaration = text.find("declaration").unwrap();
    let after = text.find("after").unwrap();
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    for wrapped in [false, true] {
        set_wrap(&owner, &mut visual, wrapped);
        set_lenses(&owner, &mut visual, &[1]);
        select(&owner, &mut visual, 0);
        draw(&mut visual);
        let line = line_height(&owner, &visual);
        let start = glyph_at(&owner, &mut visual, 1);
        let word = glyph_at(&owner, &mut visual, declaration + 2);
        let lens = point(word.x, word.y - length(line));
        let end = glyph_at(&owner, &mut visual, after + 2);
        visual.update(|window, app| {
            let view = owner.read(app);
            assert!(view.hover_word_at(lens, window, app).is_none());
            assert!(view.hover_word_at(word, window, app).is_some());
        });
        let modifiers = Modifiers::default();
        visual.simulate_mouse_down(start, MouseButton::Left, modifiers);
        assert_eq!(primary(&owner, &visual), Selection::caret(1));
        visual.simulate_mouse_move(lens, MouseButton::Left, modifiers);
        assert_eq!(primary(&owner, &visual), Selection::caret(1));
        visual.simulate_mouse_move(end, MouseButton::Left, modifiers);
        visual.simulate_mouse_up(end, MouseButton::Left, modifiers);
        let dragged = Selection {
            anchor: 1,
            head: after + 2,
        };
        assert_eq!(primary(&owner, &visual), dragged);
        for (position, selection) in [
            (lens, dragged),
            (
                word,
                Selection {
                    anchor: declaration,
                    head: declaration + "declaration".len(),
                },
            ),
        ] {
            visual.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 2,
                first_mouse: false,
            });
            visual.simulate_mouse_up(position, MouseButton::Left, modifiers);
            assert_eq!(primary(&owner, &visual), selection);
        }
    }
}

#[gpui::test]
fn add_caret_above_crosses_the_lens_at_the_same_column(cx: &mut TestAppContext) {
    let text = "first line\ndeclaration\nlast line";
    let declaration = text.find("declaration").unwrap();
    let (_temp, owner, mut visual) = setup_wrap(cx, text);
    for wrapped in [false, true] {
        set_wrap(&owner, &mut visual, wrapped);
        set_lenses(&owner, &mut visual, &[1]);
        select(&owner, &mut visual, declaration + 3);
        draw(&mut visual);
        visual.simulate_keystrokes("alt-cmd-up");
        owner.read_with(&visual, |view, _| {
            assert_eq!(
                view.documents.active().unwrap().selections.selections,
                [Selection::caret(3), Selection::caret(declaration + 3)],
            );
        });
    }
}

#[gpui::test]
fn find_reveals_a_match_below_its_lens_inside_a_fold(cx: &mut TestAppContext) {
    let text = format!(
        "function outer() {{\n{}  const needle = 1;\n}}\nafter();\n",
        "  work();\n".repeat(40)
    );
    let needle = text.find("needle").unwrap();
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    for wrapped in [false, true] {
        set_wrap(&owner, &mut visual, wrapped);
        select(&owner, &mut visual, 0);
        set_lenses(&owner, &mut visual, &[41]);
        visual.simulate_keystrokes("alt-cmd-[");
        draw(&mut visual);
        let folded = owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert!(doc.folds.map().is_hidden(41));
            doc.folds.header(0).unwrap().clone()
        });
        visual.simulate_keystrokes("cmd-f cmd-a");
        visual.simulate_input("needle");
        visual.run_until_parked();
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            assert_eq!(doc.find.current, Some(needle..needle + 6));
            assert_eq!(doc.selections, tempest_text::SelectionSet::caret(0));
            // Recreate the pre-paint reveal if the asynchronous results have
            // already completed a frame.
            if !doc.folds.map().is_hidden(41) {
                assert!(doc.folds.insert(doc.buffer.as_ref().unwrap(), folded));
            }
            view.find.as_ref().unwrap().reveal_current.set(true);
            let map = view.visible_display_map(None).unwrap();
            assert_eq!(map.lens_at(41), Some(41));
            assert_eq!(map.text_line(42), Some(41));
            cx.notify();
        });
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        let frame = paint(&mut visual);
        let row = frame.panes[0].1.iter().find(|row| row.index == 41).unwrap();
        assert_eq!(row.display, 42);
        assert_eq!(
            primary(&owner, &visual),
            Selection {
                anchor: needle,
                head: needle + 6
            }
        );
        visual.update(|window, cx| {
            let view = owner.read(cx);
            let bounds = view.input.bounds.unwrap().1;
            let glyph = view
                .input_range_bounds(needle..needle + 1, bounds, window, cx)
                .unwrap();
            assert!(bounds.contains(&glyph.center()));
        });
        visual.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn page_keys_preserve_the_mark_and_the_lens_during_editor_composition(cx: &mut TestAppContext) {
    let text = "before\ndeclaration\nafter";
    let (_temp, owner, mut visual) = setup_wrap(cx, text);
    for wrapped in [false, true] {
        set_wrap(&owner, &mut visual, wrapped);
        set_lenses(&owner, &mut visual, &[1]);
        select(&owner, &mut visual, 0);
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, "tiếng\n", None, window, cx);
            })
        });
        for keys in ["pageup", "pagedown"] {
            visual.simulate_keystrokes(keys);
            let frame = paint(&mut visual);
            assert_eq!(
                frame.panes[0]
                    .1
                    .iter()
                    .map(|row| (row.index, row.display))
                    .collect::<Vec<_>>(),
                [(0, 0), (1, 1), (2, 3), (3, 4)],
            );
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    assert_eq!(view.marked_text_range(window, cx), Some(0..6));
                    assert_eq!(
                        view.documents
                            .active()
                            .unwrap()
                            .buffer
                            .as_ref()
                            .unwrap()
                            .serialize(),
                        text
                    );
                })
            });
        }
        owner.update(&mut visual, |view, cx| {
            view.clear_composition();
            cx.notify();
        });
    }
}
