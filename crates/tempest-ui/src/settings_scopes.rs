//! The Scopes settings page uses the shared line editor for both fields.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{prelude::*, *};
use tempest_scopes::{BuiltIn, Membership, ScopeRef, TESTS_PATTERN, save_scopes};

use crate::{
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    settings_dialog::{page_heading, settings_button},
    state::{
        measurement::Target,
        popup::Files,
        scopes::{Field, Focus, Preview, ScopeSettings, count_matches},
        settings_dialog::Page,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

const EMPTY: &str = "No scopes yet. Add one to name a set of files.";

const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(150);

struct PreviewSubject {
    row: usize,
    name_revision: u64,
    membership: Membership,
}

impl PreviewSubject {
    fn same_as(&self, other: &Self) -> bool {
        self.row == other.row
            && self.name_revision == other.name_revision
            && match (&self.membership, &other.membership) {
                (Membership::All, Membership::All) => true,
                (Membership::Pattern(left), Membership::Pattern(right)) => Arc::ptr_eq(left, right),
                (Membership::Paths(left), Membership::Paths(right)) => {
                    Arc::ptr_eq(left, right) || left == right
                }
                _ => false,
            }
    }
}

struct PreviewRequest {
    subject: PreviewSubject,
    index: Option<Arc<Files>>,
    generation: u64,
    after: Duration,
}

#[derive(Default)]
pub(crate) struct ScopePreview {
    pub(crate) state: Preview,
    request: Option<PreviewRequest>,
    job: Option<(Arc<AtomicBool>, Task<()>)>,
}

impl ScopePreview {
    fn cancel(&mut self) {
        if let Some((cancelled, _task)) = self.job.take() {
            cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn clear(&mut self) {
        self.cancel();
        self.request = None;
        self.state.clear();
    }

    pub(crate) fn task_pending(&self) -> bool {
        self.job.is_some()
    }
}

impl Drop for ScopePreview {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Foundation {
    pub(crate) fn load_scope_settings(&mut self) {
        let Some(dialog) = self
            .settings_dialog
            .as_mut()
            .filter(|dialog| dialog.page == Page::Scopes && dialog.scopes.is_none())
        else {
            return;
        };
        if let Some(file) = self.scope_host.file.clone() {
            let mut settings = ScopeSettings::new(file);
            settings.select(0);
            dialog.scopes = Some(settings);
            self.scope_host.preview.clear();
            self.scope_settings_scroll = UniformListScrollHandle::new();
        }
    }

    pub(crate) fn scope_settings(&self) -> Option<&ScopeSettings> {
        let dialog = self.settings_dialog.as_ref()?;
        (dialog.page == Page::Scopes && self.scopes.file_error.is_none())
            .then_some(dialog.scopes.as_ref())
            .flatten()
    }

    fn scope_settings_mut(&mut self) -> Option<&mut ScopeSettings> {
        self.settings_dialog.as_mut()?.scopes.as_mut()
    }

    fn scope_preview_subject(&self) -> Option<PreviewSubject> {
        let settings = self.scope_settings()?;
        let row = settings.selected?;
        if let Some(scope) = BuiltIn::ALL.get(row) {
            let membership = self.scope_membership(&ScopeRef::BuiltIn(*scope)).ok()?;
            return Some(PreviewSubject {
                row,
                name_revision: 0,
                membership,
            });
        }
        let draft = settings.selected_user()?;
        Some(PreviewSubject {
            row,
            name_revision: draft.input(Field::Name).revision,
            membership: Membership::Pattern(draft.matcher().ok()?),
        })
    }

    pub(crate) fn sync_scope_preview(&mut self, cx: &mut Context<Self>) {
        if self.scope_settings().is_some()
            && self
                .text_target()
                .is_some_and(|input| input.composition().is_some())
        {
            return;
        }
        let (Some(root), Some(subject)) = (
            self.canonical_file_operation_root.clone(),
            self.scope_preview_subject(),
        ) else {
            self.scope_host.preview.clear();
            return;
        };
        let index = self
            .quick_open_index
            .as_ref()
            .filter(|index| self.project_root.as_ref() == Some(&index.root));
        let now = self.executor_now(cx);
        let preview = &mut self.scope_host.preview;
        if preview.request.as_ref().is_none_or(|request| {
            !request.subject.same_as(&subject)
                || match (&request.index, index) {
                    (Some(previous), Some(current)) => !Arc::ptr_eq(previous, current),
                    (None, None) => false,
                    _ => true,
                }
        }) {
            preview.cancel();
            preview.request = Some(PreviewRequest {
                subject,
                index: index.cloned(),
                generation: preview.state.start(),
                after: now + PREVIEW_DEBOUNCE,
            });
        }
        let request = preview.request.as_ref().unwrap();
        if !preview.state.is_counting() || preview.job.is_some() {
            return;
        }
        let index = index.cloned();
        let delay = request.after.saturating_sub(now);
        let generation = request.generation;
        let membership = request.subject.membership.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let task = cx.spawn(async move |this, cx| {
            let executor = cx.background_executor();
            if !delay.is_zero() {
                executor.timer(delay).await;
            }
            let count = executor
                .spawn(async move {
                    if let Some(index) = index {
                        count_matches(&membership, &index.paths, &worker_cancelled)
                    } else {
                        let paths = tempest_project::index_files(root).ok()?;
                        count_matches(&membership, &paths, &worker_cancelled)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let preview = &mut this.scope_host.preview;
                if preview.state.finish(generation, count) {
                    preview.job = None;
                    cx.notify();
                }
            });
        });
        preview.job = Some((cancelled, task));
    }

    fn scope_preview_line(&self, a: &ThemeAdapter) -> Option<Stateful<Div>> {
        let message = self.scope_host.preview.state.message()?;
        Some(detail("scope-preview", &message, a))
    }

    pub(crate) fn scope_settings_list_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(settings) = self.scope_settings() else {
            return false;
        };
        if settings.focus != Focus::List || key.modifiers.modified() {
            return false;
        }
        let row = settings.selected.unwrap_or(0);
        let next = match key.key.as_str() {
            "up" => row.saturating_sub(1),
            "down" => (row + 1).min(settings.row_count() - 1),
            _ => return false,
        };
        self.select_scope_settings_row(next, window, cx);
        true
    }

    pub(crate) fn tab_scope_settings(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scopes.file_error.is_some() {
            return;
        }
        let Some(settings) = self.scope_settings_mut() else {
            return;
        };
        if settings.selected_user().is_none() {
            return;
        }
        settings.focus = match (settings.focus, backwards) {
            (Focus::List, false) | (Focus::Field(Field::Pattern), true) => {
                Focus::Field(Field::Name)
            }
            (Focus::List, true) | (Focus::Field(Field::Name), false) => {
                Focus::Field(Field::Pattern)
            }
            _ => Focus::List,
        };
        self.scope_settings_focus_changed(window, cx);
    }

    pub(crate) fn apply_scope_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        let (Some(root), Some(settings)) = (self.project_root.as_ref(), self.scope_settings())
        else {
            return;
        };
        if let Some(row) = settings.first_invalid() {
            self.select_scope_settings_row(row, window, cx);
            return;
        }
        let Some(edits) = settings.edits() else {
            return;
        };
        match save_scopes(root, &settings.loaded, &edits.entries) {
            Ok(saved) => {
                self.install_scopes(Ok(saved), &edits.renames, cx);
                let saved = self.scope_host.file.clone().unwrap();
                self.scope_settings_mut().unwrap().accept(saved);
            }
            Err(error) => self.scope_settings_mut().unwrap().write_error = Some(error.to_string()),
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn scope_settings_focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scope_settings_mut().unwrap().text_scroll.set(0.);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn select_scope_settings_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_scope_list(|settings| settings.select(row), window, cx);
    }

    fn edit_scope_list(
        &mut self,
        edit: impl FnOnce(&mut ScopeSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        let settings = self.scope_settings_mut().unwrap();
        edit(settings);
        if let Some(row) = settings.selected {
            self.scope_settings_scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
        self.scope_settings_focus_changed(window, cx);
    }

    pub(crate) fn settings_scopes_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let page = div()
            .id("settings-scopes-page")
            .debug_selector(|| "settings-scopes-page".into())
            .size_full()
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("Scopes", a));
        if let Some(error) = &self.scopes.file_error {
            return page
                .child(error_message("scope-file-error", error, a))
                .into_any_element();
        }
        let Some(settings) = self.scope_settings() else {
            let message = if self.project_root.is_some() {
                "Loading scopes…"
            } else {
                "Open a folder to configure scopes"
            };
            return page
                .child(detail("scope-settings-notice", message, a))
                .into_any_element();
        };
        let editable = settings.selected_user().is_some();
        page.child(
            div()
                .flex()
                .flex_wrap()
                .gap(length(s.space.step_1))
                .child(settings_button(
                    "scope-add",
                    "Add",
                    true,
                    a,
                    cx,
                    |this, window, cx| {
                        this.edit_scope_list(ScopeSettings::add, window, cx);
                    },
                ))
                .child(settings_button(
                    "scope-duplicate",
                    "Duplicate",
                    editable,
                    a,
                    cx,
                    |this, window, cx| {
                        this.edit_scope_list(ScopeSettings::duplicate, window, cx);
                    },
                ))
                .child(settings_button(
                    "scope-remove",
                    "Remove",
                    editable,
                    a,
                    cx,
                    |this, window, cx| {
                        this.edit_scope_list(ScopeSettings::remove, window, cx);
                    },
                ))
                .child(div().flex_1())
                .child(settings_button(
                    "scope-apply",
                    "Apply",
                    settings.can_apply() || settings.first_invalid().is_some(),
                    a,
                    cx,
                    Self::apply_scope_settings,
                )),
        )
        .when_some(settings.write_error.as_deref(), |page, error| {
            page.child(error_message("scope-write-error", error, a))
        })
        .child(
            div()
                .flex_1()
                .min_h(length(s.space.step_0))
                .flex()
                .gap(length(s.space.step_3))
                .child(
                    div()
                        .w(length(s.metric.settings_dialog_page_list_width))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .rounded(length(s.radius.sm))
                        .border(length(s.border.hairline))
                        .border_color(color(if settings.focus == Focus::List {
                            c.focus_ring
                        } else {
                            c.border_subtle
                        }))
                        .child(
                            uniform_list(
                                "settings-scope-list",
                                settings.row_count(),
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    range.map(|row| this.scope_settings_row(row, cx)).collect()
                                }),
                            )
                            .flex_1()
                            .min_h(length(s.space.step_0))
                            .track_scroll(&self.scope_settings_scroll),
                        )
                        .when(settings.drafts.is_empty(), |list| {
                            list.child(detail("scope-empty", EMPTY, a).p(length(s.space.step_2)))
                        }),
                )
                .child(
                    div()
                        .id("scope-details")
                        .flex_1()
                        .min_w(length(s.space.step_0))
                        .overflow_y_scroll()
                        .when_some(
                            settings
                                .selected
                                .and_then(|row| BuiltIn::ALL.get(row))
                                .copied(),
                            |details, built_in| {
                                details.child(self.built_in_scope_details(built_in, a))
                            },
                        )
                        .when(editable, |details| {
                            details.child(
                                div()
                                    .id("scope-editor")
                                    .debug_selector(|| "scope-editor".into())
                                    .flex()
                                    .flex_col()
                                    .gap(length(s.space.step_2))
                                    .child(self.scope_settings_field(Field::Name, settings, a, cx))
                                    .child(self.scope_settings_field(
                                        Field::Pattern,
                                        settings,
                                        a,
                                        cx,
                                    ))
                                    .children(self.scope_preview_line(a)),
                            )
                        }),
                ),
        )
        .into_any_element()
    }

    fn scope_settings_row(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let settings = self.scope_settings().unwrap();
        let built_in = BuiltIn::ALL.get(row);
        let invalid = row
            .checked_sub(BuiltIn::ALL.len())
            .is_some_and(|index| settings.drafts[index].matcher().is_err());
        let label = built_in.map_or_else(
            || settings.drafts[row - BuiltIn::ALL.len()].name(),
            |scope| scope.label().to_owned(),
        );
        div()
            .id(("scope-row", row))
            .debug_selector(move || format!("scope-row-{row}"))
            .w_full()
            .h(length(s.metric.tree_row_height))
            .px(length(s.space.step_2))
            .flex()
            .items_center()
            .gap(length(s.space.step_1))
            .cursor_pointer()
            .when(built_in.is_some(), |row| {
                row.text_color(color(c.text_muted))
            })
            .when(settings.selected == Some(row), |row| {
                row.bg(color(c.fill_selected))
            })
            .when(settings.selected != Some(row), |row| {
                row.hover(|row| row.bg(color(c.fill_hover)))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .max_w_full()
                    .truncate()
                    .debug_selector(|| format!("scope-row-{row}-name-{label}"))
                    .child(label),
            )
            .when(invalid, |el| {
                el.child(
                    div()
                        .debug_selector(move || format!("scope-row-pattern-error-{row}"))
                        .flex_1()
                        .min_w(length(s.space.step_0))
                        .truncate()
                        .text_right()
                        .text_color(color(c.diag_error))
                        .child("Invalid pattern"),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_scope_settings_row(row, window, cx);
            }))
    }

    fn built_in_scope_details(&self, built_in: BuiltIn, a: &ThemeAdapter) -> Stateful<Div> {
        div()
            .id("scope-built-in")
            .debug_selector(|| "scope-built-in".into())
            .flex()
            .flex_col()
            .gap(length(a.scales.space.step_2))
            .child(page_heading(built_in.label(), a))
            .child(
                detail(
                    "scope-built-in-description",
                    built_in_description(built_in),
                    a,
                )
                .whitespace_nowrap()
                .overflow_x_scroll(),
            )
            .children(self.scope_preview_line(a))
    }

    fn scope_settings_field(
        &self,
        field: Field,
        settings: &ScopeSettings,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let (label, id, error_id) = match field {
            Field::Name => ("Name", "scope-name", "scope-name-error"),
            Field::Pattern => ("Pattern", "scope-pattern", "scope-pattern-error"),
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let active = settings.focus == Focus::Field(field);
        let input = settings.selected_user().unwrap().input(field);
        let error = settings.selected_error(field);
        let owner = cx.entity();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .w(length(s.metric.settings_postfix_key_width))
                            .flex_shrink_0()
                            .child(label),
                    )
                    .child(
                        div()
                            .id(id)
                            .debug_selector(move || id.into())
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .h(length(s.metric.button_height))
                            .rounded(length(s.radius.sm))
                            .border(length(s.border.hairline))
                            .border_color(color(if error.is_some() {
                                c.diag_error
                            } else if active {
                                c.focus_ring
                            } else {
                                c.border_subtle
                            }))
                            .bg(color(c.surface_editor))
                            .cursor(CursorStyle::IBeam)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    let index = active
                                        .then(|| {
                                            this.character_index_for_point(
                                                event.position,
                                                window,
                                                cx,
                                            )
                                        })
                                        .flatten();
                                    this.commit_composition();
                                    this.scope_settings_mut().unwrap().focus = Focus::Field(field);
                                    if let Some(index) = index
                                        && let Some(input) = this.text_target_mut()
                                    {
                                        let byte = input.buffer.utf16_offset_to_byte(index);
                                        input.select_pointer(
                                            byte,
                                            event.modifiers.shift,
                                            event.click_count,
                                        );
                                    }
                                    this.scope_settings_focus_changed(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .when(!active, |el| {
                                el.px(length(s.space.step_2))
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .min_w(length(s.space.step_0))
                                            .text_ellipsis()
                                            .child(input.text()),
                                    )
                            })
                            .when(active, |el| {
                                el.child(
                                    canvas(
                                        |_, _, _| (),
                                        move |bounds, _, window, cx| {
                                            let (focus, bounds) = owner.update(cx, |view, cx| {
                                                let settings = view.scope_settings().unwrap();
                                                let input = settings.input().unwrap();
                                                let bounds = paint_query(
                                                    view,
                                                    QueryPaint {
                                                        input,
                                                        placeholder: "",
                                                        scroll: &settings.text_scroll,
                                                        target: Target::LineInput {
                                                            session: view.popup_generation,
                                                            revision: input.revision,
                                                            generation: view
                                                                .input
                                                                .composition_generation,
                                                        },
                                                    },
                                                    bounds,
                                                    window,
                                                    cx,
                                                );
                                                view.input.line_bounds = Some(bounds);
                                                (view.focus_handle.clone(), bounds)
                                            });
                                            window.handle_input(
                                                &focus,
                                                ElementInputHandler::new(bounds, owner),
                                                cx,
                                            );
                                        },
                                    )
                                    .size_full(),
                                )
                            }),
                    ),
            )
            .when_some(error, |el, error| {
                el.child(
                    div()
                        .pl(length(s.metric.settings_postfix_key_width + s.space.step_2))
                        .child(error_message(error_id, &error, a)),
                )
            })
    }
}

pub(crate) fn built_in_description(scope: BuiltIn) -> &'static str {
    match scope {
        BuiltIn::ProjectFiles => "All files in the project",
        BuiltIn::OpenFiles => "Project files open in editor tabs",
        BuiltIn::CurrentFile => "The active project file",
        BuiltIn::ChangedFiles => "Files with changes in Git",
        BuiltIn::Tests => TESTS_PATTERN,
    }
}

fn detail(id: &'static str, message: &str, a: &ThemeAdapter) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .text_color(color(a.theme.color.text_muted))
        .child(message.to_owned())
}

fn error_message(id: &'static str, message: &str, a: &ThemeAdapter) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .text_color(color(a.theme.color.diag_error))
        .child(message.to_owned())
}
