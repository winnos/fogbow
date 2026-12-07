//! Workbench rendering and actions for the editor group tree.
use crate::{
    actions,
    breadcrumbs::Placement,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        documents::DocumentId,
        editor_groups::{Axis, GroupId, Node},
        focus::FocusRegion,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    path::PathBuf,
    rc::Rc,
};

#[derive(Default)]
pub(crate) struct Panes {
    tab_scroll: RefCell<HashMap<GroupId, ScrollHandle>>,
    windows: HashMap<GroupId, PaneWindows>,
    pub(crate) menu_group: Option<GroupId>,
}

struct PaneWindows {
    document: DocumentId,
    headers: Vec<Range<usize>>,
    ranges: Vec<Range<usize>>,
}

impl Panes {
    pub(crate) fn tab_scroll(&self, group: GroupId) -> ScrollHandle {
        self.tab_scroll
            .borrow_mut()
            .entry(group)
            .or_default()
            .clone()
    }
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::SplitRight.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::SplitRight, window, cx| {
            this.split_editor_group(Axis::Horizontal, window, cx);
        }))
    })
    .when(ActionId::SplitDown.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::SplitDown, window, cx| {
            this.split_editor_group(Axis::Vertical, window, cx);
        }))
    })
    .when(
        ActionId::FocusNextSplit.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::FocusNextSplit, window, cx| {
                    this.step_editor_group(true, window, cx);
                }),
            )
        },
    )
    .when(
        ActionId::FocusPreviousSplit.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::FocusPreviousSplit, window, cx| {
                    this.step_editor_group(false, window, cx);
                }),
            )
        },
    )
    .when(
        ActionId::SplitAndMoveRight.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::SplitAndMoveRight, window, cx| {
                    this.split_tab(Axis::Horizontal, true, window, cx)
                }),
            )
        },
    )
    .when(
        ActionId::SplitAndMoveDown.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::SplitAndMoveDown, window, cx| {
                    this.split_tab(Axis::Vertical, true, window, cx)
                }),
            )
        },
    )
    .when(
        ActionId::MoveTabToOtherSplit.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::MoveTabToOtherSplit, window, cx| {
                    this.move_tab_to_other_split(window, cx)
                }),
            )
        },
    )
    .when(ActionId::Unsplit.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::Unsplit, window, cx| {
            this.unsplit_editor_group(false, window, cx)
        }))
    })
    .when(ActionId::UnsplitAll.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::UnsplitAll, window, cx| {
            this.unsplit_editor_group(true, window, cx)
        }))
    })
    .when(
        ActionId::OpenInOtherSplit.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::OpenInOtherSplit, window, cx| {
                    if let Some(path) = this.selected_tree_file(cx) {
                        this.open_document_in_other_split(path, window, cx);
                    }
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn selected_tree_file(&self, cx: &App) -> Option<PathBuf> {
        let path = self.selected_move_source(cx)?;
        let tree = self.project.as_ref()?.read(cx);
        let row = tree.state.row_for_key(tree.state.selected()?)?;
        (!row.is_dir).then_some(path)
    }

    pub(crate) fn open_document_in_other_split(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_editor(window, cx);
        self.open_path_in_other_split(path, cx);
    }

    fn open_path_in_other_split(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.project_switch_waiting {
            return;
        }
        if self.refactor_path_busy(&path) {
            self.refactor_busy_notice(cx);
            return;
        }
        if self.rename_destination_reserved(&path) {
            let request = self.navigation.checkpoint(&self.documents, 0);
            let activation = self.documents.active().map(|doc| doc.last_activation);
            self.open_after_rename(move |view, cx| {
                if view.navigation.origin_current(&request, &view.documents)
                    && view.documents.active().map(|doc| doc.last_activation) == activation
                {
                    view.open_path_in_other_split(path.canonicalize().unwrap_or(path), cx);
                }
            });
            return;
        }
        let groups = &mut self.documents.groups;
        let source = groups.focused();
        let target = groups
            .other(source)
            .unwrap_or_else(|| groups.split(source, Axis::Horizontal));
        groups.focus(target);
        self.clear_pane_input();
        self.open_document(path, cx);
    }

    pub(crate) fn editor_view_action_context(&self, context: &mut ActionContext) {
        context.editor_group_count = self.documents.groups.order().len();
        let (group, target) = self.editor_tab_target();
        context.editor_group_tab_count = self
            .documents
            .groups
            .group(group)
            .map(|group| group.tabs.len());
        context.can_split = target
            .and_then(|id| self.documents.get(id))
            .is_some_and(|doc| doc.view.is_none() && doc.merge().is_none());
    }

    fn editor_tab_target(&self) -> (GroupId, Option<DocumentId>) {
        let focused = self.documents.groups.focused();
        match self.tab_menu_target {
            Some(id) => (self.editor_panes.menu_group.unwrap_or(focused), Some(id)),
            None => (focused, self.documents.active),
        }
    }

    fn take_editor_tab_target(&mut self, cx: &mut Context<Self>) -> Option<(GroupId, DocumentId)> {
        if self.menu.is_some() && self.tab_menu_target.is_none() {
            return None;
        }
        let (group, document) = self.editor_tab_target();
        if self.tab_menu_target.is_some() {
            self.clear_menu(cx);
        }
        let document = document?;
        self.documents
            .groups
            .group(group)
            .is_some_and(|group| group.tabs.binary_search(&document).is_ok())
            .then_some((group, document))
    }

    pub(crate) fn split_editor_group(
        &mut self,
        axis: Axis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_tab(axis, false, window, cx);
    }

    fn split_tab(
        &mut self,
        axis: Axis,
        move_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let context = self.action_context();
        let action = if move_tab {
            ActionId::SplitAndMoveRight
        } else {
            ActionId::SplitRight
        };
        if !action.spec().enabled(&context, true) {
            return;
        }
        let Some((source, document)) = self.take_editor_tab_target(cx) else {
            return;
        };
        self.break_edit_run();
        let group = self.documents.groups.split(source, axis);
        if move_tab {
            self.move_editor_tab(source, group, document, window, cx);
        } else {
            self.documents.groups.add_tab(group, document);
            self.documents
                .get_mut(document)
                .unwrap()
                .park_clone_from(source, group);
            self.switch_group_document(group, document, window, cx);
        }
    }

    fn move_tab_to_other_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::MoveTabToOtherSplit
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        if let Some((source, id)) = self.take_editor_tab_target(cx)
            && let Some(target) = self.documents.groups.other(source)
        {
            self.break_edit_run();
            self.move_editor_tab(source, target, id, window, cx);
        }
    }

    fn move_editor_tab(
        &mut self,
        source: GroupId,
        target: GroupId,
        id: DocumentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.documents.groups.add_tab(target, id);
        self.documents.groups.remove_tab(source, id);
        self.documents
            .get_mut(id)
            .unwrap()
            .move_view(source, target);
        self.clear_pane_input();
        self.documents.groups.focus(target);
        self.switch_document(id, window, cx);
    }

    fn unsplit_editor_group(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::Unsplit
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        let Some((source, _)) = self.take_editor_tab_target(cx) else {
            return;
        };
        self.break_edit_run();
        self.flush_pending_command(cx);
        let groups = &mut self.documents.groups;
        let removed = if all {
            groups.order().into_iter().skip(1).collect()
        } else {
            vec![source]
        };
        let tabs: Vec<_> = removed
            .into_iter()
            .map(|group| (group, groups.group(group).unwrap().tabs.clone()))
            .collect();
        let target = if all {
            groups.unsplit_all()
        } else {
            groups.unsplit(source)
        };
        for (group, tabs) in tabs {
            for id in tabs {
                self.documents.get_mut(id).unwrap().move_view(group, target);
            }
        }
        self.clear_pane_input();
        self.documents.groups.focus(target);
        if let Some(id) = self.documents.groups.group(target).unwrap().active {
            self.switch_document(id, window, cx);
        }
    }

    fn step_editor_group(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_composition().is_some() {
            return;
        }
        let groups = &self.documents.groups;
        let next = groups.step(groups.focused(), forward);
        self.focus_editor_group(next, window, cx);
    }

    pub(crate) fn focus_editor_group(
        &mut self,
        group: GroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if group != self.documents.groups.focused()
            && let Some(id) = self
                .documents
                .groups
                .group(group)
                .and_then(|group| group.active)
        {
            self.switch_group_document(group, id, window, cx);
        }
    }

    pub(crate) fn switch_group_document(
        &mut self,
        group: GroupId,
        id: DocumentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .documents
            .groups
            .group(group)
            .is_some_and(|group| group.tabs.binary_search(&id).is_ok())
        {
            return;
        }
        if group != self.documents.groups.focused() {
            if self.menu.is_some() || self.action_context().dialog_open {
                return;
            }
            self.clear_pane_input();
            self.documents.groups.focus(group);
        }
        self.switch_document(id, window, cx);
    }

    pub(crate) fn request_group_tab_menu(
        &mut self,
        group: GroupId,
        id: DocumentId,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.request_tab_menu(group, id, pointer, cx);
    }

    pub(crate) fn close_editor_tab(&mut self, cx: &mut Context<Self>) {
        if !self.documents.groups.is_split() {
            self.close_tab_action(cx);
        } else if let Some((group, id)) = self.take_editor_tab_target(cx) {
            self.close_group_document(group, id, cx);
        }
    }

    pub(crate) fn close_group_document(
        &mut self,
        group: GroupId,
        id: DocumentId,
        cx: &mut Context<Self>,
    ) {
        if !self
            .documents
            .groups
            .group(group)
            .is_some_and(|group| group.tabs.contains(&id))
            || self.action_context().dialog_open
        {
            return;
        }
        if self.documents.groups.showing(id).len() == 1 {
            self.close_document(id, cx);
            return;
        }
        self.break_edit_run();
        self.remove_editor_tab_memberships(group, &[id], cx);
    }

    pub(crate) fn close_editor_group_tabs(&mut self, others: bool, cx: &mut Context<Self>) {
        if self.action_context().dialog_open {
            return;
        }
        if !self.documents.groups.is_split() {
            self.close_group_action(others, cx);
            return;
        }
        let Some((group, keep)) = self.take_editor_tab_target(cx) else {
            return;
        };
        let (shared, closing): (Vec<_>, Vec<_>) = self
            .documents
            .groups
            .group(group)
            .unwrap()
            .tabs
            .iter()
            .copied()
            .filter(|id| !others || *id != keep)
            .partition(|id| self.documents.groups.showing(*id).len() > 1);
        if closing.iter().any(|id| self.refactor_document_busy(*id)) {
            self.refactor_busy_notice(cx);
            return;
        }
        self.break_edit_run();
        self.remove_editor_tab_memberships(group, &shared, cx);
        if !closing.is_empty() {
            self.request_close_targets(closing, cx);
        }
    }

    fn remove_editor_tab_memberships(
        &mut self,
        group: GroupId,
        tabs: &[DocumentId],
        cx: &mut Context<Self>,
    ) {
        if tabs.is_empty() {
            return;
        }
        let focused = self.documents.groups.focused();
        if group == focused && self.documents.active.is_some_and(|id| tabs.contains(&id)) {
            self.flush_pending_command(cx);
        }
        for &id in tabs {
            self.documents.groups.remove_tab(group, id);
            let remaining = self.documents.groups.showing(id);
            self.documents
                .get_mut(id)
                .unwrap()
                .drop_view(group, &remaining);
        }
        let current = self.documents.groups.focused();
        let active = self.documents.groups.group(current).unwrap().active;
        if (current != focused || active != self.documents.active)
            && let Some(id) = active
        {
            self.clear_pane_input();
            self.documents.switch(id);
            self.ensure_active_tab_visible();
            self.reset_caret(cx);
        }
        cx.notify();
    }

    fn clear_pane_input(&mut self) {
        self.input.bounds = None;
        self.diagnostic_targets.clear();
        self.diagnostic_hover.hide();
    }

    pub(crate) fn pane_windows(
        &mut self,
        group: GroupId,
        doc: DocumentId,
        headers: Vec<Range<usize>>,
        ranges: Vec<Range<usize>>,
    ) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
        if !self.documents.groups.is_split() {
            return (headers, ranges);
        }

        // Each document owns one syntax job, even when its panes show different rows.
        self.editor_panes.windows.insert(
            group,
            PaneWindows {
                document: doc,
                headers,
                ranges,
            },
        );
        let windows = self
            .editor_panes
            .windows
            .iter()
            .filter(|&(group, windows)| {
                windows.document == doc
                    && self
                        .documents
                        .groups
                        .group(*group)
                        .and_then(|group| group.active)
                        == Some(doc)
            })
            .map(|(_, windows)| windows);
        (
            union(
                windows
                    .clone()
                    .flat_map(|windows| windows.headers.iter().cloned()),
            ),
            union(windows.flat_map(|windows| windows.ranges.iter().cloned())),
        )
    }

    pub(crate) fn editor_group_columns(
        &mut self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> [AnyElement; 1] {
        self.editor_panes
            .tab_scroll
            .get_mut()
            .retain(|group, _| self.documents.groups.group(*group).is_some());
        self.editor_panes
            .windows
            .retain(|group, _| self.documents.groups.group(*group).is_some());
        if !self.documents.groups.is_split() {
            return [self.group_column(a, window, cx).into_any_element()];
        }
        // Rendering the focused column needs mutable access to the find bar.
        let mut focused = Some(self.group_column(a, window, cx));
        [self.editor_group_node(
            self.documents.groups.root(),
            1.,
            &mut Vec::new(),
            &mut focused,
            a,
            cx,
        )]
    }

    fn group_column(
        &mut self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let editor = div()
            .id("editor-column")
            .debug_selector(|| "editor-column".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w(length(a.scales.space.step_0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus_region(FocusRegion::Editor, window, cx)
                }),
            )
            .child(self.tabstrip(a, cx))
            .children(self.find_bar(a, cx))
            .children(self.breadcrumbs(Placement::Top, a, cx))
            .child(
                div()
                    .id("editor-region")
                    .debug_selector(|| "editor-region".into())
                    .relative()
                    .flex_1()
                    .min_h(length(a.scales.space.step_0))
                    .overflow_hidden()
                    .bg(color(a.theme.color.surface_editor))
                    .map(|el| {
                        let focused = self.focus.owns(FocusRegion::Editor)
                            && !self.active_document_is_trashing()
                            && self.dialog.is_none()
                            && self.menu.is_none()
                            && self.intentions.is_none()
                            && !self.rename.dialog_open()
                            && self.line_input.is_none();
                        if let Some(merge) = self.merge_view(focused, a, window, cx) {
                            el.child(merge)
                        } else {
                            el.children(self.editor(focused, cx))
                                .children(self.git_view(a, cx))
                        }
                    })
                    .children(self.render_intention_bulb(a, window, cx))
                    .children(self.problem_widget(a, cx)),
            )
            .children(self.breadcrumbs(Placement::Bottom, a, cx));
        editor
    }

    fn editor_group_node(
        &self,
        node: &Node,
        ratio: f32,
        path: &mut Vec<usize>,
        focused: &mut Option<Stateful<Div>>,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let zero = length(a.scales.space.step_0);
        let body = div()
            .flex()
            .flex_basis(zero)
            .flex_grow(ratio)
            .min_w(zero)
            .min_h(zero);
        match node {
            Node::Leaf(id) => {
                let id = *id;
                body.id(("editor-group", id))
                    .debug_selector(move || format!("editor-group-{id}"))
                    .flex_col()
                    .overflow_hidden()
                    .child(if id == self.documents.groups.focused() {
                        focused.take().unwrap().into_any_element()
                    } else {
                        self.unfocused_group_column(id, a, cx).into_any_element()
                    })
                    .into_any_element()
            }
            Node::Split {
                axis,
                children,
                ratios,
            } => {
                let axis = *axis;
                let handle = a.scales.metric.dock_resize_handle;
                let bounds = Rc::new(Cell::new(Bounds::default()));
                let mut split = body
                    .relative()
                    .when(axis == Axis::Vertical, |el| el.flex_col())
                    .child(
                        canvas(
                            {
                                let bounds = bounds.clone();
                                move |area, _, _| bounds.set(area)
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    );
                let mut prefix = 0.;
                for (index, child) in children.iter().enumerate() {
                    path.push(index);
                    split = split.child(self.editor_group_node(
                        child,
                        ratios[index],
                        path,
                        focused,
                        a,
                        cx,
                    ));
                    path.pop();
                    if let Some(next) = ratios.get(index + 1) {
                        split = split.child(
                            Splitter {
                                path: path.clone(),
                                index,
                                axis,
                                prefix,
                                pair: ratios[index] + next,
                                handle_count: children.len() - 1,
                                bounds: bounds.clone(),
                            }
                            .render(handle, a, cx),
                        );
                    }
                    prefix += ratios[index];
                }
                split.into_any_element()
            }
        }
    }

    fn unfocused_group_column(&self, group: GroupId, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let zero = length(a.scales.space.step_0);
        let view = self
            .documents
            .groups
            .group(group)
            .and_then(|g| g.active)
            .and_then(|id| self.documents.get(id))
            .is_some_and(|doc| doc.view.is_some() || doc.merge().is_some());
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(zero)
            .min_w(zero)
            .child(self.group_tabstrip(group, a, cx))
            .child(
                div()
                    .id("editor-region")
                    .debug_selector(move || format!("group-{group}-editor-region"))
                    .relative()
                    .flex_1()
                    .min_h(zero)
                    .overflow_hidden()
                    .bg(color(a.theme.color.surface_editor))
                    .when(view, |el| {
                        el.child(
                            div()
                                .id("click-to-show")
                                .debug_selector(move || format!("group-{group}-click-to-show"))
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(length(a.scales.typography.ui_sm.size))
                                .text_color(color(a.theme.color.text_secondary))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.focus_editor_group(group, window, cx)
                                }))
                                .child("Click to show"),
                        )
                    })
                    .when(!view, |el| el.children(self.pane_editor(group, false, cx))),
            )
    }
}

fn union(ranges: impl Iterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    let mut ranges = ranges.collect::<Vec<_>>();
    ranges.sort_unstable_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut().filter(|last| last.end >= range.start) {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

#[derive(Clone)]
struct Splitter {
    path: Vec<usize>,
    index: usize,
    axis: Axis,
    prefix: f32,
    pair: f32,
    handle_count: usize,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

struct SplitDrag {
    path: Vec<usize>,
    index: usize,
    grab: Cell<f32>,
}

impl Splitter {
    fn render(self, handle: f32, a: &ThemeAdapter, cx: &Context<Foundation>) -> Stateful<Div> {
        let id = format!("editor-group-splitter-{:?}-{}", self.path, self.index);
        let drag = SplitDrag {
            path: self.path.clone(),
            index: self.index,
            grab: Cell::new(handle / 2.),
        };
        let weak = cx.weak_entity();
        let minimum = match self.axis {
            Axis::Horizontal => a.scales.metric.dock_editor_min_width,
            Axis::Vertical => a.scales.metric.dock_editor_min_height,
        };
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .flex_shrink_0()
            .bg(color(a.theme.color.editor_group_splitter))
            .hover(|el| el.bg(color(a.theme.color.editor_group_splitter_hover)))
            .when(self.axis == Axis::Horizontal, |el| {
                el.w(length(handle)).cursor_ew_resize()
            })
            .when(self.axis == Axis::Vertical, |el| {
                el.h(length(handle)).cursor_ns_resize()
            })
            .on_drag(drag, {
                let splitter = self.clone();
                move |drag, offset, window, cx| {
                    let offset = if splitter.axis == Axis::Horizontal {
                        offset.x
                    } else {
                        offset.y
                    };
                    drag.grab.set(f32::from(offset).clamp(0., handle));
                    let _ = weak.update(cx, |this, cx| {
                        splitter.resize(
                            drag.grab.get(),
                            window.mouse_position(),
                            handle,
                            minimum,
                            this,
                            cx,
                        );
                    });
                    cx.new(|_| EmptyView)
                }
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<SplitDrag>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.path == self.path && drag.index == self.index {
                        self.resize(
                            drag.grab.get(),
                            event.event.position,
                            handle,
                            minimum,
                            this,
                            cx,
                        );
                    }
                }),
            )
    }

    fn resize(
        &self,
        grab: f32,
        point: Point<Pixels>,
        handle: f32,
        minimum: f32,
        view: &mut Foundation,
        cx: &mut Context<Foundation>,
    ) {
        let bounds = self.bounds.get();
        let (position, extent) = match self.axis {
            Axis::Horizontal => (point.x - bounds.origin.x, bounds.size.width),
            Axis::Vertical => (point.y - bounds.origin.y, bounds.size.height),
        };
        let space = f32::from(extent) - self.handle_count as f32 * handle;
        let pair_size = space * self.pair;
        if pair_size < 2. * minimum {
            return;
        }
        let pair_start = self.prefix * space + self.index as f32 * handle;
        let before = (f32::from(position) - grab - pair_start).clamp(minimum, pair_size - minimum);
        view.documents
            .groups
            .set_ratio(&self.path, self.index, before / space);
        cx.notify();
    }
}
