use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{prelude::*, *};
use tempest_project::DocumentKey;
use tempest_test::{Attachment, Failure, Location, StackLine, Status};

use crate::{
    actions,
    dock_panels::{empty_panel, header_control},
    document_view::{ConfiguredOpen, read_document},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        dock::ToolWindowId,
        label::single_line,
        line_input::LineInput,
        measurement::Target,
        navigation,
        test_runs::{ResultRow, format_duration, project_frame},
        tooltip::{Content, Rect},
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Default)]
struct OutputCache {
    revision: Option<u64>,
    selection: Option<Key>,
    failures: Vec<Failure>,
    attachments: Vec<Attachment>,
    expanded_stacks: BTreeSet<usize>,
    console: Option<ConsoleText>,
}

#[derive(Clone)]
struct ConsoleText(Rc<RefCell<ConsoleLayout>>);

struct ConsoleLayout {
    text: SharedString,
    layout: StyledText,
    style: Option<(TextStyle, Pixels, f32)>,
}

impl ConsoleText {
    fn new(text: String) -> Self {
        let text: SharedString = text.into();
        Self(Rc::new(RefCell::new(ConsoleLayout {
            layout: StyledText::new(text.clone()),
            text,
            style: None,
        })))
    }
}

impl IntoElement for ConsoleText {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

// StyledText retains its wrapped lines while the width is unchanged.
impl Element for ConsoleText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut cached = self.0.borrow_mut();
        let style = (
            window.text_style(),
            window.rem_size(),
            window.scale_factor(),
        );
        if cached.style.as_ref() != Some(&style) {
            cached.layout = StyledText::new(cached.text.clone());
            cached.style = Some(style);
        }
        cached.layout.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0
            .borrow_mut()
            .layout
            .prepaint(id, inspector, bounds, state, window, cx);
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0
            .borrow_mut()
            .layout
            .paint(id, inspector, bounds, state, prepaint, window, cx);
    }
}

pub(crate) struct Panel {
    focus: FocusHandle,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) open_on_render: bool,
    pub(crate) search: LineInput,
    search_focus: FocusHandle,
    search_focused: bool,
    search_bounds: Cell<Option<Bounds<Pixels>>>,
    search_scroll: Cell<f32>,
    output: RefCell<OutputCache>,
}

impl Panel {
    pub(crate) fn new(cx: &mut Context<Foundation>) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            open_on_render: false,
            search: LineInput::default(),
            search_focus: cx.focus_handle(),
            search_focused: false,
            search_bounds: Cell::default(),
            search_scroll: Cell::default(),
            output: RefCell::default(),
        }
    }
}

fn test_stack_label(
    frame: &StackLine,
    canonical_root: Option<&Path>,
    opened_root: Option<&Path>,
) -> String {
    let location = frame.location.as_ref();
    let relative = location.and_then(|location| {
        let path = [opened_root, canonical_root]
            .into_iter()
            .flatten()
            .find_map(|root| location.file.strip_prefix(root).ok())?;
        Some((location, path))
    });
    if let Some((location, path)) = relative {
        let mut target = format!("{}:{}", path.display(), location.line);
        if let Some(column) = location.column {
            target.push_str(&format!(":{column}"));
        }
        match frame
            .text
            .strip_suffix(')')
            .and_then(|text| text.rsplit_once(" ("))
        {
            Some((name, _)) => format!("{name} ({target})"),
            None if frame.text.starts_with("at async ") => format!("at async {target}"),
            None => format!("at {target}"),
        }
    } else {
        frame.text.clone()
    }
}

impl Foundation {
    pub(crate) fn sync_tests_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.tests_panel.open_on_render)
            && (!self.dock.showing(ToolWindowId::Tests))
        {
            self.toggle_tool_window(ToolWindowId::Tests, window, cx);
            window.focus(&self.tests_panel.focus, cx);
        }
        if self.dock.showing(ToolWindowId::Tests) {
            self.tests.state.flush_rows();
            self.tests.state.filter(&self.tests_panel.search.text());
        }
        self.sync_playwright_projects(cx);
    }

    pub(crate) fn tests_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        div()
            .debug_selector(|| "tests-window".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .child(self.tests_toolbar(a, cx))
            .child(self.tests_results_view(a, cx))
            .into_any_element()
    }

    fn tests_results_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        if self.tests.state.last.is_none() {
            return empty_panel(ToolWindowId::Tests, a);
        }
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = self.tests.state.visible_rows();
        let rows = tree.len();
        let measuring = crate::measurement::record(|m| m.test_tree.is_some()).unwrap_or(false);
        div()
            .debug_selector(|| "tests-results".into())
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
                    .when(rows == 0, |el| {
                        el.child(
                            div()
                                .debug_selector(|| "tests-no-matches".into())
                                .px(length(s.metric.dock_tab_padding_x))
                                .py(length(s.space.step_2))
                                .text_color(color(c.text_muted))
                                .child("No matching tests"),
                        )
                    })
                    .when(rows != 0, |el| {
                        el.child(
                            uniform_list(
                                "tests-list",
                                rows,
                                cx.processor(|view, range: Range<usize>, _, cx| {
                                    range.map(|index| view.test_row(index, cx)).collect()
                                }),
                            )
                            .flex_1()
                            .min_h(length(s.space.step_0))
                            .track_scroll(&self.tests_panel.scroll),
                        )
                    })
                    .when(measuring, |el| {
                        let scroll = self.tests_panel.scroll.clone();
                        let revision = tree.rebuilds();
                        el.relative().child(
                            canvas(
                                |_, _, _| (),
                                move |_, _, _, _| {
                                    let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                                    let at = crate::measurement::now();
                                    crate::measurement::record(|m| {
                                        if let Some(readings) = &mut m.test_tree {
                                            readings.painted(y, rows, revision, at);
                                        }
                                    });
                                },
                            )
                            .absolute()
                            .size_full(),
                        )
                    })
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if this.menu.is_none()
                            && !event.keystroke.modifiers.modified()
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
        let tree = self.tests.state.visible_rows();
        let row = &tree.rows()[index];
        let result = tree.get(&row.key).expect("visible result");
        let selected = tree.selected() == Some(&row.key);
        let key = row.key.clone();
        let toggle = key.clone();
        let context_key = key.clone();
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
                                view.tests.state.visible_rows_mut().toggle(&toggle);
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
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    view.focus_test_row(&context_key, window, cx);
                    view.open_test_result_menu(
                        &context_key,
                        Rect {
                            x: event.position.x.into(),
                            y: event.position.y.into(),
                            ..Rect::default()
                        },
                        cx,
                    );
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                view.focus_test_row(&key, window, cx);
                if event.click_count() == 2 {
                    view.open_test_row(&key, window, cx);
                }
            }))
    }

    fn focus_test_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(ToolWindowId::Tests, window, cx);
        self.tests
            .state
            .visible_rows_mut()
            .select(Some(key.clone()));
        window.focus(&self.tests_panel.focus, cx);
    }

    fn test_tree_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tree = self.tests.state.visible_rows_mut();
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
        let selected = state.visible_rows().selected();
        let revision = state.output_revision();
        let mut cached = self.tests_panel.output.borrow_mut();
        if cached.revision != Some(revision) || cached.selection.as_ref() != selected {
            let root = vec!["results".to_owned()];
            let output = state.output_for(selected.unwrap_or(&root));
            cached.revision = Some(revision);
            cached.attachments = output.attachments;
            if cached.selection.as_ref() != selected || cached.failures != output.failures {
                cached.expanded_stacks.clear();
                cached.selection = selected.cloned();
                cached.failures = output.failures;
            }
            if output.console.is_empty() {
                cached.console = None;
            } else if !cached
                .console
                .as_ref()
                .is_some_and(|text| text.0.borrow().text.as_ref() == output.console)
            {
                cached.console = Some(ConsoleText::new(output.console));
            }
        }
        let empty = cached.console.is_none()
            && cached.failures.is_empty()
            && cached.attachments.is_empty()
            && state.error.is_none();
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
                    .debug_selector(|| "tests-run-error".into())
                    .text_color(color(c.text_secondary))
                    .child(error.clone())
            }))
            .children(cached.failures.iter().enumerate().map(|(index, failure)| {
                let shown = if cached.expanded_stacks.contains(&index) {
                    failure.stack.len()
                } else {
                    failure.stack.len().min(10)
                };
                div()
                    .font_family(a.code_family())
                    .child(
                        div()
                            .debug_selector(move || format!("tests-failure-{index}"))
                            .child(failure.message.clone()),
                    )
                    .children(
                        failure
                            .stack
                            .iter()
                            .take(shown)
                            .enumerate()
                            .map(|(frame, line)| self.test_stack_line(index, frame, line, a, cx)),
                    )
                    .when(shown < failure.stack.len(), |el| {
                        el.child(
                            div()
                                .id(("tests-failure-more", index))
                                .debug_selector(move || format!("tests-failure-{index}-more"))
                                .text_color(color(c.accent_fg))
                                .cursor_pointer()
                                .child(format!("Show {} more", failure.stack.len() - shown))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.tests_panel
                                        .output
                                        .borrow_mut()
                                        .expanded_stacks
                                        .insert(index);
                                    cx.notify();
                                })),
                        )
                    })
                    .children(
                        failure
                            .location
                            .clone()
                            .filter(|_| failure.stack.is_empty())
                            .map(|location| {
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
                            }),
                    )
            }))
            .children(
                cached
                    .attachments
                    .iter()
                    .enumerate()
                    .filter_map(|(index, attachment)| {
                        self.test_attachment(index, attachment, a, cx)
                    }),
            )
            .children(cached.console.clone().map(|console| {
                div()
                    .debug_selector(|| "tests-console".into())
                    .font_family(a.code_family())
                    .child(console)
            }))
    }

    fn test_attachment(
        &self,
        index: usize,
        attachment: &Attachment,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let path = attachment.path.clone();
        let relative = path
            .strip_prefix(self.canonical_file_operation_root.as_deref()?)
            .ok()?;
        let trace = attachment.name == "trace" && path.extension().is_some_and(|ext| ext == "zip");
        let media = attachment_media_url(&path);
        let label = single_line(&relative.to_string_lossy());
        let label = if trace || media.is_some() {
            label
        } else {
            format!("Reveal {label}")
        };
        Some(
            div()
                .id(("tests-attachment", index))
                .debug_selector(move || format!("tests-attachment-{index}"))
                .text_color(color(a.theme.color.accent_fg))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |view, _, window, cx| {
                    if trace {
                        view.open_test_trace(&path, window, cx);
                    } else if let Some(url) = &media {
                        cx.open_url(url);
                    } else {
                        cx.reveal_path(&path);
                    }
                })),
        )
    }

    fn test_stack_line(
        &self,
        failure: usize,
        index: usize,
        frame: &StackLine,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = &a.theme.color;
        let root = self.canonical_file_operation_root.as_deref();
        let location = frame.location.as_ref();
        let label = test_stack_label(frame, root, self.project_root.as_deref());
        let link = location
            .filter(|_| root.is_some_and(|root| project_frame(root, frame)))
            .cloned();
        div()
            .id(format!("tests-failure-{failure}-frame-{index}"))
            .debug_selector(move || format!("tests-failure-{failure}-frame-{index}"))
            .text_color(color(if link.is_some() {
                c.accent_fg
            } else {
                c.text_muted
            }))
            .child(single_line(&label))
            .when_some(link, |row, location| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.open_test_location(location.clone(), window, cx);
                    }))
            })
    }

    fn open_test_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.tests.state;
        if let Some(row) = state.visible_rows().get(key)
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

    fn tests_toolbar(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let rerun = self.tests_can_rerun();
        let failed = rerun && self.tests_have_failures();
        let running = self.tests.state.running;
        let run_reason = self.test_result_run_disabled_reason(self.selected_test_to_debug());
        let can_run = run_reason.is_none();
        let run =
            header_control("tests-run", "Run", "icons/play.svg", can_run, a).when(can_run, |el| {
                el.on_click(cx.listener(|view, _, _, cx| {
                    if let Some(key) = view.tests.state.visible_rows().selected().cloned() {
                        view.run_test_result(&key, cx);
                    }
                }))
            });
        let debug_reason = self
            .selected_test_to_debug()
            .map_or(Some("Select a test or test file to debug"), |(file, _)| {
                self.test_debug_disabled_reason(file, self.tests.last_runner)
            });
        let can_debug = debug_reason.is_none();
        let debug = header_control("tests-debug", "Debug", "icons/bug.svg", can_debug, a).when(
            can_debug,
            |el| {
                el.on_click(cx.listener(|view, _, window, cx| {
                    if let Some(key) = view.tests.state.visible_rows().selected().cloned() {
                        view.debug_test_result(&key, window, cx);
                    }
                }))
            },
        );
        let coverage_reason = self.coverage_rerun_disabled_reason();
        let can_cover = coverage_reason.is_none();
        let coverage = header_control(
            "tests-rerun-coverage",
            "Coverage",
            "icons/shield-check.svg",
            can_cover,
            a,
        )
        .when(can_cover, |el| {
            el.on_click(|_, window, cx| {
                window.dispatch_action(Box::new(actions::RunTestsWithCoverage), cx);
            })
        });
        div()
            .id("tests-toolbar")
            .debug_selector(|| "tests-toolbar".into())
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(length(s.space.step_2))
            .px(length(s.metric.dock_tab_padding_x))
            .h(length(s.metric.debug_toolbar_height))
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .bg(color(c.surface_chrome))
            .child(
                header_control("tests-rerun", "Rerun", "icons/refresh-cw.svg", rerun, a).when(
                    rerun,
                    |el| {
                        el.on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(actions::RerunTests), cx);
                        })
                    },
                ),
            )
            .child(
                header_control(
                    "tests-rerun-failed",
                    "Rerun Failed",
                    "icons/circle-x.svg",
                    failed,
                    a,
                )
                .when(failed, |el| {
                    el.on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(actions::RerunFailedTests), cx);
                    })
                }),
            )
            .child(
                header_control("tests-stop", "Stop", "icons/square.svg", running, a)
                    .when(running, |el| {
                        el.on_click(cx.listener(|view, _, _, cx| view.stop_tests(cx)))
                    }),
            )
            .child(self.tooltips.anchor(
                "tests-run",
                Content::Text(run_reason.unwrap_or("Run selected test").into()),
                run,
                a,
            ))
            .child(self.tooltips.anchor(
                "tests-debug",
                Content::Text(debug_reason.unwrap_or("Debug selected test").into()),
                debug,
                a,
            ))
            .child(self.tooltips.anchor(
                "tests-rerun-coverage",
                Content::Text(coverage_reason.unwrap_or("Run Tests with Coverage").into()),
                coverage,
                a,
            ))
            .children(self.playwright_package().map(|package| {
                let enabled = self.server_trust() == Some(true) && !running;
                let selected = self
                    .selected_playwright_project(package)
                    .unwrap_or("All projects");
                let projects = header_control(
                    "tests-project-select",
                    "",
                    "icons/chevron-down.svg",
                    enabled,
                    a,
                )
                .child(single_line(selected))
                .when(enabled, |el| {
                    el.on_click(cx.listener(|view, event: &ClickEvent, _, cx| {
                        let position = event.position();
                        view.open_playwright_projects(
                            Rect {
                                x: position.x.into(),
                                y: position.y.into(),
                                ..Rect::default()
                            },
                            cx,
                        );
                    }))
                });
                let headed = header_control(
                    "tests-headed",
                    if self.tests.state.headed {
                        "Headed"
                    } else {
                        "Headless"
                    },
                    "icons/globe.svg",
                    enabled,
                    a,
                )
                .when(enabled, |el| {
                    el.on_click(cx.listener(|view, _, _, cx| {
                        view.tests.state.headed = !view.tests.state.headed;
                        cx.notify();
                    }))
                });
                div().flex().items_center().children([projects, headed])
            }))
            .child(self.tests_search_view(a, cx))
    }

    pub(crate) fn selected_test_to_debug(&self) -> Option<(&Path, &ResultRow)> {
        let state = &self.tests.state;
        let tree = state.visible_rows();
        let row = tree.get(tree.selected()?)?;
        Some((state.file_for(row)?, row))
    }

    pub(crate) fn tests_search_focused(&self) -> bool {
        self.tests_panel.search_focused
            && self.tool_window_focused(ToolWindowId::Tests)
            && self.clone_dialog.is_none()
            && !self.project_prompt_open
    }

    pub(crate) fn focus_tests_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(ToolWindowId::Tests, window, cx);
        self.tests_panel.search_focused = true;
        self.input.line_bounds = self.tests_panel.search_bounds.get();
        window.focus(&self.tests_panel.search_focus, cx);
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.tests_panel.search_focus);
    }

    pub(crate) fn blur_tests_search(&mut self) {
        if self.tests_search_focused() {
            self.commit_composition();
        }
        if std::mem::take(&mut self.tests_panel.search_focused) {
            self.tests_panel.search.composition = None;
            self.input.line_bounds = None;
        }
    }

    fn tests_search_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let owner = cx.entity();
        let c = &a.theme.color;
        let s = &a.scales;
        div()
            .id("tests-search")
            .debug_selector(|| "tests-search".into())
            .track_focus(&self.tests_panel.search_focus)
            .flex_1()
            .min_w(length(s.space.step_0))
            .h(length(s.metric.tree_row_height))
            .border_b(length(s.border.hairline))
            .border_color(color(if self.tests_search_focused() {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .bg(color(c.surface_editor))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let input = owner.update(cx, |view, cx| {
                            let field = &view.tests_panel;
                            let text_bounds = paint_query(
                                view,
                                QueryPaint {
                                    input: &field.search,
                                    placeholder: "Filter tests",
                                    scroll: &field.search_scroll,
                                    target: Target::LineInput {
                                        session: 0,
                                        revision: field.search.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            field.search_bounds.set(Some(text_bounds));
                            view.tests_search_focused().then(|| {
                                view.input.line_bounds = Some(text_bounds);
                                field.search_focus.clone()
                            })
                        });
                        if let Some(focus) = input {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, owner.clone()),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    if !view.tests_search_focused() {
                        view.focus_tests_search(window, cx);
                    }
                    view.commit_composition();
                    if let Some(index) = view.character_index_for_point(event.position, window, cx)
                    {
                        let input = &mut view.tests_panel.search;
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    }
                    view.reset_caret(cx);
                    window.notify_text_input_changed(&view.tests_panel.search_focus);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if view.tests_search_focused() && view.tests_search_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
    }

    fn tests_search_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let marked = self.tests_panel.search.composition().is_some();
        match event.keystroke.key.as_str() {
            "enter" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            "enter" | "escape" => {
                self.focus_tool_window(ToolWindowId::Tests, window, cx);
                window.focus(&self.tests_panel.focus, cx);
            }
            _ if event.keystroke.modifiers.platform => return false,
            _ => return self.line_input_key(event, cx),
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.tests_panel.search_focus);
        true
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

pub(crate) fn attachment_media_url(path: &Path) -> Option<String> {
    use std::fmt::Write as _;

    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !path.is_absolute()
        || !matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "webm" | "mp4"
        )
    {
        return None;
    }
    let mut url = "file://".to_owned();
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").expect("writing a string");
        }
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::{Location, Path, StackLine, test_stack_label};

    #[test]
    fn a_library_stack_frame_is_relative_to_the_symlinked_project_root() {
        let temp = tempfile::tempdir().unwrap();
        let canonical_root = temp.path().join("project");
        std::fs::create_dir(&canonical_root).unwrap();
        let canonical_root = canonical_root.canonicalize().unwrap();
        let opened_root = canonical_root.with_file_name("alias");
        std::os::unix::fs::symlink(&canonical_root, &opened_root).unwrap();
        let relative = Path::new("node_modules/mocha/runner.js");
        let file = opened_root.join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        let frame = StackLine {
            text: format!("at runner ({}:1:2)", file.display()),
            location: Some(Location {
                file,
                line: 1,
                column: Some(2),
            }),
        };
        assert_eq!(
            test_stack_label(&frame, Some(&canonical_root), Some(&opened_root)),
            "at runner (node_modules/mocha/runner.js:1:2)"
        );
    }
}
