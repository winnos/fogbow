use crate::{
    foundation::Foundation,
    state::dock::{Side, TOOL_WINDOWS, ToolWindowId},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

pub(crate) fn empty_panel(id: ToolWindowId, a: &ThemeAdapter) -> AnyElement {
    let spec = TOOL_WINDOWS.iter().find(|spec| spec.id == id).unwrap();
    div()
        .debug_selector(move || {
            if id == ToolWindowId::Project {
                "project-empty"
            } else if id == ToolWindowId::Bookmarks {
                "bookmarks-window-empty"
            } else {
                "dock-empty"
            }
            .into()
        })
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .text_color(color(a.theme.color.text_muted))
        .child(spec.empty)
        .into_any_element()
}

pub(crate) fn terminal_notice(a: &ThemeAdapter) -> impl IntoElement {
    let c = &a.theme.color;
    let s = &a.scales;
    div()
        .debug_selector(|| "terminal-untrusted".into())
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(length(s.metric.dock_tabstrip_height))
        .px(length(s.metric.dock_tab_padding_x))
        .gap(length(s.space.step_2))
        .border_b(length(s.border.hairline))
        .border_color(color(c.border_subtle))
        .bg(color(c.surface_chrome))
        .text_color(color(c.text_secondary))
        .child(
            svg()
                .path("icons/shield-exclamation-point.svg")
                .size(length(s.metric.icon_sm))
                .text_color(color(c.diag_warning)),
        )
        .child("Untrusted folder · shell only")
}

pub(crate) fn panel(
    view: &Foundation,
    id: ToolWindowId,
    side: Side,
    dock_height: f32,
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
) -> AnyElement {
    match id {
        ToolWindowId::Terminal => view.terminal_view(a, cx),
        ToolWindowId::Run => view.run_view(a, cx),
        ToolWindowId::NpmScripts => view.npm_scripts_view(a, cx),
        ToolWindowId::Services => view.services_view(a, cx),
        ToolWindowId::Commit => view.commit_view(a, cx),
        ToolWindowId::Find => {
            let metric = &a.scales.metric;
            let panel_height = dock_height - metric.dock_tabstrip_height - a.scales.border.hairline;
            let panel_height = if side == Side::Bottom && !view.dock.maximized() {
                panel_height - metric.dock_resize_handle
            } else {
                panel_height
            };
            view.find_window_view(panel_height, a, cx)
        }
        ToolWindowId::Debug => view.debug_view(a, cx),
        ToolWindowId::Tests => view.tests_view(a, cx),
        ToolWindowId::Project => div()
            .id("project-region")
            .debug_selector(|| "project-region".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .children(view.project.clone())
            .when(view.project.is_none(), |el| el.child(empty_panel(id, a)))
            .into_any_element(),
        ToolWindowId::RefactorPreview => view.refactor_preview_view(a, cx),
        ToolWindowId::Problems => view.problems_window_view(a, cx),
        ToolWindowId::CallHierarchy => view.call_hierarchy_view(a, cx),
        ToolWindowId::Structure => view.structure_view(a, cx),
        ToolWindowId::Git => view.git_window_view(a, cx),
        ToolWindowId::Coverage => view.coverage_window_view(a, cx),
        ToolWindowId::Bookmarks => view.bookmarks_window_view(a, cx),
        ToolWindowId::Todo => view.todo_window_view(a, cx),
        ToolWindowId::AgentChat => view.agent_chat.render(view.server_trust(), a),
    }
}

pub(crate) fn deactivate(
    view: &Foundation,
    id: ToolWindowId,
    window: &mut Window,
    cx: &mut Context<Foundation>,
) {
    match id {
        ToolWindowId::Terminal => view.commit_terminal_mark(window, cx),
        ToolWindowId::Run | ToolWindowId::NpmScripts | ToolWindowId::Services => {}
        ToolWindowId::Commit => {}
        ToolWindowId::Find => view.commit_find_field_mark(window, cx),
        ToolWindowId::Debug => {}
        ToolWindowId::Tests => {}
        ToolWindowId::Project => {}
        ToolWindowId::RefactorPreview => {}
        ToolWindowId::Problems => {}
        ToolWindowId::CallHierarchy => {}
        ToolWindowId::Structure => {}
        ToolWindowId::Git => {}
        ToolWindowId::Coverage => {}
        ToolWindowId::Bookmarks => {}
        ToolWindowId::Todo => {}
        ToolWindowId::AgentChat => {}
    }
}

pub(crate) fn console_key(
    view: &Foundation,
    key: &Keystroke,
    cx: &mut Context<Foundation>,
) -> bool {
    let run = match view
        .dock
        .focused_side(&view.focus)
        .and_then(|side| view.dock.active_on(side))
    {
        Some(ToolWindowId::Run) => view.runs.model.current(),
        Some(ToolWindowId::Services) => view.selected_service(),
        Some(ToolWindowId::Bookmarks) => None,
        Some(ToolWindowId::Todo) => None,
        Some(
            ToolWindowId::Terminal
            | ToolWindowId::NpmScripts
            | ToolWindowId::Commit
            | ToolWindowId::Find
            | ToolWindowId::Debug
            | ToolWindowId::Tests
            | ToolWindowId::Project
            | ToolWindowId::RefactorPreview
            | ToolWindowId::Structure
            | ToolWindowId::CallHierarchy
            | ToolWindowId::Problems
            | ToolWindowId::Git,
        )
        | None => None,
        Some(ToolWindowId::Coverage) => None,
        Some(ToolWindowId::AgentChat) => None,
    };
    let Some(console) = run.and_then(|run| view.runs.consoles.get(&run.id)) else {
        return false;
    };
    if key.key == "c"
        && key.modifiers
            == (Modifiers {
                platform: true,
                ..Modifiers::default()
            })
    {
        if let Some(text) = console.grid.emulator.lock().selected_text() {
            crate::clipboard_history::write(ClipboardItem::new_string(text), cx);
        }
        return true;
    }
    if key.modifiers != Modifiers::default() {
        return false;
    }
    let mut emulator = console.grid.emulator.lock();
    let page = emulator.size().0 as i32;
    let history = emulator.history_len() as i32;
    let delta = match key.key.as_str() {
        "pageup" => page,
        "pagedown" => -page,
        "home" => history,
        "end" => -history,
        _ => return false,
    };
    emulator.scroll(delta);
    cx.notify();
    true
}

pub(crate) fn header_control(
    id: &'static str,
    title: &'static str,
    icon: &'static str,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let c = &a.theme.color;
    let s = &a.scales;
    let tint = color(if enabled {
        c.text_secondary
    } else {
        c.text_disabled
    });
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(length(s.metric.toolbar_button_height))
        .px(length(s.space.step_2))
        .gap(length(s.space.step_1))
        .rounded(length(s.radius.sm))
        .text_color(tint)
        .when(enabled, |el| {
            el.hover(|style| style.bg(color(c.fill_hover)))
                .cursor_pointer()
        })
        .child(
            svg()
                .path(icon)
                .size(length(s.metric.icon_sm))
                .text_color(tint),
        )
        .child(title)
}
