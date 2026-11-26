use std::{ops::Range, path::PathBuf};

use gpui::{prelude::*, *};
use tempest_project::DocumentKey;
use tempest_test::{Location, Status};

use crate::{
    dock_panels::empty_panel,
    document_view::{ConfiguredOpen, read_document},
    foundation::Foundation,
    state::{
        dock::ToolWindowId, focus::FocusRegion, label::single_line, navigation,
        test_runs::format_duration, virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) struct Panel {
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    pub(crate) open_on_render: bool,
}

impl Panel {
    pub(crate) fn new(cx: &mut Context<Foundation>) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            open_on_render: false,
        }
    }
}

impl Foundation {
    pub(crate) fn sync_tests_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.tests_panel.open_on_render)
            && (!self.dock.visible || self.dock.active != ToolWindowId::Tests)
        {
            self.toggle_tool_window(ToolWindowId::Tests, window, cx);
            window.focus(&self.tests_panel.focus, cx);
        }
        if self.dock.visible && self.dock.active == ToolWindowId::Tests {
            self.tests.state.flush_rows();
        }
    }

    pub(crate) fn tests_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        if self.tests.state.last.is_none() {
            return empty_panel(ToolWindowId::Tests, a);
        }
        let c = &a.theme.color;
        let s = &a.scales;
        div()
            .debug_selector(|| "tests-window".into())
            .flex()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .id("tests-tree")
                    .debug_selector(|| "tests-tree".into())
                    .track_focus(&self.tests_panel.focus)
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .w(length(s.metric.tests_tree_width))
                    .border_r(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .child(
                        uniform_list(
                            "tests-list",
                            self.tests.state.rows.len(),
                            cx.processor(|view, range: Range<usize>, _, cx| {
                                range.map(|index| view.test_row(index, cx)).collect()
                            }),
                        )
                        .flex_1()
                        .min_h(length(s.space.step_0))
                        .track_scroll(&self.tests_panel.scroll),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if !event.keystroke.modifiers.modified()
                            && this.test_tree_key(&event.keystroke.key, window, cx)
                        {
                            cx.stop_propagation();
                        }
                    })),
            )
            .child(self.test_output_view(a, cx))
            .into_any_element()
    }

    fn test_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = &self.tests.state.rows;
        let row = &tree.rows()[index];
        let result = tree.get(&row.key).expect("visible result");
        let selected = tree.selected() == Some(&row.key);
        let key = row.key.clone();
        let toggle = key.clone();
        let (icon, tint, status) = match result.status {
            Status::Unknown => ("icons/play.svg", c.test_idle, "idle"),
            Status::Running => ("icons/loader-circle.svg", c.test_running, "running"),
            Status::Passed => ("icons/circle-check.svg", c.test_passed, "passed"),
            Status::Failed => ("icons/circle-x.svg", c.test_failed, "failed"),
            Status::Skipped => ("icons/circle.svg", c.test_skipped, "skipped"),
            Status::Todo => ("icons/circle.svg", c.test_skipped, "todo"),
        };
        div()
            .id(("tests-row", index))
            .debug_selector(move || format!("tests-row-{index}"))
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .w_full()
            .px(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .pl(length(
                s.metric.dock_tab_padding_x + row.depth as f32 * s.metric.debug_tree_indent,
            ))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .child(
                div()
                    .id(("tests-toggle", index))
                    .debug_selector(move || format!("tests-toggle-{index}"))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .w(length(s.metric.tree_chevron_box))
                    .when(row.expandable, |el| {
                        el.cursor_pointer()
                            .child(
                                svg()
                                    .path(if row.expanded {
                                        "icons/chevron-down.svg"
                                    } else {
                                        "icons/chevron-right.svg"
                                    })
                                    .size(length(s.metric.icon_sm))
                                    .text_color(color(c.text_secondary)),
                            )
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.focus_test_row(&toggle, window, cx);
                                view.tests.state.rows.toggle(&toggle);
                                cx.stop_propagation();
                            }))
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .debug_selector(move || format!("tests-status-{status}-{index}"))
                    .child(
                        svg()
                            .path(icon)
                            .size(length(s.metric.icon_sm))
                            .text_color(color(tint)),
                    ),
            )
            .child(
                div()
                    .min_w(length(s.space.step_0))
                    .flex_1()
                    .truncate()
                    .child(single_line(&result.name)),
            )
            .children(result.duration_ms.map(|ms| {
                div()
                    .debug_selector(move || format!("tests-duration-{index}"))
                    .flex_shrink_0()
                    .text_right()
                    .font_family(a.code_family())
                    .text_color(color(c.test_duration))
                    .child(format_duration(ms))
            }))
            .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                view.focus_test_row(&key, window, cx);
                if event.click_count() == 2 {
                    view.open_test_row(&key, window, cx);
                }
            }))
    }

    fn focus_test_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_region(FocusRegion::Dock, window, cx);
        self.tests.state.rows.select(Some(key.clone()));
        window.focus(&self.tests_panel.focus, cx);
    }

    fn test_tree_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tree = &mut self.tests.state.rows;
        match key {
            "up" => tree.move_selection(-1),
            "down" => tree.move_selection(1),
            "enter" => {
                if let Some(key) = tree.selected().cloned() {
                    self.open_test_row(&key, window, cx);
                }
                return true;
            }
            "left" | "right" => {
                if let Some(selected) = tree.selected().cloned()
                    && tree.expanded().contains(&selected) == (key == "left")
                {
                    tree.toggle(&selected);
                }
            }
            _ => return false,
        }
        if let Some(index) = tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == tree.selected())
        {
            self.tests_panel
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }

    fn test_output_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let c = &a.theme.color;
        let s = &a.scales;
        let state = &self.tests.state;
        let root = vec!["results".to_owned()];
        let output = state.output_for(state.rows.selected().unwrap_or(&root));
        let empty =
            output.console.is_empty() && output.failures.is_empty() && state.error.is_none();
        div()
            .id("tests-output")
            .debug_selector(|| "tests-output".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w(length(s.space.step_0))
            .min_h(length(s.space.step_0))
            .gap(length(s.space.step_2))
            .overflow_y_scroll()
            .px(length(s.metric.dock_tab_padding_x))
            .py(length(s.space.step_2))
            .child(div().text_color(color(c.text_secondary)).child("Output"))
            .when(empty, |el| {
                el.child(div().text_color(color(c.text_muted)).child("No output"))
            })
            .children(state.error.as_ref().map(|error| {
                div()
                    .text_color(color(c.text_secondary))
                    .child(error.clone())
            }))
            .children(
                output
                    .failures
                    .into_iter()
                    .enumerate()
                    .map(|(index, failure)| {
                        div()
                            .font_family(a.code_family())
                            .child(
                                div()
                                    .debug_selector(move || format!("tests-failure-{index}"))
                                    .child(failure.message),
                            )
                            .children(failure.location.map(|location| {
                                let label = location
                                    .file
                                    .file_name()
                                    .unwrap_or(location.file.as_os_str())
                                    .to_string_lossy();
                                let mut label = format!("{label}:{}", location.line);
                                if let Some(column) = location.column {
                                    label.push_str(&format!(":{column}"));
                                }
                                div()
                                    .id(("tests-failure-location", index))
                                    .debug_selector(move || {
                                        format!("tests-failure-location-{index}")
                                    })
                                    .text_color(color(c.accent_fg))
                                    .cursor_pointer()
                                    .child(label)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.open_test_location(location.clone(), window, cx);
                                    }))
                            }))
                    }),
            )
            .children((!output.console.is_empty()).then(|| {
                div()
                    .debug_selector(|| "tests-console".into())
                    .font_family(a.code_family())
                    .child(output.console)
            }))
    }

    fn open_test_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.tests.state;
        if let Some(row) = state.rows.get(key)
            && let Some(file) = state.file_for(row)
            && let Some(line) = row.line
        {
            self.open_test_location(
                Location {
                    file: file.to_owned(),
                    line,
                    column: None,
                },
                window,
                cx,
            );
        }
    }

    fn open_test_location(
        &mut self,
        location: Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if location.line == 0 || !location.file.is_absolute() {
            return;
        }
        self.commit_composition();
        self.focus_editor(window, cx);
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        let request = self.navigation.checkpoint(&self.documents, 0);
        if let Some(key) = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.matches_file_path(&location.file) && doc.buffer.is_some())
            .and_then(|doc| doc.key().cloned())
        {
            self.place_test_location(key, None, &location, cx);
            return;
        }
        let root = self.project_root.clone();
        let file: PathBuf = location.file.clone();
        let read = cx
            .background_executor()
            .spawn(async move { read_document(file, root) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if !this.navigation.origin_current(&request, &this.documents)
                    || this.dialog.is_some()
                {
                    return;
                }
                match result {
                    Ok(opened) => {
                        let key = opened.0.disk.key().clone();
                        this.place_test_location(key, Some(opened), &location, cx);
                    }
                    Err(error) => {
                        this.dialog = Some(crate::state::dialog::Dialog::notice(
                            "Could not open test location".into(),
                            error.to_string(),
                        ));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn place_test_location(
        &mut self,
        key: DocumentKey,
        opened: Option<ConfiguredOpen>,
        location: &Location,
        cx: &mut Context<Self>,
    ) {
        let origin = navigation::Location::active(&self.documents);
        let Some(id) = self.activate_configured_navigation(&key, opened) else {
            return;
        };
        let Some(buffer) = self.documents.get(id).and_then(|doc| doc.buffer.as_ref()) else {
            return;
        };
        let byte = tempest_lsp::lifecycle::Encoding::Utf16.byte(
            buffer,
            tempest_lsp::sync::Position {
                line: (location.line - 1) as usize,
                character: location.column.unwrap_or(1).saturating_sub(1) as usize,
            },
        );
        let target = navigation::Location { key, byte };
        if let Some(origin) = origin.filter(|origin| origin != &target) {
            self.history.jumped(origin, target);
        }
        self.place_navigation(id, byte, cx);
    }
}
