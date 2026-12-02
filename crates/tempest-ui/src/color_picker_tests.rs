use crate::state::{theme::Appearance, web_scenes::WebScene};
use crate::{
    git_gutter_tests::click,
    refactor_test_support::Workbench,
    state::color_picker::{Control, Hsva, Session},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{EntityInputHandler, Modifiers, MouseButton, Pixels, Point, TestAppContext, point};
use std::time::Duration;
use tempest_syntax::color::{Rgba, parse};
use tempest_text::{Change, EditKind, Transaction};

fn setup(cx: &mut TestAppContext, file: &str, text: &str) -> (tempfile::TempDir, Workbench) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = work.write(file, text);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    work.open(&path);
    (root, work)
}

fn swatch(work: &mut Workbench) -> Point<Pixels> {
    work.until("colour swatch did not settle", |work| {
        work.read(|view, _| {
            view.swatches_settled()
                && view.documents.active().is_some_and(|doc| {
                    !doc.viewport
                        .borrow()
                        .inlays
                        .swatches(0..=usize::MAX)
                        .is_empty()
                })
        })
    });
    work.visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
        let squares = crate::color_swatches::painted_bounds(window, app.global::<ThemeAdapter>());
        assert_eq!(squares.len(), 1);
        let center = squares[0].center();
        let scale = window.scale_factor();
        point(
            length(center.x.as_f32() / scale),
            length(center.y.as_f32() / scale),
        )
    })
}

fn contents(work: &Workbench) -> String {
    work.read(|view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()
    })
}

fn frame(work: &mut Workbench) {
    work.visual.update(|window, cx| {
        window.simulate_next_frame(cx);
    });
    work.settle();
}

#[gpui::test]
fn click_preserves_caret_ime_and_pointer_hover_hits_and_opens_at_the_swatch(
    cx: &mut TestAppContext,
) {
    let rgba = formats().nth(5).unwrap()[0];
    let source = format!("/* 🎨 */ .x {{ color: {rgba}; }}");
    let (_root, mut work) = setup(cx, "a.css", &source);
    let at = swatch(&mut work);
    let literal = source.find(rgba).unwrap();
    let utf16 = source[..literal].encode_utf16().count();
    let hover = work.update(|view, window, cx| {
        assert_eq!(view.character_index_for_point(at, window, cx), Some(utf16));
        view.hover_word_at(at, window, cx).unwrap().range
    });
    assert_eq!(hover, literal..literal + "rgba".len());
    let gutter = work.read(|view, _| view.input.bounds.unwrap().1.origin.x);
    click(&mut work.visual, point(gutter, at.y));
    assert!(work.bounds("color-picker").is_none());
    let selection = work.read(|view, _| view.documents.active().unwrap().selections.clone());
    click(&mut work.visual, at);
    let popup = work.bounds("color-picker").unwrap();
    assert!(popup.top() > at.y);
    assert!(popup.left() < at.x && popup.right() > at.x);
    work.update(|view, window, cx| {
        assert_eq!(view.character_index_for_point(at, window, cx), Some(utf16));
        assert_eq!(view.hover_word_at(at, window, cx).unwrap().range, hover);
        assert_eq!(view.documents.active().unwrap().selections, selection);
    });
}

#[gpui::test]
fn a_swatch_in_the_inactive_split_opens_in_that_pane(cx: &mut TestAppContext) {
    use crate::state::editor_groups::Axis;

    let (_root, mut work) = setup(cx, "a.css", ".x { color: #369; }");
    swatch(&mut work);
    let left = work.read(|view, _| view.documents.groups.focused());
    work.update(|view, window, cx| view.split_editor_group(Axis::Horizontal, window, cx));
    work.settle();
    assert_ne!(work.read(|view, _| view.documents.groups.focused()), left);
    let at = work.visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
        let squares = crate::color_swatches::painted_bounds(window, app.global::<ThemeAdapter>());
        assert_eq!(squares.len(), 2);
        let center = squares
            .iter()
            .map(gpui::Bounds::center)
            .min_by(|first, second| first.x.as_f32().total_cmp(&second.x.as_f32()))
            .unwrap();
        let scale = window.scale_factor();
        point(
            length(center.x.as_f32() / scale),
            length(center.y.as_f32() / scale),
        )
    });
    click(&mut work.visual, at);
    assert_eq!(work.read(|view, _| view.documents.groups.focused()), left);
    let popup = work.bounds("color-picker").unwrap();
    assert!(popup.left() < at.x && popup.right() > at.x);
}

#[gpui::test]
fn opening_commits_editor_marked_text_and_read_only_swatches_stay_closed(cx: &mut TestAppContext) {
    let source = "/* */ .x { color: #369; }";
    let (_root, mut work) = setup(cx, "a.css", source);
    let at = swatch(&mut work);
    work.update(|view, _, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.read_only_reason = Some("Read-only fixture".into());
        cx.notify();
    });
    work.settle();
    click(&mut work.visual, at);
    assert!(work.bounds("color-picker").is_none());
    work.update(|view, _, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.read_only_reason = None;
        view.select_at(3, false, false, cx);
    });
    work.mark("tiếng");
    let marked = swatch(&mut work);
    assert!(marked.x > at.x);
    assert_eq!(contents(&work), source);
    click(&mut work.visual, marked);
    assert!(work.bounds("color-picker").is_some());
    assert_eq!(contents(&work), "/* tiếng*/ .x { color: #369; }");
    assert!(work.read(|view, _| view.composition().is_none()));
}

#[gpui::test]
fn a_real_drag_rewrites_the_literal_and_undoes_in_one_step(cx: &mut TestAppContext) {
    let hex = formats().nth(2).unwrap()[0];
    let source = format!(".x {{ color: {hex}; }}");
    let (_root, mut work) = setup(cx, "a.css", &source);
    let at = swatch(&mut work);
    click(&mut work.visual, at);
    let hue = work.bounds("color-picker-hue").unwrap();
    work.visual
        .simulate_mouse_down(hue.center(), MouseButton::Left, Modifiers::default());
    frame(&mut work);
    let first = contents(&work);
    assert_ne!(first, source);
    let version = work.read(|view, _| view.documents.active().unwrap().version);
    let sampled = point(hue.left() + hue.size.width / 4., hue.center().y);
    work.visual.simulate_mouse_move(
        point(hue.left(), hue.center().y),
        MouseButton::Left,
        Modifiers::default(),
    );
    work.visual
        .simulate_mouse_move(sampled, MouseButton::Left, Modifiers::default());
    work.visual
        .simulate_mouse_up(sampled, MouseButton::Left, Modifiers::default());
    frame(&mut work);
    assert_ne!(contents(&work), first);
    assert_eq!(
        work.read(|view, _| view.documents.active().unwrap().version),
        version + 1
    );
    work.keys("enter");
    assert!(work.bounds("color-picker").is_none());
    assert_eq!(contents(&work).len(), source.len());
    work.keys("cmd-z");
    assert_eq!(contents(&work), source);
    assert!(work.read(|view, _| !view.documents.active().unwrap().history.can_undo()));
    work.keys("cmd-shift-z");
    assert_ne!(contents(&work), source);
}

#[gpui::test]
fn no_op_close_and_escape_keep_the_original_bytes(cx: &mut TestAppContext) {
    let source = "const colour = '#aBc';";
    let (_root, mut work) = setup(cx, "a.js", source);
    let at = swatch(&mut work);
    let version = work.read(|view, _| view.documents.active().unwrap().version);
    click(&mut work.visual, at);
    work.keys("enter");
    assert!(work.bounds("color-picker").is_none());
    assert_eq!(contents(&work), source);
    assert_eq!(
        work.read(|view, _| view.documents.active().unwrap().version),
        version
    );

    click(&mut work.visual, at);
    work.click("color-picker-hue");
    frame(&mut work);
    let changed = contents(&work);
    assert_ne!(changed, source);
    assert!(changed.starts_with("const colour = '#") && changed.ends_with("';"));
    work.keys("escape");
    assert!(work.bounds("color-picker").is_none());
    assert_eq!(contents(&work), source);
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty && !doc.history.can_undo() && !doc.history.can_redo());
    });
}

#[gpui::test]
fn a_multiline_css_function_opens_in_the_single_line_field_without_editing(
    cx: &mut TestAppContext,
) {
    let literal = formats().nth(4).unwrap()[0].replace(", ", ",\n  ");
    let source = format!(".x {{ color: {literal}; }}");
    let (_root, mut work) = setup(cx, "a.css", &source);
    let at = swatch(&mut work);
    let version = work.read(|view, _| view.documents.active().unwrap().version);
    click(&mut work.visual, at);
    work.click("color-picker-literal");
    assert!(work.read(|view, _| !view.text_target().unwrap().text().contains('\n')));
    work.keys("enter");
    assert_eq!(contents(&work), source);
    assert_eq!(
        work.read(|view, _| view.documents.active().unwrap().version),
        version
    );
}

#[gpui::test]
fn outside_click_commits_but_an_outside_edit_closes_the_session(cx: &mut TestAppContext) {
    let source = ".x { color: #369; }";
    let (_root, mut work) = setup(cx, "a.css", source);
    let at = swatch(&mut work);
    click(&mut work.visual, at);
    work.click("color-picker-hue");
    frame(&mut work);
    let changed = contents(&work);
    assert_ne!(changed, source);
    let outside = work.read(|view, _| view.input.bounds.unwrap().1.center());
    click(&mut work.visual, outside);
    assert!(work.bounds("color-picker").is_none());
    assert_eq!(contents(&work), changed);
    let at = swatch(&mut work);
    click(&mut work.visual, at);
    work.update(|view, _, cx| {
        let doc = view.documents.active().unwrap();
        let selection = doc.selections.clone();
        let tx = Transaction::new(vec![Change::new(0..0, " ")], selection.clone(), selection);
        view.apply_editor_transaction(tx, EditKind::Isolated, cx);
    });
    work.settle();
    assert!(work.bounds("color-picker").is_none());
    assert_eq!(contents(&work), format!(" {changed}"));
}

#[gpui::test]
fn telex_marked_text_enter_escape_tab_and_arrows_stay_in_the_field(cx: &mut TestAppContext) {
    let source = ".x { color: #369; }";
    let (_root, mut work) = setup(cx, "a.css", source);
    let at = swatch(&mut work);
    click(&mut work.visual, at);
    work.click("color-picker-literal");
    work.keys("home shift-end");
    work.mark("tiếng");
    let field = work.bounds("color-picker-literal").unwrap();
    work.update(|view, window, cx| {
        assert_eq!(view.marked_text_range(window, cx), Some(0..5));
        let text = view.input.line_bounds.unwrap();
        let bounds = view.bounds_for_range(0..5, text, window, cx).unwrap();
        assert!(field.contains(&bounds.center()));
    });
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let a = cx.global::<ThemeAdapter>();
        let scale = window.scale_factor();
        let hairline = a.scales.border.hairline * scale;
        assert!(window.painted_quads().iter().any(|quad| {
            quad.background == color(a.theme.color.text_primary).into()
                && quad.bounds.size.height.as_f32() == hairline
                && quad.bounds.size.width.as_f32() > hairline
                && field.scale(scale).contains(&quad.bounds.center())
        }));
    });
    work.keys("up down left right");
    assert!(work.read(|view, _| view.input_composition().is_some()));
    assert_eq!(contents(&work), source);
    work.keys("escape");
    assert!(work.read(|view, _| view.input_composition().is_none()));
    assert!(work.bounds("color-picker").is_some());
    assert_eq!(contents(&work), source);

    for (key, mark) in [("enter", "#abc"), ("tab", "#def")] {
        work.keys("home shift-end");
        work.mark(mark);
        work.keys(key);
        work.read(|view, _| {
            let input = view.text_target().unwrap();
            assert!(input.composition().is_none());
            assert_eq!(input.text(), mark);
        });
        assert_eq!(contents(&work), source.replace("#369", mark));
    }
    work.keys("home right");
    assert!(work.read(|view, _| view.text_target().unwrap().selections.selections[0].head == 1));
    work.keys("cmd-a");
    work.visual.simulate_input("tiếng");
    work.keys("enter");
    assert!(work.bounds("color-picker-invalid").is_some());
    assert_eq!(contents(&work), source.replace("#369", "#def"));
    work.keys("escape");
    assert_eq!(contents(&work), source);
}

#[gpui::test]
fn format_round_trips_through_the_document_session(cx: &mut TestAppContext) {
    let source = ".x { color: #369; }";
    let (_root, mut work) = setup(cx, "a.css", source);
    work.update(|view, _, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        for [original, input, expected] in formats() {
            let tx = Transaction::new(
                vec![Change::new(
                    0..doc.buffer.as_ref().unwrap().len_bytes(),
                    original,
                )],
                doc.selections.clone(),
                doc.selections.clone(),
            );
            doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
            let mut session = Session::open(doc, 0..original.len()).unwrap();
            assert_eq!(session.input.text(), original);
            let tx = Transaction::new(
                vec![Change::new(0..original.len(), input)],
                session.input.selections.clone(),
                tempest_text::SelectionSet::caret(input.len()),
            );
            session.input.apply(&tx, EditKind::Isolated, Duration::ZERO);
            session.sync_field(doc);
            assert_eq!(doc.buffer.as_ref().unwrap().serialize(), expected);
            assert_eq!(session.control, Control::SaturationValue);
            session.finish(doc, false);
        }
    });
}

#[test]
fn hsv_round_trips_rgb_and_alpha() {
    for original in ["#000", "#fff"].into_iter().chain(formats().flatten()) {
        let rgb = parse(original).unwrap();
        let result: Rgba = Hsva::from(rgb).into();
        assert_eq!(result.to_bytes(), rgb.to_bytes(), "{original}");
        assert_eq!(result.alpha, rgb.alpha);
    }
}

fn formats() -> impl Iterator<Item = [&'static str; 3]> {
    include_str!("../tests/fixtures/color-picker-formats.txt")
        .lines()
        .map(|row| {
            row.split(" | ")
                .collect::<Vec<_>>()
                .try_into()
                .expect("format fixture columns")
        })
}

#[gpui::test]
fn picker_scenes_render_controls_and_the_alpha_checker_in_both_themes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&root, cx);
        work.visual
            .update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        work.update(|view, _, _| view.prepare_web_scene_driver());
        for scene in [
            WebScene::ColorPicker,
            WebScene::ColorPickerAlpha,
            WebScene::ColorPickerTelex,
        ] {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                work.update(|view, window, cx| view.arrange_web_scene(scene, window, cx));
                work.settle();
                if work.read(|view, _| view.web_scene_ready(scene)) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{appearance:?} {scene:?}"
                );
            }
            let sv = work.bounds("color-picker-sv").unwrap();
            assert_eq!(sv.size.width, sv.size.height);
            let alpha = work.bounds("color-picker-alpha").unwrap();
            assert!(work.bounds("color-picker-hue").is_some());
            assert!(work.bounds("color-picker-literal").is_some());
            work.visual.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                let a = cx.global::<ThemeAdapter>();
                let alpha = alpha.scale(window.scale_factor());
                let ink = color(a.theme.color.editor_swatch_checker_dark);
                assert!(
                    window
                        .painted_quads()
                        .iter()
                        .filter(|quad| {
                            quad.background == ink.into() && alpha.contains(&quad.bounds.center())
                        })
                        .count()
                        > 2
                );
            });
        }
    }
}
