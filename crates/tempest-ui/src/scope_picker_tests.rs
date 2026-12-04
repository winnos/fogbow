use std::fs;

use gpui::{Bounds, EntityInputHandler, Pixels, TestAppContext, point, size};
use serde_json::json;
use tempest_scopes::{BuiltIn, CONFIG_PATH, ScopeRef};

use crate::{
    bookmarks_tests::Workbench,
    foundation::Foundation,
    popup::STATE_ROW,
    scope_picker::Site,
    state::{dock::ToolWindowId, problems_window::Tab, settings_dialog::Page},
    theme_adapter::{ThemeAdapter, length},
};

fn workbench(cx: &mut TestAppContext, scopes: &[(&str, &str)]) -> Workbench {
    let mut work = Workbench::new(cx);
    let config = work.root.join(CONFIG_PATH);
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let scopes: Vec<_> = scopes
        .iter()
        .map(|(name, pattern)| json!({ "name": name, "pattern": pattern }))
        .collect();
    fs::write(config, json!({ "scopes": scopes }).to_string()).unwrap();
    work.update(|view, _, cx| view.load_scopes(cx));
    work.update(|view, window, cx| view.show_tool_window(ToolWindowId::Todo, window, cx));
    work
}

fn open(work: &mut Workbench, top: Pixels) -> Bounds<Pixels> {
    let anchor = Bounds::new(point(length(32.), top), size(length(100.), length(26.)));
    work.update(|view, window, cx| {
        view.open_scope_picker(
            Site::Todo,
            anchor,
            view.todo_window.scope.clone(),
            window,
            cx,
        );
    });
    anchor
}

fn filter(work: &mut Workbench, query: &str) {
    work.visual.simulate_input(query);
    work.update(|_, _, _| {});
}

fn filtered_labels(view: &Foundation) -> Vec<&str> {
    let picker = view.scope_picker().unwrap();
    view.popup
        .as_ref()
        .unwrap()
        .state
        .filtered
        .iter()
        .map(|matched| picker.rows[matched.index].label.as_str())
        .collect()
}

#[gpui::test]
fn the_picker_opens_under_its_anchor(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[]);
    let anchor = open(&mut work, length(72.));
    let popup = work.visual.debug_bounds("scope-picker").unwrap();
    assert_eq!(popup.top(), anchor.bottom());
    assert_eq!(popup.left(), anchor.left());
    assert!(work.visual.debug_bounds("scope-picker-filter").is_some());
}

#[gpui::test]
fn the_find_picker_keeps_a_margin_at_the_right_window_edge(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[]);
    let width = length(1440.);
    work.visual.simulate_resize(size(width, length(900.)));
    let margin = work.read(|_, cx| length(cx.global::<ThemeAdapter>().scales.space.step_2));
    let anchor = Bounds::new(
        point(width - length(100.), length(72.)),
        size(length(80.), length(26.)),
    );
    work.update(|view, window, cx| {
        view.open_scope_picker(
            Site::Find,
            anchor,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles),
            window,
            cx,
        );
    });
    let popup = work.visual.debug_bounds("scope-picker").unwrap();
    assert!(
        popup.right() <= width - margin,
        "picker right edge {} exceeds the window's right margin at {}",
        popup.right(),
        width - margin,
    );
}

#[gpui::test]
fn the_picker_opens_above_a_trigger_near_the_window_bottom(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Source", "src/**"), ("Notes", "*.md")]);
    let height = work
        .visual
        .update(|window, _| window.viewport_size().height);
    let anchor = open(&mut work, height - length(124.));
    let popup = work.visual.debug_bounds("scope-picker").unwrap();
    assert_eq!(popup.bottom(), anchor.top());
    assert_eq!(popup.left(), anchor.left());
    assert!(work.visual.debug_bounds("scope-picker-row-7").is_some());
}

#[gpui::test]
fn the_picker_uses_the_larger_side_when_neither_side_fits(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Source", "src/**"), ("Notes", "*.md")]);
    work.visual
        .simulate_resize(size(length(800.), length(180.)));
    let anchor = open(&mut work, length(20.));
    let popup = work.visual.debug_bounds("scope-picker").unwrap();
    assert_eq!(popup.top(), anchor.bottom());
    assert!(popup.bottom() <= length(180.));
    assert!(work.visual.debug_bounds("scope-picker-row-0").is_some());
}

#[gpui::test]
fn a_thousand_scopes_build_only_visible_rows(cx: &mut TestAppContext) {
    let names: Vec<_> = (0..1000).map(|index| format!("Scope {index:04}")).collect();
    let scopes: Vec<_> = names.iter().map(|name| (name.as_str(), "src/**")).collect();
    let mut work = workbench(cx, &scopes);
    open(&mut work, length(72.));
    work.read(|view, cx| {
        let picker = view.scope_picker().unwrap();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        assert_eq!(picker.rows.len(), 1006);
        let built = picker.rows_built.get();
        assert!(
            (1..=max + 2).contains(&built),
            "built {built} rows for {max} visible rows"
        );
    });
    assert!(work.visual.debug_bounds("scope-picker-row-0").is_some());
    assert!(work.visual.debug_bounds("scope-picker-row-1004").is_none());
}

#[gpui::test]
fn typing_filters_the_rows(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Source", "src/**"), ("Notes", "*.md")]);
    open(&mut work, length(72.));
    assert!(work.visual.debug_bounds("scope-picker-row-6").is_some());
    filter(&mut work, "sour");
    work.read(|view, _| assert_eq!(filtered_labels(view), ["Source"]));
    assert!(work.visual.debug_bounds("scope-picker-row-5").is_some());
    assert!(work.visual.debug_bounds("scope-picker-row-6").is_none());
}

#[gpui::test]
fn an_open_picker_refreshes_scopes_without_losing_filter_or_selection(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Notes A", "*.md"), ("Notes B", "*.txt")]);
    open(&mut work, length(72.));
    filter(&mut work, "Notes");
    work.keys("down");
    let config = work.root.join(CONFIG_PATH);
    fs::write(
        config,
        r#"{"scopes":[{"name":"Notes B","pattern":"*.txt"},{"name":"Notes C","pattern":"*.rs"}]}"#,
    )
    .unwrap();
    work.update(|view, _, cx| view.load_scopes(cx));
    work.read(|view, _| {
        assert_eq!(filtered_labels(view), ["Notes B", "Notes C"]);
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.query(), "Notes");
        assert_eq!(
            state.selected.map(|row| filtered_labels(view)[row]),
            Some("Notes B")
        );
    });
}

#[gpui::test]
fn the_picker_checks_project_files_after_problems_falls_back(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Source", "src/**")]);
    let anchor = Bounds::new(
        point(length(32.), length(72.)),
        size(length(100.), length(26.)),
    );
    work.update(|view, window, cx| {
        view.show_tool_window(ToolWindowId::Problems, window, cx);
        view.problems_window.model.tab = Tab::Project;
        view.set_problems_scope(ScopeRef::User("Source".into()), cx);
        view.open_scope_picker(
            Site::Problems,
            anchor,
            view.problems_window.scope.clone(),
            window,
            cx,
        );
    });
    let checked = |view: &Foundation| {
        view.scope_picker()
            .unwrap()
            .rows
            .iter()
            .filter(|row| row.checked)
            .map(|row| row.label.clone())
            .collect::<Vec<_>>()
    };
    work.read(|view, _| assert_eq!(checked(view), ["Source"]));

    fs::write(
        work.root.join(CONFIG_PATH),
        r#"{"scopes":[{"name":"Source","pattern":"("}]}"#,
    )
    .unwrap();
    work.update(|view, _, cx| view.load_scopes(cx));
    work.read(|view, _| {
        assert_eq!(
            view.problems_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
        );
        let source = view
            .scope_picker()
            .unwrap()
            .rows
            .iter()
            .find(|row| row.label == "Source")
            .unwrap();
        assert!(!source.enabled);
        assert_eq!(checked(view), ["Project Files"]);
    });
}

#[gpui::test]
fn an_open_picker_enables_changed_files_when_git_is_ready(cx: &mut TestAppContext) {
    use tempest_git::{Head, Sequence};

    let mut work = workbench(cx, &[]);
    open(&mut work, length(72.));
    filter(&mut work, "Changed Files");
    let root = work.root.canonicalize().unwrap();
    assert!(work.visual.debug_bounds("scope-picker-reason-3").is_some());
    work.update(|view, _, cx| {
        assert!(view.apply_git_snapshot(Ok(crate::state::git::Ready {
            worktree: root,
            head: Head {
                branch: None,
                oid: None
            },
            entries: Vec::new(),
            sequence: Sequence::None,
        })));
        cx.notify();
    });
    work.read(|view, _| {
        assert_eq!(filtered_labels(view), ["Changed Files"]);
        assert!(view.scope_picker().unwrap().rows[3].enabled);
    });
}

#[gpui::test]
fn a_filter_with_no_match_shows_the_empty_message(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[]);
    open(&mut work, length(72.));
    STATE_ROW.with(|row| row.borrow_mut().take());
    filter(&mut work, "zzzzz");
    assert!(work.visual.debug_bounds("scope-picker-empty").is_some());
    assert!(work.visual.debug_bounds("scope-picker-row-0").is_none());
    let text = STATE_ROW.with(|row| row.borrow().as_ref().unwrap().text());
    assert_eq!(text, "No matching scopes");
}

#[gpui::test]
fn enter_on_a_scope_sets_the_todo_scope(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Source", "src/**")]);
    open(&mut work, length(72.));
    filter(&mut work, "sour");
    work.keys("enter");
    work.read(|view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.todo_window.scope, ScopeRef::User("Source".into()));
        assert!(view.tool_window_focused(ToolWindowId::Todo));
    });
}

#[gpui::test]
fn disabled_rows_show_their_reason_and_cannot_be_accepted(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Broken", "(")]);
    open(&mut work, length(72.));
    filter(&mut work, "Broken");
    assert!(work.visual.debug_bounds("scope-picker-reason-5").is_some());
    let text = STATE_ROW.with(|row| row.borrow().as_ref().unwrap().text());
    assert_eq!(text, "Invalid pattern");
    work.read(|view, _| {
        assert_eq!(filtered_labels(view), ["Broken"]);
        let row = &view.scope_picker().unwrap().rows[5];
        assert_eq!(row.reason, Some("Invalid pattern"));
        assert!(view.popup.as_ref().unwrap().state.selected.is_none());
    });
    let row = work
        .visual
        .debug_bounds("scope-picker-row-5")
        .unwrap()
        .center();
    work.visual.simulate_click(row, Default::default());
    work.keys("down enter");
    work.read(|view, _| {
        assert!(view.scope_picker().is_some());
        assert_eq!(
            view.todo_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
        );
    });
}

#[gpui::test]
fn the_selected_scope_shows_a_check(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Source", "src/**")]);
    work.update(|view, _, cx| view.set_todo_scope(ScopeRef::User("Source".into()), cx));
    open(&mut work, length(72.));
    assert!(work.visual.debug_bounds("scope-picker-check-5").is_some());
    assert!(work.visual.debug_bounds("scope-picker-check-0").is_none());
    let text = STATE_ROW.with(|row| row.borrow().as_ref().unwrap().text());
    assert_eq!(text, "✓");
}

#[gpui::test]
fn edit_scopes_opens_settings_on_the_scopes_page_with_the_scope_selected(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[("Source", "src/**"), ("Notes", "*.md")]);
    work.update(|view, _, cx| view.set_todo_scope(ScopeRef::User("Notes".into()), cx));
    open(&mut work, length(72.));
    filter(&mut work, "edit scopes");
    work.keys("enter");
    assert!(work.visual.debug_bounds("settings-scopes-page").is_some());
    work.read(|view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.settings_dialog.as_ref().unwrap().page, Page::Scopes);
        assert_eq!(
            view.scope_settings()
                .unwrap()
                .selected_user()
                .unwrap()
                .name(),
            "Notes"
        );
    });
}

#[gpui::test]
fn escape_and_an_outside_click_return_focus_to_the_opener(cx: &mut TestAppContext) {
    let mut work = workbench(cx, &[]);
    open(&mut work, length(72.));
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.popup.is_none());
        assert!(view.tool_window_focused(ToolWindowId::Todo));
    });
    open(&mut work, length(72.));
    let outside = work
        .visual
        .update(|window, _| point(window.viewport_size().width - length(12.), length(62.)));
    work.visual.simulate_click(outside, Default::default());
    work.update(|_, _, _| {});
    work.read(|view, _| {
        assert!(view.popup.is_none());
        assert!(view.tool_window_focused(ToolWindowId::Todo));
    });
}

#[gpui::test]
fn telex_mark_filters_and_enter_escape_tab_while_composing_do_not_accept_or_close(
    cx: &mut TestAppContext,
) {
    let mark = "tiếng";
    let mut work = workbench(cx, &[("tiếng Việt", "src/**"), ("Notes", "*.md")]);
    open(&mut work, length(72.));
    let mark_text =
        |view: &mut Foundation, window: &mut gpui::Window, cx: &mut gpui::Context<Foundation>| {
            view.replace_and_mark_text_in_range(None, mark, None, window, cx)
        };
    work.update(mark_text);
    work.read(|view, _| {
        assert_eq!(view.input_composition().unwrap().text, mark);
        assert_eq!(view.popup.as_ref().unwrap().state.query(), mark);
        assert_eq!(filtered_labels(view), ["tiếng Việt"]);
    });
    assert!(work.visual.debug_bounds("scope-picker-row-5").is_some());
    assert!(work.visual.debug_bounds("scope-picker-row-6").is_none());
    work.keys("tab");
    work.read(|view, _| {
        assert!(view.scope_picker().is_some());
        assert_eq!(view.input_composition().unwrap().text, mark);
    });
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.scope_picker().is_some());
        assert!(view.input_composition().is_none());
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "");
    });
    work.update(mark_text);
    work.keys("enter");
    work.read(|view, _| {
        assert!(view.scope_picker().is_some());
        assert!(view.input_composition().is_none());
        assert_eq!(filtered_labels(view), ["tiếng Việt"]);
        assert_eq!(
            view.todo_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
        );
    });
    work.keys("enter");
    work.read(|view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.todo_window.scope, ScopeRef::User("tiếng Việt".into()));
    });
}
