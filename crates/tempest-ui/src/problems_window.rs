use crate::{
    actions,
    foundation::Foundation,
    scope_picker::{Site, scope_name},
    state::{
        actions::{ActionContext, ActionId},
        analysis::Passive,
        diagnostics::Severity,
        dock::ToolWindowId,
        documents::DocumentId,
        problems_window::{
            DocumentInput, Filter, Inputs, Model, ProblemNode, ProjectScope, ServerGeneration, Tab,
        },
        project_problems::{Source, Status},
        scopes::rename,
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, ops::Range, path::Path, rc::Rc};
use tempest_lsp::lifecycle::{ServerId, State};
use tempest_scopes::{BuiltIn, Membership, ScopeRef};

const DEFAULT_SCOPE: ScopeRef = ScopeRef::BuiltIn(BuiltIn::ProjectFiles);

pub(crate) struct ProblemsWindow {
    pub(crate) model: Model,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) scope: ScopeRef,
}

impl Default for ProblemsWindow {
    fn default() -> Self {
        Self {
            model: Model::default(),
            scroll: UniformListScrollHandle::default(),
            scope: DEFAULT_SCOPE,
        }
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element
        .when(
            ActionId::Problems.spec().enabled(context, true),
            |element| {
                element.on_action(cx.listener(|this, _: &actions::Problems, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Problems, window, cx);
                }))
            },
        )
        .when(
            ActionId::RefreshProjectErrors.spec().enabled(context, true),
            |element| {
                element.on_action(
                    cx.listener(|this, _: &actions::RefreshProjectErrors, _, cx| {
                        this.refresh_project_errors(cx);
                    }),
                )
            },
        )
}

impl Foundation {
    pub(crate) fn problems_window_showing(&self) -> bool {
        self.dock.showing(ToolWindowId::Problems)
    }

    pub(crate) fn problems_window_action_context(&self, context: &mut ActionContext) {
        context.problems_window_focused = self.tool_window_focused(ToolWindowId::Problems);
        context.project_errors_available = self.can_refresh_project_errors();
    }

    fn problems_server_generation(&self) -> ServerGeneration {
        (
            self.lsp_epoch,
            self.lsp_status.server,
            self.lsp_status
                .connection
                .as_ref()
                .map(|connection| connection.generation),
        )
    }

    pub(crate) fn note_problems_publish(&mut self, document: DocumentId, server: ServerId) {
        let generation = self.problems_server_generation();
        if generation.1 == Some(server) {
            self.problems_window
                .model
                .note_publish(generation, document);
        }
    }

    fn problems_waiting_for_server(&self) -> bool {
        matches!(
            self.lsp_status.state,
            Some(State::Starting | State::Ready { .. })
        ) && self.documents.active().is_some_and(|doc| {
            self.lsp_attached.contains_key(&doc.id)
                && !self
                    .problems_window
                    .model
                    .has_published(self.problems_server_generation(), doc.id)
        })
    }

    pub(crate) fn sync_problems_window(&mut self) {
        let generation = self.problems_server_generation();
        self.problems_window
            .model
            .retain_publishes(generation, |id| self.documents.get(id).is_some());
        if !self.problems_window_showing() {
            return;
        }
        let membership = (self.problems_window.model.tab == Tab::Project).then(|| {
            self.scope_membership(&self.problems_window.scope)
                .unwrap_or_else(|_| {
                    self.problems_window.scope = DEFAULT_SCOPE;
                    Membership::All
                })
        });
        let documents = self
            .documents
            .tabs
            .iter()
            .map(|doc| DocumentInput {
                id: doc.id,
                canonical_path: doc.key().map(|key| key.path()),
                path: &doc.path,
                version: doc.version,
                revision: doc.diagnostics.revision,
                entries: &doc.diagnostics.entries,
                buffer: doc.buffer.as_ref(),
                typescript_published: self.problems_window.model.has_published(generation, doc.id),
            })
            .collect::<Vec<_>>();
        let selection = &self.problems_window.scope;
        let scope = membership.as_ref().map(|membership| ProjectScope {
            selection,
            membership,
            registry_generation: self.scope_host.generation,
            git_status_generation: (*selection == ScopeRef::BuiltIn(BuiltIn::ChangedFiles))
                .then_some(self.git.status_generation),
        });
        self.problems_window.model.rebuild(&Inputs {
            canonical_root: self.canonical_file_operation_root.as_deref(),
            scratches_root: self.scratches_root.as_deref(),
            active: self.documents.active,
            documents: &documents,
            project: &self.code_quality.project.problems,
            scope,
        });
    }

    pub(crate) fn set_problems_scope(&mut self, scope: ScopeRef, cx: &mut Context<Self>) {
        if self.problems_window.model.tab == Tab::Project {
            self.problems_window.scope = scope;
            self.problems_window
                .scroll
                .scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    pub(crate) fn problems_scopes_changed(&mut self, renames: &[(String, String)]) {
        rename(&mut self.problems_window.scope, renames);
        let selection = &self.problems_window.scope;
        if matches!(selection, ScopeRef::User(_)) && self.scope_membership(selection).is_err() {
            self.problems_window.scope = DEFAULT_SCOPE;
        }
    }

    pub(crate) fn problems_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if !self.problems_window_showing()
            || event.keystroke.modifiers != Modifiers::default()
            || !matches!(key, "up" | "down" | "left" | "right" | "enter" | "f4")
            || !self.action_context().problems_window_focused
        {
            return false;
        }
        let tree = self.problems_window.model.tree_mut();
        match key {
            "up" => tree.move_selection(-1),
            "down" => tree.move_selection(1),
            "left" | "right" => {
                if let Some(selected) = tree.selected().cloned()
                    && tree.expanded().contains(&selected) == (key == "left")
                {
                    tree.toggle(&selected);
                }
            }
            _ => {
                if let Some(selected) = tree.selected().cloned() {
                    self.activate_problem(&selected, window, cx);
                }
                return true;
            }
        }
        if let Some(index) = tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == tree.selected())
        {
            self.problems_window
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }

    fn focus_problems_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(ToolWindowId::Problems, window, cx);
    }

    fn activate_problem(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let problem = match self.problems_window.model.tree().get(key) {
            Some(ProblemNode::Problem(problem)) => problem.clone(),
            Some(ProblemNode::Compiler(row)) => {
                if let Some(location) = row.location.clone() {
                    self.activate_project_problem(location, window, cx);
                }
                return;
            }
            _ => return,
        };
        self.switch_document(problem.document, window, cx);
        let Some(byte) = self
            .documents
            .active()
            .filter(|doc| doc.id == problem.document)
            .and_then(|doc| {
                let byte = problem.start_in(
                    doc.version,
                    doc.diagnostics.revision,
                    &doc.diagnostics.entries,
                )?;
                doc.buffer.as_ref()?.is_char_boundary(byte).then_some(byte)
            })
        else {
            return;
        };
        self.select_at(byte, false, false, cx);
        self.notify_selection_changed(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn project_problems_header(&self) -> Option<String> {
        let problems = &self.code_quality.project.problems;
        match &problems.source {
            Source::Compile(config) => {
                let title = format!("Compile: {}", config.display());
                Some(match problems.status.message() {
                    Some(message) => format!("{title} · {message}"),
                    None => title,
                })
            }
            Source::Check => {
                let config = self
                    .code_quality
                    .project
                    .tsconfig
                    .as_deref()
                    .filter(|path| *path != Path::new("tsconfig.json"));
                let message = problems.status.message();
                if let Some(config) = config {
                    let title = format!("Project check: {}", config.display());
                    Some(match message {
                        Some(message) => format!("{title} · {message}"),
                        None => title,
                    })
                } else {
                    message
                        .map(str::to_owned)
                        .or_else(|| (!problems.rows.is_empty()).then(|| "Project check".into()))
                }
            }
        }
    }

    pub(crate) fn project_alias_header(&self) -> Option<&str> {
        let check = &self.code_quality.project;
        matches!(check.problems.source, Source::Check)
            .then_some(check.alias_notice.as_deref())
            .flatten()
    }

    pub(crate) fn problems_window_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let model = &self.problems_window.model;
        let rows = model.tree().len();
        let c = &a.theme.color;
        let s = &a.scales;
        let status = &self.code_quality.project.problems.status;
        let project_message = status.message();
        let paused = model.tab == Tab::Project
            && !self.analysis_allows_project(Passive::ProjectErrors)
            && self.project_errors_available();
        let header_message = (model.tab == Tab::Project
            && (matches!(status, Status::Checking)
                || matches!(
                    self.code_quality.project.problems.source,
                    Source::Compile(_)
                )
                || rows > 0))
            .then(|| self.project_problems_header())
            .flatten();
        let header_selector = match self.code_quality.project.problems.source {
            Source::Check if project_message.is_some() => "problems-project-status",
            _ => "problems-project-source",
        };
        let empty = match model.tab {
            Tab::File if self.problems_waiting_for_server() => "Waiting for the TypeScript server…",
            Tab::File => "No problems in this file",
            Tab::Project if !matches!(status, Status::Checking) => {
                project_message.unwrap_or("No problems found")
            }
            Tab::Project => "",
        };
        div()
            .id("problems-window")
            .debug_selector(|| "problems-window".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(length(s.metric.dock_tabstrip_height))
                    .px(length(s.metric.dock_tab_padding_x))
                    .gap(length(s.space.step_1))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .bg(color(c.surface_chrome))
                    .text_size(length(s.typography.ui_sm.size))
                    .children([Tab::File, Tab::Project].map(|tab| {
                        let id = match tab {
                            Tab::File => "problems-file",
                            Tab::Project => "problems-project",
                        };
                        header_button(id, model.tab == tab, a)
                            .child(tab.title())
                            .when(
                                tab == Tab::Project && self.problems_window.scope != DEFAULT_SCOPE,
                                |button| {
                                    let label =
                                        format!("· {}", scope_name(&self.problems_window.scope));
                                    button.child(
                                        div()
                                            .debug_selector({
                                                let label = label.clone();
                                                move || format!("problems-project-title-{label}")
                                            })
                                            .max_w(length(s.metric.breadcrumbs_crumb_max_width))
                                            .truncate()
                                            .child(label),
                                    )
                                },
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_problems_window(window, cx);
                                if this.problems_window.model.tab != tab {
                                    this.problems_window.model.tab = tab;
                                    this.problems_window
                                        .scroll
                                        .scroll_to_item(0, ScrollStrategy::Top);
                                }
                            }))
                    }))
                    .when(
                        model.tab == Tab::Project && self.project_errors_available(),
                        |header| {
                            header.child(
                                header_button("refresh-project-errors", false, a)
                                    .child("Refresh")
                                    .when(self.can_refresh_project_errors(), |button| {
                                        button.on_click(cx.listener(|this, _, window, cx| {
                                            this.focus_problems_window(window, cx);
                                            this.refresh_project_errors(cx);
                                        }))
                                    })
                                    .when(!self.can_refresh_project_errors(), |button| {
                                        button.cursor_default().text_color(color(c.text_disabled))
                                    }),
                            )
                        },
                    )
                    .child(div().flex_1())
                    .children(
                        paused
                            .then(|| "Paused in Power Save Mode".to_owned())
                            .or(header_message)
                            .map(|message| {
                                div()
                                    .debug_selector(move || {
                                        if paused {
                                            "problems-project-paused"
                                        } else {
                                            header_selector
                                        }
                                        .into()
                                    })
                                    .min_w(length(s.space.step_0))
                                    .truncate()
                                    .text_color(color(c.text_muted))
                                    .child(crate::state::label::single_line(&message))
                            }),
                    )
                    .children(Filter::ALL.map(|filter| {
                        let id = match filter {
                            Filter::Errors => "problems-errors",
                            Filter::Warnings => "problems-warnings",
                            Filter::Info => "problems-info",
                        };
                        header_button(id, model.filters.includes(filter), a)
                            .child(severity_icon(filter.severity(), a))
                            .child(format!("{} {}", filter.title(), model.counts.get(filter)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_problems_window(window, cx);
                                this.problems_window.model.filters.toggle(filter);
                            }))
                    }))
                    .when(model.tab == Tab::Project, |header| {
                        header.child(self.problems_scope_button(a, cx))
                    }),
            )
            .when_some(
                (model.tab == Tab::Project)
                    .then(|| self.project_alias_header())
                    .flatten(),
                |el, notice| {
                    el.child(
                        div()
                            .debug_selector(|| "problems-project-alias-notice".into())
                            .px(length(s.space.step_2))
                            .text_color(color(c.text_muted))
                            .truncate()
                            .child(crate::state::label::single_line(notice)),
                    )
                },
            )
            .when(rows == 0, |el| {
                let id = match model.tab {
                    Tab::File if self.problems_waiting_for_server() => "problems-waiting",
                    Tab::File => "problems-file-empty",
                    Tab::Project => "problems-project-empty",
                };
                el.child(
                    div()
                        .debug_selector(move || id.into())
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_color(color(c.text_muted))
                        .child(empty.to_owned()),
                )
            })
            .when(rows > 0, |el| {
                el.child(
                    uniform_list(
                        "problems-list",
                        rows,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range
                                .map(|index| this.problems_window_row(index, cx))
                                .collect()
                        }),
                    )
                    .debug_selector(|| "problems-list".into())
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .w_full()
                    .track_scroll(&self.problems_window.scroll),
                )
            })
            .when(self.measuring_problems_tree(), |el| {
                el.relative().child(self.perf_problems_tree_paint())
            })
            .into_any_element()
    }

    fn problems_scope_button(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let bounds = Rc::new(Cell::<Bounds<Pixels>>::default());
        let anchor = bounds.clone();
        let s = &a.scales;
        let scope = &self.problems_window.scope;
        header_button("problems-scope", *scope != DEFAULT_SCOPE, a)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_problems_window(window, cx);
                this.open_scope_picker(
                    Site::Problems,
                    anchor.get(),
                    this.problems_window.scope.clone(),
                    window,
                    cx,
                );
            }))
            .child(
                div()
                    .debug_selector(|| "problems-scope-label".into())
                    .max_w(length(s.metric.breadcrumbs_crumb_max_width))
                    .truncate()
                    .child(scope_name(scope).to_owned()),
            )
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .top(length(s.space.step_0))
                    .left(length(s.space.step_0))
                    .size_full(),
            )
    }

    fn problems_window_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        #[cfg(test)]
        ROWS_RENDERED.set(ROWS_RENDERED.get() + 1);
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = self.problems_window.model.tree();
        let row = &tree.rows()[index];
        let key = row.key.clone();
        let selected = tree.selected() == Some(&key);
        let mut el = div()
            .id(("problems-row", index))
            .debug_selector(move || {
                if selected {
                    format!("problems-selected-row-{index}")
                } else {
                    format!("problems-row-{index}")
                }
            })
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .w_full()
            .pl(length(
                s.metric.dock_tab_padding_x + row.depth as f32 * s.metric.tree_indent,
            ))
            .pr(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))));
        match tree.get(&key).expect("visible problem or file") {
            ProblemNode::File { label, counts } => {
                let toggle = key.clone();
                el = el
                    .child(
                        div()
                            .id(("problems-disclosure", index))
                            .debug_selector(move || format!("problems-disclosure-{index}"))
                            .flex()
                            .h_full()
                            .w(length(s.metric.tree_chevron_box))
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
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
                                this.select_problem_row(&toggle, window, cx);
                                this.problems_window.model.tree_mut().toggle(&toggle);
                                cx.stop_propagation();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .child(label.clone()),
                    )
                    .children(Filter::ALL.map(|filter| {
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(length(s.space.step_1))
                            .text_size(length(s.typography.ui_sm.size))
                            .text_color(color(c.text_secondary))
                            .child(severity_icon(filter.severity(), a))
                            .child(counts.get(filter).to_string())
                    }));
            }
            ProblemNode::Problem(problem) => {
                let diagnostic = &problem.diagnostic;
                let detail = diagnostic.header_detail();
                let detail = match diagnostic.server {
                    crate::state::analysis::SYNTAX_SERVER => "Syntax".into(),
                    _ => detail,
                };
                el = el
                    .child(severity_icon(diagnostic.severity, a))
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .child(crate::state::problems_window::row_message(
                                &diagnostic.message,
                            )),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(color(c.text_secondary))
                            .debug_selector(|| format!("problems-detail-{detail}"))
                            .child(detail),
                    )
                    .children(
                        self.documents
                            .get(problem.document)
                            .and_then(|doc| doc.buffer.as_ref())
                            .map(|buffer| {
                                let (line, column) = buffer.line_col(diagnostic.range.start);
                                div()
                                    .flex_shrink_0()
                                    .font_family(a.code_family())
                                    .text_color(color(c.text_secondary))
                                    .child(format!("{line}:{column}"))
                            }),
                    );
            }
            ProblemNode::Compiler(row) => {
                el = el
                    .child(severity_icon(Severity::Error, a))
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .child(crate::state::problems_window::row_message(&row.message)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(color(c.text_secondary))
                            .child(format!("tsc {}", row.code)),
                    )
                    .children(row.location.as_ref().map(|location| {
                        div()
                            .flex_shrink_0()
                            .font_family(a.code_family())
                            .text_color(color(c.text_secondary))
                            .child(format!("{}:{}", location.line, location.column))
                    }));
            }
        }
        el.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.select_problem_row(&key, window, cx);
            if event.click_count() == 2 {
                this.activate_problem(&key, window, cx);
            }
        }))
    }

    fn select_problem_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_problems_window(window, cx);
        self.problems_window
            .model
            .tree_mut()
            .select(Some(key.clone()));
    }
}

pub(crate) fn header_button(id: &'static str, selected: bool, a: &ThemeAdapter) -> Stateful<Div> {
    let c = &a.theme.color;
    let s = &a.scales;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .flex_shrink_0()
        .h(length(s.metric.toolbar_button_height))
        .px(length(s.space.step_2))
        .gap(length(s.space.step_1))
        .rounded(length(s.radius.sm))
        .cursor_pointer()
        .when(selected, |el| {
            el.bg(color(c.fill_active))
                .text_color(color(c.text_primary))
        })
        .when(!selected, |el| {
            el.text_color(color(c.text_muted))
                .hover(|el| el.bg(color(c.fill_hover)))
        })
}

fn severity_icon(
    severity: crate::state::diagnostics::Severity,
    a: &ThemeAdapter,
) -> impl IntoElement {
    svg()
        .path(severity.icon())
        .flex_shrink_0()
        .size(length(a.scales.metric.icon_sm))
        .text_color(color(severity.color(&a.theme.color)))
}

#[cfg(test)]
thread_local! {
    pub(crate) static ROWS_RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
