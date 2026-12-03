use std::{fs, path::Path};

use gpui::{EntityInputHandler, TestAppContext};

use crate::{
    actions::ToggleNavigationBar,
    bookmarks_tests::Workbench,
    foundation::Foundation,
    outline_tests::Harness,
    owned_popup::Owned,
    state::{
        actions::ActionId, dock::ToolWindowId, focus::FocusRegion, navigation_bar::Target, settings,
    },
    theme_adapter::ThemeAdapter,
};

fn toggle(work: &mut Workbench) {
    work.visual.dispatch_action(ToggleNavigationBar);
    work.update(|_, _, _| {});
}

fn click(work: &mut Workbench, selector: &'static str) {
    let position = work.visual.debug_bounds(selector).unwrap().center();
    work.visual.simulate_click(position, Default::default());
    work.update(|_, _, _| {});
}

fn selected_label(view: &Foundation) -> &str {
    let state = &view.popup.as_ref().unwrap().state;
    &state.items[state.filtered[state.selected.unwrap()].index].text
}

#[gpui::test]
fn toggling_updates_settings_and_the_native_menu_check(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.read(|view, _| {
        view.config_directory
            .as_ref()
            .unwrap()
            .join("settings.json")
    });
    assert!(work.visual.debug_bounds("navigation-bar").is_none());
    for enabled in [true, false] {
        toggle(&mut work);
        let source = fs::read_to_string(&path).unwrap();
        let settings = settings::load(&Default::default(), Some(&source)).unwrap();
        assert_eq!(settings.navigation_bar_enabled, enabled);
        assert_eq!(
            work.visual.debug_bounds("navigation-bar").is_some(),
            enabled
        );
        work.read(|_, cx| {
            assert_eq!(
                crate::analysis::checked_actions(cx).contains(&ActionId::ToggleNavigationBar),
                enabled
            );
        });
    }
}

#[gpui::test]
fn clicking_file_selects_it_and_enter_opens_a_filtered_sibling(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    // An unloaded folder goes through the same ignore rules as the Project tree.
    let nested = work.root.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join(".gitignore"), "hidden.txt\n").unwrap();
    fs::write(nested.join("hidden.txt"), "").unwrap();
    fs::copy(&work.path, nested.join("notes.txt")).unwrap();
    let sibling = nested.join("sibling.txt");
    fs::write(&sibling, "open me").unwrap();
    let sibling = sibling.canonicalize().unwrap();
    let root = work.root.clone();
    work.update(|view, _, cx| view.open_project(root, cx));
    work.open(&nested.join("notes.txt"));
    toggle(&mut work);
    click(&mut work, "navigation-crumb-2");
    work.read(|view, _| {
        assert!(view.navigation_dropdown_ready());
        assert_eq!(selected_label(view), "notes.txt");
        let state = &view.popup.as_ref().unwrap().state;
        assert!(state.items.iter().any(|item| item.text == "sibling.txt"));
        assert!(!state.items.iter().any(|item| item.text == "hidden.txt"));
    });
    work.visual.simulate_input("sibling");
    work.keys("enter");
    work.read(|view, _| {
        assert!(view.popup.is_none());
        assert!(view.documents.active().unwrap().matches_file_path(&sibling));
    });
}

#[gpui::test]
fn right_drills_into_a_folder_and_left_returns_to_it(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let sub = work.root.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("leaf.txt"), "").unwrap();
    let root = work.root.clone();
    work.update(|view, _, cx| view.open_project(root, cx));
    toggle(&mut work);
    click(&mut work, "navigation-crumb-0");
    assert_eq!(work.read(|view, _| selected_label(view).to_owned()), "sub");
    work.keys("right");
    work.read(|view, _| {
        assert_eq!(
            view.navigation_bar
                .dropdown
                .as_ref()
                .unwrap()
                .trail
                .current()
                .unwrap()
                .path,
            Path::new("sub")
        );
        assert_eq!(selected_label(view), "leaf.txt");
    });
    work.visual.simulate_input("lea");
    work.keys("left");
    work.read(|view, _| {
        assert_eq!(
            view.navigation_bar
                .dropdown
                .as_ref()
                .unwrap()
                .trail
                .current()
                .unwrap()
                .path,
            Path::new("sub")
        );
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "lea");
    });
    work.visual.simulate_input("f");
    work.read(|view, _| {
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "lefa");
    });
    work.keys("cmd-a backspace");
    work.keys("left");
    work.read(|view, _| {
        assert!(
            view.navigation_bar
                .dropdown
                .as_ref()
                .unwrap()
                .trail
                .current()
                .unwrap()
                .path
                .as_os_str()
                .is_empty()
        );
        assert_eq!(selected_label(view), "sub");
    });
    work.keys("enter");
    assert_eq!(
        work.read(|view, _| selected_label(view).to_owned()),
        "leaf.txt"
    );
}

#[gpui::test]
fn symbols_load_with_both_other_outline_surfaces_hidden_and_jump_to_siblings(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx);
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            if view.dock.showing(ToolWindowId::Structure) {
                view.toggle_tool_window(ToolWindowId::Structure, window, cx);
            }
            assert!(!view.outline_wanted());
            assert!(view.active_outline().1.is_none());
            let mut settings = view.settings.clone();
            settings.navigation_bar_enabled = true;
            view.apply_settings(Ok(settings), cx);
            view.select_at(5, false, false, cx);
        });
    });
    h.until(|view| {
        view.navigation_crumbs()
            .last()
            .is_some_and(|crumb| crumb.label == "Outer")
    });
    h.visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    assert!(h.visual.debug_bounds("breadcrumbs-bottom").is_none());
    let bounds = h.visual.debug_bounds("navigation-crumb-2").unwrap();
    h.visual.simulate_click(bounds.center(), Default::default());
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_label(view), "Outer");
        assert_eq!(view.popup.as_ref().unwrap().state.items.len(), 2);
    });
    h.press("down enter");
    h.until(|view| {
        view.navigation_crumbs().last().is_some_and(|crumb| {
            matches!(crumb.target, Target::Symbol { .. }) && crumb.label == "leaf"
        })
    });
    h.close();
}

#[gpui::test]
fn the_existing_breadcrumb_strip_keeps_its_placement_and_height(cx: &mut TestAppContext) {
    let mut h = Harness::with_default_settings(cx);
    h.visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    let original = h.visual.debug_bounds("breadcrumbs-bottom").unwrap();
    h.owner.update(&mut h.visual, |view, cx| {
        let mut settings = view.settings.clone();
        settings.navigation_bar_enabled = true;
        view.apply_settings(Ok(settings), cx);
    });
    h.visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    assert!(h.visual.debug_bounds("navigation-bar").is_some());
    let crumbs = h.visual.debug_bounds("breadcrumbs-bottom").unwrap();
    assert_eq!(crumbs.size, original.size);
    assert_eq!(
        crumbs.top(),
        h.visual.debug_bounds("editor-region").unwrap().bottom()
    );
    h.close();
}

#[gpui::test]
fn the_stress_folder_builds_only_visible_rows(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let path = root.join("stress/entry-04999.ts");
    work.update(|view, _, cx| view.open_project(root, cx));
    work.open(&path);
    toggle(&mut work);
    click(&mut work, "navigation-crumb-2");
    work.read(|view, cx| {
        assert_eq!(selected_label(view), "entry-04999.ts");
        assert_eq!(view.popup.as_ref().unwrap().state.filtered.len(), 5_000);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let built = view.navigation_bar.rows_built.get();
        assert!((1..=max + 2).contains(&built), "built {built} rows");
    });
    assert!(work.visual.debug_bounds("navigation-entry-4999").is_some());
    assert!(work.visual.debug_bounds("navigation-entry-0").is_none());
}

#[gpui::test]
fn keyboard_focus_starts_on_the_file_and_down_opens_the_focused_folder(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let folder = work.root.join("nested");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("notes.txt");
    fs::copy(&work.path, &file).unwrap();
    let root = work.root.clone();
    work.update(|view, _, cx| view.open_project(root, cx));
    work.open(&file);
    toggle(&mut work);

    work.keys("alt-home");
    work.read(|view, _| assert_eq!(view.focused_navigation_crumb(3), Some(2)));
    work.keys("left left left");
    work.read(|view, _| assert_eq!(view.focused_navigation_crumb(3), Some(0)));
    work.keys("right down");
    work.read(|view, _| {
        assert!(view.navigation_dropdown_ready());
        assert_eq!(selected_label(view), "nested");
        assert!(view.focus.owns(FocusRegion::Query));
    });
    work.keys("escape");
    work.read(|view, _| assert!(view.editor_focused()));
    assert!(work.visual.debug_bounds("navigation-bar").is_some());
}

#[gpui::test]
fn escape_hides_the_temporary_bar_and_preserves_the_editor_caret(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(2);
    let head = |view: &Foundation| view.documents.active().unwrap().selections.selections[0].head;
    let before = work.read(|view, _| head(view));
    assert!(before > 0);

    work.keys("alt-home");
    assert!(work.visual.debug_bounds("navigation-bar").is_some());
    work.read(|view, _| {
        assert!(view.focus.owns(FocusRegion::NavigationBar));
        assert_eq!(view.focused_navigation_crumb(2), Some(1));
        assert!(!view.settings.navigation_bar_enabled);
    });
    work.keys("escape");
    assert!(work.visual.debug_bounds("navigation-bar").is_none());
    work.read(|view, _| {
        assert!(view.editor_focused());
        assert_eq!(head(view), before);
    });

    work.keys("cmd-up");
    work.read(|view, _| {
        assert!(view.editor_focused());
        assert_eq!(head(view), 0);
    });
    assert!(work.visual.debug_bounds("navigation-bar").is_none());
}

const MARK: &str = "tiếng";

fn composing(cx: &mut TestAppContext) -> Workbench {
    let mut work = Workbench::new(cx);
    let sibling = work.root.join(format!("{MARK}.txt"));
    fs::write(&sibling, "matched by the composition").unwrap();
    let root = work.root.clone();
    work.update(|view, _, cx| view.open_project(root, cx));
    work.keys("alt-home");
    work.keys("enter");
    work.read(|view, _| {
        assert!(view.navigation_dropdown_ready());
        assert_eq!(selected_label(view), "notes.txt");
        assert!(!view.settings.navigation_bar_enabled);
    });
    assert!(work.visual.debug_bounds("navigation-bar").is_some());
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, MARK, None, window, cx)
    });
    work
}

#[gpui::test]
fn telex_mark_is_visible_and_filters_the_rows(cx: &mut TestAppContext) {
    let mut work = composing(cx);
    assert!(work.visual.debug_bounds("navigation-bar-filter").is_some());
    work.read(|view, _| {
        assert_eq!(view.input_composition().unwrap().text, MARK);
        assert_eq!(view.popup.as_ref().unwrap().state.query(), MARK);
        assert_eq!(selected_label(view), "tiếng.txt");
    });
    work.update(|view, window, cx| {
        let range = view.marked_text_range(window, cx).unwrap();
        assert_eq!(
            view.text_for_range(range, &mut None, window, cx).as_deref(),
            Some(MARK)
        );
    });
}

#[gpui::test]
fn telex_enter_commits_without_opening_the_selected_file(cx: &mut TestAppContext) {
    let mut work = composing(cx);
    let document = work.id();
    work.keys("enter");
    assert_eq!(work.id(), document);
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert!(matches!(view.owned_popup(), Some(Owned::NavigationBar)));
        assert_eq!(view.popup.as_ref().unwrap().state.query(), MARK);
    });
    work.keys("enter");
    assert_ne!(work.id(), document);
    work.read(|view, _| assert!(view.editor_focused()));
    assert!(work.visual.debug_bounds("navigation-bar").is_none());
}

#[gpui::test]
fn telex_escape_clears_the_mark_before_closing(cx: &mut TestAppContext) {
    let mut work = composing(cx);
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert!(matches!(view.owned_popup(), Some(Owned::NavigationBar)));
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "");
    });
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.popup.is_none());
        assert!(view.editor_focused());
    });
    assert!(work.visual.debug_bounds("navigation-bar").is_none());
}

#[gpui::test]
fn telex_tab_consumes_the_key_and_keeps_the_mark(cx: &mut TestAppContext) {
    let mut work = composing(cx);
    let document = work.id();
    work.keys("tab");
    assert_eq!(work.id(), document);
    work.read(|view, _| {
        assert!(matches!(view.owned_popup(), Some(Owned::NavigationBar)));
        assert_eq!(view.input_composition().unwrap().text, MARK);
    });
}
