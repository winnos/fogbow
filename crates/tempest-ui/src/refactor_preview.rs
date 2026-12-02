//! Workspace-edit review inside the bottom dock.
use crate::{
    commit_panel::{Check, button, checkbox},
    diff_view::RowStyle,
    foundation::Foundation,
    refactor::Origin,
    state::{
        dock::ToolWindowId,
        documents::Documents,
        refactor::{Application, EditPlan, FsOp, Preview, Row, Sources, Target},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::RefCell, path::Path, rc::Rc};

pub(crate) struct RefactorPreview {
    model: Rc<RefCell<Preview>>,
    pub(crate) origin: Option<Origin>,
    rows: Vec<usize>,
    collapsed: Vec<bool>,
    cursor: usize,
    list_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
    focus_on_open: bool,
    pub(crate) record_dock_open: bool,
    working: bool,
    stale: Option<String>,
    refresh_blocked: bool,
    #[cfg(test)]
    painted: RefCell<std::collections::BTreeSet<usize>>,
}

impl RefactorPreview {
    pub(crate) fn new(plan: EditPlan, origin: Origin, record_dock_open: bool) -> Self {
        let mut panel = Self {
            collapsed: vec![false; plan.files.len()],
            model: Rc::new(RefCell::new(Preview::new(plan))),
            origin: Some(origin),
            rows: Vec::new(),
            cursor: 0,
            list_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            focus_on_open: true,
            record_dock_open,
            working: false,
            stale: None,
            refresh_blocked: false,
            #[cfg(test)]
            painted: RefCell::default(),
        };
        panel.rebuild_rows();
        panel
    }

    fn rebuild_rows(&mut self) {
        let model = self.model.borrow();
        let rows = model.rows().iter().enumerate();
        self.rows.clear();
        self.rows.extend(
            rows.clone()
                .filter_map(|(index, row)| matches!(row, Row::Conflict(_)).then_some(index)),
        );
        self.rows.extend(rows.filter_map(|(index, row)| match *row {
            Row::Conflict(_) => None,
            Row::Edit { file, .. } if self.collapsed[file] => None,
            _ => Some(index),
        }));
    }

    pub(crate) fn can_apply(&self) -> bool {
        if self.working || self.stale.is_some() {
            return false;
        }
        let model = self.model.borrow();
        let plan = model.baseline();
        !plan.has_blocking_conflict()
            && (!plan.ops.is_empty()
                || (0..plan.files.len()).any(|file| model.included(Row::File(file)) == Some(true)))
    }

    pub(crate) fn changed(&mut self, reason: String) {
        self.working = false;
        self.stale = Some(reason);
    }

    #[cfg(test)]
    pub(crate) fn stale_reason(&self) -> Option<&str> {
        self.stale.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn refresh_blocked(&self) -> bool {
        self.refresh_blocked
    }

    fn notice_open_changes(&mut self, documents: &Documents) {
        if self.working || self.stale.is_some() {
            return;
        }
        let changed = {
            let model = self.model.borrow();
            model
                .baseline()
                .files
                .iter()
                .enumerate()
                .find_map(|(index, file)| {
                    let Target::Open { id, version } = file.target else {
                        return None;
                    };
                    let changed = documents.get(id).is_none_or(|doc| {
                        doc.version != version
                            || doc.key().is_none_or(|key| key.path() != file.key.path())
                    });
                    (changed && model.included(Row::File(index)) == Some(true)).then(|| {
                        format!("{}: Document version is stale", file.key.path().display())
                    })
                })
        };
        if let Some(reason) = changed {
            self.changed(reason);
        }
    }

    fn selected_row(&self) -> Option<Row> {
        self.model.borrow().row(*self.rows.get(self.cursor)?)
    }

    fn selected_file(&self) -> Option<usize> {
        match self.selected_row()? {
            Row::File(file) | Row::Edit { file, .. } => Some(file),
            Row::Operation(_) | Row::Conflict(_) => None,
        }
    }

    fn select(&mut self, cursor: usize) {
        let previous = self.selected_file();
        self.cursor = cursor;
        if self.selected_file() != previous {
            self.diff_scroll = UniformListScrollHandle::new();
        }
    }

    pub(crate) fn set_collapsed(&mut self, file: usize, collapsed: bool) {
        if self.collapsed[file] != collapsed {
            self.collapsed[file] = collapsed;
            self.rebuild_rows();
            self.list_scroll
                .scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        }
    }

    pub(crate) fn toggle_row(&mut self, row: Row) {
        if let Some(cursor) = self
            .rows
            .iter()
            .position(|index| self.model.borrow().row(*index) == Some(row))
        {
            self.select(cursor);
            self.toggle();
        }
    }

    fn toggle(&mut self) {
        if self.can_toggle()
            && let Some(&index) = self.rows.get(self.cursor)
        {
            self.model.borrow_mut().toggle(index);
        }
    }

    fn can_toggle(&self) -> bool {
        !self.working
            && !self.refresh_blocked
            && !self
                .origin
                .as_ref()
                .is_some_and(|origin| origin.atomic_preview)
    }

    pub(crate) fn measurement_scroll(&self) -> &UniformListScrollHandle {
        &self.list_scroll
    }

    pub(crate) fn select_first_measurement_file(&mut self) {
        // The synthetic plan begins with its blocking conflict, then the files.
        self.select(1);
    }
}

impl Foundation {
    pub(crate) fn sync_refactor_preview_dock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.invalidate_held_preview();
        let preview = ToolWindowId::RefactorPreview;
        if let Some(panel) = &mut self.refactor.preview {
            panel.notice_open_changes(&self.documents);
            if std::mem::take(&mut panel.focus_on_open) {
                if std::mem::take(&mut panel.record_dock_open)
                    || !self.dock.visible_on(self.dock.side_of(preview))
                {
                    self.dock.record_preview_open();
                }
                if !self.dock.showing(preview) {
                    self.toggle_tool_window(preview, window, cx);
                } else {
                    self.focus_tool_window(preview, window, cx);
                }
            }
        } else if self.dock.active_on(self.dock.side_of(preview)) == Some(preview) {
            #[cfg(test)]
            if self.refactor.defer_preview_dock_close {
                return;
            }
            self.close_refactor_preview(window, cx);
        }
    }

    pub(crate) fn refactor_preview_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tool_window_focused(ToolWindowId::RefactorPreview) {
            return false;
        }
        let Some(panel) = &mut self.refactor.preview else {
            return false;
        };
        let key = &event.keystroke;
        if key.modifiers
            == (Modifiers {
                platform: true,
                ..Modifiers::default()
            })
        {
            match key.key.as_str() {
                "enter" => self.confirm_refactor_preview(cx),
                "." => self.close_refactor_preview(window, cx),
                _ => return false,
            }
        } else if key.modifiers == Modifiers::default() {
            match key.key.as_str() {
                "up" | "down" => {
                    let cursor = if key.key == "up" {
                        panel.cursor.saturating_sub(1)
                    } else {
                        (panel.cursor + 1).min(panel.rows.len().saturating_sub(1))
                    };
                    panel.select(cursor);
                    panel
                        .list_scroll
                        .scroll_to_item(cursor, ScrollStrategy::Nearest);
                }
                "space" => panel.toggle(),
                "left" | "right" => {
                    if let Some(Row::File(file)) = panel.selected_row() {
                        panel.set_collapsed(file, key.key == "left");
                    }
                }
                _ => return false,
            }
            cx.notify();
        } else {
            return false;
        }
        true
    }

    fn confirm_refactor_preview(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self
            .refactor
            .preview
            .as_mut()
            .filter(|panel| panel.can_apply())
        else {
            return;
        };
        let plan = panel.model.borrow().confirm_resource_changes();
        if let Err(error) = Application::validate(&plan, &self.documents) {
            panel.changed(error.to_string());
            cx.notify();
            return;
        }
        panel.working = true;
        let model = Rc::downgrade(&panel.model);
        let disk = cx.background_executor().spawn(async move {
            let result = Application::validate_disk(&plan);
            (plan, result)
        });
        cx.spawn(async move |this, cx| {
            let (plan, result) = disk.await;
            let _ = this.update(cx, |this, cx| {
                let Some(panel) = this
                    .refactor
                    .preview
                    .as_mut()
                    .filter(|panel| model.ptr_eq(&Rc::downgrade(&panel.model)))
                else {
                    return;
                };
                match result {
                    Ok(()) => {
                        let origin = panel.origin.take().expect("pending preview origin");
                        this.apply_refactor(plan, origin, true, cx);
                    }
                    Err(error) => panel.changed(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh_refactor_preview(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self
            .refactor
            .preview
            .as_mut()
            .filter(|panel| panel.stale.is_some() && !panel.working && !panel.refresh_blocked)
        else {
            return;
        };
        let held = panel.origin.as_ref().is_some_and(Origin::is_held);
        let model = Rc::downgrade(&panel.model);
        let plan = if held {
            panel.model.borrow().confirm_resource_changes()
        } else {
            panel.model.borrow().baseline().clone()
        };
        let sources = Sources::capture(&self.documents, |_| None);
        panel.working = true;
        let refreshed = cx.background_executor().spawn(async move {
            if held {
                Application::validate_disk(&plan)
                    .map(|()| plan)
                    .map_err(|error| error.to_string())
            } else {
                plan.refresh_snapshots(&sources)
                    .map_err(|conflict| format!("{}: {}", conflict.path.display(), conflict.reason))
            }
        });
        cx.spawn(async move |this, cx| {
            let refreshed = refreshed.await;
            let _ = this.update(cx, |this, cx| {
                let Some(panel) = this
                    .refactor
                    .preview
                    .as_mut()
                    .filter(|panel| model.ptr_eq(&Rc::downgrade(&panel.model)))
                else {
                    return;
                };
                let result = refreshed.and_then(|plan| {
                    let candidate = if held {
                        plan
                    } else {
                        let mut model = panel.model.borrow_mut();
                        model.refresh_snapshots(plan);
                        model.confirm_resource_changes()
                    };
                    Application::validate(&candidate, &this.documents)
                        .map_err(|error| error.to_string())
                });
                panel.working = false;
                panel.stale = result.err();
                panel.refresh_blocked = held && panel.stale.is_some();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn refactor_preview_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let Some(panel) = &self.refactor.preview else {
            return crate::dock_panels::empty_panel(ToolWindowId::RefactorPreview, a);
        };
        let c = &a.theme.color;
        let s = &a.scales;
        let (label, has_conflicts) = {
            let model = panel.model.borrow();
            (
                model.baseline().label.clone(),
                !model.baseline().conflicts.is_empty(),
            )
        };
        let enabled = panel.can_apply();
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(length(s.metric.diff_header_height))
            .px(length(s.space.step_2))
            .gap(length(s.space.step_2))
            .bg(color(c.surface_chrome))
            .child(div().flex_1().min_w(Pixels::ZERO).truncate().child(label))
            .child(
                button("refactor-preview-cancel", "Cancel", true, false, a).on_click(
                    cx.listener(|this, _, window, cx| this.close_refactor_preview(window, cx)),
                ),
            )
            .child(
                button(
                    "refactor-preview-apply",
                    if has_conflicts {
                        "Refactor Anyway"
                    } else {
                        "Do Refactor"
                    },
                    enabled,
                    false,
                    a,
                )
                .on_click(cx.listener(|this, _, _, cx| this.confirm_refactor_preview(cx))),
            );
        let owner = cx.entity();
        let list = uniform_list(
            "refactor-preview-list",
            panel.rows.len(),
            move |range, _, cx| {
                let view = owner.read(cx);
                let Some(panel) = &view.refactor.preview else {
                    return Vec::new();
                };
                #[cfg(test)]
                panel.painted.borrow_mut().extend(range.clone());
                let model = panel.model.borrow();
                let a = cx.global::<ThemeAdapter>();
                range
                    .filter_map(|index| {
                        let model_index = *panel.rows.get(index)?;
                        let row = model.row(model_index)?;
                        Some(preview_row(view, panel, &model, index, row, a, &owner))
                    })
                    .collect()
            },
        )
        .size_full()
        .track_scroll(&panel.list_scroll)
        .when(crate::measurement::refactor_measurement_active(), |list| {
            let model = panel.model.borrow();
            let plan = model.baseline();
            list.with_decoration(crate::measurement::RefactorListPaint::preview(
                plan.files.len(),
                plan.ops.len() + plan.conflicts.len(),
            ))
        });
        div()
            .id("refactor-preview")
            .debug_selector(|| "refactor-preview".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(Pixels::ZERO)
            .text_size(length(s.typography.ui_sm.size))
            .child(header)
            .when_some(panel.stale.clone(), |el, reason| {
                el.child(
                    div()
                        .id("refactor-preview-stale")
                        .debug_selector(|| "refactor-preview-stale".into())
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .h(length(s.metric.diff_header_height))
                        .px(length(s.space.step_2))
                        .gap(length(s.space.step_2))
                        .border_b(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .child(
                            div()
                                .text_color(color(c.diag_warning))
                                .child("Files changed"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(Pixels::ZERO)
                                .truncate()
                                .text_color(color(c.text_secondary))
                                .child(reason),
                        )
                        .when(!panel.refresh_blocked, |bar| {
                            bar.child(
                                button(
                                    "refactor-preview-refresh",
                                    "Refresh",
                                    !panel.working,
                                    false,
                                    a,
                                )
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.refresh_refactor_preview(cx)),
                                ),
                            )
                        }),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(Pixels::ZERO)
                    .child(
                        div()
                            .id("refactor-preview-rows")
                            .debug_selector(|| "refactor-preview-rows".into())
                            .w(length(s.metric.commit_list_width))
                            .border_r(length(s.border.hairline))
                            .border_color(color(c.border_subtle))
                            .child(list),
                    )
                    .child(panel.diff_view(self, a, cx)),
            )
            .into_any_element()
    }
}

fn preview_row(
    view: &Foundation,
    panel: &RefactorPreview,
    model: &Preview,
    index: usize,
    row: Row,
    a: &ThemeAdapter,
    owner: &Entity<Foundation>,
) -> Stateful<Div> {
    let c = &a.theme.color;
    let s = &a.scales;
    let active = panel.cursor == index;
    let toggle_enabled = panel.can_toggle();
    let check = model.included(row).map(|checked| match row {
        Row::File(file) if checked && model.file_has_exclusions(file) => Check::Partial,
        _ if checked => Check::On,
        _ => Check::Off,
    });
    let (text, tint, icon) = match row {
        Row::File(file) => {
            let plan = model.file(file).unwrap();
            (
                display_path(view, plan.key.path()),
                c.text_primary,
                Some(if panel.collapsed[file] {
                    "icons/chevron-right.svg"
                } else {
                    "icons/chevron-down.svg"
                }),
            )
        }
        Row::Edit { file, change } => {
            let plan = model.file(file).unwrap();
            let edit = &plan.changes[change];
            let line = plan.before.byte_to_line(edit.range.start) + 1;
            let old = plan.before.slice(edit.range.clone()).unwrap();
            let old = snippet(old.chunks().flat_map(str::chars));
            let new = snippet(edit.text().chars());
            let note = plan.annotations[change]
                .as_deref()
                .map_or(String::new(), |note| format!(" · {note}"));
            (
                format!("L{line}  {old} → {new}{note}"),
                c.text_secondary,
                None,
            )
        }
        Row::Operation(op) => match model.operation(op).unwrap() {
            FsOp::Create { path } => (
                format!("Create {}", display_path(view, path)),
                c.text_primary,
                None,
            ),
            FsOp::Rename { from, to } => (
                format!("{} → {}", display_path(view, from), display_path(view, to)),
                c.text_primary,
                None,
            ),
            FsOp::Delete { path } => (
                format!("Move {} to Trash", display_path(view, path)),
                c.text_primary,
                None,
            ),
        },
        Row::Conflict(conflict) => {
            let conflict = model.conflict(conflict).unwrap();
            (
                display_path(view, &conflict.path),
                if conflict.blocking {
                    c.diag_error
                } else {
                    c.diag_warning
                },
                Some("icons/circle-exclamation-point.svg"),
            )
        }
    };
    let reason = if let Row::Conflict(index) = row {
        model
            .conflict(index)
            .map(|conflict| conflict.reason.clone())
    } else {
        None
    };
    let icon_size = length(s.metric.icon_sm);
    let entity = owner.clone();
    div()
        .id(("refactor-preview-row", index))
        .debug_selector(move || format!("refactor-preview-row-{index}"))
        .w_full()
        .h(length(s.metric.toolbar_button_height))
        .flex()
        .items_center()
        .gap(length(s.space.step_1))
        .px(length(s.space.step_2))
        .when(matches!(row, Row::Edit { .. }), |el| {
            el.pl(length(s.space.step_5))
        })
        .text_color(color(tint))
        .when(active, |el| el.bg(color(c.fill_selected)))
        .when(!active, |el| {
            el.hover(|style| style.bg(color(c.fill_hover)))
        })
        .cursor_pointer()
        .when_some(icon, |el, icon| {
            let entity = owner.clone();
            el.child(
                div()
                    .id("refactor-preview-row-icon")
                    .flex_shrink_0()
                    .child(svg().path(icon).size(icon_size).text_color(color(tint)))
                    .when(matches!(row, Row::File(_)), |el| {
                        el.on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            entity.update(cx, |view, cx| {
                                if let (Some(panel), Row::File(file)) =
                                    (&mut view.refactor.preview, row)
                                {
                                    panel.select(index);
                                    panel.set_collapsed(file, !panel.collapsed[file]);
                                    cx.notify();
                                }
                            });
                        })
                    }),
            )
        })
        .when_some(check, |el, check| {
            let entity = owner.clone();
            el.child(
                checkbox("refactor-preview-check", check, toggle_enabled, a)
                    .debug_selector(move || format!("refactor-preview-check-{index}"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        entity.update(cx, |view, cx| {
                            if let Some(panel) = &mut view.refactor.preview {
                                panel.select(index);
                                panel.toggle();
                                cx.notify();
                            }
                        });
                    }),
            )
        })
        .child(div().min_w(Pixels::ZERO).flex_1().truncate().child(text))
        .when_some(reason, |el, reason| {
            el.child(
                div()
                    .flex_1()
                    .min_w(Pixels::ZERO)
                    .truncate()
                    .text_color(color(c.text_secondary))
                    .child(reason),
            )
        })
        .on_click(move |_, _, cx| {
            entity.update(cx, |view, cx| {
                if let Some(panel) = &mut view.refactor.preview {
                    panel.select(index);
                    cx.notify();
                }
            });
        })
}

impl RefactorPreview {
    fn diff_view(
        &self,
        view: &Foundation,
        a: &ThemeAdapter,
        cx: &Context<Foundation>,
    ) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(length(s.metric.commit_preview_min_width))
            .min_h(Pixels::ZERO)
            .overflow_hidden()
            .id("refactor-preview-diff")
            .debug_selector(|| "refactor-preview-diff".into());
        let Some(file) = self.selected_file() else {
            let model = self.model.borrow();
            let detail = match self.selected_row() {
                Some(Row::Conflict(conflict)) => model.conflict(conflict).map(|c| c.reason.clone()),
                Some(Row::Operation(op)) => model.operation(op).map(|op| match op {
                    FsOp::Create { path } => format!("Create {}", display_path(view, path)),
                    FsOp::Delete { path } => format!("Move {} to Trash", display_path(view, path)),
                    FsOp::Rename { from, to } => format!(
                        "Rename {} to {}",
                        display_path(view, from),
                        display_path(view, to)
                    ),
                }),
                _ => None,
            };
            return pane
                .children(detail.map(|detail| {
                    div()
                        .p(length(s.space.step_2))
                        .text_color(color(c.text_secondary))
                        .child(detail)
                }))
                .into_any_element();
        };
        let mut model = self.model.borrow_mut();
        let path = display_path(view, model.file(file).unwrap().key.path());
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(length(s.metric.dock_tabstrip_height))
            .px(length(s.space.step_2))
            .bg(color(c.surface_chrome))
            .child(div().flex_1().min_w(Pixels::ZERO).truncate().child(path));
        let Some(diff) = model.diff(file).filter(|diff| !diff.rows.is_empty()) else {
            return pane
                .child(header)
                .child(
                    div()
                        .p(length(s.space.step_2))
                        .text_color(color(c.text_muted))
                        .child("No text changes"),
                )
                .into_any_element();
        };
        let longest = diff.hunks.last().map_or(0, |hunk| {
            (hunk.old_start + hunk.old_lines).max(hunk.new_start + hunk.new_lines) as usize
        });
        let style = RowStyle::new(longest, a, cx);
        let mut count = 0;
        let offsets: Vec<_> = diff
            .rows
            .iter()
            .map(|hunk| {
                let first = count;
                count += hunk.len() + 1;
                first
            })
            .collect();
        let model = Rc::clone(&self.model);
        let list = uniform_list("refactor-preview-diff-list", count, move |range, _, _| {
            let mut model = model.borrow_mut();
            let diff = model.diff(file).unwrap();
            range
                .map(|index| {
                    let hunk = offsets.partition_point(|offset| *offset <= index) - 1;
                    let within = index - offsets[hunk];
                    if within == 0 {
                        let hunk = &diff.hunks[hunk];
                        style.hunk_header(
                            index,
                            format!(
                                "@@ -{},{} +{},{} @@",
                                hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
                            ),
                            None,
                        )
                    } else {
                        let row = &diff.rows[hunk][within - 1];
                        style.preview_row(
                            index,
                            row.row,
                            String::from_utf8_lossy(&row.text).trim_end_matches(['\r', '\n']),
                            None,
                        )
                    }
                })
                .collect()
        })
        .size_full()
        .track_scroll(&self.diff_scroll);
        pane.child(header)
            .child(
                div()
                    .flex_1()
                    .min_h(Pixels::ZERO)
                    .font_family(a.code_family())
                    .text_size(length(s.typography.code_md.size))
                    .line_height(length(s.typography.code_md.line))
                    .child(list),
            )
            .into_any_element()
    }
}

fn display_path(view: &Foundation, path: &Path) -> String {
    view.canonical_file_operation_root
        .as_deref()
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn snippet(chars: impl Iterator<Item = char>) -> String {
    let mut text = String::new();
    for (index, ch) in chars.enumerate() {
        if index == 96 || ch == '\n' {
            text.push('…');
            break;
        }
        text.push(if ch == '\t' { ' ' } else { ch });
    }
    if text.is_empty() { "∅".into() } else { text }
}

#[cfg(test)]
#[path = "refactor_preview_tests.rs"]
mod refactor_preview_tests;

#[cfg(test)]
impl RefactorPreview {
    pub(crate) fn test_model(&self) -> std::cell::Ref<'_, Preview> {
        self.model.borrow()
    }
}

#[cfg(test)]
pub(crate) fn test_display_path(view: &Foundation, path: &Path) -> String {
    display_path(view, path)
}
