use std::{cell::RefCell, fs, path::Path};

use gpui::{
    Bounds, Entity, EntityInputHandler, Hsla, Pixels, Point, ShapedLine, TestAppContext, TextRun,
    VisualTestContext, point, size,
};
use tempest_dap::protocol::{Scope, Variable};

use crate::{
    debug_tests::{frames_at, launch, node_fixture, stopped},
    foundation::Foundation,
    run_tests::Fixture,
    state::{
        debug::DebugReply, folds::Fold, settings::Settings, settings_dialog::Page,
        theme::Appearance, wrap::Affinity,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

const SOURCE: &str =
    "function add(a, b) {\n  const sum = a + b;\n  return sum;\n}\nconst outside = 1;\n";

struct Painted {
    row: usize,
    display: usize,
    right: f32,
    line_end: Point<Pixels>,
    text_origin: Point<Pixels>,
    text_width: Pixels,
    text: String,
    colors: Vec<Hsla>,
}

thread_local! {
    static PAINT: RefCell<Option<Vec<Painted>>> = const { RefCell::new(None) };
}

pub(crate) fn observe(
    row: usize,
    display: usize,
    right: f32,
    line_end: Point<Pixels>,
    text_origin: Point<Pixels>,
    shaped: &ShapedLine,
    runs: &[TextRun],
) {
    PAINT.with_borrow_mut(|paint| {
        if let Some(paint) = paint {
            paint.push(Painted {
                row,
                display,
                right,
                line_end,
                text_origin,
                text_width: shaped.width,
                text: shaped.text.to_string(),
                colors: runs.iter().map(|run| run.color).collect(),
            });
        }
    });
}

fn paint(visual: &mut VisualTestContext) -> Vec<Painted> {
    PAINT.replace(Some(Vec::new()));
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    PAINT.take().unwrap()
}

fn setup(
    cx: &mut TestAppContext,
    source: &str,
) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let path = fixture.project.join("values.js");
    fs::write(&path, source).unwrap();
    view.update(cx, |view, cx| view.open_document(path, cx));
    cx.run_until_parked();
    launch(&fixture, cx);
    let visual = VisualTestContext::from_window(fixture.window.into(), cx);
    (fixture, view, visual)
}

fn pause_at(
    view: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    project: &Path,
    line: u32,
    bindings: &[(&str, &str)],
) {
    let path = project.join("values.js");
    view.update(visual, |view, cx| {
        stopped(view, cx);
        frames_at(view, &path, line, cx);
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        view.debug_reply(
            DebugReply::InlineScopes {
                ticket,
                frame: 1,
                result: Ok(vec![Scope {
                    name: "Local".into(),
                    variables_reference: 2,
                    expensive: false,
                }]),
            },
            cx,
        );
        view.debug_reply(
            DebugReply::InlineVariables {
                ticket,
                scope: 0,
                result: Ok(bindings
                    .iter()
                    .map(|(name, value)| Variable {
                        name: (*name).to_owned(),
                        value: (*value).to_owned(),
                        type_name: None,
                        variables_reference: 0,
                    })
                    .collect()),
            },
            cx,
        );
    });
    visual.run_until_parked();
}

#[gpui::test]
fn values_paint_after_the_lines_of_the_paused_function(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(
        &view,
        &mut visual,
        &fixture.project,
        3,
        &[("a", "1"), ("b", "2"), ("sum", "3"), ("outside", "9")],
    );
    let painted = paint(&mut visual);
    assert_eq!(
        painted
            .iter()
            .map(|row| (row.row, row.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (0, "a = 1, b = 2"),
            (1, "sum = 3, a = 1, b = 2"),
            (2, "sum = 3"),
        ]
    );
    let editor = visual.debug_bounds("editor-column").unwrap();
    assert!(
        painted
            .iter()
            .all(|row| row.text_origin.x > editor.origin.x + length(row.right))
    );
}

#[gpui::test]
fn values_paint_in_an_inlay_pill_after_the_hint_gap(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(
        &view,
        &mut visual,
        &fixture.project,
        3,
        &[("a", "1"), ("b", "2"), ("sum", "3")],
    );
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        let painted = paint(&mut visual);
        assert_eq!(painted.len(), 3);
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let line_height = a.scales.typography.code_md.line;
            let height = a.scales.typography.code_sm.line.min(line_height);
            let pad = length(a.scales.metric.inlay_hint_pad_x);
            let gap = length(a.scales.metric.inlay_hint_gap);
            let background = color(a.theme.color.editor_inlay_hint_background).into();
            let scale = window.scale_factor();
            // GPUI snaps each quad edge to a device pixel, with ties toward zero.
            let snap = |value: Pixels| {
                let scaled = f32::from(value) * scale;
                (scaled.abs() - 0.5).ceil().copysign(scaled).into()
            };
            let quads = window.painted_quads();
            for row in painted {
                let origin = row.line_end + point(gap, length((line_height - height) / 2.));
                let bounds = Bounds::new(origin, size(row.text_width + pad * 2., length(height)));
                let expected = Bounds::from_corners(
                    point(snap(bounds.left()), snap(bounds.top())),
                    point(snap(bounds.right()), snap(bounds.bottom())),
                );
                let matching: Vec<_> = quads
                    .iter()
                    .filter(|quad| quad.bounds == expected && quad.background == background)
                    .collect();
                assert_eq!(
                    matching.len(),
                    1,
                    "inlay pill for \"{}\" in {appearance:?}",
                    row.text
                );
                let radius = length(a.scales.radius.full)
                    .min(bounds.size.width.min(bounds.size.height) / 2.);
                assert_eq!(
                    matching[0].corner_radii.top_left,
                    (f32::from(radius) * scale).into()
                );
                assert_eq!(row.text_origin.x, origin.x + pad);
            }
        });
    }
}

#[gpui::test]
fn inline_values_hide_shadowed_bindings_from_the_paused_frame(cx: &mut TestAppContext) {
    let source = "function inspect() {\n  let count = 1;\n  {\n    let count = 2;\n    const visible = count;\n  }\n}\n";
    let (fixture, view, mut visual) = setup(cx, source);
    let path = fixture.project.join("values.js");
    view.update(&mut visual, |view, cx| {
        stopped(view, cx);
        frames_at(view, &path, 5, cx);
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        view.debug_reply(
            DebugReply::InlineScopes {
                ticket,
                frame: 1,
                result: Ok(["Block", "Local"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| Scope {
                        name: name.into(),
                        variables_reference: index as i64 + 2,
                        expensive: false,
                    })
                    .collect()),
            },
            cx,
        );
        for (scope, bindings) in [
            &[("count", "2"), ("visible", "2")][..],
            &[("count", "1")][..],
        ]
        .into_iter()
        .enumerate()
        {
            view.debug_reply(
                DebugReply::InlineVariables {
                    ticket,
                    scope,
                    result: Ok(bindings
                        .iter()
                        .map(|&(name, value)| Variable {
                            name: name.into(),
                            value: value.into(),
                            type_name: None,
                            variables_reference: 0,
                        })
                        .collect()),
                },
                cx,
            );
        }
    });
    visual.run_until_parked();
    let painted = paint(&mut visual);
    assert_eq!(
        painted
            .iter()
            .map(|row| (row.row, row.text.as_str()))
            .collect::<Vec<_>>(),
        [(4, "visible = 2")]
    );
}

#[gpui::test]
fn inline_values_hide_repeated_declarations_even_with_one_scope(cx: &mut TestAppContext) {
    let source = "function inspect() {\n  let count = 1;\n  {\n    let count = 2;\n    const visible = count;\n  }\n}\n";
    let (fixture, view, mut visual) = setup(cx, source);
    pause_at(
        &view,
        &mut visual,
        &fixture.project,
        5,
        &[("count", "2"), ("visible", "2")],
    );
    let painted = paint(&mut visual);
    assert_eq!(
        painted
            .iter()
            .map(|row| (row.row, row.text.as_str()))
            .collect::<Vec<_>>(),
        [(4, "visible = 2")]
    );
}

#[gpui::test]
fn a_changed_value_uses_the_changed_colour(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(
        &view,
        &mut visual,
        &fixture.project,
        3,
        &[("sum", "3"), ("a", "1")],
    );
    assert!(!paint(&mut visual).is_empty());
    pause_at(
        &view,
        &mut visual,
        &fixture.project,
        3,
        &[("sum", "4"), ("a", "1")],
    );
    let (normal, changed) = visual.update(|_, cx| {
        let palette = &cx.global::<ThemeAdapter>().theme.color;
        (
            color(palette.debug_inline_value),
            color(palette.debug_inline_value_changed),
        )
    });
    assert_ne!(normal, changed);
    let painted = paint(&mut visual);
    assert_eq!(painted[0].colors, [normal]);
    assert_eq!(painted[1].colors, [changed, normal, normal]);
}

#[gpui::test]
fn values_hide_while_ime_text_is_marked(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(&view, &mut visual, &fixture.project, 3, &[("sum", "3")]);
    assert!(!paint(&mut visual).is_empty());
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.replace_and_mark_text_in_range(None, "tiê", None, window, cx);
        });
    });
    assert!(view.read_with(&visual, |view, _| view.composition().is_some()));
    assert!(paint(&mut visual).is_empty());
}

#[gpui::test]
fn values_skip_the_inline_author_row(cx: &mut TestAppContext) {
    use crate::state::{
        annotate::Annotations,
        git::{Ready, Repo},
    };
    use tempest_git::{BlameCommit, Head, Sequence};

    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(&view, &mut visual, &fixture.project, 3, &[("sum", "3")]);
    assert_eq!(
        paint(&mut visual)
            .iter()
            .map(|row| row.row)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    view.update(&mut visual, |view, cx| {
        view.settings.git_annotate_inline_author = true;
        view.git.state.repo = Repo::Ready(Ready {
            worktree: fixture.project.clone(),
            head: Head {
                branch: None,
                oid: None,
            },
            entries: Vec::new(),
            sequence: Sequence::None,
        });
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.annotate.adopt(
            doc.version,
            Annotations {
                version: doc.version,
                lines: vec![0, 0, 0],
                commits: vec![BlameCommit {
                    author_name: "Developer".into(),
                    ..Default::default()
                }],
                ages: vec![1],
            },
        );
        cx.notify();
    });
    view.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            view.inline_author_hint(
                doc.id,
                doc.buffer.as_ref().unwrap(),
                doc.version,
                &doc.selections
            )
            .unwrap()
            .0,
            2
        );
    });
    assert_eq!(
        paint(&mut visual)
            .iter()
            .map(|row| row.row)
            .collect::<Vec<_>>(),
        [1]
    );
}

#[gpui::test]
fn a_wrapped_line_paints_values_on_its_last_visual_row(cx: &mut TestAppContext) {
    let source = format!(
        "function add(a) {{\n  const sum = {}a;\n  return sum;\n}}\n",
        "a + ".repeat(120)
    );
    let (fixture, view, mut visual) = setup(cx, &source);
    view.update(&mut visual, |view, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .views
            .extras
            .wrap
            .override_on = Some(true);
        cx.notify();
    });
    pause_at(&view, &mut visual, &fixture.project, 2, &[("a", "1")]);
    let painted = paint(&mut visual);
    view.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let viewport = doc.viewport.borrow();
        let map = viewport.wrap.as_ref().unwrap();
        let last = map
            .locate(buffer, buffer.line_to_byte(2) - 1, Affinity::Upstream)
            .display;
        assert!(last > map.first_display(1));
        assert_eq!(
            painted
                .iter()
                .filter(|row| row.row == 1)
                .map(|row| row.display)
                .collect::<Vec<_>>(),
            [last]
        );
    });
}

#[gpui::test]
fn a_folded_function_paints_values_on_the_fold_header(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(
        &view,
        &mut visual,
        &fixture.project,
        3,
        &[("a", "1"), ("sum", "3")],
    );
    let right_before_fold = paint(&mut visual)[0].right;
    view.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let start = buffer.line_to_byte(1) - 1;
        let end = buffer.line_to_byte(4) - 1;
        doc.selections = tempest_text::SelectionSet::caret(start);
        assert!(doc.folds.insert(
            buffer,
            Fold {
                start,
                end,
                closer: None
            }
        ));
        cx.notify();
    });
    let painted = paint(&mut visual);
    assert_eq!(painted.len(), 1);
    assert_eq!((painted[0].row, painted[0].text.as_str()), (0, "a = 1"));
    assert!(painted[0].right > right_before_fold);
}

#[gpui::test]
fn values_never_change_row_widths_or_caret_x(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(
        &view,
        &mut visual,
        &fixture.project,
        3,
        &[("sum", &"4".repeat(60))],
    );
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.hold_scene_caret(cx);
        });
    });
    let geometry = |visual: &mut VisualTestContext| {
        let width = view.read_with(visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .content_width
        });
        let carets = visual.update(|window, cx| {
            let ink = color(cx.global::<ThemeAdapter>().theme.color.editor_caret).into();
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.background == ink)
                .map(|quad| quad.bounds.origin.x)
                .collect::<Vec<_>>()
        });
        assert!(!carets.is_empty());
        (width, carets)
    };
    assert!(!paint(&mut visual).is_empty());
    let with = geometry(&mut visual);
    view.update(&mut visual, |view, cx| {
        view.settings.debugger_inline_values = false;
        cx.notify();
    });
    assert!(paint(&mut visual).is_empty());
    assert_eq!(geometry(&mut visual), with);
}

#[gpui::test]
fn turning_the_setting_off_clears_the_values(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    pause_at(&view, &mut visual, &fixture.project, 3, &[("sum", "3")]);
    assert!(!paint(&mut visual).is_empty());
    view.update(&mut visual, |view, cx| {
        let settings = Settings {
            debugger_inline_values: false,
            ..view.settings.clone()
        };
        view.apply_settings(Ok(settings), cx);
    });
    visual.run_until_parked();
    assert!(paint(&mut visual).is_empty());
    view.read_with(&visual, |view, _| {
        assert!(view.debug.controller.inline_values.shown().is_none())
    });
}

fn open_settings(view: &Entity<Foundation>, visual: &mut VisualTestContext, page: Page) {
    visual.update(|window, app| {
        view.update(app, |view, cx| view.open_settings_dialog(page, window, cx));
    });
    visual.run_until_parked();
}

#[gpui::test]
fn the_debugger_page_toggle_writes_debugger_inline_values(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, SOURCE);
    let config = fixture.project.join("settings.json");
    fs::write(&config, "{}\n").unwrap();
    view.update(&mut visual, |view, _| {
        view.config_directory = Some(fixture.project.clone())
    });
    open_settings(&view, &mut visual, Page::Debugger);
    let toggle = visual
        .debug_bounds("settings-inline-values-checkbox")
        .unwrap()
        .center();
    visual.simulate_click(toggle, Default::default());
    visual.run_until_parked();
    assert!(
        fs::read_to_string(config)
            .unwrap()
            .contains("\"debugger.inlineValues\": false")
    );
    assert!(!view.read_with(&visual, |view, _| view.settings.debugger_inline_values));
}

#[gpui::test]
fn the_debugger_page_follows_completion_and_precedes_todo(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, SOURCE);
    open_settings(&view, &mut visual, Page::TypeScriptServer);
    let completion = visual.debug_bounds("settings-postfix-templates").unwrap();
    let page = visual.debug_bounds("settings-debugger").unwrap();
    let todo = visual.debug_bounds("settings-todo").unwrap();
    assert_eq!(completion.bottom(), page.top());
    assert_eq!(page.bottom(), todo.top());
    let position = visual
        .debug_bounds("settings-editor-group")
        .unwrap()
        .center();
    visual.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(
            crate::theme_adapter::length(0.),
            crate::theme_adapter::length(-180.),
        )),
        ..Default::default()
    });
    visual.run_until_parked();
    let page = visual.debug_bounds("settings-debugger").unwrap();
    visual.simulate_click(page.center(), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("settings-debugger-page").is_some());
}
