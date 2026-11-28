use std::path::PathBuf;

use gpui::{prelude::*, *};
use tempest_project::DocumentKey;

use crate::{
    commit_panel::{Check, checkbox},
    debug_panel::DebugTab,
    document_view::{ConfiguredOpen, read_document},
    foundation::Foundation,
    state::{
        breakpoints_list::{self, Counts, Line, Row},
        dialog::Dialog,
        dock::ToolWindowId,
        navigation::Location,
        virtual_tree::{Key, VirtualTree},
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) const EMPTY_MESSAGE: &str = "No breakpoints. Click the gutter or press ⌘F8 to add one.";

#[derive(Clone, Copy)]
enum Edit {
    ToggleEnabled,
    Remove,
}

pub(crate) struct Host {
    pub(crate) tree: VirtualTree<Row>,
    pub(crate) focus: FocusHandle,
    pub(crate) scroll: UniformListScrollHandle,
    revision: Option<u64>,
    root: Option<PathBuf>,
    counts: Counts,
    #[cfg(test)]
    pub(crate) rebuilds: usize,
}

impl Host {
    pub(crate) fn new(cx: &Context<Foundation>) -> Self {
        Self {
            tree: VirtualTree::default(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            revision: None,
            root: None,
            counts: Counts::default(),
            #[cfg(test)]
            rebuilds: 0,
        }
    }
}

impl Foundation {
    pub(crate) fn show_breakpoints(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tool_window(ToolWindowId::Debug, window, cx);
        if self.tool_window_focused(ToolWindowId::Debug) {
            self.debug.tab = DebugTab::Breakpoints;
            window.focus(&self.debug.breakpoints.focus, cx);
        }
    }

    pub(crate) fn sync_breakpoints_list(&mut self) {
        if self.debug.tab != DebugTab::Breakpoints || !self.dock.showing(ToolWindowId::Debug) {
            return;
        }
        let revision = self
            .breakpoint_revision()
            .max(self.debug.controller.exception_revision());
        let root = self
            .canonical_file_operation_root
            .as_ref()
            .or(self.project_root.as_ref());
        let list = &self.debug.breakpoints;
        if list.revision == Some(revision) && list.root.as_ref() == root {
            return;
        }

        let mut tree = if list.root.as_ref() == root {
            std::mem::take(&mut self.debug.breakpoints.tree)
        } else {
            VirtualTree::default()
        };
        let controller = &self.debug.controller;
        let counts = breakpoints_list::rebuild(
            &mut tree,
            root.map(PathBuf::as_path),
            self.project_breakpoint_lines(),
            Some(breakpoints_list::exception_group(
                controller.exception_filters(),
            )),
            |path, index| {
                (controller.verified(path, index) == Some(false))
                    .then(|| controller.message(path, index).map(str::to_owned))
                    .flatten()
            },
        );
        let list = &mut self.debug.breakpoints;
        list.tree = tree;
        list.counts = counts;
        list.revision = Some(revision);
        list.root = root.cloned();
        #[cfg(test)]
        {
            list.rebuilds += 1;
        }
    }

    pub(crate) fn breakpoints_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let list = &self.debug.breakpoints;
        let count = list.tree.len();
        let measuring =
            crate::measurement::record(|m| m.debug_breakpoints.is_some()).unwrap_or(false);
        div()
            .id("debug-breakpoints")
            .debug_selector(|| "debug-breakpoints-list".into())
            .track_focus(&list.focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .w_full()
            .child(
                uniform_list(
                    "debug-breakpoint-rows",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| this.breakpoint_list_row(index, cx))
                            .collect()
                    }),
                )
                .flex_1()
                .w_full()
                .min_h(length(s.space.step_0))
                .track_scroll(&list.scroll),
            )
            .when(list.counts.files == 0, |el| {
                el.child(
                    div()
                        .debug_selector(|| "debug-breakpoints-empty".into())
                        .flex_shrink_0()
                        .px(length(s.metric.dock_tab_padding_x))
                        .py(length(s.space.step_2))
                        .text_center()
                        .text_color(color(a.theme.color.text_muted))
                        .child(EMPTY_MESSAGE),
                )
            })
            .when(measuring, |el| {
                let scroll = list.scroll.clone();
                let counts = list.counts;
                let expanded = list.tree.rows().first().is_some_and(|row| row.expanded);
                el.relative().child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, _, _| {
                            let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                            let at = crate::measurement::now();
                            crate::measurement::record(|m| {
                                if let Some(readings) = &mut m.debug_breakpoints {
                                    readings.painted(
                                        y,
                                        counts.breakpoints,
                                        counts.files,
                                        expanded,
                                        at,
                                    );
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified()
                    && this.tool_window_focused(ToolWindowId::Debug)
                    && this.breakpoint_list_key(event.keystroke.key.as_str(), window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .into_any_element()
    }

    fn breakpoint_list_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = &self.debug.breakpoints.tree;
        let row = &tree.rows()[index];
        let key = row.key.clone();
        let selected = tree.selected() == Some(&key);
        let contents = tree.get(&key).unwrap();
        let mut element = div()
            .id(("debug-breakpoint-row", index))
            .debug_selector(move || format!("debug-breakpoint-row-{index}"))
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .w_full()
            .pl(length(
                s.metric.dock_tab_padding_x + row.depth as f32 * s.metric.debug_tree_indent,
            ))
            .pr(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| {
                el.hover(|style| style.bg(color(c.fill_hover)))
            });

        match contents {
            Row::File { .. } | Row::Exceptions => {
                let disclosure_key = key.clone();
                element = element
                    .child(
                        div()
                            .id("debug-breakpoint-disclosure")
                            .debug_selector(move || format!("debug-breakpoint-disclosure-{index}"))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .w(length(s.metric.tree_chevron_box))
                            .h_full()
                            .cursor_pointer()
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
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_breakpoint_row(&disclosure_key, window, cx);
                                this.debug.breakpoints.tree.toggle(&disclosure_key);
                                cx.stop_propagation();
                            })),
                    )
                    .when(matches!(contents, Row::Exceptions), |el| {
                        el.debug_selector(|| "debug-exception-group".into())
                            .child("Exception Breakpoints")
                    });
                if let Row::File { path, count } = contents {
                    element = element
                        .child(div().truncate().child(path.to_string_lossy().into_owned()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(color(c.text_muted))
                                .child(format!("({count})")),
                        );
                }
            }
            Row::Line(line) => {
                let check_key = key.clone();
                element = element
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .w(length(s.metric.tree_chevron_box))
                            .child(
                                checkbox(
                                    "debug-breakpoint-check",
                                    if line.enabled { Check::On } else { Check::Off },
                                    true,
                                    a,
                                )
                                .debug_selector(move || format!("debug-breakpoint-check-{index}"))
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.focus_breakpoint_row(&check_key, window, cx);
                                        this.edit_selected_breakpoint(Edit::ToggleEnabled, cx);
                                        cx.stop_propagation();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .child(format!("Line {}", line.row + 1)),
                    )
                    .when(!line.summary.is_empty(), |el| {
                        el.child(
                            div()
                                .min_w(length(s.space.step_0))
                                .truncate()
                                .text_color(color(c.text_muted))
                                .child(line.summary.clone()),
                        )
                    })
                    .children(line.message.as_ref().map(|message| {
                        div()
                            .debug_selector(move || format!("debug-breakpoint-message-{index}"))
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .text_color(color(c.text_muted))
                            .child(message.replace(['\r', '\n'], " "))
                    }));
            }
            Row::ExceptionFilter(filter) => {
                let check = if self.debug.controller.exception_enabled(&filter.filter) {
                    Check::On
                } else {
                    Check::Off
                };
                let selector = format!("debug-exception-filter-{}", filter.filter);
                return element
                    .debug_selector(move || selector.clone())
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .w(length(s.metric.tree_chevron_box))
                            .child(checkbox("debug-exception-check", check, true, a)),
                    )
                    .child(div().truncate().child(filter.label.clone()))
                    .children(filter.description.as_ref().map(|description| {
                        let selector = format!("debug-exception-description-{}", filter.filter);
                        div()
                            .debug_selector(move || selector.clone())
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .text_color(color(c.text_muted))
                            .child(description.replace(['\r', '\n'], " "))
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_breakpoint_row(&key, window, cx);
                        this.edit_selected_breakpoint(Edit::ToggleEnabled, cx);
                    }));
            }
        }
        element.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.focus_breakpoint_row(&key, window, cx);
            if event.click_count() == 2 {
                this.jump_to_selected_breakpoint(window, cx);
            }
        }))
    }

    fn focus_breakpoint_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.debug.breakpoints.tree.select(Some(key.clone()));
        self.focus_tool_window(ToolWindowId::Debug, window, cx);
        window.focus(&self.debug.breakpoints.focus, cx);
    }

    fn breakpoint_list_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tree = &mut self.debug.breakpoints.tree;
        match key {
            "up" => tree.move_selection(-1),
            "down" => tree.move_selection(1),
            "left" => {
                if let Some(mut key) = tree.selected().cloned() {
                    if tree.expanded().contains(&key) {
                        tree.toggle(&key);
                    } else if key.len() > 1 {
                        key.pop();
                        tree.select(Some(key));
                    }
                }
            }
            "right" => {
                if let Some(key) = tree.selected().cloned() {
                    if tree.expanded().contains(&key) {
                        if let Some(child) = tree
                            .rows()
                            .iter()
                            .find(|row| row.key.len() == key.len() + 1 && row.key.starts_with(&key))
                        {
                            tree.select(Some(child.key.clone()));
                        }
                    } else {
                        tree.toggle(&key);
                    }
                }
            }
            "space" => self.edit_selected_breakpoint(Edit::ToggleEnabled, cx),
            "delete" | "backspace" => self.edit_selected_breakpoint(Edit::Remove, cx),
            "enter" | "f4" => {
                self.jump_to_selected_breakpoint(window, cx);
                return true;
            }
            _ => return false,
        }
        let list = &self.debug.breakpoints;
        if let Some(index) = list
            .tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == list.tree.selected())
        {
            list.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }

    fn selected_breakpoint(&self) -> Option<Line> {
        let tree = &self.debug.breakpoints.tree;
        match tree.get(tree.selected()?)? {
            Row::Line(line) => Some(line.clone()),
            _ => None,
        }
    }

    fn edit_selected_breakpoint(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let tree = &self.debug.breakpoints.tree;
        if let Some(Row::ExceptionFilter(filter)) = tree.selected().and_then(|key| tree.get(key)) {
            if matches!(edit, Edit::ToggleEnabled) {
                let commands = self
                    .debug
                    .controller
                    .toggle_exception_filter(&filter.filter);
                self.send_debug_commands(commands, cx);
                cx.notify();
            }
            return;
        }
        let Some(line) = self.selected_breakpoint() else {
            return;
        };
        let apply = |lines: &mut crate::state::breakpoints::Lines| {
            if let Some(row) = lines.rows().iter().find(|row| row.id == line.id) {
                match edit {
                    Edit::ToggleEnabled => lines.toggle_enabled(row.row),
                    Edit::Remove => lines.toggle(row.row),
                }
            }
        };
        if let Some(doc) = self.documents.tabs.iter_mut().find(|doc| {
            doc.supports_breakpoints() && doc.key().is_some_and(|key| key.path() == line.path)
        }) {
            apply(&mut doc.breakpoints);
        } else {
            let parked = &mut self.documents.breakpoints;
            let mut lines = parked.adopt(&line.path);
            apply(&mut lines);
            parked.park(line.path, lines);
        }
        cx.notify();
    }

    fn jump_to_selected_breakpoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.selected_breakpoint() else {
            return;
        };
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        self.focus_editor(window, cx);
        let request = self.navigation.checkpoint(&self.documents, 0);
        if let Some(key) = self
            .documents
            .tabs
            .iter()
            .filter(|doc| doc.supports_breakpoints())
            .filter_map(|doc| doc.key())
            .find(|key| key.path() == line.path)
            .cloned()
        {
            self.place_breakpoint_location(key, None, line.row, cx);
            return;
        }

        let root = self.project_root.clone();
        let read_root = root.clone();
        let read = cx
            .background_executor()
            .spawn(async move { read_document(line.path, read_root) });
        cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                if view.project_root != root
                    || !view.navigation.origin_current(&request, &view.documents)
                {
                    return;
                }
                match result {
                    Ok(opened) => {
                        let key = opened.0.disk.key().clone();
                        view.place_breakpoint_location(key, Some(opened), line.row, cx);
                    }
                    Err(error) => {
                        view.replace_dialog(Some(Dialog::notice(
                            "Could not open breakpoint location".into(),
                            error.to_string(),
                        )));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn place_breakpoint_location(
        &mut self,
        key: DocumentKey,
        opened: Option<ConfiguredOpen>,
        row: usize,
        cx: &mut Context<Self>,
    ) {
        let origin = Location::active(&self.documents);
        let Some(id) = self.activate_configured_navigation(&key, opened) else {
            return;
        };
        let Some(buffer) = self.documents.get(id).and_then(|doc| doc.buffer.as_ref()) else {
            return;
        };
        let byte = buffer.line_to_byte(row.min(buffer.line_count() - 1));
        let target = Location { key, byte };
        if let Some(origin) = origin.filter(|origin| origin != &target) {
            self.history.jumped(origin, target);
        }
        self.place_navigation(id, byte, cx);
    }
}
