use std::{cell::RefCell, collections::BTreeMap, fs, path::Path, sync::mpsc};

use gpui::{
    Bounds, Entity, EntityInputHandler, Hsla, Modifiers, MouseButton, Pixels, Point, ScrollDelta,
    ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, point, size,
};
use tempest_git::Cancel;

use crate::{
    foundation::Foundation,
    git_gutter_tests::{click, marker_center},
    git_test_support::{Fixture, WAIT},
    git_tests::mount,
    state::{
        actions::ActionId,
        annotate::{Lane, UNCOMMITTED},
        editor::GutterLanes,
        git_window::Tab,
        scenes::GitScene,
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

type Gutter = (Bounds<Pixels>, Bounds<Pixels>, Bounds<Pixels>, Pixels);

#[derive(Default)]
struct Paint {
    bounds: Option<(Bounds<Pixels>, Bounds<Pixels>, Bounds<Pixels>, GutterLanes)>,
    gutter: BTreeMap<usize, Gutter>,
    cells: Vec<(usize, Bounds<Pixels>, bool, bool)>,
    ink: BTreeMap<usize, Hsla>,
    inline_author: Vec<(usize, String)>,
}

thread_local! {
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

pub(crate) fn observe_bounds(
    strip: Bounds<Pixels>,
    prepaint: Bounds<Pixels>,
    paint: Bounds<Pixels>,
    lanes: &GutterLanes,
) {
    PAINT.with_borrow_mut(|observed| {
        if let Some(observed) = observed {
            observed.bounds = Some((strip, prepaint, paint, lanes.clone()));
        }
    });
}

pub(crate) fn observe_gutter(
    line: usize,
    numbers: Bounds<Pixels>,
    run: Bounds<Pixels>,
    fold: Bounds<Pixels>,
    text: Pixels,
) {
    PAINT.with_borrow_mut(|observed| {
        if let Some(observed) = observed {
            observed.gutter.insert(line, (numbers, run, fold, text));
        }
    });
}

pub(crate) fn observe_cell(line: usize, bounds: Bounds<Pixels>, sticky: bool, continuation: bool) {
    PAINT.with_borrow_mut(|observed| {
        if let Some(observed) = observed {
            observed.cells.push((line, bounds, sticky, continuation));
        }
    });
}

pub(crate) fn observe_inline_author(line: usize, text: &str) {
    PAINT.with_borrow_mut(|observed| {
        if let Some(observed) = observed {
            observed.inline_author.push((line, text.to_owned()));
        }
    });
}

pub(crate) fn observe_ink(line: usize, ink: Hsla) {
    PAINT.with_borrow_mut(|observed| {
        if let Some(observed) = observed {
            observed.ink.insert(line, ink);
        }
    });
}

struct Workbench {
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Workbench {
    fn new(fixture: &Fixture, cx: &mut TestAppContext) -> Self {
        let owner = mount(fixture, cx);
        let window = cx.update(|app| app.windows()[0]);
        Self {
            owner,
            visual: VisualTestContext::from_window(window, cx),
        }
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut gpui::Window, &mut gpui::Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn paint(&mut self) -> Paint {
        self.visual.run_until_parked();
        PAINT.replace(Some(Paint::default()));
        self.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        PAINT.take().unwrap()
    }

    fn open(&mut self, path: &Path) {
        self.update(|view, window, cx| {
            view.open_document(path.to_owned(), cx);
            view.focus_editor(window, cx);
        });
        self.paint();
    }

    fn toggle(&mut self) {
        self.visual.dispatch_action(crate::actions::Annotate);
        self.paint();
        self.paint();
    }

    fn position(&mut self, line: usize) -> Point<Pixels> {
        self.paint()
            .cells
            .iter()
            .find(|cell| cell.0 == line)
            .unwrap()
            .1
            .center()
    }

    fn move_to(&mut self, line: usize) {
        let point = self.position(line);
        self.visual
            .simulate_mouse_move(point, None, Modifiers::default());
        self.paint();
        self.paint();
    }

    fn replace_first(&mut self) {
        self.update(|view, window, cx| {
            view.replace_text_in_range(Some(0..1), "X", window, cx);
        });
    }

    fn status(&mut self) {
        self.read(|view| {
            view.request_git_status();
            view.git.session.as_ref().unwrap().drain();
        });
        self.paint();
        self.paint();
    }

    fn blocked_blame(&mut self) -> (Cancel, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (started, reading) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let cancel = self.update(|view, _, cx| {
            view.git.before_blame = Some(Box::new(move || {
                started.send(()).unwrap();
                resume.recv_timeout(WAIT).unwrap();
            }));
            view.toggle_annotate(cx);
            view.documents
                .active()
                .unwrap()
                .annotate
                .read
                .as_ref()
                .unwrap()
                .cancel
                .clone()
        });
        (cancel, reading, release)
    }
}

fn opened(cx: &mut TestAppContext, source: &str) -> (Fixture, Workbench) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.ts", source);
    let mut work = Workbench::new(&fixture, cx);
    work.open(&fixture.root.join("cache.ts"));
    (fixture, work)
}

#[gpui::test]
fn ordinary_annotate_rows_use_the_age_tint_and_secondary_text(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "const first = 1;\nconst second = 2;\n");
    work.toggle();
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        let paint = work.paint();
        let ordinary = paint.cells.iter().find(|cell| cell.0 == 1).unwrap().1;
        work.visual.update(|window, cx| {
            let palette = &cx.global::<ThemeAdapter>().theme.color;
            assert_eq!(paint.ink[&0], color(palette.annotate_age_1));
            assert_eq!(paint.ink[&1], color(palette.text_secondary));
            let center = ordinary.center().scale(window.scale_factor());
            assert!(
                window.painted_quads().iter().any(|quad| {
                    quad.bounds.contains(&center)
                        && quad.content_mask.bounds.contains(&center)
                        && quad.background == color(palette.annotate_tint_1).into()
                }),
                "{appearance:?}: missing age tint at {center:?}"
            );
        });
    }
}

#[gpui::test]
fn existing_lanes_keep_their_offsets_from_the_legacy_origin(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "export const size = 12;\n");
    let off = work.paint();
    work.toggle();
    let on = work.paint();
    let (_, off_prepaint, off_paint, off_lanes) = off.bounds.unwrap();
    let (strip, on_prepaint, on_paint, on_lanes) = on.bounds.unwrap();
    assert!(strip.size.width > Pixels::ZERO);
    assert_eq!(off_paint, off_prepaint);
    assert_eq!(on_paint, on_prepaint);
    assert_eq!(strip.origin, off_paint.origin);
    assert_eq!(on_paint.origin.x, off_paint.origin.x + strip.size.width);
    assert_eq!(on_paint.right(), off_paint.right());
    assert_eq!(off_lanes.width, on_lanes.width);
    assert_eq!(off_lanes.diagnostics, on_lanes.diagnostics);
    assert_eq!(off_lanes.numbers, on_lanes.numbers);
    assert_eq!(off_lanes.change, on_lanes.change);
    assert_eq!(off_lanes.run, on_lanes.run);
    assert_eq!(off_lanes.fold, on_lanes.fold);
    let (numbers, run, fold, text) = off.gutter[&0];
    let (new_numbers, new_run, new_fold, new_text) = on.gutter[&0];
    for (off, on) in [(numbers, new_numbers), (run, new_run), (fold, new_fold)] {
        assert_eq!(off.size, on.size);
        let off = off.origin.x - off_paint.origin.x;
        let on = on.origin.x - on_paint.origin.x;
        assert!(f32::from(off - on).abs() < 0.001);
    }
    let off = text - off_paint.origin.x;
    let on = new_text - on_paint.origin.x;
    assert!(f32::from(off - on).abs() < 0.001);
}

#[gpui::test]
fn breakpoint_run_fold_and_change_clicks_still_hit_with_annotations_on(cx: &mut TestAppContext) {
    use crate::test_scenes::{GUTTER_FILE, GUTTER_SOURCE};
    let fixture = Fixture::new();
    let path = fixture.root.join(GUTTER_FILE);
    fixture.commit_file(
        GUTTER_FILE,
        &GUTTER_SOURCE.replace("checkout", "old checkout"),
    );
    fs::write(&path, GUTTER_SOURCE).unwrap();
    let mut work = Workbench::new(&fixture, cx);
    work.open(&path);
    work.update(|view, _, cx| {
        let version = view.documents.active().unwrap().version;
        view.tests.state.expect_listing(&path, version);
        assert!(view.tests.state.set_listed(
            &path,
            version,
            tempest_test::list_tests_for(tempest_test::RunnerKind::Vitest, &path, GUTTER_SOURCE),
        ));
        cx.notify();
    });
    work.toggle();
    let (number, run, fold, _) = work.paint().gutter[&0];
    assert!(run.size.width > Pixels::ZERO);
    click(&mut work.visual, run.center());
    assert!(work.read(|view| view.tests.menu_target.is_some()));
    work.update(|view, _, cx| view.clear_menu(cx));
    let change = marker_center(&mut work.visual, 0);
    click(&mut work.visual, change);
    assert_eq!(
        work.read(|view| view.hunk_popup.as_ref().unwrap().press.row),
        0
    );
    work.visual.simulate_keystrokes("escape");
    work.paint();
    click(
        &mut work.visual,
        point(number.right() - length(1.), number.center().y),
    );
    assert!(work.read(|view| view.documents.active().unwrap().breakpoints.at(0).is_some()));
    let at = fold.center();
    work.visual
        .simulate_mouse_move(at, None, Modifiers::default());
    work.paint();
    click(&mut work.visual, at);
    assert!(work.read(|view| {
        view.documents
            .active()
            .unwrap()
            .folds
            .iter()
            .next()
            .is_some()
    }));
}

#[gpui::test]
fn a_click_in_the_strip_opens_the_commit_in_the_log_and_sets_no_breakpoint(
    cx: &mut TestAppContext,
) {
    let (fixture, mut work) = opened(cx, "export const base = 12;\n");
    let oid = fixture.git(&["rev-parse", "HEAD"]);
    for i in 0..7 {
        fixture.commit_file("other.txt", &format!("{i}\n"));
    }
    work.status();
    work.update(|view, window, cx| {
        view.git.log.page_size = Some(2);
        view.apply_log_filters(
            crate::state::git_log::Filters {
                text: Some("other.txt".into()),
                ..Default::default()
            },
            cx,
        );
        view.show_git_tab(Tab::Log, window, cx);
        view.focus_editor(window, cx);
    });
    work.paint();
    work.paint();
    assert!(work.read(|view| !view.git.log.model.rows.is_empty() && view.git.log.idle()));
    work.toggle();
    let at = work.position(0);
    click(&mut work.visual, at);
    for _ in 0..6 {
        work.paint();
    }
    work.read(|view| {
        assert!(view.git_tab_showing(Tab::Log));
        assert!(view.git.log.filters.chips().is_empty());
        assert_eq!(view.git.log.model.selected_oid(), Some(oid.as_str()));
        assert!(view.git.log.model.selected.unwrap() >= 6);
        assert_eq!(view.git.log.details.oid.as_deref(), Some(oid.as_str()));
        assert!(
            matches!(&view.git.log.details.content, Some(Ok(details)) if details.summary.oid == oid)
        );
        assert!(
            view.documents
                .active()
                .unwrap()
                .breakpoints
                .rows()
                .is_empty()
        );
    });
}

#[gpui::test]
fn the_wheel_over_the_strip_scrolls_the_editor(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, &"export {};\n".repeat(180));
    work.toggle();
    let position = work.position(2);
    work.visual
        .simulate_mouse_move(position, None, Modifiers::default());
    work.visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(Pixels::ZERO, length(-75.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    assert_eq!(
        work.read(|view| view.documents.active().unwrap().viewport.borrow().y),
        75.
    );
}

#[gpui::test]
fn annotations_follow_folds_soft_wrap_and_the_sticky_header(cx: &mut TestAppContext) {
    let source = format!(
        "function alpha() {{\n  if (true) {{\n    call();\n  }}\n  const greeting = '{}';\n{}}}\n",
        "hello ".repeat(35),
        "  tick();\n".repeat(70),
    );
    let (_fixture, mut work) = opened(cx, &source);
    work.visual
        .simulate_resize(size(length(780.), length(460.)));
    work.update(|view, _, cx| {
        view.settings.soft_wrap = true;
        view.settings.sticky_lines = true;
        cx.notify();
    });
    work.toggle();
    let painted = work.paint();
    assert!(
        painted
            .cells
            .iter()
            .any(|&(line, _, _, continuation)| line == 4 && continuation)
    );
    let fold = painted.gutter[&1].2.center();
    work.visual
        .simulate_mouse_move(fold, None, Modifiers::default());
    work.paint();
    click(&mut work.visual, fold);
    assert!(work.read(|view| {
        view.documents
            .active()
            .unwrap()
            .folds
            .iter()
            .next()
            .is_some()
    }));
    assert!(!work.paint().cells.iter().any(|cell| cell.0 == 2));
    work.update(|view, _, cx| {
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        view.scroll_editor(0., 18. * line, cx);
    });
    let painted = work.paint();
    let sticky = painted
        .cells
        .iter()
        .find(|cell| cell.2)
        .expect("pinned annotation");
    assert_eq!(sticky.0, 0);
    assert!(
        painted
            .cells
            .iter()
            .filter(|cell| !cell.2)
            .all(|cell| cell.1.top() >= sticky.1.bottom())
    );
}

#[gpui::test]
fn typing_keeps_annotations_visible_and_starts_no_blame(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "first\nsecond\nthird\n");
    work.toggle();
    let (generation, old_lines) = work.read(|view| {
        let annotate = &view.documents.active().unwrap().annotate;
        (annotate.generation, annotate.ready().unwrap().lines.clone())
    });
    work.update(|view, window, cx| view.replace_text_in_range(Some(1..2), "X\nnew", window, cx));
    work.visual
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    work.paint();
    work.read(|view| {
        let doc = view.documents.active().unwrap();
        let rows = doc.annotate.ready().unwrap();
        assert_eq!(rows.version, doc.version);
        assert_eq!(
            rows.lines,
            [
                UNCOMMITTED,
                UNCOMMITTED,
                old_lines[1],
                old_lines[2],
                old_lines[3]
            ]
        );
        assert_eq!(doc.annotate.generation, generation);
        assert!(doc.annotate.read.is_none());
    });
    work.update(|view, _, cx| view.save_document(view.documents.active.unwrap(), cx));
    work.paint();
    work.status();
    work.read(|view| {
        let doc = view.documents.active().unwrap();
        assert!(doc.annotate.generation > generation);
        assert!(doc.annotate.read.is_none());
        assert!(!doc.dirty);
    });
}

#[gpui::test]
fn a_head_change_reruns_blame_without_a_watcher(cx: &mut TestAppContext) {
    let (fixture, mut work) = opened(cx, "export {};\n");
    work.toggle();
    let new_head = fixture.commit_file("cache.ts", "export {}; /* changed in HEAD */\n");
    work.status();
    work.read(|view| {
        let state = &view.documents.active().unwrap().annotate;
        assert_eq!(
            state.source.as_ref().unwrap().head.as_deref(),
            Some(new_head.as_str())
        );
        assert!(state.read.is_none());
        assert!(state.ready().unwrap().commit(0).unwrap().0.uncommitted);
    });
}

#[gpui::test]
fn power_save_blanks_the_lane_after_an_edit_and_the_explicit_toggle_still_runs(
    cx: &mut TestAppContext,
) {
    let (_fixture, mut work) = opened(cx, "export {};\n");
    work.update(|view, _, cx| view.set_power_save(true, cx));
    work.toggle();
    work.read(|view| assert!(view.documents.active().unwrap().annotate.ready().is_some()));
    work.replace_first();
    work.paint();
    work.read(|view| {
        let state = &view.documents.active().unwrap().annotate;
        assert!(matches!(state.lane, Lane::Paused));
        assert!(state.read.is_none());
    });
    work.update(|view, _, cx| view.set_power_save(false, cx));
    work.paint();
    work.paint();
    work.read(|view| assert!(view.documents.active().unwrap().annotate.ready().is_some()));
}

#[gpui::test]
fn a_write_finishing_during_blame_reruns_it(cx: &mut TestAppContext) {
    let (fixture, mut work) = opened(cx, "export {};\n");
    fs::write(fixture.root.join("stage.txt"), "stage this\n").unwrap();
    work.update(|view, _, cx| view.set_power_save(true, cx));
    let (_, reading, release) = work.blocked_blame();
    let generation = work.read(|view| view.documents.active().unwrap().annotate.generation);
    work.update(|view, _, _| {
        assert!(view.git_write(
            "Stage",
            false,
            move |repo, _, _| {
                reading.recv_timeout(WAIT).unwrap();
                repo.stage(&[Path::new("stage.txt")])
            },
            |_, result, _| result.unwrap(),
        ));
        assert!(view.git_write(
            "Check index",
            false,
            move |repo, _, _| {
                release.send(()).unwrap();
                repo.status()
            },
            |_, result, _| {
                result.unwrap();
            },
        ));
    });
    work.visual.run_until_parked();
    work.status();
    work.read(|view| {
        let state = &view.documents.active().unwrap().annotate;
        assert!(state.generation > generation);
        assert!(state.read.is_none());
        assert!(state.ready().is_some());
    });
}

#[gpui::test]
fn closing_the_document_cancels_blame(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "export {};\n");
    let (cancel, _reading, release) = work.blocked_blame();
    work.update(|view, _, cx| view.close_document(view.documents.active.unwrap(), cx));
    assert!(cancel.is_cancelled());
    release.send(()).unwrap();
    work.paint();
    assert!(work.read(|view| view.documents.active().is_none()));
}

#[gpui::test]
fn a_blame_already_in_flight_preserves_attribution_through_an_edit(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "first\nsecond\nthird\n");
    let (_cancel, _reading, release) = work.blocked_blame();
    let generation = work.read(|view| view.documents.active().unwrap().annotate.generation);
    work.replace_first();
    release.send(()).unwrap();
    work.paint();
    work.paint();
    work.read(|view| {
        let doc = view.documents.active().unwrap();
        let annotations = doc.annotate.ready().unwrap();
        assert_eq!(annotations.version, doc.version);
        assert_eq!(annotations.lines[0], UNCOMMITTED);
        assert!(
            annotations
                .commit(1)
                .is_some_and(|(commit, _)| !commit.uncommitted)
        );
        assert_eq!(doc.annotate.generation, generation);
    });
}

#[gpui::test]
fn a_project_switch_cancels_blame(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "export {};\n");
    let other = tempfile::tempdir().unwrap();
    let (cancel, _reading, release) = work.blocked_blame();
    work.update(|view, _, cx| view.open_project(other.path().to_owned(), cx));
    assert!(cancel.is_cancelled());
    release.send(()).unwrap();
    work.paint();
    assert!(work.read(|view| view.git.session.is_none()));
}

#[gpui::test]
fn right_click_in_the_strip_offers_close_annotations(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "export {};\n");
    work.toggle();
    let at = work.position(0);
    work.visual
        .simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    work.visual
        .simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    work.read(|view| {
        let submenu = view.menu.as_ref().unwrap().state.levels[0]
            .rows
            .iter()
            .find(|row| row.label.as_deref() == Some("Git"))
            .unwrap();
        let row = submenu.children.last().unwrap();
        assert_eq!(row.action, Some(ActionId::Annotate));
        assert_eq!(row.title(), "Close Annotations");
    });
    work.update(|view, window, cx| view.run_menu_action(ActionId::Annotate, window, cx));
    assert!(work.paint().cells.is_empty());
}

#[gpui::test]
fn the_hover_card_shows_the_summary_in_power_save_and_the_full_message_otherwise(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    let path = fixture.root.join("cache.ts");
    fs::write(&path, "export {};\n").unwrap();
    fixture.git(&["add", "cache.ts"]);
    fixture.git(&[
        "commit",
        "-m",
        "Summarize the cache",
        "-m",
        "Explain the cache policy.",
    ]);
    fs::write(&path, "export {};\n// Trial cache policy\n").unwrap();
    let oid = fixture.git(&["rev-parse", "HEAD"]);
    let mut work = Workbench::new(&fixture, cx);
    work.open(&path);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    work.toggle();
    work.move_to(0);
    assert!(work.visual.debug_bounds("annotate-hover-summary").is_some());
    assert!(work.visual.debug_bounds("annotate-hover-body").is_none());
    work.read(|view| {
        let state = &view.documents.active().unwrap().annotate;
        assert!(state.hover.is_some());
        assert!(state.detail_read.is_none());
        assert!(state.details.is_empty());
        assert_eq!(
            state.ready().unwrap().commit(0).unwrap().0.summary,
            "Summarize the cache"
        );
    });
    work.update(|view, _, cx| view.set_power_save(false, cx));
    work.paint();
    work.paint();
    assert!(work.visual.debug_bounds("annotate-hover-body").is_some());
    work.read(|view| {
        let state = &view.documents.active().unwrap().annotate;
        assert_eq!(
            state.details[&oid].body.trim_end(),
            "Explain the cache policy."
        );
    });
    work.move_to(1);
    assert!(work.visual.debug_bounds("annotate-hover").is_none());
}

#[gpui::test]
fn the_annotate_scenes_reach_ready(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let root = crate::prepare_git_annotate_fixture(directory.path()).unwrap();
    fixture.trust(&root);
    let mut work = Workbench::new(&fixture, cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for kind in [GitScene::Annotate, GitScene::AnnotateHover] {
            work.update(|view, window, cx| {
                view.lsp_environment.path = fixture.path_env.clone();
                view.arrange_git_scene(kind, &root, &fixture.support, window, cx);
            });
            work.visual.run_until_parked();
            work.status();
            for _ in 0..12 {
                work.update(|view, window, cx| view.advance_git_scene(kind, &root, window, cx));
                work.paint();
                if work.read(|view| view.git_scene_ready(kind) && view.active_syntax_ready()) {
                    break;
                }
            }
            work.read(|view| {
                assert!(view.git_scene_ready(kind), "{kind:?} in {appearance:?}");
                assert!(view.active_syntax_ready());
                let doc = view.documents.active().unwrap();
                let rows = doc.annotate.ready().unwrap();
                let mut ages: Vec<_> = (0..5).map(|line| rows.commit(line).unwrap().1).collect();
                ages.sort_unstable();
                assert_eq!(ages, [1, 2, 3, 4, 5]);
                assert!(rows.commit(5).unwrap().0.uncommitted);
            });
            assert!(!work.paint().cells.is_empty());
            if kind == GitScene::AnnotateHover {
                assert!(work.visual.debug_bounds("annotate-hover").is_some());
            }
            work.toggle();
        }
    }
}

#[gpui::test]
fn opening_a_file_runs_no_blame_while_the_setting_is_off(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("cache.ts", "export {};\n");
    let mut work = Workbench::new(&fixture, cx);
    work.update(|view, _, _| view.git.before_blame = Some(Box::new(|| {})));
    work.open(&fixture.root.join("cache.ts"));
    work.read(|view| {
        assert!(view.git.before_blame.is_some());
        let state = &view.documents.active().unwrap().annotate;
        assert!(state.read.is_none());
        assert!(state.ready().is_none());
    });
    assert!(work.paint().inline_author.is_empty());
}

#[gpui::test]
fn the_setting_runs_blame_for_the_active_file_but_not_in_power_save(cx: &mut TestAppContext) {
    let (fixture, mut work) = opened(cx, "// Cache\nexport {};\n");
    fixture.commit_file("retry.ts", "export {};\n");
    work.status();
    work.update(|view, _, cx| {
        view.set_power_save(true, cx);
        view.git.before_blame = Some(Box::new(|| {}));
        let mut settings = view.settings.clone();
        settings.git_annotate_inline_author = true;
        view.apply_settings(Ok(settings), cx);
    });
    assert!(work.paint().inline_author.is_empty());
    work.read(|view| assert!(view.git.before_blame.is_some()));

    work.update(|view, _, cx| view.set_power_save(false, cx));
    work.paint();
    let paint = work.paint();
    assert!(paint.cells.is_empty());
    assert_eq!(
        paint.inline_author,
        [(0, "Tempest Test · 2025-01-01 · cache.ts".into())]
    );
    work.read(|view| assert!(view.git.before_blame.is_none()));

    work.visual.simulate_keystrokes("down");
    assert_eq!(work.paint().inline_author[0].0, 1);
    work.visual.simulate_keystrokes("shift-right");
    assert!(work.paint().inline_author.is_empty());

    work.open(&fixture.root.join("retry.ts"));
    assert_eq!(
        work.paint().inline_author,
        [(0, "Tempest Test · 2025-01-01 · retry.ts".into())]
    );
    work.read(|view| {
        let previous = view
            .documents
            .tabs
            .iter()
            .find(|doc| doc.path.ends_with("cache.ts"))
            .unwrap();
        assert!(previous.annotate.read.is_none());
        assert!(previous.annotate.ready().is_none());
    });
    work.update(|view, _, cx| view.set_power_save(true, cx));
    assert!(work.paint().inline_author.is_empty());
}

#[gpui::test]
fn the_inline_author_and_settings_scenes_reach_ready(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let root = crate::prepare_git_annotate_fixture(directory.path()).unwrap();
    fixture.trust(&root);
    let mut work = Workbench::new(&fixture, cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for kind in [GitScene::VersionControlSettings, GitScene::InlineAuthor] {
            work.update(|view, window, cx| {
                view.lsp_environment.path = fixture.path_env.clone();
                view.arrange_git_scene(kind, &root, &fixture.support, window, cx);
            });
            work.visual.run_until_parked();
            work.status();
            for _ in 0..12 {
                work.update(|view, window, cx| view.advance_git_scene(kind, &root, window, cx));
                work.paint();
                if work.read(|view| view.git_scene_ready(kind)) {
                    break;
                }
            }
            assert!(
                work.read(|view| view.git_scene_ready(kind)),
                "{kind:?} in {appearance:?}"
            );
            match kind {
                GitScene::VersionControlSettings => {
                    assert!(
                        work.visual
                            .debug_bounds("settings-version-control-page")
                            .is_some()
                    );
                    work.visual.simulate_keystrokes("escape");
                }
                GitScene::InlineAuthor => {
                    assert!(work.read(|view| view.active_syntax_ready()));
                    let paint = work.paint();
                    assert!(paint.cells.is_empty());
                    assert_eq!(
                        paint.inline_author,
                        [(
                            0,
                            "An Nguyen · 2024-01-15 · Configure cache capacity".into()
                        )]
                    );
                }
                _ => unreachable!(),
            }
        }
    }
}

#[gpui::test]
fn power_save_does_not_rerun_blame_on_a_head_change_until_it_ends(cx: &mut TestAppContext) {
    let (fixture, mut work) = opened(cx, "export {};\n");
    let old_head = fixture.git(&["rev-parse", "HEAD"]).trim().to_owned();
    work.update(|view, _, cx| view.set_power_save(true, cx));
    work.toggle();
    work.read(|view| {
        let state = &view.documents.active().unwrap().annotate;
        assert!(state.ready().is_some());
        assert_eq!(
            state.source.as_ref().unwrap().head.as_deref(),
            Some(old_head.as_str())
        );
    });
    let new_head = fixture.commit_file("other.ts", "export {};\n");
    work.status();
    work.read(|view| {
        assert!(
            matches!(&view.git.state.repo, crate::state::git::Repo::Ready(ready)
                if ready.head.oid.as_deref() == Some(new_head.as_str())),
            "the status refresh did not reach the new HEAD"
        );
        let state = &view.documents.active().unwrap().annotate;
        assert!(state.read.is_none());
        assert_eq!(
            state.source.as_ref().unwrap().head.as_deref(),
            Some(old_head.as_str())
        );
    });
    work.update(|view, _, cx| view.set_power_save(false, cx));
    work.paint();
    work.paint();
    work.read(|view| {
        let state = &view.documents.active().unwrap().annotate;
        assert!(state.ready().is_some());
        assert_eq!(
            state.source.as_ref().unwrap().head.as_deref(),
            Some(new_head.as_str())
        );
    });
}

#[gpui::test]
fn context_click_below_annotations_keeps_the_selection(cx: &mut TestAppContext) {
    let (_fixture, mut work) = opened(cx, "export const a = 1;\nexport const b = 2;\n");
    work.toggle();
    let (strip, ..) = work.paint().bounds.unwrap();
    let at = strip.center();
    for (button, control) in [(MouseButton::Right, false), (MouseButton::Left, true)] {
        let selection = tempest_text::Selection {
            anchor: 22,
            head: 29,
        };
        work.update(|view, _, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.selections.selections = vec![selection];
            cx.notify();
        });
        work.paint();
        let modifiers = Modifiers {
            control,
            ..Modifiers::default()
        };
        work.visual.simulate_mouse_down(at, button, modifiers);
        work.visual.simulate_mouse_up(at, button, modifiers);
        work.read(|view| {
            assert!(view.editor_menu_visible());
            assert_eq!(
                view.documents.active().unwrap().selections.selections,
                [selection]
            );
        });
        work.update(|view, _, cx| view.clear_menu(cx));
    }
}
