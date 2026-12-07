//! One token-styled popup shell, painted in the application's window.
use crate::{
    actions,
    foundation::Foundation,
    run_dialog::FIX_RUN_CONFIG,
    state::{
        actions::ActionId,
        label::single_line,
        menu::{Effect, MenuState, Row, StripeCommand, place, relative_path},
        run_configs::Selection,
        toolbar::ADD_CONFIGURATION,
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, easing, fade, length, shadow, tabular_figures},
};
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

type RowBounds = Rc<RefCell<Vec<Vec<Rect>>>>;

pub(crate) struct Session {
    pub state: MenuState,
    anchor: Rect,
    protected: Option<Rect>,
    widget: bool,
    started: Instant,
    closing: bool,
    pub(crate) animate: bool,
    bounds: RowBounds,
    pub(crate) scroll: Option<ScrollHandle>,
}
impl Session {
    fn scroll_to_highlight(&self) {
        if let Some(scroll) = &self.scroll
            && let Some(row) = self.state.levels[0].highlighted
        {
            scroll.scroll_to_item(row);
        }
    }
}

impl Foundation {
    pub(crate) fn request_find_tab_menu(
        &mut self,
        id: crate::state::find_results::SessionId,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .find_window
            .window
            .sessions
            .iter()
            .find(|tab| tab.id == id)
        else {
            return;
        };
        let context = self.action_context();
        if context.dialog_open || context.popup_open {
            return;
        }
        let mut pin = Row::action(ActionId::PinFindTab, &context, true);
        pin.label = Some(if tab.pinned { "Unpin" } else { "Pin" }.into());
        self.commit_composition();
        self.clear_menu(cx);
        self.find_window.menu_target = Some(id);
        self.menu_generation += 1;
        self.menu = Some(Session {
            state: MenuState::new(vec![
                pin,
                Row::action(ActionId::CloseFindTab, &context, true),
            ]),
            anchor: Rect {
                x: pointer.x.into(),
                y: pointer.y.into(),
                ..Rect::default()
            },
            protected: None,
            widget: false,
            started: Instant::now(),
            closing: false,
            animate: true,
            bounds: Rc::default(),
            scroll: None,
        });
        cx.notify();
    }

    pub fn request_tab_menu(
        &mut self,
        group: crate::state::editor_groups::GroupId,
        id: crate::state::documents::DocumentId,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.action_context().dialog_open
            || !self
                .documents
                .groups
                .group(group)
                .is_some_and(|group| group.tabs.contains(&id))
        {
            return;
        }
        self.break_edit_run();
        self.clear_menu(cx);
        self.diagnostic_hover.hide();
        self.tab_menu_target = Some(id);
        self.editor_panes.menu_group = Some(group);
        self.menu_generation += 1;
        self.menu = Some(Session {
            state: MenuState::new(crate::state::menu::tab_rows(&self.action_context())),
            anchor: Rect {
                x: pointer.x.into(),
                y: pointer.y.into(),
                ..Rect::default()
            },
            protected: None,
            widget: false,
            started: Instant::now(),
            closing: false,
            animate: true,
            bounds: Rc::default(),
            scroll: None,
        });
        cx.notify();
    }
    pub fn arrange_tab_menu(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.name() == "view.tsx")
            .map(|doc| doc.id)
        else {
            return;
        };
        let bounds = self.tab_bounds.borrow().get(&id).copied();
        if let Some(bounds) = bounds {
            self.request_tab_menu(
                self.documents.groups.focused(),
                id,
                point(
                    length(bounds.x + bounds.width / 2.),
                    length(bounds.y + bounds.height / 2.),
                ),
                cx,
            );
            if let Some(menu) = &mut self.menu {
                menu.state.key("down");
            }
        }
    }
    pub fn tab_menu_visible(&self) -> bool {
        self.tab_menu_target.is_some() && self.menu.as_ref().is_some_and(|menu| !menu.closing)
    }
    /// Both the editor's pointer handler and SH1 use this context-menu request.
    pub fn request_editor_menu(
        &mut self,
        byte: usize,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.request_editor_menu_at(Some(byte), pointer, cx);
    }

    pub(crate) fn request_editor_menu_at(
        &mut self,
        byte: Option<usize>,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.action_context().dialog_open {
            return;
        }
        self.break_edit_run();
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return;
        };
        let Some(buffer) = &doc.buffer else {
            return;
        };
        if let Some(byte) = byte {
            if byte > buffer.len_bytes() || !buffer.is_char_boundary(byte) {
                return;
            }
            if !doc
                .selections
                .selections
                .iter()
                .any(|s| s.range().contains(&byte) || (s.is_empty() && s.head == byte))
            {
                doc.selections = fogbow_text::SelectionSet::caret(byte);
            }
        }
        self.reset_caret(cx);
        self.diagnostic_hover.hide();
        self.clear_menu(cx);
        self.menu_generation += 1;
        let context = self.action_context();
        let file_name = self
            .documents
            .active()
            .and_then(|doc| doc.key()?.path().file_name()?.to_str());
        let mut rows = crate::state::menu::editor_rows(&context);
        rows.extend(crate::state::history_run_menu::editor_extra(
            &context, file_name,
        ));
        rows.extend(crate::state::history_run_menu::git_editor_rows(
            &context,
            self.documents.active().is_some_and(|doc| doc.annotate.on),
        ));
        self.menu = Some(Session {
            state: MenuState::new(rows),
            anchor: Rect {
                x: pointer.x.into(),
                y: pointer.y.into(),
                ..Rect::default()
            },
            protected: None,
            widget: false,
            started: Instant::now(),
            closing: false,
            animate: true,
            bounds: Rc::default(),
            scroll: None,
        });
        cx.notify();
    }
    pub fn arrange_editor_menu(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(doc) = self.documents.active()
            && let Some((id, bounds)) = self.input.bounds
            && id == doc.id
            && let Some(buffer) = &doc.buffer
        {
            let byte = doc.selections.selections[0].range().start;
            let offset = buffer.byte_to_utf16_offset(byte);
            if let Some(rect) = self.input_range_bounds(offset..offset, bounds, window, cx) {
                self.request_editor_menu(byte, rect.center(), cx);
                if let Some(menu) = &mut self.menu {
                    menu.state.key("down");
                }
            }
        }
    }
    pub fn editor_menu_visible(&self) -> bool {
        self.menu.as_ref().is_some_and(|menu| {
            !menu.closing
                && menu.state.levels[0]
                    .rows
                    .first()
                    .is_some_and(|row| row.action == Some(ActionId::GoToDefinition))
        })
    }

    pub(crate) fn arrange_git_submenu(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if menu.state.levels.len() == 1
            && let Some(index) = menu.state.levels[0]
                .rows
                .iter()
                .position(|row| row.label.as_deref() == Some("Git"))
        {
            menu.animate = false;
            menu.state.activate(0, index);
            cx.notify();
        }
    }

    pub(crate) fn git_submenu_painted(&self) -> bool {
        self.menu.as_ref().is_some_and(|menu| {
            !menu.closing
                && menu
                    .state
                    .levels
                    .get(1)
                    .and_then(|level| level.rows.first())
                    .is_some_and(|row| row.action == Some(ActionId::GitShowHistory))
                && menu
                    .bounds
                    .borrow()
                    .get(1)
                    .and_then(|rows| rows.first())
                    .is_some_and(|bounds| bounds.width > 0. && bounds.height > 0.)
        })
    }

    pub(crate) fn open_tree_menu(
        &mut self,
        request: crate::tree::ContextMenuRequest,
        cx: &mut Context<Self>,
    ) {
        self.clear_menu(cx);
        if let Some(tree) = &self.project {
            tree.update(cx, |tree, cx| {
                tree.context_target = Some(request.key.clone());
                cx.notify();
            });
        }
        self.menu_generation += 1;
        let context = crate::state::actions::ActionContext {
            history_target: self.history_tree_target(&request).is_some(),
            git_history_target: self.git_history_tree_target(&request).is_some(),
            ..self.action_context()
        };
        let file_name = request
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let rows = if self.scratch_root_for(&request.path).is_some() {
            [ActionId::Open, ActionId::Rename, ActionId::MoveToTrash]
                .map(|id| Row::action(id, &context, true))
                .into()
        } else {
            let mut rows = crate::state::menu::tree_rows(request.folder, request.expanded);
            if let Some(row) = rows
                .last_mut()
                .filter(|row| row.action == Some(ActionId::ToggleBookmark))
            {
                row.enabled = self.bookmarks.is_some()
                    && !self
                        .project
                        .as_ref()
                        .is_some_and(|tree| tree.read(cx).is_ignored(&request.path, false));
            }
            rows.extend(crate::state::history_run_menu::tree_extra(
                &context,
                file_name,
                request.folder,
            ));
            rows.extend(crate::state::history_run_menu::git_tree_rows(&context));
            rows.extend(crate::state::history_run_menu::install_tree_row(
                &context,
                &request.path,
                self.project_root.as_deref(),
                request.folder,
            ));
            rows
        };
        self.menu = Some(Session {
            state: MenuState::new(rows),
            anchor: request.pointer,
            protected: Some(request.label),
            widget: false,
            started: Instant::now(),
            closing: false,
            animate: true,
            bounds: Rc::default(),
            scroll: None,
        });
        self.menu_target = Some(request);
        self.tooltips.hide_on_input();
        cx.notify();
    }

    pub(crate) fn open_stripe_menu(
        &mut self,
        id: crate::state::dock::ToolWindowId,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let context = self.action_context();
        if context.dialog_open || context.popup_open {
            return;
        }
        self.commit_composition();
        self.clear_menu(cx);
        self.menu_generation += 1;
        self.menu = Some(Session {
            state: MenuState::new(crate::state::menu::stripe_rows(
                id,
                self.dock.side_of(id),
                self.dock.showing(id),
            )),
            anchor: Rect {
                x: pointer.x.into(),
                y: pointer.y.into(),
                ..Rect::default()
            },
            protected: None,
            widget: false,
            started: Instant::now(),
            closing: false,
            animate: true,
            bounds: Rc::default(),
            scroll: None,
        });
        cx.notify();
    }
    pub(crate) fn clear_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.agent_chat.sessions.menu_ids = None;
        self.menu_target = None;
        self.tab_menu_target = None;
        self.find_window.menu_target = None;
        self.project_menu_target = false;
        self.run_menu_target = false;
        self.tests.menu_target = None;
        self.cargo_run.menu_scroll = None;
        self.cargo_run.gutter_menu = None;
        self.tooltips.hide_on_input();
        if let Some(tree) = &self.project {
            tree.update(cx, |tree, cx| {
                tree.context_target = None;
                cx.notify();
            });
        }
        cx.notify();
    }
    pub(crate) fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if menu.closing {
            return;
        }
        menu.closing = true;
        self.tooltips.hide_on_input();
        let generation = self.menu_generation;
        let delay = cx.global::<ThemeAdapter>().scales.motion.popover_out_ms as u64;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            this.update(cx, |this, cx| {
                if this.menu_generation == generation {
                    this.clear_menu(cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn run_menu_action(
        &mut self,
        id: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            id,
            ActionId::GitShowHistory | ActionId::GitShowHistoryForSelection
        ) {
            self.run_git_history_action(id == ActionId::GitShowHistoryForSelection, window, cx);
            return;
        }
        if id == ActionId::Annotate {
            self.clear_menu(cx);
            self.toggle_annotate(cx);
            return;
        }
        if id == ActionId::New {
            if let Some(menu) = &mut self.menu
                && let Some(index) = menu.state.levels[0]
                    .rows
                    .iter()
                    .position(|row| row.action == Some(id))
            {
                menu.state.activate(0, index);
                cx.notify();
            }
            return;
        }
        let target = self.menu_target.clone();
        let path = if self.project_menu_target {
            self.project_root.clone()
        } else if let Some(id) = self.tab_menu_target {
            self.documents.get(id).map(|doc| doc.path.clone())
        } else {
            target.as_ref().map(|t| t.path.clone())
        };
        let root = self.project_root.clone();
        self.clear_menu(cx);
        if target.as_ref().is_some_and(|target| {
            self.project
                .as_ref()
                .is_some_and(|tree| tree.read(cx).is_ignored(&target.path, target.folder))
        }) {
            return;
        }
        if matches!(
            id,
            ActionId::NewFile | ActionId::NewFolder | ActionId::Rename
        ) {
            self.start_tree_edit(id, target, window, cx);
            return;
        }
        let Some(path) = path else {
            return;
        };
        match id {
            ActionId::Open => self.open_document(path, cx),
            ActionId::Expand | ActionId::Collapse => {
                if let (Some(tree), Some(target)) = (&self.project, target) {
                    tree.update(cx, |tree, cx| {
                        if let Some(key) = tree.state.key_for_path(&target.path) {
                            tree.toggle_target(&key, cx);
                        }
                    });
                }
            }
            ActionId::CopyPath => crate::clipboard_history::write(
                ClipboardItem::new_string(path.to_string_lossy().into_owned()),
                cx,
            ),
            ActionId::CopyRelativePath => {
                if let Some(path) = root.and_then(|root| relative_path(&root, &path)) {
                    crate::clipboard_history::write(
                        ClipboardItem::new_string(path.to_string_lossy().into_owned()),
                        cx,
                    );
                }
            }
            ActionId::RevealInFinder => cx.reveal_path(&path),
            ActionId::MoveToTrash if target.is_some() => self.request_trash(path, cx),
            ActionId::MoveFile if target.is_some() => self.open_move_dialog(path, window, cx),
            ActionId::CopyFile if target.is_some() => self.open_copy_dialog(path, window, cx),
            ActionId::SafeDelete if target.is_some_and(|target| !target.folder) => {
                self.open_safe_delete_file(path, cx)
            }
            _ => (),
        }
    }
    pub(crate) fn toggle_project_menu(&mut self, cx: &mut Context<Self>) {
        if self.project_menu_target {
            self.dismiss_menu(cx);
            return;
        }
        let rows = crate::state::toolbar::project_rows(
            crate::project_switch::recent_menu_projects(cx),
            self.canonical_file_operation_root
                .as_deref()
                .or(self.project_root.as_deref()),
            &self.action_context(),
            self.can_switch_project(ActionId::OpenFolder.spec(), cx),
        );
        self.open_choice_menu(rows, self.project_widget_bounds.get(), cx);
        self.project_menu_target = true;
    }

    pub(crate) fn open_choice_menu(
        &mut self,
        rows: Vec<Row>,
        anchor: Rect,
        cx: &mut Context<Self>,
    ) {
        self.clear_menu(cx);
        self.menu_generation += 1;
        self.menu = Some(Session {
            state: MenuState::new(rows),
            anchor,
            protected: None,
            widget: true,
            started: Instant::now(),
            closing: false,
            animate: true,
            bounds: Rc::default(),
            scroll: Some(ScrollHandle::new()),
        });
        cx.notify();
    }

    pub(crate) fn toggle_toolbar_overflow(
        &mut self,
        rows: &[Row],
        anchor: Rect,
        cx: &mut Context<Self>,
    ) {
        if !self.run_menu_target
            && self
                .menu
                .as_ref()
                .is_some_and(|menu| menu.widget && menu.anchor == anchor && !menu.closing)
        {
            self.dismiss_menu(cx);
        } else if !self.action_context().dialog_open {
            self.open_choice_menu(rows.to_vec(), anchor, cx);
        }
    }

    pub(crate) fn toggle_run_menu(&mut self, cx: &mut Context<Self>) {
        if self.run_menu_target && self.menu.as_ref().is_some_and(|menu| !menu.closing) {
            self.dismiss_menu(cx);
            return;
        }
        let context = self.action_context();
        if !ActionId::RunConfigurations
            .spec()
            .enabled(&context, self.can_edit_configurations())
        {
            return;
        }
        self.refresh_pending_angular_run_targets(true, cx);
        self.refresh_pending_cargo_run(true, cx);
        self.open_run_selector(cx);
    }

    fn open_run_selector(&mut self, cx: &mut Context<Self>) {
        const VIRTUAL_CARGO_MENU_ROWS: usize = 128;
        let context = self.action_context();
        self.recheck_run_selection();
        let saved = &self.run_configs.saved;
        let mut rows: Vec<_> = saved
            .iter()
            .chain(&self.run_configs.temporary)
            .enumerate()
            .map(|(index, entry)| {
                let reason = if self.server_trust() != Some(true) {
                    Some(crate::npm_scripts::TRUST_NOTICE)
                } else {
                    self.configuration_problem(entry)
                        .map(|invalid| invalid.message())
                };
                Row::configuration(
                    single_line(&entry.name),
                    index,
                    index >= saved.len(),
                    reason,
                )
            })
            .collect();
        self.append_angular_run_rows(&mut rows);
        let first_cargo = rows.len();
        self.append_cargo_run_rows(&mut rows);
        let large_cargo_menu = rows.len() > first_cargo && rows.len() >= VIRTUAL_CARGO_MENU_ROWS;
        let mut edit = Row::action(ActionId::EditConfigurations, &context, true);
        if rows.is_empty() {
            edit.label = Some(ADD_CONFIGURATION.to_owned());
        } else {
            rows.push(Row::separator());
        }
        rows.push(edit);
        let mut save = Row::action(ActionId::SaveConfiguration, &context, true);
        save.disabled_reason = self.run_configs.load_error.as_ref().map(|_| FIX_RUN_CONFIG);
        save.disabled_reason_detail = self.run_configs.load_error.clone();
        rows.push(save);
        let selected = self.run_configs.selected.map(|choice| match choice {
            Selection::Saved(index) => index,
            Selection::Temporary(index) => saved.len() + index,
        });
        self.open_choice_menu(rows, self.run_widget_bounds.get(), cx);
        self.run_menu_target = true;
        if large_cargo_menu {
            self.cargo_run.menu_scroll = Some(UniformListScrollHandle::default());
        }
        let menu = self.menu.as_mut().unwrap();
        menu.state.hover(0, selected, 0);
        self.scroll_menu_to_highlight();
    }

    fn scroll_menu_to_highlight(&self) {
        let Some(menu) = &self.menu else {
            return;
        };
        if let Some(scroll) = &self.cargo_run.menu_scroll
            && let Some(index) = menu.state.levels[0].highlighted
        {
            scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        } else {
            menu.scroll_to_highlight();
        }
    }

    pub(crate) fn refresh_open_cargo_run_menu(&mut self, cx: &mut Context<Self>) {
        if self.run_menu_target && self.menu.as_ref().is_some_and(|menu| !menu.closing) {
            self.open_run_selector(cx);
        }
    }

    pub(crate) fn refresh_open_cargo_gutter_menu(&mut self, cx: &mut Context<Self>) {
        let anchor = self
            .menu
            .as_ref()
            .filter(|menu| !menu.closing)
            .map(|menu| menu.anchor);
        let (Some((id, version, row)), Some(anchor)) = (self.cargo_run.gutter_menu, anchor) else {
            return;
        };
        let current = self
            .documents
            .active()
            .is_some_and(|doc| doc.id == id && doc.version == version);
        if !current || !self.show_cargo_gutter_menu(row, anchor, cx) {
            self.clear_menu(cx);
        }
    }

    fn select_run_configuration(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.run_menu_target || self.server_trust() != Some(true) {
            return;
        }
        let saved_len = self.run_configs.saved.len();
        if index < saved_len {
            self.run_configs.selected = Some(Selection::Saved(index));
        } else if index - saved_len < self.run_configs.temporary.len() {
            self.run_configs.selected = Some(Selection::Temporary(index - saved_len));
        } else if let Some(entry) =
            self.angular_run_choice(index - saved_len - self.run_configs.temporary.len())
        {
            self.run_configs.record_temporary(&entry.name, entry.target);
        } else if let Some(entry) =
            self.cargo_run_choice(index - saved_len - self.run_configs.temporary.len())
        {
            self.run_configs.record_temporary(&entry.name, entry.target);
            self.recheck_run_selection();
            self.clear_menu(cx);
            self.run_selected(window, cx);
            return;
        }
        self.recheck_run_selection();
        self.clear_menu(cx);
    }

    pub(crate) fn expand_open_recent_menu(&mut self, cx: &mut Context<Self>) {
        if !self.project_menu_target || self.menu.as_ref().is_some_and(|menu| menu.closing) {
            self.clear_menu(cx);
            self.toggle_project_menu(cx);
        }
        let Some(menu) = &mut self.menu else {
            return;
        };
        let level = &menu.state.levels[0];
        if let Some(index) = level
            .rows
            .iter()
            .position(|row| row.project_path.is_some() && row.enabled)
            && level.highlighted != Some(index)
        {
            menu.state.hover(0, Some(index), 0);
            menu.scroll_to_highlight();
            cx.notify();
        }
    }

    pub(crate) fn arrange_project_menu_recents(&mut self, cx: &mut Context<Self>) -> bool {
        if self.project_widget_bounds.get().width <= 0. {
            return false;
        }
        self.expand_open_recent_menu(cx);
        self.menu.as_ref().is_some_and(|menu| {
            let [level] = menu.state.levels.as_slice() else {
                return false;
            };
            level
                .rows
                .iter()
                .filter(|row| row.annotation != Some("Current"))
                .filter_map(|row| row.project_path.as_ref()?.file_name())
                .eq(["jest-sample", "cypress-sample", "karma-sample"])
        })
    }

    pub(crate) fn menu_effect(
        &mut self,
        effect: Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match effect {
            Effect::Close => self.dismiss_menu(cx),
            Effect::OpenRecent(path) => self.request_project_switch(path, window, cx),
            Effect::Run(ActionId::Branches) => self.open_branches_popup(window, cx),
            Effect::Run(id) => {
                // Keep the target until the one action handler consumes it.
                self.menu = None;
                self.cargo_run.menu_scroll = None;
                if let Some(tree) = &self.project {
                    tree.update(cx, |tree, cx| {
                        tree.context_target = None;
                        cx.notify();
                    });
                }
                window.dispatch_action(actions::action(id), cx);
                cx.notify();
            }
            Effect::Pick(index) if self.tests.menu_target.is_some() => {
                if self.menu.as_ref().is_some_and(|menu| !menu.closing) {
                    self.pick_test_run_menu(index, window, cx);
                }
            }
            Effect::Pick(index) if self.watcher_status_menu_visible() => {
                self.pick_watcher_status_menu(index, window, cx);
            }
            Effect::Pick(0) if self.web_language_server_menu_visible() => {
                if self.menu.as_ref().is_some_and(|menu| !menu.closing) {
                    self.pick_rust_analyzer_restart(cx);
                }
            }
            Effect::Pick(index) if self.status_item_menu_visible() => {
                if self.menu.as_ref().is_some_and(|menu| !menu.closing) {
                    self.pick_status_item_menu(index, window, cx);
                }
            }
            Effect::Pick(index) if self.python_interpreter_menu_visible() => {
                if self.menu.as_ref().is_some_and(|menu| !menu.closing) {
                    self.pick_python_interpreter_menu(index, cx);
                }
            }
            Effect::Pick(0) if self.cargo_run.gutter_menu.is_some() => {
                if self.menu.as_ref().is_some_and(|menu| !menu.closing) {
                    self.pick_cargo_gutter_menu(window, cx);
                }
            }
            Effect::Pick(index) if self.agent_chat_session_menu_open() => {
                if self.menu.as_ref().is_some_and(|menu| !menu.closing) {
                    self.pick_agent_chat_session(index, window, cx);
                }
            }
            Effect::Pick(index) => self.pick_run_dialog_choice(index, window, cx),
            Effect::SelectConfiguration(index) => self.select_run_configuration(index, window, cx),
            Effect::Stripe(command) => {
                self.clear_menu(cx);
                match command {
                    StripeCommand::Hide(side) => self.hide_dock_side(side, window, cx),
                    StripeCommand::Move(id, side) => self.move_tool_window(id, side, window, cx),
                }
            }
            Effect::None => {
                self.scroll_menu_to_highlight();
                cx.notify();
            }
        }
    }
    fn hover_menu_row(&mut self, depth: usize, row: usize, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if menu.closing {
            return;
        }
        let now = menu.started.elapsed().as_millis() as u64;
        menu.state.hover(depth, Some(row), now);
        let generation = self.menu_generation;
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .submenu_open_delay_ms as u64;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            this.update(cx, |this, cx| {
                if this.menu_generation == generation
                    && let Some(menu) = &mut this.menu
                {
                    menu.state
                        .tick(menu.started.elapsed().as_millis() as u64, delay);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
    pub fn arrange_tree_menu(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
                let done = this.update(cx, |this, cx| {
                    if !this.document_scene_ready {
                        return false;
                    }
                    let Some(path) = this
                        .project_root
                        .as_ref()
                        .map(|root| root.join("src/session/types.ts"))
                    else {
                        return false;
                    };
                    this.project.as_ref().is_some_and(|tree| {
                        tree.update(cx, |tree, cx| tree.request_context_path(&path, cx))
                    })
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
            this.update(cx, |this, cx| {
                if let Some(menu) = &mut this.menu {
                    menu.state.key("down");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
    pub(crate) fn render_menu(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let s = &a.scales;
        let mut overlay = div()
            .id("menu-overlay")
            .debug_selector(|| "menu-overlay".into())
            .absolute()
            .top(length(s.space.step_0))
            .left(length(s.space.step_0))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.dismiss_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.dismiss_menu(cx)),
            );
        menu.bounds
            .borrow_mut()
            .resize(menu.state.levels.len(), vec![]);
        for (depth, level) in menu.state.levels.iter().enumerate() {
            menu.bounds.borrow_mut()[depth].resize(level.rows.len(), Rect::default());
            let mut panel = div()
                .id(("menu-panel", depth))
                .debug_selector(move || format!("menu-panel-{depth}"))
                .min_w(length(s.metric.menu_min_width))
                .max_w(length(s.metric.menu_max_width))
                .flex()
                .flex_col()
                .py(length(s.metric.menu_inset - s.border.hairline))
                .bg(color(a.theme.color.surface_raised))
                .rounded(length(s.radius.md))
                .border(length(a.theme.shadow.popover.ring.width))
                .border_color(color(a.theme.shadow.popover.ring.color))
                .shadow(shadow(a.theme.shadow.popover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
            let scroll_height = || {
                let viewport: f32 = window.viewport_size().height.into();
                let above = menu.anchor.y;
                let below = viewport - menu.anchor.y - menu.anchor.height;
                (above.max(below) - s.space.step_2).max(s.metric.menu_row_height)
            };
            let rows: &[Row] = if let Some(scroll) = &self.cargo_run.menu_scroll {
                let height = scroll_height() - 2. * s.metric.menu_inset;
                panel = panel.child(self.render_cargo_menu_list(level, height, scroll, cx));
                &[]
            } else {
                if let Some(scroll) = &menu.scroll {
                    panel = panel
                        .max_h(length(scroll_height()))
                        .overflow_y_scroll()
                        .track_scroll(scroll);
                }
                level.rows.as_slice()
            };
            for (index, row) in rows.iter().enumerate() {
                if row.is_separator() {
                    panel = panel.child(
                        div()
                            .flex_shrink_0()
                            .my(length(s.metric.menu_separator_gap))
                            .mx(length(-s.border.hairline))
                            .h(length(s.border.hairline))
                            .bg(color(a.theme.color.border_default)),
                    );
                } else {
                    panel = panel.child(self.menu_row(
                        row,
                        depth,
                        index,
                        level.highlighted == Some(index),
                        a,
                        cx,
                    ));
                }
            }
            let duration = if menu.closing {
                s.motion.popover_out_ms
            } else {
                s.motion.popover_in_ms
            };
            let closing = menu.closing;
            let rise = s.space.step_1;
            let offset_y = Rc::new(Cell::new(0.));
            let panel = if menu.animate {
                let animated_offset = offset_y.clone();
                panel
                    .with_animation(
                        (
                            if closing { "menu-out" } else { "menu-in" },
                            self.menu_generation * 32 + depth,
                        ),
                        Animation::new(Duration::from_millis(duration as u64))
                            .with_easing(easing(&s.motion.easing_out)),
                        move |el, p| {
                            let visible = if closing { 1. - p } else { p };
                            animated_offset.set(-rise * (1. - visible));
                            fade(el, visible)
                        },
                    )
                    .into_any_element()
            } else {
                panel.into_any_element()
            };
            let anchor = if depth == 0 {
                menu.anchor
            } else {
                Rect::default()
            };
            let parent = if depth > 0 {
                Some((
                    menu.bounds.clone(),
                    depth - 1,
                    menu.state.levels[depth - 1].highlighted.unwrap(),
                ))
            } else {
                None
            };
            overlay = overlay.child(MenuLayer {
                anchor,
                parent,
                protected: if depth == 0 { menu.protected } else { None },
                widget: menu.widget && depth == 0,
                margin: s.space.step_2,
                offset_y,
                child: panel,
            });
        }
        Some(overlay.into_any_element())
    }

    fn render_cargo_menu_list(
        &self,
        level: &crate::state::menu::Level,
        height: f32,
        scroll: &UniformListScrollHandle,
        cx: &Context<Self>,
    ) -> UniformList {
        let row_height = cx.global::<ThemeAdapter>().scales.metric.menu_row_height;
        let widest = level
            .rows
            .iter()
            .enumerate()
            .max_by_key(|(_, row)| row.title().len())
            .map(|(index, _)| index);
        uniform_list(
            "cargo-run-selector-list",
            level.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let level = &this.menu.as_ref().unwrap().state.levels[0];
                let a = cx.global::<ThemeAdapter>();
                let s = &a.scales;
                range
                    .map(|index| {
                        let row = &level.rows[index];
                        if row.is_separator() {
                            div()
                                .h(length(s.metric.menu_row_height))
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .w_full()
                                        .h(length(s.border.hairline))
                                        .bg(color(a.theme.color.border_default)),
                                )
                                .into_any_element()
                        } else {
                            this.menu_row(row, 0, index, level.highlighted == Some(index), a, cx)
                        }
                    })
                    .collect()
            }),
        )
        .with_width_from_item(widest)
        .h(length(
            height
                .max(row_height)
                .min(row_height * level.rows.len() as f32),
        ))
        .track_scroll(scroll)
    }

    fn menu_row(
        &self,
        row: &Row,
        depth: usize,
        index: usize,
        highlighted: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &a.scales;
        let id = row.action;
        let current_project = row.project_path.is_some() && row.annotation == Some("Current");
        let checked = row.checked || current_project;
        let annotated = row.annotation.is_some() && !checked;
        let bounds = self.menu.as_ref().unwrap().bounds.clone();
        let mut el = div()
            .id(("menu-row", depth * 32 + index))
            .debug_selector(move || format!("menu-row-{depth}-{index}"))
            .relative()
            .h(length(s.metric.menu_row_height))
            .flex_shrink_0()
            .mx(length(s.metric.menu_inset - s.border.hairline))
            .px(length(s.metric.menu_row_padding_x))
            .rounded(length(s.radius.sm))
            .flex()
            .items_center()
            .justify_between()
            .gap(length(if annotated {
                s.space.step_2
            } else {
                s.metric.menu_shortcut_gap
            }))
            .text_color(color(if row.enabled && !annotated {
                a.theme.color.text_primary
            } else {
                a.theme.color.text_disabled
            }))
            .when(highlighted && row.enabled, |el| {
                el.bg(color(a.theme.color.fill_selected))
            })
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                if *hovered {
                    this.hover_menu_row(depth, index, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(annotated, |el| {
                el.child(
                    svg()
                        .path("icons/circle.svg")
                        .debug_selector(move || format!("menu-annotation-icon-{depth}-{index}"))
                        .size(length(s.metric.icon_sm))
                        .flex_shrink_0()
                        .text_color(color(a.theme.color.text_disabled)),
                )
            })
            .child(
                div()
                    .debug_selector(move || format!("menu-row-title-{depth}-{index}"))
                    .min_w(length(s.space.step_0))
                    .when(annotated, |el| el.flex_1().truncate().text_left())
                    .when(row.parent_label.is_some(), |el| {
                        el.flex_shrink_0().max_w(length(s.metric.menu_min_width))
                    })
                    .text_ellipsis()
                    .child(SharedString::new(row.title())),
            )
            .child(
                canvas(
                    move |rect, _, _| {
                        bounds.borrow_mut()[depth][index] = Rect {
                            x: rect.origin.x.into(),
                            y: rect.origin.y.into(),
                            width: rect.size.width.into(),
                            height: rect.size.height.into(),
                        };
                    },
                    move |_, _, _window, _| {
                        #[cfg(test)]
                        crate::analysis_status_tests::observe_menu_ink(
                            depth,
                            index,
                            false,
                            _window.text_style().color,
                        );
                    },
                )
                .absolute()
                .top(length(s.space.step_0))
                .left(length(s.space.step_0))
                .size_full(),
            );
        if let Some(parent) = &row.parent_label {
            el = el.child(
                recent_path_label(StyledText::new(parent.clone()), a)
                    .debug_selector(move || format!("recent-project-parent-{index}")),
            );
        }
        let tag = if checked {
            let check = if current_project {
                "current-project-check"
            } else {
                "menu-check"
            };
            let tag = div()
                .debug_selector(move || format!("{check}-{depth}-{index}"))
                .text_color(color(a.theme.color.accent_fg))
                .child("✓");
            #[cfg(test)]
            let tag = tag.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        crate::analysis_status_tests::observe_menu_ink(
                            depth,
                            index,
                            true,
                            window.text_style().color,
                        );
                    },
                )
                .absolute()
                .size_full(),
            );
            Some(tag.into_any_element())
        } else {
            row.annotation
                .map(|annotation| annotation.into_any_element())
        };
        if let Some(tag) = tag {
            el = el.child(
                div()
                    .debug_selector(move || format!("menu-annotation-{depth}-{index}"))
                    .flex_shrink_0()
                    .text_size(length(s.typography.ui_sm.size))
                    .text_right()
                    .child(tag),
            );
        }
        if row.has_submenu() {
            el = el.child(
                svg()
                    .path("icons/chevron-right.svg")
                    .size(length(s.metric.menu_chevron_size))
                    .flex_shrink_0()
                    .text_color(color(if row.enabled {
                        a.theme.color.text_muted
                    } else {
                        a.theme.color.text_disabled
                    })),
            );
        } else if let Some(id) = id
            && let Some(text) = crate::actions::effective_keymap(cx)
                .effective_shortcut(id)
                .map(|shortcut| shortcut.text())
                .or_else(|| tree_shortcut(id))
        {
            let selector = format!("menu-shortcut-{text}");
            el = el.child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex_shrink_0()
                    .font_features(tabular_figures())
                    .text_color(color(if !row.enabled {
                        a.theme.color.text_disabled
                    } else if highlighted {
                        a.theme.color.text_secondary
                    } else {
                        a.theme.color.text_muted
                    }))
                    .child(text),
            );
        }
        if row.enabled {
            el = el.on_click(cx.listener(move |this, _, window, cx| {
                if let Some(menu) = &mut this.menu {
                    let effect = menu.state.activate(depth, index);
                    this.menu_effect(effect, window, cx);
                }
            }));
        }
        if let Some(reason) = row
            .disabled_reason_detail
            .as_deref()
            .or(row.disabled_reason)
            .filter(|_| !row.enabled || (self.run_menu_target && row.configuration.is_some()))
        {
            let id = format!("menu-{depth}-{index}");
            el = self
                .tooltips
                .anchor(&id, Content::Text(reason.to_owned()), el, a);
        } else if !row.enabled
            && let Some(id) = id
            && !id.spec().is_built()
        {
            el = self
                .tooltips
                .anchor(&format!("menu-{depth}-{index}"), Content::Action(id), el, a);
        }
        el.into_any_element()
    }
}

fn recent_path_label(text: StyledText, a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    div()
        .min_w(length(s.space.step_0))
        .text_ellipsis_start()
        .overflow_hidden()
        .text_size(length(s.typography.ui_sm.size))
        .line_height(length(s.typography.ui_sm.line))
        .text_color(color(a.theme.color.text_muted))
        .child(text)
}

struct MenuLayer {
    anchor: Rect,
    parent: Option<(RowBounds, usize, usize)>,
    protected: Option<Rect>,
    widget: bool,
    margin: f32,
    offset_y: Rc<Cell<f32>>,
    child: AnyElement,
}
impl IntoElement for MenuLayer {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for MenuLayer {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let child = self.child.request_layout(window, cx);
        (
            window.request_layout(
                Style {
                    position: Position::Absolute,
                    ..Default::default()
                },
                [child],
                cx,
            ),
            child,
        )
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let b = window.layout_bounds(*child);
        let viewport = window.viewport_size();
        let anchor = self
            .parent
            .as_ref()
            .map_or(self.anchor, |(bounds, depth, index)| {
                let row = bounds.borrow()[*depth][*index];
                Rect {
                    x: row.x + row.width,
                    y: row.y,
                    width: row.width,
                    ..Rect::default()
                }
            });
        let [x, y] = place(
            anchor,
            [b.size.width.into(), b.size.height.into()],
            [viewport.width.into(), viewport.height.into()],
            self.margin,
            self.protected,
            self.widget,
        );
        window.with_element_offset(
            point(
                length(x) - b.origin.x,
                length(y + self.offset_y.get()) - b.origin.y,
            ),
            |window| self.child.prepaint(window, cx),
        );
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        actions,
        foundation::Foundation,
        state::{actions::ActionId, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    #[gpui::test]
    fn current_project_has_room_for_its_name_and_a_check(cx: &mut TestAppContext) {
        use super::*;
        init(cx);
        let fixture = tempfile::Builder::new()
            .prefix("fogbow-header-scene-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = fixture.path().join("atlas-web");
        std::fs::create_dir(&root).unwrap();
        let canonical = root.canonicalize().unwrap();
        cx.update(|app| {
            crate::project_switch::install(fixture.path().join("support"), &canonical, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.project_root = Some(root.clone());
            shell.canonical_file_operation_root = Some(canonical.clone());
            shell.toggle_project_menu(cx);
            shell
        });
        let view = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        view.read_with(&visual, |view, _| {
            let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
            assert_eq!(row.title(), "atlas-web");
            assert_eq!(row.project_path.as_deref(), Some(canonical.as_path()));
            assert_eq!(
                row.parent_label.as_deref(),
                canonical.parent().unwrap().to_str()
            );
        });
        let title = visual.debug_bounds("menu-row-title-0-0").unwrap();
        let name_width = visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            window
                .text_system()
                .shape_line(
                    "atlas-web".into(),
                    length(a.scales.typography.ui_md.size),
                    &[TextRun {
                        len: "atlas-web".len(),
                        font: font(a.ui_family()),
                        ..Default::default()
                    }],
                    None,
                )
                .width
        });
        assert!(
            title.size.width >= name_width,
            "the current project name needs {name_width}, but only {} is available",
            title.size.width
        );
        assert!(visual.debug_bounds("recent-project-parent-0").is_some());
        assert!(
            visual.debug_bounds("current-project-check-0-0").is_some(),
            "the current project row must show a check mark"
        );
        assert!(visual.debug_bounds("menu-check-0-0").is_none());
        assert!(visual.debug_bounds("menu-annotation-icon-0-0").is_none());
    }

    #[gpui::test]
    fn menu_open_recent_scene_arranges_with_inline_rows(cx: &mut TestAppContext) {
        use crate::state::scenes::Step;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("ts-sample");
        let support = temp.path().join("support");
        init(cx);
        cx.update(|app| {
            let mut store = crate::state::recent_projects::Store::load(support.clone());
            for name in ["karma-sample", "cypress-sample", "jest-sample"] {
                store.record(&temp.path().join(name)).unwrap();
            }
            crate::project_switch::install(support, &root, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(root.clone());
            view
        });
        let view = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|window, cx| {
            view.update(cx, |view, cx| {
                assert!(view.arrange_workbench_scene(Step::OpenRecentMenu, window, cx));
            });
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("menu-panel-0").is_some());
        assert!(visual.debug_bounds("menu-annotation-0-0").is_some());
        assert!(visual.debug_bounds("menu-panel-1").is_none());
    }

    #[gpui::test]
    fn clone_repository_opens_the_clone_dialog_from_the_project_menu(cx: &mut TestAppContext) {
        init(cx);
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(root);
            view
        });
        let view = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.dispatch_action(actions::ProjectMenu);
        visual.run_until_parked();
        let clone = view.read_with(&visual, |view, _| {
            view.menu.as_ref().unwrap().state.levels[0]
                .rows
                .iter()
                .position(|r| r.action == Some(ActionId::CloneRepository))
                .unwrap()
        });
        assert_eq!(clone, 1);
        let position = visual.debug_bounds("menu-row-0-1").unwrap().center();
        visual.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        view.read_with(&visual, |view, _| assert!(view.clone_dialog.is_some()));
    }

    #[gpui::test]
    fn recent_project_rows_keep_full_names_and_truncate_paths(cx: &mut TestAppContext) {
        use super::*;

        let names = ["jest-sample", "cypress-sample", "karma-sample"];
        // A long fixed path makes the parent paths truncate on every machine.
        let fixtures = std::path::PathBuf::from(
            "/Users/test/projects/workspaces/tempest-checkout/samples/fixtures",
        );
        let config = tempfile::tempdir().unwrap();

        init(cx);
        cx.update(|app| {
            let mut recent = crate::state::recent_projects::Store::load(config.path().into());
            for name in names.into_iter().rev() {
                recent.record(&fixtures.join(name)).unwrap();
            }
            crate::project_switch::install(
                config.path().into(),
                &fixtures.join(names[0]),
                |_| {},
                app,
            );
        });
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.expand_open_recent_menu(cx);
            shell
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let panel = visual.debug_bounds("menu-panel-0").unwrap();
        assert_eq!(
            panel.size.width,
            visual.read(|app| length(app.global::<ThemeAdapter>().scales.metric.menu_max_width))
        );
        let paths = [
            "recent-project-parent-0",
            "recent-project-parent-1",
            "recent-project-parent-2",
        ]
        .map(|selector| visual.debug_bounds(selector).unwrap());
        for ((name, selector), path) in names
            .into_iter()
            .zip([
                "menu-row-title-0-0",
                "menu-row-title-0-1",
                "menu-row-title-0-2",
            ])
            .zip(paths)
        {
            let title = visual.debug_bounds(selector).unwrap();
            let natural_width = visual.update(|window, app| {
                let a = app.global::<ThemeAdapter>();
                window
                    .text_system()
                    .shape_line(
                        name.into(),
                        length(a.scales.typography.ui_md.size),
                        &[TextRun {
                            len: name.len(),
                            font: font(a.ui_family()),
                            ..Default::default()
                        }],
                        None,
                    )
                    .width
            });
            assert!(
                title.size.width >= natural_width,
                "{name} has {} available but needs {natural_width}",
                title.size.width,
            );
            assert!(path.origin.x >= title.right() && path.right() <= panel.right());

            let parent = Row::recent_project(&fixtures.join(name))
                .parent_label
                .unwrap();
            let text = StyledText::new(parent);
            let layout = text.layout().clone();
            visual.draw(
                path.origin,
                path.size.map(AvailableSpace::Definite),
                |_, app| {
                    let a = app.global::<ThemeAdapter>();
                    div()
                        .size_full()
                        .font_family(a.ui_family())
                        .child(recent_path_label(text, a))
                },
            );
            let text = layout.text();
            assert!(
                text.starts_with('…') && text.ends_with("/fixtures"),
                "{text}"
            );
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
    }
    #[gpui::test]
    fn right_click_does_not_change_the_tree_selection_and_keys_open_the_target(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        std::fs::write(temp.path().join("a.ts"), "a").unwrap();
        std::fs::write(temp.path().join("b.ts"), "b").unwrap();
        init(cx);
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(temp.path().into(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let a = visual.debug_bounds("tree-row-0").unwrap();
        let b = visual.debug_bounds("tree-row-1").unwrap();
        visual.simulate_mouse_down(a.center(), MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        for modifiers in [
            Modifiers::default(),
            Modifiers {
                control: true,
                ..Default::default()
            },
        ] {
            visual.simulate_mouse_down(
                b.center(),
                if modifiers.control {
                    MouseButton::Left
                } else {
                    MouseButton::Right
                },
                modifiers,
            );
            visual.run_until_parked();
            assert!(visual.debug_bounds("menu-panel-0").is_some());
            let overlay = visual.debug_bounds("menu-overlay").unwrap();
            assert_eq!(
                f32::from(overlay.top()),
                0.,
                "click-away layer must cover the app viewport"
            );
            shell.read_with(&visual, |shell, _| {
                let label = shell.menu_target.as_ref().unwrap().label;
                assert!(
                    label.y >= f32::from(b.top())
                        && label.y + label.height <= f32::from(b.bottom()),
                    "context label anchor must live inside its actual row"
                );
            });
            shell.read_with(&visual, |shell, cx| {
                assert_eq!(
                    shell.project.as_ref().unwrap().read(cx).state.selected(),
                    Some([0].as_slice())
                );
                assert_eq!(
                    shell
                        .project
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .context_target
                        .as_deref(),
                    Some([1].as_slice())
                );
            });
            visual.simulate_keystrokes("escape");
            visual
                .executor()
                .advance_clock(std::time::Duration::from_millis(100));
            visual.run_until_parked();
            shell.read_with(&visual, |shell, _| {
                assert_eq!(shell.documents.tabs.len(), 1)
            });
            assert!(visual.debug_bounds("menu-panel-0").is_none());
        }
        visual.simulate_mouse_down(b.center(), MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        visual.simulate_keystrokes("down enter");
        visual.run_until_parked();
        shell.read_with(&visual, |shell, cx| {
            assert!(shell.menu.is_none());
            assert!(shell.menu_target.is_none());
            assert_eq!(shell.documents.tabs.len(), 2);
            assert_eq!(
                shell.documents.active().unwrap().path,
                temp.path().join("b.ts").canonicalize().unwrap()
            );
            assert!(
                shell
                    .project
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .context_target
                    .is_none()
            );
        });
    }
    #[gpui::test]
    fn menu_click_away_dismisses_without_opening_a_document(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("a.ts"), "a").unwrap();
        init(cx);
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(temp.path().into(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let row = visual.debug_bounds("tree-row-0").unwrap();
        visual.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        let editor = visual.debug_bounds("editor-column").unwrap();
        visual.simulate_mouse_down(editor.center(), MouseButton::Left, Modifiers::default());
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(100));
        visual.run_until_parked();
        shell.read_with(&visual, |shell, _| {
            assert!(shell.menu.is_none());
            assert!(shell.documents.tabs.is_empty());
        });
    }
    #[gpui::test]
    fn tree_menu_copies_real_paths_and_file_actions_have_handlers(cx: &mut TestAppContext) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        std::fs::write(temp.path().join("kiểu.ts"), "a").unwrap();
        init(cx);
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(temp.path().into(), cx);
            shell
        });
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let row = visual.debug_bounds("tree-row-0").unwrap();
        for (keys, expected) in [
            (
                "down down down enter",
                temp.path().join("kiểu.ts").to_string_lossy().into_owned(),
            ),
            ("down down down down enter", "kiểu.ts".into()),
        ] {
            visual.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::default());
            visual.run_until_parked();
            visual.simulate_keystrokes(keys);
            visual.run_until_parked();
            visual.update(|_, cx| {
                assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), expected)
            });
        }
        visual.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        visual.update(|window, cx| {
            for id in [
                ActionId::New,
                ActionId::NewFile,
                ActionId::NewFolder,
                ActionId::Rename,
                ActionId::MoveFile,
                ActionId::CopyFile,
                ActionId::MoveToTrash,
            ] {
                assert!(window.is_action_available(actions::action(id).as_ref(), cx));
            }
        });
    }
}

/// Tree menu rows also show their Project tree bindings, which are contextual defaults.
fn tree_shortcut(id: ActionId) -> Option<String> {
    crate::state::keymap::CONTEXT_DEFAULTS
        .iter()
        .find(|(action, _, context)| *action == id && *context == "ProjectTree")
        .map(|(_, shortcut, _)| shortcut.text())
}

#[cfg(test)]
#[path = "editor_menu_tests.rs"]
mod editor_tests;
