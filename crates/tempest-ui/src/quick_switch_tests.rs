use std::fs;

use gpui::{EntityInputHandler, Modifiers, TestAppContext};
use serde_json::Value;

use crate::{
    bookmarks_tests::Workbench,
    state::{
        quick_switch::{Level, Look},
        settings::Theme,
        theme::Appearance,
        view_mode::ViewMode,
    },
    theme_adapter::ThemeAdapter,
};

fn level(work: &Workbench) -> Option<Level> {
    work.read(|view, _| view.quick_switch_level())
}

fn query(work: &Workbench) -> String {
    work.read(|view, _| view.popup.as_ref().unwrap().state.query().to_owned())
}

fn mark(work: &mut Workbench, text: &str) {
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, text, None, window, cx)
    });
}

#[gpui::test]
fn quick_switch_applies_all_theme_choices(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let config = work.read(|view, _| view.config_directory.clone().unwrap());
    fs::create_dir_all(&config).unwrap();
    let path = config.join("settings.json");
    fs::write(
        &path,
        "{\n  // Keep this comment\n  \"editor.tabSize\": 2,\n}\n",
    )
    .unwrap();

    for (digit, theme, name, appearance) in [
        ("3", Theme::Dark, "dark", Some(Appearance::Dark)),
        ("2", Theme::Light, "light", Some(Appearance::Light)),
        ("1", Theme::System, "system", None),
    ] {
        work.keys("ctrl-` enter");
        assert_eq!(level(&work), Some(Level::Theme));
        work.keys(digit);
        assert_eq!(level(&work), None);
        work.read(|view, cx| {
            assert_eq!(view.settings.theme, theme);
            assert_eq!(view.settings.tab_size, 2);
            if let Some(appearance) = appearance {
                assert_eq!(cx.global::<ThemeAdapter>().theme.appearance, appearance);
            }
        });
        let source = fs::read_to_string(&path).unwrap();
        assert!(source.contains("// Keep this comment"));
        assert!(source.contains(&format!("\"theme\": \"{name}\"")));
    }
    work.keys("ctrl-` 1");
    assert!(work.visual.debug_bounds("quick-switch-check-1").is_some());
    assert!(work.visual.debug_bounds("quick-switch-check-3").is_none());
}

#[gpui::test]
fn quick_switch_dispatches_all_view_modes(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    for (digit, mode, fullscreen) in [
        ("1", ViewMode::Normal, true),
        ("2", ViewMode::DistractionFree, true),
        ("3", ViewMode::Zen, true),
        ("4", ViewMode::Presentation, true),
        ("4", ViewMode::Normal, false),
    ] {
        work.keys("ctrl-` 2");
        assert_eq!(level(&work), Some(Level::ViewMode));
        work.keys(digit);
        assert_eq!(level(&work), None);
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.update(|view, window, _| {
            assert_eq!(view.view_mode.mode(), mode);
            assert_eq!(window.is_fullscreen(), fullscreen);
        });
    }
}

#[gpui::test]
fn quick_switch_keymap_shows_the_default_and_opens_the_user_file(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.read(|view, _| view.config_directory.as_ref().unwrap().join("keymap.json"));
    work.keys("ctrl-` 3");
    assert_eq!(level(&work), Some(Level::Keymap));
    assert!(work.visual.debug_bounds("quick-switch-check-1").is_some());
    work.keys("1");
    assert_eq!(level(&work), None);
    assert!(!path.exists());

    work.keys("ctrl-` 3 2");
    assert_eq!(level(&work), None);
    assert_eq!(fs::read_to_string(&path).unwrap().trim(), "[]");
    let path = path.canonicalize().unwrap();
    work.read(|view, _| assert_eq!(view.documents.active().unwrap().path, path));
}

#[gpui::test]
fn quick_switch_applies_every_look_toggle(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.read(|view, _| {
        view.config_directory
            .as_ref()
            .unwrap()
            .join("settings.json")
    });
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{}\n").unwrap();
    for (digit, look, key, enabled) in [
        ("1", Look::NavigationBar, "navigationBar.enabled", true),
        ("2", Look::Breadcrumbs, "editor.breadcrumbs.enabled", false),
        ("3", Look::CodeVision, "editor.codeVision.enabled", false),
        ("4", Look::StickyLines, "editor.stickyLines.enabled", false),
        ("5", Look::IndentGuides, "editor.indentGuides", false),
    ] {
        work.keys("ctrl-` 4");
        assert_eq!(level(&work), Some(Level::Look));
        work.keys(digit);
        assert_eq!(level(&work), None);
        work.read(|view, _| assert_eq!(look.enabled(&view.settings), enabled));
        let settings: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(settings.get(key), Some(&Value::Bool(enabled)));
    }
    assert!(work.visual.debug_bounds("navigation-bar").is_some());
}

#[gpui::test]
fn quick_switch_mouse_uses_the_original_row_under_a_filter(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("ctrl-`");
    let theme = work.visual.debug_bounds("quick-switch-row-1").unwrap();
    work.visual
        .simulate_click(theme.center(), Modifiers::default());
    assert_eq!(level(&work), Some(Level::Theme));
    work.visual.simulate_input("dark");
    assert!(work.visual.debug_bounds("quick-switch-row-1").is_none());
    let dark = work.visual.debug_bounds("quick-switch-row-3").unwrap();
    work.visual
        .simulate_click(dark.center(), Modifiers::default());
    assert_eq!(level(&work), None);
    work.read(|view, _| assert_eq!(view.settings.theme, Theme::Dark));
}

#[gpui::test]
fn quick_switch_escape_steps_back_then_closes(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("ctrl-`");
    work.visual.simulate_input("look");
    work.keys("enter");
    assert_eq!(level(&work), Some(Level::Look));
    assert_eq!(query(&work), "");
    work.visual.simulate_input("code");
    work.keys("escape");
    assert_eq!(level(&work), Some(Level::Root));
    assert_eq!(query(&work), "");
    work.keys("escape");
    assert_eq!(level(&work), None);
}

#[gpui::test]
fn quick_switch_digits_type_into_a_nonempty_query(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("ctrl-`");
    work.visual.simulate_input("key");
    work.keys("1");
    assert_eq!(level(&work), Some(Level::Root));
    assert_eq!(query(&work), "key1");
}

#[gpui::test]
fn quick_switch_telex_shows_marked_text_and_does_not_run_a_digit(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("ctrl-`");
    mark(&mut work, "tiếng");
    assert_eq!(query(&work), "tiếng");
    work.read(|view, _| {
        assert_eq!(view.input_composition().unwrap().text, "tiếng");
        assert_eq!(view.input_snapshot().unwrap().0.to_string(), "tiếng");
    });
    // A zero-length mark isolates the composition gate from the nonempty-query gate.
    mark(&mut work, "");
    assert_eq!(query(&work), "");
    work.read(|view, _| assert!(view.input_composition().is_some()));
    work.keys("1");
    assert_eq!(level(&work), Some(Level::Root));
}

#[gpui::test]
fn quick_switch_telex_enter_commits_the_mark_before_accepting(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("ctrl-` 1");
    mark(&mut work, "dark");
    work.keys("enter");
    assert_eq!(level(&work), Some(Level::Theme));
    assert_eq!(query(&work), "dark");
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert_eq!(view.settings.theme, Theme::System);
    });
    work.keys("enter");
    assert_eq!(level(&work), None);
    work.read(|view, _| assert_eq!(view.settings.theme, Theme::Dark));
}

#[gpui::test]
fn quick_switch_telex_escape_clears_the_mark_in_the_same_level(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("ctrl-` 4");
    mark(&mut work, "tiếng");
    work.keys("escape");
    assert_eq!(level(&work), Some(Level::Look));
    assert_eq!(query(&work), "");
    work.read(|view, _| assert!(view.input_composition().is_none()));
}

#[gpui::test]
fn quick_switch_telex_tab_preserves_the_mark_and_selection(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("ctrl-` 1");
    mark(&mut work, "dark");
    let selected = work.read(|view, _| view.popup.as_ref().unwrap().state.selected);
    work.keys("tab");
    assert_eq!(level(&work), Some(Level::Theme));
    work.read(|view, _| {
        assert_eq!(view.input_composition().unwrap().text, "dark");
        assert_eq!(view.popup.as_ref().unwrap().state.selected, selected);
        assert_eq!(view.focus.owner(), crate::state::focus::FocusRegion::Query);
    });
}

#[gpui::test]
fn quick_switch_commits_editor_composition_before_opening_its_filter(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(0);
    mark(&mut work, "tiếng");
    work.keys("ctrl-`");
    assert_eq!(level(&work), Some(Level::Root));
    assert_eq!(query(&work), "");
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            "tiếngfirst\nmarked\nlast\n",
        );
    });
}
