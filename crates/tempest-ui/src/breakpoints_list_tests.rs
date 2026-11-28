use std::{fs, path::Path};

use gpui::{
    Entity, MouseButton, MouseDownEvent, MouseUpEvent, ScrollStrategy, TestAppContext,
    VisualTestContext,
};
use tempest_text::SelectionSet;

use crate::{
    breakpoint_scenes::{KINDS_FILE, KINDS_SOURCE, LIST_SECOND_FILE},
    breakpoints_list::EMPTY_MESSAGE,
    debug_panel::DebugTab,
    debug_tests::node_fixture,
    foundation::Foundation,
    run_tests::Fixture,
    state::{
        breakpoints::Lines,
        breakpoints_list::Row,
        dock::{Side, ToolWindowId},
        scenes::{self, Step},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

fn draw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let position = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_click(position, Default::default());
    draw(visual);
}

fn reveal(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("cmd-shift-f8");
    draw(visual);
}

fn open_list(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    view.update(&mut visual, |view, cx| view.toggle_breakpoint_at(2, cx));
    reveal(&mut visual);
    (fixture, view, visual)
}

fn open_line_list(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let (fixture, view, mut visual) = open_list(cx);
    click(&mut visual, "debug-breakpoint-disclosure-0");
    (fixture, view, visual)
}

fn parked(view: &mut Foundation, path: &Path, rows: impl IntoIterator<Item = usize>) {
    let mut lines = Lines::default();
    for row in rows {
        lines.toggle(row);
    }
    view.documents.breakpoints.park(path.to_owned(), lines);
}

#[gpui::test]
fn cmd_shift_f8_shows_debug_selects_the_tab_and_focuses_the_list(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    for side in [Side::Bottom, Side::Left, Side::Right] {
        visual.update(|window, app| {
            view.update(app, |view, cx| {
                view.move_tool_window(ToolWindowId::Debug, side, window, cx);
                view.hide_dock_side(side, window, cx);
                view.debug.tab = DebugTab::Console;
            });
        });
        draw(&mut visual);
        reveal(&mut visual);
        visual.update(|window, cx| {
            let view = view.read(cx);
            assert_eq!(view.dock.side_of(ToolWindowId::Debug), side);
            assert!(view.dock.showing(ToolWindowId::Debug));
            assert!(view.tool_window_focused(ToolWindowId::Debug));
            assert!(view.debug.tab == DebugTab::Breakpoints);
            assert!(view.debug.breakpoints.focus.is_focused(window));
        });
    }
}

#[gpui::test]
fn the_list_works_without_a_debug_session(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = open_line_list(cx);
    view.read_with(&visual, |view, _| {
        assert!(!view.debug.controller.live());
        assert_eq!(view.debug.breakpoints.tree.len(), 3);
    });
    assert!(visual.debug_bounds("debug-breakpoint-row-2").is_some());
    assert!(visual.debug_bounds("debug-breakpoint-check-2").is_some());
}

#[gpui::test]
fn space_toggles_enabled_and_delete_removes(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = open_line_list(cx);
    let closed = fixture.project.join("closed.js");
    view.update(&mut visual, |view, cx| {
        parked(view, &closed, [0, 1]);
        cx.notify();
    });
    draw(&mut visual);
    visual.simulate_keystrokes("down down space");
    draw(&mut visual);
    view.read_with(&visual, |view, _| {
        assert!(
            !view
                .documents
                .active()
                .unwrap()
                .breakpoints
                .at(2)
                .unwrap()
                .enabled
        );
    });
    click(&mut visual, "debug-breakpoint-check-2");
    view.read_with(&visual, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .breakpoints
                .at(2)
                .unwrap()
                .enabled
        );
    });
    visual.simulate_keystrokes("delete");
    draw(&mut visual);
    view.read_with(&visual, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .breakpoints
                .rows()
                .is_empty()
        );
    });
    click(&mut visual, "debug-breakpoint-check-2");
    view.read_with(&visual, |view, _| {
        let (path, lines) = view.documents.breakpoints.parked().next().unwrap();
        assert_eq!(path, closed);
        assert!(!lines.at(0).unwrap().enabled);
    });
    visual.simulate_keystrokes("backspace");
    draw(&mut visual);
    view.read_with(&visual, |view, _| {
        let (_, lines) = view.documents.breakpoints.parked().next().unwrap();
        assert_eq!(
            lines.rows().iter().map(|line| line.row).collect::<Vec<_>>(),
            [1]
        );
    });
}

#[gpui::test]
fn enter_f4_and_double_click_jump_to_the_source_line(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = open_line_list(cx);
    let closed = fixture.project.join("closed.js");
    fs::write(&closed, "one();\ntwo();\nthree();\n").unwrap();
    view.update(&mut visual, |view, cx| {
        parked(view, &closed, [1]);
        cx.notify();
    });
    draw(&mut visual);
    click(&mut visual, "debug-breakpoint-row-2");
    visual.simulate_keystrokes("enter");
    draw(&mut visual);
    assert_source(&view, &visual, "app.js", 2);

    click(&mut visual, "debug-breakpoint-row-4");
    assert_eq!(
        view.read_with(&visual, |view, _| view.documents.tabs.len()),
        1
    );
    visual.simulate_keystrokes("f4");
    draw(&mut visual);
    assert_source(&view, &visual, "closed.js", 1);

    let position = visual
        .debug_bounds("debug-breakpoint-row-2")
        .unwrap()
        .center();
    visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 2,
    });
    draw(&mut visual);
    assert_source(&view, &visual, "app.js", 2);
}

fn assert_source(view: &Entity<Foundation>, visual: &VisualTestContext, file: &str, row: usize) {
    view.read_with(visual, |view, _| {
        assert!(view.editor_focused());
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), file);
        let buffer = doc.buffer.as_ref().unwrap();
        assert_eq!(buffer.byte_to_line(doc.selections.selections[0].head), row);
    });
}

#[gpui::test]
fn left_and_right_collapse_and_expand_groups(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = open_line_list(cx);
    visual.simulate_keystrokes("down down left left");
    draw(&mut visual);
    assert!(visual.debug_bounds("debug-breakpoint-row-2").is_none());
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug.breakpoints.tree.len()),
        2
    );
    visual.simulate_keystrokes("right right");
    draw(&mut visual);
    assert!(visual.debug_bounds("debug-breakpoint-row-2").is_some());
    view.read_with(&visual, |view, _| {
        let tree = &view.debug.breakpoints.tree;
        assert_eq!(tree.selected(), Some(&tree.rows()[2].key));
    });
    click(&mut visual, "debug-breakpoint-disclosure-1");
    assert!(visual.debug_bounds("debug-breakpoint-row-2").is_none());
}

#[gpui::test]
fn the_list_renders_only_the_visible_range(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = open_line_list(cx);
    view.update(&mut visual, |view, cx| {
        parked(view, &fixture.project.join("closed.js"), 0..5_000);
        cx.notify();
    });
    draw(&mut visual);
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug.breakpoints.tree.len()),
        5_004
    );
    assert!(visual.debug_bounds("debug-breakpoint-row-2").is_some());
    assert!(visual.debug_bounds("debug-breakpoint-row-101").is_none());
    assert!(visual.debug_bounds("debug-breakpoint-row-5003").is_none());
    view.update(&mut visual, |view, cx| {
        view.debug
            .breakpoints
            .scroll
            .scroll_to_item_strict(5_003, ScrollStrategy::Nearest);
        cx.notify();
    });
    draw(&mut visual);
    assert!(visual.debug_bounds("debug-breakpoint-row-5003").is_some());
    assert!(visual.debug_bounds("debug-breakpoint-row-2").is_none());
}

#[gpui::test]
fn an_unverified_row_shows_the_adapter_message(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = open_line_list(cx);
    let path = fixture.project.join("app.js");
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.toggle_breakpoint_at(0, cx);
            view.toggle_breakpoint_enabled_at(0, cx);
        });
    });
    visual.simulate_keystrokes("shift-f9");
    draw(&mut visual);
    view.update(&mut visual, |view, cx| {
        use crate::debug::{Payload, Update};
        use crate::state::debug::DebugReply;
        use tempest_dap::{SessionEvent, SessionId, protocol::Breakpoint};

        let launch = view.debug.controller.launch_id();
        view.update_debug(
            Update {
                launch,
                payload: Payload::Reply(DebugReply::Started),
            },
            cx,
        );
        view.update_debug(
            Update {
                launch,
                payload: Payload::Event(SessionEvent::Breakpoints {
                    session: SessionId::ROOT,
                    source: path,
                    breakpoints: vec![Breakpoint {
                        id: Some(1),
                        verified: false,
                        message: Some("No executable code".into()),
                        source: None,
                        line: Some(3),
                    }],
                }),
            },
            cx,
        );
    });
    reveal(&mut visual);
    view.read_with(&visual, |view, _| {
        let tree = &view.debug.breakpoints.tree;
        assert_eq!(tree.len(), 4);
        assert!(matches!(tree.get(&tree.rows()[2].key), Some(Row::Line(line)) if line.message.is_none()));
        assert!(matches!(tree.get(&tree.rows()[3].key), Some(Row::Line(line)) if line.message.as_deref() == Some("No executable code")));
    });
    assert!(visual.debug_bounds("debug-breakpoint-message-3").is_some());
}

#[gpui::test]
fn the_empty_state_names_the_gutter_and_cmd_f8(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    reveal(&mut visual);
    assert_eq!(
        EMPTY_MESSAGE,
        "No breakpoints. Click the gutter or press ⌘F8 to add one."
    );
    assert!(visual.debug_bounds("debug-breakpoints-empty").is_some());
    assert!(visual.debug_bounds("debug-exception-group").is_some());
    assert!(visual.debug_bounds("dock-empty").is_none());
}

#[gpui::test]
fn the_list_rebuilds_once_per_revision(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = open_line_list(cx);
    let count = |visual: &VisualTestContext| {
        view.read_with(visual, |view, _| view.debug.breakpoints.rebuilds)
    };
    assert_eq!(count(&visual), 1);
    draw(&mut visual);
    assert_eq!(count(&visual), 1);
    click(&mut visual, "debug-tab-console");
    view.update(&mut visual, |view, cx| {
        parked(view, &fixture.project.join("closed.js"), [0]);
        cx.notify();
    });
    draw(&mut visual);
    assert_eq!(count(&visual), 1);
    click(&mut visual, "debug-tab-breakpoints");
    assert_eq!(count(&visual), 2);
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.hide_dock_side(Side::Bottom, window, cx);
            view.toggle_breakpoint_at(0, cx);
        });
    });
    draw(&mut visual);
    assert_eq!(count(&visual), 2);
    reveal(&mut visual);
    assert_eq!(count(&visual), 3);
    draw(&mut visual);
    assert_eq!(count(&visual), 3);
}

#[gpui::test]
fn a_line_shift_from_typing_and_a_rename_update_the_list(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = open_line_list(cx);
    let old = fixture.project.join("closed.js");
    let new = fixture.project.join("renamed.js");
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            parked(view, &old, [0]);
            view.focus_editor(window, cx);
            let id = view.documents.active().unwrap().id;
            view.documents.get_mut(id).unwrap().selections = SelectionSet::caret(0);
        });
    });
    draw(&mut visual);
    let path_key = view.read_with(&visual, |view, _| {
        view.debug.breakpoints.tree.rows()[3].key.clone()
    });
    visual.simulate_keystrokes("enter");
    draw(&mut visual);
    view.read_with(&visual, |view, _| {
        let tree = &view.debug.breakpoints.tree;
        assert!(matches!(tree.get(&tree.rows()[2].key), Some(Row::Line(line)) if line.row == 3));
    });
    view.update(&mut visual, |view, cx| {
        view.documents.breakpoints.rekey(&old, &new);
        cx.notify();
    });
    draw(&mut visual);
    view.read_with(&visual, |view, _| {
        let tree = &view.debug.breakpoints.tree;
        assert!(tree.get(&path_key).is_none());
        assert!(matches!(tree.get(&tree.rows()[3].key), Some(Row::File { path, .. }) if path == Path::new("renamed.js")));
    });
}

#[gpui::test]
fn the_list_scenes_are_ready_and_paint_in_both_themes(cx: &mut TestAppContext) {
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (name, populated) in [
            ("debug-breakpoints-list", true),
            ("debug-breakpoints-empty", false),
        ] {
            let fixture = Fixture::new(cx, true);
            fs::write(fixture.project.join(KINDS_FILE), KINDS_SOURCE).unwrap();
            if populated {
                fs::write(fixture.project.join(LIST_SECOND_FILE), KINDS_SOURCE).unwrap();
            }
            let view = fixture.view(cx);
            let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
            visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
            let [Step::ShowShell, Step::Breakpoints(kind)] = scenes::find(name).unwrap().steps
            else {
                panic!("expected breakpoint scene");
            };
            for _ in 0..8 {
                visual.update(|window, cx| {
                    view.update(cx, |view, cx| {
                        if !view.breakpoint_scene_ready(*kind) {
                            view.arrange_breakpoint_scene(*kind, &fixture.project, window, cx);
                        }
                    });
                });
                draw(&mut visual);
            }
            assert!(view.read_with(&visual, |view, _| view.breakpoint_scene_ready(*kind)));
            if populated {
                let row = visual.debug_bounds("debug-breakpoint-row-2").unwrap();
                assert_eq!(
                    row.size.width,
                    visual
                        .debug_bounds("debug-breakpoints-list")
                        .unwrap()
                        .size
                        .width
                );
                assert!(visual.debug_bounds("debug-breakpoint-message-2").is_some());
                assert!(visual.debug_bounds("debug-breakpoint-row-6").is_some());
                assert!(visual.debug_bounds("debug-breakpoint-row-7").is_none());
            } else {
                assert!(visual.debug_bounds("debug-breakpoints-empty").is_some());
            }
        }
    }
}

#[gpui::test]
fn the_exception_group_is_first_and_space_toggles_a_filter(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = open_list(cx);
    assert!(
        visual.debug_bounds("debug-exception-group").unwrap().top()
            < visual.debug_bounds("debug-breakpoint-row-3").unwrap().top()
    );
    click(&mut visual, "debug-exception-filter-uncaught");
    assert!(view.read_with(&visual, |view, _| {
        view.debug.controller.exception_enabled("uncaught")
    }));
    visual.simulate_keystrokes("space");
    draw(&mut visual);
    assert!(!view.read_with(&visual, |view, _| {
        view.debug.controller.exception_enabled("uncaught")
    }));
}

#[gpui::test]
fn exception_rows_show_with_no_breakpoints_and_no_session(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    reveal(&mut visual);
    assert!(!view.read_with(&visual, |view, _| view.debug.controller.live()));
    let empty = visual.debug_bounds("debug-breakpoints-empty").unwrap();
    for selector in [
        "debug-exception-filter-all",
        "debug-exception-filter-uncaught",
    ] {
        assert!(visual.debug_bounds(selector).unwrap().bottom() <= empty.top());
    }
}

#[gpui::test]
fn the_exception_scene_is_ready_and_paints_in_both_themes(cx: &mut TestAppContext) {
    let scene = scenes::find("debug-breakpoints-exceptions").unwrap();
    let [Step::ShowShell, Step::Breakpoints(kind)] = scene.steps else {
        panic!("expected breakpoint scene");
    };
    for appearance in [Appearance::Dark, Appearance::Light] {
        let fixture = Fixture::new(cx, true);
        fs::write(fixture.project.join(KINDS_FILE), KINDS_SOURCE).unwrap();
        let view = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for _ in 0..8 {
            visual.update(|window, cx| {
                view.update(cx, |view, cx| {
                    if !view.breakpoint_scene_ready(*kind) {
                        view.arrange_breakpoint_scene(*kind, &fixture.project, window, cx);
                    }
                });
            });
            draw(&mut visual);
        }
        assert!(view.read_with(&visual, |view, _| view.breakpoint_scene_ready(*kind)));
        assert!(visual.debug_bounds("debug-exception-group").is_some());
        assert!(
            visual
                .debug_bounds("debug-exception-description-uncaught")
                .is_some()
        );
        assert!(visual.debug_bounds("debug-breakpoint-row-3").is_some());
    }
}

#[gpui::test]
fn the_perf_workload_paints_the_fixture_scrolls_and_toggles_the_group(cx: &mut TestAppContext) {
    use crate::measurement::{self, record, tests::SessionGuard};
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let _session = SessionGuard::new();
    let mut frame = |update: &mut dyn FnMut(
        &mut Foundation,
        &mut gpui::Window,
        &mut gpui::Context<Foundation>,
    )| {
        let start = measurement::now();
        visual.update(|window, app| view.update(app, |view, cx| update(view, window, cx)));
        draw(&mut visual);
        let submitted = measurement::now();
        record(|m| m.submitted(start, submitted, None, None));
    };
    frame(&mut |view, window, cx| view.begin_perf_debug_breakpoints(window, cx).unwrap());
    assert_eq!(
        record(|m| m.debug_breakpoints.as_ref().unwrap().fixture_rendered()),
        Some(true)
    );
    frame(&mut |view, _, cx| view.scroll_perf_debug_breakpoints(30, cx));
    assert_eq!(
        record(|m| m.debug_breakpoints.as_ref().unwrap().scroll_ms.len()),
        Some(1)
    );
    for expected in 1..=2 {
        frame(&mut |view, _, cx| view.toggle_perf_debug_breakpoints(cx));
        assert_eq!(
            record(|m| m.debug_breakpoints.as_ref().unwrap().toggle_ms.len()),
            Some(expected)
        );
    }
}

#[gpui::test]
fn file_groups_are_project_relative_through_a_tmp_symlink_root(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let temporary = tempfile::Builder::new()
        .prefix("tempest-breakpoints-link-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path().to_owned();
    let canonical = root.canonicalize().unwrap();
    assert_ne!(canonical, root, "/tmp should be a symlinked root");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/server.js"),
        "const a = 1;\nconsole.log(a);\n",
    )
    .unwrap();
    view.update(&mut visual, |view, cx| {
        view.open_project(root.clone(), cx);
        view.open_document(root.join("src/server.js"), cx);
    });
    draw(&mut visual);
    view.update(&mut visual, |view, cx| {
        view.toggle_breakpoint_at(1, cx);
        parked(view, &canonical.join("lib/parked.js"), [0, 2]);
        cx.notify();
    });
    reveal(&mut visual);
    let files = view.read_with(&visual, |view, _| {
        let tree = &view.debug.breakpoints.tree;
        tree.rows()
            .iter()
            .filter_map(|row| match tree.get(&row.key) {
                Some(Row::File { path, count }) => Some(format!("{} ({count})", path.display())),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(files, ["lib/parked.js (2)", "src/server.js (1)"]);
}

#[gpui::test]
fn an_external_breakpoint_can_be_removed_from_the_list(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = open_list(cx);
    let external = fixture.project.parent().unwrap().join("outside.js");
    view.update(&mut visual, |view, cx| {
        parked(view, &external, [19]);
        cx.notify();
    });
    draw(&mut visual);
    assert!(visual.debug_bounds("debug-breakpoint-row-6").is_some());
    click(&mut visual, "debug-breakpoint-check-6");
    visual.simulate_keystrokes("delete");
    draw(&mut visual);
    assert!(visual.debug_bounds("debug-breakpoint-row-6").is_none());
    view.read_with(&visual, |view, _| {
        assert!(view.documents.breakpoints.parked().next().is_none());
    });
}
