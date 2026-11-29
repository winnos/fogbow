use crate::{
    foundation::Foundation,
    input::tests::setup,
    recent_locations::{READ_GATE, Session, Snippet},
    state::{
        focus::FocusRegion,
        navigation::{Direction, Location},
        scenes::NavScene,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Bounds, Entity, EntityInputHandler, TestAppContext, VisualTestContext, point, size};
use std::path::Path;
use tempest_project::DocumentKey;

struct Work {
    temp: tempfile::TempDir,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Work {
    fn new(cx: &mut TestAppContext, source: &str) -> Self {
        let (temp, owner, visual) = setup(cx, source.as_bytes());
        Self {
            temp,
            owner,
            visual,
        }
    }

    fn file(&self, name: &str, text: &str, byte: usize) -> Location {
        let path = self.temp.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        Location {
            key: DocumentKey::new(path).unwrap(),
            byte,
        }
    }

    fn seed(&mut self, places: &[Location]) {
        self.owner.update(&mut self.visual, |view, cx| {
            for place in places {
                view.history.record_visit(place.clone());
            }
            cx.notify();
        });
        self.visual.run_until_parked();
    }

    fn active(&self) -> Location {
        self.owner.read_with(&self.visual, |view, _| {
            Location::active(&view.documents).unwrap()
        })
    }

    fn press(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn open(&mut self) {
        self.press("cmd-shift-e");
        assert!(self.visual.debug_bounds("recent-locations").is_some());
    }

    fn session<T>(&self, read: impl FnOnce(&Session) -> T) -> T {
        self.owner.read_with(&self.visual, |view, _| {
            read(view.recent_locations().unwrap())
        })
    }

    fn mark(&mut self, text: &str) {
        self.visual.update(|window, app| {
            self.owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx);
            });
        });
        self.visual.run_until_parked();
    }
}

#[gpui::test]
fn the_shortcut_lists_recent_places_newest_first(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let older = work.file("older.ts", "older", 0);
    let newer = work.file("newer.ts", "newer", 0);
    work.seed(&[older.clone(), newer.clone()]);
    work.open();
    work.session(|session| {
        let places: Vec<_> = session
            .shown
            .iter()
            .map(|&index| &session.entries[index].recent.location)
            .collect();
        assert_eq!(places, [&newer, &older]);
    });
    assert!(work.visual.debug_bounds("recent-locations-row-0").is_some());
    assert!(work.visual.debug_bounds("recent-locations-row-1").is_some());
}

#[gpui::test]
fn paths_are_project_relative_even_through_a_symlinked_root(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let project = work.temp.path().join("project");
    let alias = work.temp.path().join("alias");
    let place = work.file("project/src/ledger.ts", "ledger", 0);
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    for root in [project, alias] {
        work.owner
            .update(&mut work.visual, |view, cx| view.open_project(root, cx));
        work.seed(std::slice::from_ref(&place));
        work.open();
        work.session(|session| assert_eq!(session.entries[0].path, "src/ledger.ts"));
        assert!(
            work.visual
                .debug_bounds("recent-locations-path-src/ledger.ts")
                .is_some()
        );
        work.press("escape");
    }
}

#[gpui::test]
fn empty_history_shows_the_empty_message(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    work.open();
    assert!(work.visual.debug_bounds("No recent locations").is_some());
    work.press("enter");
    work.session(|session| assert!(session.shown.is_empty()));
}

#[gpui::test]
fn enter_reopens_a_closed_file_and_records_one_back_entry(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let target = work.file("closed.ts", "😀closed", 4);
    work.press("end");
    let origin = work.active();
    work.seed(std::slice::from_ref(&target));
    work.open();
    work.press("enter");
    assert_eq!(work.active(), target);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations().is_none());
        assert!(view.editor_focused());
        assert_eq!(view.history.target(Direction::Back), Some(&origin));
    });
    work.press("cmd-[");
    assert_eq!(work.active(), origin);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.history.target(Direction::Back).is_none());
    });
}

#[gpui::test]
fn escape_closes_without_moving_the_caret_and_reopen_takes_a_new_snapshot(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let older = work.file("older.ts", "older", 0);
    let newer = work.file("newer.ts", "newer", 0);
    work.press("end");
    let origin = work.active();
    work.seed(&[older]);
    work.open();
    work.press("escape");
    assert_eq!(work.active(), origin);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations.is_none());
        assert!(view.editor_focused());
    });
    work.seed(std::slice::from_ref(&newer));
    work.open();
    work.session(|session| assert_eq!(session.entries[0].recent.location, newer));
}

#[gpui::test]
fn a_cached_outline_supplies_the_crumb_but_a_closed_file_has_none(cx: &mut TestAppContext) {
    let mut harness = crate::outline_tests::Harness::with_default_settings(cx);
    harness.until(|view| view.active_outline().1.is_some());
    let path = harness.fixture.root.join("closed.ts");
    std::fs::write(&path, "closed").unwrap();
    let closed = Location {
        key: DocumentKey::new(path).unwrap(),
        byte: 0,
    };
    harness.owner.update(&mut harness.visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let open = Location {
            key: doc.key().unwrap().clone(),
            byte: doc.buffer.as_ref().unwrap().line_to_byte(1) + 4,
        };
        view.history.record_visit(closed);
        view.history.record_visit(open);
        cx.notify();
    });
    harness.press("cmd-shift-e");
    harness.owner.read_with(&harness.visual, |view, _| {
        let session = view.recent_locations().unwrap();
        assert_eq!(session.entries[0].crumb, "Outer › run");
        assert!(session.entries[1].crumb.is_empty());
    });
    assert!(
        harness
            .visual
            .debug_bounds("recent-locations-crumb-0")
            .is_some()
    );
    assert!(
        harness
            .visual
            .debug_bounds("recent-locations-crumb-1")
            .is_none()
    );
    harness.close();
}

#[gpui::test]
fn an_open_file_uses_the_unsaved_buffer_for_its_snippet(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "on disk\nsecond\nthird\nfourth");
    work.visual.simulate_input("unsaved ");
    work.open();
    work.session(|session| {
        let Snippet::Lines { buffer, .. } = &session.entries[0].snippet else {
            panic!("expected the open file's snippet");
        };
        assert_eq!(buffer.line(0).unwrap().to_string(), "unsaved on disk\n");
    });
    assert_eq!(
        std::fs::read_to_string(work.temp.path().join("a.ts")).unwrap(),
        "on disk\nsecond\nthird\nfourth"
    );
}

#[gpui::test]
fn a_closed_file_loads_in_the_background_and_keeps_its_row_height(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("closed.ts", "old content", 0);
    work.seed(&[place]);
    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    let pending = work.visual.debug_bounds("recent-locations-row-0").unwrap();
    work.session(|session| assert!(matches!(session.entries[0].snippet, Snippet::Pending)));
    std::fs::write(work.temp.path().join("closed.ts"), "new content").unwrap();
    release.send(()).unwrap();
    work.visual.run_until_parked();
    work.session(|session| {
        let Snippet::Lines { buffer, .. } = &session.entries[0].snippet else {
            panic!("expected the closed file's snippet");
        };
        assert_eq!(buffer.serialize(), "new content");
    });
    assert_eq!(
        work.visual
            .debug_bounds("recent-locations-row-0")
            .unwrap()
            .size,
        pending.size
    );
}

#[gpui::test]
fn a_deleted_file_has_a_static_missing_message(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("removed.ts", "gone", 0);
    std::fs::remove_file(place.key.path()).unwrap();
    work.seed(&[place]);
    work.open();
    work.session(|session| assert!(matches!(session.entries[0].snippet, Snippet::Missing)));
    assert!(work.visual.debug_bounds("File no longer exists").is_some());
}

#[gpui::test]
fn the_place_line_is_marked_and_surrounded_by_code(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "one\ntwo\nthree\nfour\nfive\nsix\n");
    let mut place = work.active();
    place.byte = "one\ntwo\n".len();
    work.seed(&[place]);
    work.open();
    work.session(|session| {
        let Snippet::Lines {
            lines, caret_line, ..
        } = &session.entries[0].snippet
        else {
            panic!("expected a snippet");
        };
        assert_eq!(*lines, 1..5);
        assert_eq!(*caret_line, 2);
    });
    assert!(
        work.visual
            .debug_bounds("recent-locations-marked-0-2")
            .is_some()
    );
    assert!(
        work.visual
            .debug_bounds("recent-locations-marked-0-1")
            .is_none()
    );
}

#[gpui::test]
fn a_short_file_at_its_first_line_keeps_the_full_row_height(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "one\ntwo\nthree\nfour\nfive");
    let long = work.active();
    let short = work.file("short.ts", "one", 0);
    work.seed(&[long, short]);
    work.open();
    let short_row = work.visual.debug_bounds("recent-locations-row-0").unwrap();
    let long_row = work.visual.debug_bounds("recent-locations-row-1").unwrap();
    assert_eq!(short_row.size.height, long_row.size.height);
    assert_eq!(short_row.bottom(), long_row.top());
    assert!(
        work.visual
            .debug_bounds("recent-locations-marked-0-0")
            .is_some()
    );
    for selector in [
        "recent-locations-line-1-1",
        "recent-locations-line-1-2",
        "recent-locations-line-1-3",
    ] {
        assert!(work.visual.debug_bounds(selector).is_some());
    }
}

#[gpui::test]
fn switching_to_another_popup_discards_a_pending_load(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("closed.ts", "pending", 0);
    work.seed(&[place]);
    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    work.press("cmd-shift-p");
    assert!(work.visual.debug_bounds("picker-panel").is_some());
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations.is_none())
    });
    assert!(release.send(()).is_err());
    work.press("escape");
    work.open();
    work.session(|session| assert!(matches!(session.entries[0].snippet, Snippet::Lines { .. })));
}

fn with_query_fixture(cx: &mut TestAppContext) -> Work {
    let mut work = Work::new(cx, "active");
    let matches = work.file("ledger.ts", "bộ nhớ", 0);
    let other = work.file("other.ts", "other", 0);
    work.seed(&[matches, other]);
    work.open();
    work
}

#[gpui::test]
fn marked_text_paints_an_underline_and_filters_before_commit(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    work.mark("ộ");
    work.session(|session| {
        assert_eq!(session.shown.len(), 1);
        assert!(
            session.entries[session.shown[0]]
                .path
                .ends_with("ledger.ts")
        );
    });
    work.visual.update(|window, app| {
        work.owner.update(app, |view, cx| {
            let input = view.line_input.as_ref().unwrap();
            assert_eq!(input.buffer.serialize(), "");
            assert_eq!(input.text(), "ộ");
            let mark = view
                .bounds_for_range(0..1, view.input.line_bounds.unwrap(), window, cx)
                .unwrap();
            let adapter = cx.global::<ThemeAdapter>();
            let hairline = length(adapter.scales.border.hairline);
            let underline = Bounds::new(
                point(mark.origin.x, mark.bottom() - hairline),
                size(mark.size.width, hairline),
            );
            let snapped = Bounds::from_corners(
                window.pixel_snap_point(underline.origin),
                window.pixel_snap_point(underline.bottom_right()),
            )
            .scale(window.scale_factor());
            assert!(window.painted_quads().iter().any(|quad| {
                quad.background == color(adapter.theme.color.text_primary).into()
                    && quad.bounds == snapped
            }));
        });
    });
}

#[gpui::test]
fn enter_while_composing_commits_only_the_query(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    let origin = work.active();
    work.mark("ộ");
    work.press("enter");
    assert_eq!(work.active(), origin);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations().is_some());
        let input = view.line_input.as_ref().unwrap();
        assert_eq!(input.buffer.serialize(), "ộ");
        assert!(input.composition().is_none());
    });
    work.press("enter");
    assert!(work.active().key.path().ends_with(Path::new("ledger.ts")));
}

#[gpui::test]
fn escape_while_composing_clears_only_the_mark(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    work.visual.simulate_input("led");
    work.mark("ộ");
    assert!(work.visual.debug_bounds("No matching locations").is_some());
    work.press("escape");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.recent_locations().unwrap().shown.len(), 1);
        let input = view.line_input.as_ref().unwrap();
        assert_eq!(input.text(), "led");
        assert!(input.composition().is_none());
    });
}

#[gpui::test]
fn tab_while_composing_keeps_the_mark_and_query_focus(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    work.mark("ộ");
    work.press("tab");
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations().is_some());
        assert!(view.focus.owns(FocusRegion::Query));
        assert_eq!(
            view.line_input
                .as_ref()
                .unwrap()
                .composition()
                .unwrap()
                .text,
            "ộ"
        );
    });
}

#[gpui::test]
fn a_filtered_out_pending_file_is_reconsidered_when_its_code_loads(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("closed.ts", "const credit = 7;", 0);
    work.seed(&[place]);
    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    work.visual.simulate_input("credit");
    work.session(|session| assert!(session.shown.is_empty()));
    release.send(()).unwrap();
    work.visual.run_until_parked();
    work.session(|session| assert_eq!(session.shown, [0]));
    assert!(work.visual.debug_bounds("recent-locations-row-0").is_some());
}

#[gpui::test]
fn a_loaded_snippet_preserves_the_selected_match(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "const credit = 1;");
    let first = work.active();
    let second = work.file("second.ts", "const credit = 2;", 0);
    let closed = work.file("closed.ts", "const credit = 3;", 0);
    work.owner.update(&mut work.visual, |view, cx| {
        view.navigate_to_location(second.clone(), cx);
    });
    work.visual.run_until_parked();
    assert_eq!(work.active(), second);
    work.seed(&[first.clone(), second, closed]);

    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    work.visual.simulate_input("credit");
    work.press("down");

    let selected = |work: &Work| {
        work.owner.read_with(&work.visual, |view, _| {
            let state = &view.popup.as_ref().unwrap().state;
            let index = state.filtered[state.selected.unwrap()].index;
            view.recent_locations().unwrap().entries[index]
                .recent
                .location
                .clone()
        })
    };
    work.session(|session| assert_eq!(session.shown.len(), 2));
    assert_eq!(selected(&work), first);
    release.send(()).unwrap();
    work.visual.run_until_parked();
    work.session(|session| assert_eq!(session.shown.len(), 3));
    assert_eq!(
        selected(&work),
        first,
        "a newly matched row must preserve the selection"
    );
}

#[gpui::test]
fn filters_the_painted_snippet_but_ignores_hidden_code(cx: &mut TestAppContext) {
    let source = format!("VISIBLE_PREFIX {} hidden_suffix", "x".repeat(4096));
    let mut work = Work::new(cx, &source);
    let place = work.active();
    work.seed(&[place]);
    work.open();
    work.visual.simulate_input("hidden_suffix");
    work.session(|session| {
        assert!(session.shown.is_empty(), "hidden code must not match");
    });
    assert!(work.visual.debug_bounds("No matching locations").is_some());
    work.press("cmd-a");
    work.visual.simulate_input("visible_prefix");
    work.session(|session| assert_eq!(session.shown, [0]));
}

#[gpui::test]
fn the_recent_location_scenes_wait_for_the_server_and_visible_snippets(cx: &mut TestAppContext) {
    use crate::state::lsp::Event;
    use tempest_lsp::progress::{Progress, Token};

    let mut harness = crate::outline_tests::Harness::with_default_settings(cx);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    for name in [
        crate::nav_scenes::OUTLINE_FILE,
        crate::nav_scenes::CALLERS_FILE,
        "src/session/store.ts",
    ] {
        let path = harness.fixture.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(name), path).unwrap();
    }
    let root = harness.fixture.root.canonicalize().unwrap();
    let outline_path = root.join(crate::nav_scenes::OUTLINE_FILE);
    harness.answer(
        ".answer",
        serde_json::json!([crate::outline_tests::symbol(
            "NavigationLedger",
            5,
            0,
            9,
            vec![crate::outline_tests::symbol(
                "currentBalance",
                6,
                7,
                8,
                vec![]
            )],
        )]),
    );
    let arrange = |harness: &mut crate::outline_tests::Harness, kind| {
        harness.visual.update(|window, app| {
            harness.owner.update(app, |view, cx| {
                assert!(!view.nav_scene_ready(kind));
                view.arrange_nav_scene(kind, &root, window, cx);
            });
        });
    };
    arrange(&mut harness, NavScene::RecentLocations);
    harness.until(|view| {
        view.documents
            .active()
            .is_some_and(|doc| doc.path == outline_path)
            && view.active_outline().1.is_some()
            && view.lsp_status.has_progress()
    });
    arrange(&mut harness, NavScene::RecentLocations);
    harness.owner.update(&mut harness.visual, |view, cx| {
        assert!(view.recent_locations().is_none());
        view.receive_language_event(
            view.lsp_epoch,
            Event::Progress(Progress {
                server: view.lsp_status.server.unwrap(),
                token: Token::String("load".into()),
                title: "Loading project".into(),
                message: None,
                percentage: None,
                done: true,
            }),
            cx,
        );
    });
    use crate::state::scenes::{Step, find};

    let changed_scene = find("recent-locations-changed").unwrap();
    assert!(changed_scene.tree_required);
    assert!(changed_scene.steps.contains(&Step::MainTree));
    let Some(Step::Nav(changed)) = changed_scene.steps.last() else {
        panic!("expected navigation scene");
    };
    for (kind, paths, marked) in [
        (NavScene::RecentLocationsEmpty, [].as_slice(), false),
        (
            NavScene::RecentLocations,
            [
                "src/navigation/outline.ts",
                "src/session/store.ts",
                "src/navigation/callers.ts",
            ]
            .as_slice(),
            false,
        ),
        (
            NavScene::RecentLocationsFiltered,
            ["src/navigation/outline.ts", "src/navigation/callers.ts"].as_slice(),
            false,
        ),
        (
            NavScene::RecentLocationsTelex,
            ["src/session/store.ts"].as_slice(),
            true,
        ),
        (
            *changed,
            ["src/navigation/outline.ts", "src/session/store.ts"].as_slice(),
            false,
        ),
    ] {
        let (release, wait) = tokio::sync::oneshot::channel();
        if !paths.is_empty() {
            READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
        }
        arrange(&mut harness, kind);
        if !paths.is_empty() {
            harness.visual.run_until_parked();
            harness.owner.read_with(&harness.visual, |view, _| {
                assert!(!view.nav_scene_ready(kind));
                assert!(
                    view.recent_locations()
                        .unwrap()
                        .entries
                        .iter()
                        .any(|entry| matches!(entry.snippet, Snippet::Pending))
                );
            });
            release.send(()).unwrap();
        }
        harness.until(|view| view.nav_scene_ready(kind));
        harness.owner.read_with(&harness.visual, |view, _| {
            let session = view.recent_locations().unwrap();
            let shown: Vec<_> = session
                .shown
                .iter()
                .map(|&row| session.entries[row].path.as_str())
                .collect();
            assert_eq!(shown, paths);
            assert_eq!(session.changed_only, kind == *changed);
            assert_eq!(
                view.line_input.as_ref().unwrap().composition().is_some(),
                marked
            );
        });
        if kind == *changed {
            assert!(
                harness
                    .visual
                    .debug_bounds("Recently Changed Locations")
                    .is_some()
            );
        }
        harness.press(if marked { "escape escape" } else { "escape" });
    }
    harness.close();
}

fn with_changed_fixture(cx: &mut TestAppContext) -> Work {
    let mut work = Work::new(cx, "active");
    let visited = work.file("visited.ts", "visited", 0);
    work.seed(&[visited]);
    work.visual.simulate_input("changed ");
    work.open();
    work
}

#[gpui::test]
fn the_header_toggle_hides_visits_and_changes_the_title(cx: &mut TestAppContext) {
    let mut work = with_changed_fixture(cx);
    assert!(work.visual.debug_bounds("Recent Locations").is_some());
    let toggle = work
        .visual
        .debug_bounds("recent-locations-changed-only")
        .unwrap();
    work.visual
        .simulate_click(toggle.center(), Default::default());
    work.visual.run_until_parked();
    work.session(|session| {
        assert!(session.changed_only);
        assert_eq!(session.shown.len(), 1);
        assert!(session.entries[session.shown[0]].recent.changed);
    });
    assert!(
        work.visual
            .debug_bounds("Recently Changed Locations")
            .is_some()
    );
    assert!(work.visual.debug_bounds("recent-locations-row-1").is_none());
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.focus.owns(FocusRegion::Query));
    });
}

#[gpui::test]
fn show_changed_only_is_an_unchecked_then_checked_checkbox(cx: &mut TestAppContext) {
    let mut work = with_changed_fixture(cx);
    let assert_checked = |work: &mut Work, checked| {
        let bounds = work
            .visual
            .debug_bounds("recent-locations-changed-only-check")
            .expect("missing Show changed only checkbox");
        work.visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let edge = length(a.scales.metric.commit_checkbox_size);
            assert_eq!(bounds.size, size(edge, edge));
            let bounds = Bounds::from_corners(
                window.pixel_snap_point(bounds.origin),
                window.pixel_snap_point(bounds.bottom_right()),
            )
            .scale(window.scale_factor());
            let fill = color(a.theme.color.checkbox_fill_checked).into();
            let shows_checked_fill = window
                .painted_quads()
                .iter()
                .any(|quad| quad.bounds == bounds && quad.background == fill);
            assert_eq!(shows_checked_fill, checked);
        });
    };
    assert_checked(&mut work, false);
    work.press("cmd-shift-e");
    assert_checked(&mut work, true);
}

#[gpui::test]
fn the_second_shortcut_shows_changes_and_the_third_shows_all_places(cx: &mut TestAppContext) {
    let mut work = with_changed_fixture(cx);
    work.session(|session| assert!(session.shown.len() > 1));
    work.press("cmd-shift-e");
    work.session(|session| {
        assert!(session.changed_only);
        assert_eq!(session.shown.len(), 1);
    });
    work.press("cmd-shift-e");
    work.session(|session| {
        assert!(!session.changed_only);
        assert!(session.shown.len() > 1);
    });
}

#[gpui::test]
fn the_query_survives_switching_to_changed_only_and_back(cx: &mut TestAppContext) {
    let mut work = with_changed_fixture(cx);
    work.visual.simulate_input("visited");
    work.session(|session| assert_eq!(session.shown.len(), 1));
    work.press("cmd-shift-e");
    work.session(|session| assert!(session.shown.is_empty()));
    assert!(work.visual.debug_bounds("No matching locations").is_some());
    work.press("cmd-shift-e");
    work.session(|session| {
        assert_eq!(session.shown.len(), 1);
        assert!(
            session.entries[session.shown[0]]
                .path
                .ends_with("visited.ts")
        );
    });
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.line_input.as_ref().unwrap().text(), "visited");
    });
}

#[gpui::test]
fn backspace_with_an_empty_query_deletes_and_selects_the_next_place(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let oldest = work.file("oldest.ts", "oldest", 0);
    let middle = work.file("middle.ts", "middle", 0);
    let newest = work.file("newest.ts", "newest", 0);
    work.seed(&[oldest.clone(), middle, newest.clone()]);
    work.open();
    work.press("down backspace");
    work.session(|session| {
        let places: Vec<_> = session
            .shown
            .iter()
            .map(|&index| &session.entries[index].recent.location)
            .collect();
        assert_eq!(places, [&newest, &oldest]);
    });
    work.press("enter");
    assert_eq!(work.active(), oldest);
}

#[gpui::test]
fn backspace_with_a_nonempty_query_edits_the_query(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    work.visual.simulate_input("ledg");
    work.press("backspace");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.line_input.as_ref().unwrap().text(), "led");
        assert_eq!(view.recent_locations().unwrap().entries.len(), 2);
        assert_eq!(view.history.recent().len(), 2);
    });
}

#[gpui::test]
fn backspace_edits_the_marked_query_without_deleting_a_place(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    work.mark("ledger");
    work.press("backspace");
    work.owner.read_with(&work.visual, |view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert_eq!(input.buffer.serialize(), "");
        assert_eq!(input.composition().unwrap().text, "ledge");
        assert_eq!(view.recent_locations().unwrap().shown.len(), 1);
        assert_eq!(view.history.recent().len(), 2);
    });
}

#[gpui::test]
fn forward_delete_deletes_the_selected_match_with_a_nonempty_query(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    work.visual.simulate_input("ledger");
    work.press("delete");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.line_input.as_ref().unwrap().text(), "ledger");
        assert!(view.recent_locations().unwrap().shown.is_empty());
        assert_eq!(view.history.recent().len(), 1);
    });
    assert!(work.visual.debug_bounds("No matching locations").is_some());
}

#[gpui::test]
fn forward_delete_while_composing_preserves_the_mark_and_the_place(cx: &mut TestAppContext) {
    let mut work = with_query_fixture(cx);
    work.mark("ledger");
    work.press("delete");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(
            view.line_input
                .as_ref()
                .unwrap()
                .composition()
                .unwrap()
                .text,
            "ledger"
        );
        assert_eq!(view.recent_locations().unwrap().shown.len(), 1);
        assert_eq!(view.history.recent().len(), 2);
    });
}

#[gpui::test]
fn deleting_a_place_skips_its_line_in_back_forward_and_last_edit(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "current");
    let current = work.active();
    let older = work.file("older.ts", "older", 0);
    let place = work.file("place.ts", "place\nsecond line", 0);
    let later = Location {
        byte: 2,
        ..place.clone()
    };
    work.owner.update(&mut work.visual, |view, cx| {
        view.history.jumped(older.clone(), place.clone());
        view.history.jumped(place, current.clone());
        view.history
            .record_edit(older.clone(), &tempest_text::Buffer::new("older"));
        view.history
            .record_edit(later, &tempest_text::Buffer::new("place\nsecond line"));
        cx.notify();
    });
    work.visual.run_until_parked();
    work.open();
    work.visual.simulate_input("place.ts");
    work.press("delete escape cmd-[");
    assert_eq!(work.active(), older, "Back must skip the deleted line");
    work.press("cmd-]");
    assert_eq!(work.active(), current, "Forward must skip the deleted line");
    work.press("cmd-shift-backspace");
    assert_eq!(work.active(), older, "Last Edit must skip the deleted line");
}

#[gpui::test]
fn deleting_the_last_place_replaces_the_row_with_the_empty_message(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("place.ts", "place", 0);
    work.seed(&[place]);
    work.open();
    work.press("backspace");
    assert!(work.visual.debug_bounds("No recent locations").is_some());
    assert!(work.visual.debug_bounds("recent-locations-row-0").is_none());
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.history.recent().is_empty());
    });
}

#[gpui::test]
fn deleting_a_pending_place_skips_its_line_in_back_history(cx: &mut TestAppContext) {
    delete_pending_place(cx, false);
}

#[gpui::test]
fn deleting_a_pending_place_finishes_after_the_popup_closes(cx: &mut TestAppContext) {
    delete_pending_place(cx, true);
}

fn delete_pending_place(cx: &mut TestAppContext, close_while_pending: bool) {
    let mut work = Work::new(cx, "current");
    let current = work.active();
    let place = work.file("place.ts", "place\nsecond line", 0);
    work.owner.update(&mut work.visual, |view, cx| {
        view.navigate_to_location(place.clone(), cx);
    });
    work.visual.run_until_parked();
    work.visual.update(|window, app| {
        work.owner.update(app, |view, cx| {
            view.navigate_outline_byte(2, true, window, cx);
            view.navigate_outline_byte(4, true, window, cx);
        });
    });
    work.visual.run_until_parked();
    work.press("cmd-w");
    assert_eq!(work.active(), current);

    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    work.session(|session| {
        assert_eq!(
            session.entries[0].recent.location,
            Location {
                byte: 4,
                ..place.clone()
            }
        );
        assert!(matches!(session.entries[0].snippet, Snippet::Pending));
    });
    work.press("backspace");
    work.session(|session| {
        assert!(
            session
                .entries
                .iter()
                .all(|entry| entry.recent.location.key != place.key)
        );
    });
    if close_while_pending {
        work.press("escape");
    }
    release.send(()).unwrap();
    work.visual.run_until_parked();
    if !close_while_pending {
        work.press("escape");
    }
    work.press("cmd-[");
    assert_eq!(
        work.active(),
        current,
        "Back must skip all columns on the deleted line"
    );
}

#[gpui::test]
fn deleting_a_pending_place_keeps_snippets_with_their_own_rows(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let older = work.file("older.ts", "older", 0);
    let newer = work.file("newer.ts", "newer", 0);
    work.seed(&[older.clone(), newer]);
    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    work.press("delete");
    release.send(()).unwrap();
    work.visual.run_until_parked();
    work.session(|session| {
        assert_eq!(session.entries.len(), 1);
        assert_eq!(session.entries[0].recent.location, older);
        let Snippet::Lines { buffer, .. } = &session.entries[0].snippet else {
            panic!("expected loaded snippet");
        };
        assert_eq!(buffer.serialize(), "older");
    });
}
