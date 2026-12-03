use std::{fs, path::Path};

use gpui::{Entity, TestAppContext, VisualTestContext, point, size};
use serde_json::Value;

use crate::{
    actions::{ToggleDistractionFree, ToggleFullScreen, TogglePresentation, ToggleZen, ZoomIn},
    bookmarks_tests::Workbench,
    foundation::Foundation,
    state::{
        dock::{Side, ToolWindowId},
        focus::FocusRegion,
        settings::BreadcrumbsPlacement,
        view_mode::ViewMode,
    },
    theme_adapter::{length, zoom_editor},
};

fn open_window(
    cx: &mut TestAppContext,
    root: &Path,
    support: &Path,
) -> (Entity<Foundation>, VisualTestContext) {
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.config_directory = Some(support.into());
        view.open_project(root.to_owned(), cx);
        view
    });
    let owner = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.update(|window, app| window.draw(app).clear(app));
    (owner, visual)
}

fn layout_path(work: &Workbench) -> std::path::PathBuf {
    work.read(|view, _| {
        let root = view.canonical_file_operation_root.as_ref().unwrap();
        let key = tempest_project::path_key(root);
        view.config_directory
            .as_ref()
            .unwrap()
            .join("layout/v1")
            .join(format!("{key}.json"))
    })
}

#[gpui::test]
fn view_modes_remove_chrome_and_center_the_editor(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.root.join("notes.html");
    fs::write(&path, "<main><h1>Work</h1></main>").unwrap();
    work.open(&path);
    let width = length(1440.);
    work.visual.simulate_resize(size(width, length(900.)));
    work.update(|view, window, cx| {
        view.skip_native_view_mode();
        view.settings.navigation_bar_enabled = true;
        view.settings.breadcrumbs_enabled = true;
        view.settings.breadcrumbs_placement = BreadcrumbsPlacement::Top;
        view.show_tool_window(ToolWindowId::NpmScripts, window, cx);
        view.show_tool_window(ToolWindowId::Problems, window, cx);
        view.focus_editor(window, cx);
    });
    let chrome = [
        "titlebar",
        "navigation-bar",
        "stripe",
        "stripe-right",
        "dock-left",
        "dock-right",
        "dock",
        "statusbar",
        "tabstrip",
        "breadcrumbs-top",
    ];
    let max_width = work.read(|view, cx| {
        length(
            view.editor_theme(cx)
                .scales
                .metric
                .distraction_free_max_width,
        )
    });
    let before = work.read(|view, _| view.dock_layout());
    for mode in [
        ViewMode::DistractionFree,
        ViewMode::Zen,
        ViewMode::Presentation,
    ] {
        for selector in chrome {
            assert!(work.visual.debug_bounds(selector).is_some(), "{selector}");
        }
        work.update(|view, window, cx| view.set_view_mode(mode, window, cx));
        for selector in chrome {
            assert!(
                work.visual
                    .debug_bounds(selector)
                    .is_none_or(|bounds| bounds.size.height == length(0.)),
                "{selector} remained visible in {mode:?}"
            );
        }
        let editor = work.visual.debug_bounds("editor-column").unwrap();
        assert_eq!(editor.size.width, max_width);
        assert_eq!(editor.center().x, width / 2.);
        assert_eq!(editor.top(), length(0.));
        assert_eq!(editor.bottom(), length(900.));
        work.keys("cmd-1");
        assert!(work.visual.debug_bounds("dock-left").is_some());
        assert!(work.visual.debug_bounds("dock-right").is_none());
        assert!(work.visual.debug_bounds("dock").is_none());
        work.read(|view, _| {
            assert!(view.dock.showing(ToolWindowId::Project));
            assert!(view.focus.owns(FocusRegion::Tree));
        });
        work.update(|view, window, cx| view.set_view_mode(ViewMode::Normal, window, cx));
        work.read(|view, _| assert_eq!(view.dock_layout(), before));
    }
}

#[gpui::test]
fn view_modes_round_trip_without_rewriting_dock_rows(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let support = work.read(|view, _| view.config_directory.clone().unwrap());
    let layout = layout_path(&work);
    work.update(|view, window, cx| {
        view.move_tool_window(ToolWindowId::Run, Side::Right, window, cx);
        view.show_tool_window(ToolWindowId::Problems, window, cx);
        view.dock.set_maximized(true);
        view.flush_dock_layout();
    });
    let read = || serde_json::from_slice::<Value>(&fs::read(&layout).unwrap()).unwrap();
    let before = read();
    assert_eq!(before["docks"]["bottom"]["maximized"], true);
    assert_eq!(before["moved"]["run"], "right");
    for (mode, name, restored) in [
        (
            ViewMode::DistractionFree,
            "distraction-free",
            ViewMode::DistractionFree,
        ),
        (ViewMode::Zen, "zen", ViewMode::Zen),
        (ViewMode::Presentation, "normal", ViewMode::Normal),
    ] {
        work.update(|view, window, cx| {
            view.skip_native_view_mode();
            view.set_view_mode(mode, window, cx);
            view.flush_dock_layout();
        });
        let saved = read();
        assert_eq!(saved["view"]["mode"], name);
        for key in ["docks", "moved"] {
            assert_eq!(saved[key].to_string(), before[key].to_string());
        }
        let (other, mut visual) = open_window(cx, &work.root, &support);
        other.read_with(&visual, |view, _| {
            assert_eq!(view.view_mode.mode(), restored)
        });
        assert_eq!(
            visual.debug_bounds("titlebar").is_none(),
            restored.hides_chrome()
        );
        visual.update(|window, _| {
            assert_eq!(window.is_fullscreen(), restored == ViewMode::Zen);
        });
    }
    for legacy in [
        r#"{"version":1,"docks":{"left":{"visible":false}}}"#,
        r#"{"version":1,"view":{"mode":"unknown"}}"#,
    ] {
        fs::write(&layout, legacy).unwrap();
        let (other, visual) = open_window(cx, &work.root, &support);
        other.read_with(&visual, |view, _| {
            assert_eq!(view.view_mode.mode(), ViewMode::Normal)
        });
    }
}

#[gpui::test]
fn plain_full_screen_round_trips_and_external_changes_are_saved(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let support = work.read(|view, _| view.config_directory.clone().unwrap());
    let layout = layout_path(&work);
    work.update(|view, _, cx| {
        view.mark_dock_layout_dirty(cx);
        view.flush_dock_layout();
    });
    work.visual.dispatch_action(ToggleFullScreen);
    work.update(|view, _, _| view.flush_dock_layout());
    let read_mode = || {
        let saved: Value = serde_json::from_slice(&fs::read(&layout).unwrap()).unwrap();
        saved["view"]["mode"].as_str().unwrap().to_owned()
    };
    assert_eq!(read_mode(), "full-screen");
    let (_, mut reopened) = open_window(cx, &work.root, &support);
    reopened.update(|window, _| assert!(window.is_fullscreen()));
    assert!(reopened.debug_bounds("titlebar").is_some());

    for (native, persisted) in [(false, "normal"), (true, "full-screen")] {
        work.visual.update(|window, app| {
            window.toggle_fullscreen();
            window.bounds_changed(app);
            assert_eq!(window.is_fullscreen(), native);
        });
        work.update(|view, _, _| view.flush_dock_layout());
        assert_eq!(read_mode(), persisted);
    }

    work.visual.dispatch_action(ToggleDistractionFree);
    work.update(|view, _, _| view.flush_dock_layout());
    assert_eq!(read_mode(), "distraction-free");
    let (other, mut reopened) = open_window(cx, &work.root, &support);
    other.read_with(&reopened, |view, _| {
        assert_eq!(view.view_mode.mode(), ViewMode::DistractionFree);
    });
    reopened.update(|window, _| assert!(window.is_fullscreen()));
}

#[gpui::test]
fn view_mode_native_full_screen_actions_and_external_exit(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let check = |work: &mut Workbench, mode, full_screen| {
        work.update(|view, window, _| {
            assert_eq!(view.view_mode.mode(), mode);
            assert_eq!(window.is_fullscreen(), full_screen);
        });
    };
    work.visual.dispatch_action(ToggleFullScreen);
    check(&mut work, ViewMode::Normal, true);
    work.visual.dispatch_action(ToggleZen);
    check(&mut work, ViewMode::Zen, true);
    work.visual.dispatch_action(TogglePresentation);
    check(&mut work, ViewMode::Presentation, true);
    work.visual.dispatch_action(ToggleDistractionFree);
    check(&mut work, ViewMode::DistractionFree, false);
    work.visual.dispatch_action(ToggleZen);
    check(&mut work, ViewMode::Zen, true);
    work.visual.update(|window, app| {
        window.toggle_fullscreen();
        window.bounds_changed(app);
    });
    check(&mut work, ViewMode::Normal, false);
    work.visual.dispatch_action(ToggleZen);
    work.visual.dispatch_action(ToggleZen);
    check(&mut work, ViewMode::Normal, false);
    work.visual.dispatch_action(TogglePresentation);
    work.visual.dispatch_action(ToggleFullScreen);
    check(&mut work, ViewMode::Normal, false);
}

#[gpui::test]
fn presentation_view_mode_zooms_the_editor_and_its_input_in_one_window(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let support = work.read(|view, _| view.config_directory.clone().unwrap());
    let (other, other_visual) = open_window(cx, &work.root, &support);
    work.visual.update(|_, app| zoom_editor(Some(2), app));
    let font_size =
        |view: &Foundation, app: &gpui::App| view.editor_theme(app).scales.typography.code_md.size;
    let before = work.read(font_size);
    work.update(|view, _, _| view.skip_native_view_mode());
    work.visual.dispatch_action(TogglePresentation);
    work.update(|_, _, _| {});
    work.update(|view, window, app| {
        let theme = view.editor_theme(app);
        assert_eq!(
            font_size(view, app),
            theme.scales.metric.presentation_font_size
        );
        let line = theme.scales.typography.code_md.line;
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        assert_eq!(
            doc.viewport.borrow().content_height,
            buffer.line_count() as f32 * line
        );
        let (second, _) = view
            .caret_anchor_rect(buffer.line_to_byte(1), window, app)
            .unwrap();
        let (first, _) = view.caret_anchor_rect(0, window, app).unwrap();
        assert_eq!(second.y - first.y, line);
        assert_eq!(second.height, line);
        let second_row = point(length(second.x), length(second.y + line / 2.));
        assert_eq!(
            view.input_index_at(second_row, window, app),
            Some(buffer.line_to_byte(1))
        );
    });
    work.visual.dispatch_action(ZoomIn);
    assert_eq!(other.read_with(&other_visual, font_size), before);
    work.visual.dispatch_action(TogglePresentation);
    assert_eq!(work.read(font_size), before);
}

#[gpui::test]
fn presentation_diagnostic_overlay_matches_editor_row_below_a_fold(cx: &mut TestAppContext) {
    use crate::state::{
        diagnostics::{Diagnostic, Severity},
        folds::Fold,
    };
    use std::sync::Arc;
    use tempest_lsp::lifecycle::ServerId;

    let mut work = Workbench::new(cx);
    let file = work.root.join("overlay.txt");
    fs::write(&file, "a\nb\nc\nd\nerror").unwrap();
    work.open(&file);
    work.update(|view, window, cx| {
        view.skip_native_view_mode();
        view.set_view_mode(ViewMode::Presentation, window, cx);
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        assert!(doc.folds.insert(
            doc.buffer.as_ref().unwrap(),
            Fold {
                start: 1,
                end: 7,
                closer: None
            },
        ));
        doc.diagnostics.entries = Arc::new(vec![Diagnostic {
            server: ServerId(1),
            range: 8..13,
            severity: Severity::Error,
            deprecated: false,
            unnecessary: false,
            source: None,
            code: None,
            message: "example diagnostic".into(),
        }]);
        cx.notify();
    });
    work.update(|view, window, cx| {
        let (_, area) = view.input.bounds.unwrap();
        let (anchor, _) = view.caret_anchor_rect(8, window, cx).unwrap();
        let scales = &view.editor_theme(cx).scales;
        let line = scales.typography.code_md.line;
        assert_ne!(
            line,
            cx.global::<crate::theme_adapter::ThemeAdapter>()
                .scales
                .typography
                .code_md
                .line
        );
        assert_eq!(view.diagnostic_targets.len(), 1);
        let target = &view.diagnostic_targets[0].bounds;
        assert_eq!(target.y, anchor.y);
        assert_eq!(target.height, line);
        assert_eq!(target.y, area.top().as_f32() + scales.space.step_1 + line);
    });
}
