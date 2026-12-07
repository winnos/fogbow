use std::{
    cell::{Cell, RefCell},
    ops::Range,
    path::PathBuf,
};

use gpui::{prelude::*, *};

use crate::{
    dock_panels::{empty_panel, header_control},
    foundation::Foundation,
    state::{
        coverage::{CoverageState, FolderEntry, Totals},
        dock::ToolWindowId,
        label::single_line,
        virtual_tree::{Key, Node, VirtualTree},
    },
    theme_adapter::{ThemeAdapter, color, length},
};

const WINDOW: ToolWindowId = ToolWindowId::Coverage;

#[derive(Default)]
pub(crate) struct Panel {
    epoch: Cell<Option<u64>>,
    tree: RefCell<VirtualTree<Row>>,
    pub(crate) scroll: UniformListScrollHandle,
}

struct Row {
    name: String,
    path: Option<PathBuf>,
    totals: Totals,
}

fn folder_rows(folder: &FolderEntry, coverage: &CoverageState) -> Vec<Node<Row>> {
    folder
        .folders
        .iter()
        .map(|(name, child)| Node {
            part: name.clone(),
            value: Row {
                name: name.clone(),
                path: None,
                totals: child.totals,
            },
            expandable: true,
            children: None,
        })
        .chain(folder.files.iter().enumerate().map(|(index, path)| {
            Node {
                // A file's index can never collide with a directory name.
                part: format!("\0{index}"),
                value: Row {
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    path: Some(path.clone()),
                    totals: coverage.files[path].totals(),
                },
                expandable: false,
                children: None,
            }
        }))
        .collect()
}

impl Panel {
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn row_index_by_name(&self, name: &str) -> Option<usize> {
        let tree = self.tree.borrow();
        tree.rows()
            .iter()
            .position(|row| tree.get(&row.key).is_some_and(|value| value.name == name))
    }

    pub(crate) fn sync(&self, coverage: &CoverageState) {
        if self.epoch.get() == Some(coverage.epoch) {
            return;
        }
        let mut tree = VirtualTree::default();
        tree.set_roots(folder_rows(&coverage.folders, coverage));
        *self.tree.borrow_mut() = tree;
        self.epoch.set(Some(coverage.epoch));
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    pub(crate) fn toggle(&self, key: &Key, coverage: &CoverageState) {
        let mut tree = self.tree.borrow_mut();
        if let Some(unloaded) = tree.toggle(key) {
            let mut folder = &coverage.folders;
            for name in &unloaded {
                folder = &folder.folders[name];
            }
            tree.set_children(&unloaded, folder_rows(folder, coverage));
        }
    }
}

impl Foundation {
    pub(crate) fn coverage_window_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let coverage = &self.tests.state.coverage;
        self.coverage_window.sync(coverage);
        let c = &a.theme.color;
        let s = &a.scales;
        let rows = self.coverage_window.tree.borrow().len();
        let width = s.metric.dock_tab_padding_x;
        let status = match (coverage.running, coverage.incomplete) {
            (true, _) => Some(("coverage-running", "Running…")),
            (false, true) => Some(("coverage-incomplete", "Incomplete")),
            _ => None,
        };
        div()
            .debug_selector(|| "coverage-window".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .px(length(width))
                    .gap(length(s.space.step_2))
                    .h(length(s.metric.dock_tabstrip_height))
                    .child(
                        div()
                            .min_w(length(s.space.step_0))
                            .flex_1()
                            .truncate()
                            .child(single_line(&coverage.scope_label)),
                    )
                    .children(
                        coverage
                            .folders
                            .totals
                            .line_percent()
                            .map(|percent| div().flex_shrink_0().child(format!("{percent:.0}%"))),
                    )
                    .child(
                        header_control("coverage-close", "Close", "icons/x.svg", true, a).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.tests.state.coverage.clear();
                                this.hide_dock_side(this.dock.side_of(WINDOW), window, cx);
                            }),
                        ),
                    ),
            )
            .children(status.map(|(id, status)| {
                div()
                    .debug_selector(move || id.into())
                    .px(length(width))
                    .text_color(color(c.text_muted))
                    .child(status)
            }))
            .when(rows == 0, |el| el.child(empty_panel(WINDOW, a)))
            .when(rows != 0, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .px(length(width))
                        .gap(length(s.space.step_2))
                        .h(length(s.metric.tree_row_height))
                        .border_b(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .text_color(color(c.text_secondary))
                        .child(div().min_w(length(s.space.step_0)).flex_1().child("Name"))
                        .child(metric_column(
                            "coverage-lines-header",
                            "Lines",
                            s.metric.coverage_lines_column_width,
                        ))
                        .child(metric_column(
                            "coverage-branches-header",
                            "Branches",
                            s.metric.coverage_branches_column_width,
                        )),
                )
                .child(
                    uniform_list(
                        "coverage-list",
                        rows,
                        cx.processor(|view, range: Range<usize>, _, cx| {
                            #[cfg(test)]
                            crate::coverage_window_tests::observe_rows(range.len());
                            range.map(|index| view.coverage_row(index, cx)).collect()
                        }),
                    )
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .track_scroll(&self.coverage_window.scroll),
                )
            })
            .into_any_element()
    }

    fn coverage_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = self.coverage_window.tree.borrow();
        let row = &tree.rows()[index];
        let value = tree.get(&row.key).expect("visible coverage row");
        let selected = tree.selected() == Some(&row.key);
        let key = row.key.clone();
        let toggle = key.clone();
        let totals = value.totals;
        div()
            .id(("coverage-row", index))
            .debug_selector(move || format!("coverage-row-{index}"))
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .w_full()
            .px(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .child(
                div()
                    .debug_selector(move || format!("coverage-name-{index}"))
                    .min_w(length(s.space.step_0))
                    .flex_1()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .pl(length(row.depth as f32 * s.metric.debug_tree_indent))
                    .child(
                        div()
                            .id(("coverage-toggle", index))
                            .debug_selector(move || format!("coverage-toggle-{index}"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .h(length(s.metric.tree_row_height))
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
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.focus_coverage_row(&toggle, window, cx);
                                        this.coverage_window
                                            .toggle(&toggle, &this.tests.state.coverage);
                                        cx.stop_propagation();
                                    }))
                            }),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("coverage-name-text-{index}"))
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .child(single_line(&value.name)),
                    ),
            )
            .child(metric_column(
                "coverage-lines",
                line_text(totals),
                s.metric.coverage_lines_column_width,
            ))
            .child(metric_column(
                "coverage-branches",
                branch_text(totals),
                s.metric.coverage_branches_column_width,
            ))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus_coverage_row(&key, window, cx);
                if event.click_count() == 2 {
                    this.open_coverage_row(&key, window, cx);
                }
            }))
    }

    fn focus_coverage_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(WINDOW, window, cx);
        self.coverage_window
            .tree
            .borrow_mut()
            .select(Some(key.clone()));
        cx.notify();
    }

    fn open_coverage_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let file = self
            .coverage_window
            .tree
            .borrow()
            .get(key)
            .and_then(|row| row.path.clone());
        if let Some(file) = file {
            self.focus_editor(window, cx);
            self.open_document(file, cx);
        } else {
            self.coverage_window.toggle(key, &self.tests.state.coverage);
            cx.notify();
        }
    }

    pub(crate) fn coverage_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tool_window_focused(WINDOW) || event.keystroke.modifiers.modified() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let panel = &self.coverage_window;
        panel.sync(&self.tests.state.coverage);
        match key {
            "up" => panel.tree.borrow_mut().move_selection(-1),
            "down" => panel.tree.borrow_mut().move_selection(1),
            "enter" => {
                let selected = panel.tree.borrow().selected().cloned();
                if let Some(selected) = selected {
                    self.open_coverage_row(&selected, window, cx);
                }
                return true;
            }
            "left" | "right" => {
                let selected = {
                    let tree = panel.tree.borrow();
                    tree.selected()
                        .filter(|selected| tree.expanded().contains(*selected) == (key == "left"))
                        .cloned()
                };
                if let Some(selected) = selected {
                    panel.toggle(&selected, &self.tests.state.coverage);
                }
            }
            _ => return false,
        }
        let tree = panel.tree.borrow();
        if let Some(index) = tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == tree.selected())
        {
            panel.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }
}

fn metric_column(selector: &'static str, text: impl Into<SharedString>, width: f32) -> Div {
    div()
        .debug_selector(move || selector.into())
        .flex_shrink_0()
        .w(length(width))
        .text_right()
        .truncate()
        .child(text.into())
}

pub(crate) fn line_text(totals: Totals) -> String {
    totals
        .line_percent()
        .map_or_else(|| "—".into(), |percent| format!("{percent:.0}%"))
}

fn branch_text(totals: Totals) -> String {
    totals
        .branch_percent()
        .map_or_else(|| "—".into(), |percent| format!("{percent:.0}%"))
}
