//! Move or copy a project item into a selected project directory.
use crate::{
    actions,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        actions::{ActionContext, ActionId},
        focus::FocusRegion,
        line_input::LineInput,
        measurement::Target,
        move_dialog::{Transfer, destination, transfer_destination},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
};
use tempest_text::{Buffer, Selection, SelectionSet};

pub(crate) struct Form {
    pub(crate) input: LineInput,
    name: Option<LineInput>,
    name_scroll: Cell<f32>,
    source: PathBuf,
    previous_focus: FocusRegion,
    scroll: Cell<f32>,
    focused: usize,
    pending: bool,
    error: Option<String>,
}

const DESTINATION: usize = 0;
const PREVIEW: usize = 1;
const APPLY: usize = 2;
const CANCEL: usize = 3;
const NAME: usize = 4;

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element
        .when(
            ActionId::MoveFile.spec().enabled(context, true),
            |element| {
                element.on_action(cx.listener(|this, _: &actions::MoveFile, window, cx| {
                    if this.menu_target.is_some() {
                        this.run_refactor_gated_tree_action(ActionId::MoveFile, window, cx);
                    } else if let Some(source) = this.selected_move_source(cx) {
                        this.open_move_dialog(source, window, cx);
                    }
                }))
            },
        )
        .when(context.tree_item_selected, |element| {
            element.on_action(cx.listener(|this, _: &actions::Rename, window, cx| {
                if this.menu_target.is_some() {
                    // The open context menu owns Rename and its guards.
                    cx.propagate();
                } else {
                    this.rename_selected_tree_item(window, cx);
                }
            }))
        })
        .when(
            ActionId::CopyFile.spec().enabled(context, true),
            |element| {
                element.on_action(cx.listener(|this, _: &actions::CopyFile, window, cx| {
                    if this.menu_target.is_some() {
                        this.run_refactor_gated_tree_action(ActionId::CopyFile, window, cx);
                    } else if let Some(source) = this.selected_move_source(cx) {
                        this.open_copy_dialog(source, window, cx);
                    }
                }))
            },
        )
}

fn selected_input(initial: &str) -> LineInput {
    LineInput {
        buffer: Buffer::new(initial),
        selections: SelectionSet {
            selections: vec![Selection {
                anchor: 0,
                head: initial.len(),
            }],
        },
        ..LineInput::default()
    }
}

impl Foundation {
    pub(crate) fn selected_move_source(&self, cx: &App) -> Option<PathBuf> {
        if !self.focus.owns(FocusRegion::Tree)
            || !self.dock.showing(crate::state::dock::ToolWindowId::Project)
        {
            return None;
        }
        let tree = self.project.as_ref()?.read(cx);
        let row = tree.state.row_for_key(tree.state.selected()?)?;
        (!tree.is_ignored(&row.path, row.is_dir)).then(|| row.path.clone())
    }

    fn rename_selected_tree_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_move_source(cx) else {
            return;
        };
        let Some(target) = self.project.as_ref().and_then(|tree| {
            let state = &tree.read(cx).state;
            let key = state.key_for_path(&path)?;
            Some(crate::tree::ContextMenuRequest {
                folder: state.row_for_key(&key)?.is_dir,
                expanded: state.is_expanded(&key),
                key,
                path,
                pointer: Default::default(),
                label: Default::default(),
            })
        }) else {
            return;
        };
        if self.refactor.applying {
            self.refactor_busy_notice(cx);
        } else {
            self.start_tree_edit(ActionId::Rename, Some(target), window, cx);
        }
    }

    pub(crate) fn open_move_dialog(
        &mut self,
        source: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_transfer_dialog(source, Transfer::Move, window, cx);
    }

    pub(crate) fn open_copy_dialog(
        &mut self,
        source: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_transfer_dialog(source, Transfer::Copy, window, cx);
    }

    fn open_transfer_dialog(
        &mut self,
        source: PathBuf,
        transfer: Transfer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.file_operation {
            self.refactor_busy_notice(cx);
            return;
        }
        if self.scratch_root_for(&source).is_some() {
            return;
        }
        let Some(root) = &self.project_root else {
            return;
        };
        let source = self
            .canonical_file_operation_root
            .as_ref()
            .and_then(|canonical| source.strip_prefix(canonical).ok())
            .map_or(source.clone(), |relative| root.join(relative));
        if self.action_context().dialog_open
            || self.project_switch_waiting
            || self.pending_project.is_some()
            || source == *root
            || !source.starts_with(root)
        {
            return;
        }
        let parent = source
            .parent()
            .and_then(|parent| parent.strip_prefix(root).ok())
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let input = selected_input(&parent.to_string_lossy());
        let name = (transfer == Transfer::Copy)
            .then(|| selected_input(&source.file_name().unwrap_or_default().to_string_lossy()));
        let focused = if name.is_some() { NAME } else { DESTINATION };
        self.commit_composition();
        self.cancel_tree_edit(cx);
        self.clear_menu(cx);
        self.popup_generation = self.popup_generation.wrapping_add(1);
        self.move_dialog = Some(Form {
            input,
            name,
            name_scroll: Cell::new(0.),
            source,
            previous_focus: self.focus.owner(),
            scroll: Cell::new(0.),
            focused,
            pending: false,
            error: None,
        });
        self.focus_region(FocusRegion::Query, window, cx);
        self.refresh_move_input(window, cx);
    }

    pub(crate) fn move_text(&self) -> Option<&LineInput> {
        let form = self
            .move_dialog
            .as_ref()
            .filter(|_| self.dialog.is_none())?;
        match form.focused {
            DESTINATION => Some(&form.input),
            NAME => form.name.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn move_text_mut(&mut self) -> Option<&mut LineInput> {
        let form = self
            .move_dialog
            .as_mut()
            .filter(|_| self.dialog.is_none())?;
        match form.focused {
            DESTINATION => Some(&mut form.input),
            NAME => form.name.as_mut(),
            _ => None,
        }
    }

    fn refresh_move_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn dismiss_move_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_composition();
        if let Some(form) = self.move_dialog.take() {
            self.focus_region(form.previous_focus, window, cx);
            self.refresh_move_input(window, cx);
        }
    }

    fn submit_move(&mut self, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(form), Some(root)) = (
            &mut self.move_dialog,
            self.canonical_file_operation_root.clone(),
        ) else {
            return;
        };
        if form.pending {
            return;
        }
        form.pending = true;
        form.error = None;
        let text = form.input.text();
        let revision = form.input.revision;
        let name = form.name.as_ref().map(LineInput::text);
        let name_revision = form.name.as_ref().map(|input| input.revision);
        let transfer = if name.is_some() {
            Transfer::Copy
        } else {
            Transfer::Move
        };
        let generation = self.popup_generation;
        let source = form.source.clone();
        let task = cx.background_executor().spawn(async move {
            let result = if let Some(name) = name.as_deref() {
                transfer_destination(&root, &source, &text, Some(name))
            } else {
                destination(&root, &source, &text)
            };
            (source, result)
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (source, result) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(form) = this
                    .move_dialog
                    .as_mut()
                    .filter(|_| this.popup_generation == generation)
                else {
                    return;
                };
                form.pending = false;
                if form.input.revision == revision
                    && form.input.composition().is_none()
                    && form.name.as_ref().map(|input| input.revision) == name_revision
                    && form
                        .name
                        .as_ref()
                        .and_then(LineInput::composition)
                        .is_none()
                {
                    match result {
                        Ok(target) => {
                            this.dismiss_move_dialog(window, cx);
                            this.request_tree_transfer(source, target, transfer, preview, cx);
                        }
                        Err(error) => form.error = Some(error.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn move_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(form) = &self.move_dialog else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        if self.input_composition().is_some() && matches!(key, "enter" | "escape" | "tab") {
            match key {
                "enter" => self.commit_composition(),
                "escape" => self.clear_composition(),
                _ => (),
            }
            self.refresh_move_input(window, cx);
            return true;
        }
        let focused = form.focused;
        let count = if form.name.is_some() {
            NAME + 1
        } else {
            CANCEL + 1
        };
        match key {
            "escape" => self.dismiss_move_dialog(window, cx),
            "enter" => self.move_button(focused, window, cx),
            "tab" => {
                self.move_dialog.as_mut().unwrap().focused = (focused
                    + if event.keystroke.modifiers.shift {
                        count - 1
                    } else {
                        1
                    })
                    % count;
                self.refresh_move_input(window, cx);
            }
            _ if matches!(focused, DESTINATION | NAME) => return self.line_input_key(event, cx),
            _ => (),
        }
        true
    }

    fn move_button(&mut self, button: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_composition().is_some() {
            self.commit_composition();
            self.refresh_move_input(window, cx);
        } else if button == CANCEL {
            self.dismiss_move_dialog(window, cx);
        } else {
            self.submit_move(button == PREVIEW, window, cx);
        }
    }

    pub(crate) fn render_move_dialog(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let form = self
            .move_dialog
            .as_ref()
            .filter(|_| self.dialog.is_none())?;
        let s = &a.scales;
        let c = &a.theme.color;
        let transfer = if form.name.is_some() {
            Transfer::Copy
        } else {
            Transfer::Move
        };
        let verb = transfer.verb();
        let focused_border = |focused| {
            color(if focused {
                c.focus_ring
            } else {
                c.border_default
            })
        };
        let field = |field| {
            let owner = cx.entity();
            let (id, placeholder) = match (field, form.name.is_some()) {
                (NAME, _) => ("copy-name", "Item name"),
                (_, true) => ("copy-destination", "Project-relative folder"),
                _ => ("move-destination", "Project-relative folder"),
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(length(s.metric.form_field_height))
                .border(length(s.border.hairline))
                .border_color(color(if form.focused == field {
                    c.focus_ring
                } else {
                    c.border_default
                }))
                .rounded(length(s.radius.sm))
                .bg(color(c.surface_editor))
                .overflow_hidden()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        let position = if this
                            .move_dialog
                            .as_ref()
                            .is_some_and(|form| form.focused == field)
                        {
                            this.character_index_for_point(event.position, window, cx)
                        } else {
                            None
                        };
                        this.commit_composition();
                        if let Some(form) = &mut this.move_dialog {
                            form.focused = field;
                            if let (Some(position), Some(input)) = (position, this.move_text_mut())
                            {
                                let byte = input.buffer.utf16_offset_to_byte(position);
                                input.select_pointer(
                                    byte,
                                    event.modifiers.shift,
                                    event.click_count,
                                );
                            }
                            this.refresh_move_input(window, cx);
                        }
                    }),
                )
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx: &mut App| {
                            let painted = owner.update(cx, |view, cx| {
                                let form = view.move_dialog.as_ref()?;
                                let (input, scroll) = if field == NAME {
                                    (form.name.as_ref()?, &form.name_scroll)
                                } else {
                                    (&form.input, &form.scroll)
                                };
                                let bounds = paint_query(
                                    view,
                                    QueryPaint {
                                        input,
                                        placeholder,
                                        scroll,
                                        target: Target::LineInput {
                                            session: view.popup_generation,
                                            revision: input.revision,
                                            generation: view.input.composition_generation,
                                        },
                                    },
                                    bounds,
                                    window,
                                    cx,
                                );
                                if form.focused != field {
                                    return None;
                                }
                                view.move_text()?;
                                view.input.line_bounds = Some(bounds);
                                Some((view.focus_handle.clone(), bounds))
                            });
                            if let Some((focus, bounds)) = painted {
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, owner),
                                    cx,
                                );
                            }
                        },
                    )
                    .size_full(),
                )
        };
        let buttons = [(PREVIEW, "Preview"), (APPLY, verb), (CANCEL, "Cancel")]
            .into_iter()
            .map(|(id, label)| {
                div()
                    .id(("move-button", id))
                    .debug_selector(move || format!("move-button-{label}"))
                    .h(length(s.metric.button_height))
                    .min_w(length(s.metric.button_min_width))
                    .px(length(s.space.step_3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(length(s.radius.md))
                    .border(length(s.border.hairline))
                    .border_color(focused_border(form.focused == id))
                    .bg(color(if id == APPLY {
                        c.accent_base
                    } else {
                        c.fill_active
                    }))
                    .text_color(color(if id == APPLY {
                        c.text_on_accent
                    } else {
                        c.text_primary
                    }))
                    .child(label)
                    .when(!form.pending || id == CANCEL, |el| {
                        el.on_click(cx.listener(move |this, _, window, cx| {
                            this.move_button(id, window, cx);
                        }))
                    })
            });
        let item = form
            .source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        Some(
            div()
                .id("move-dialog-scrim")
                .absolute()
                .inset(length(s.space.step_0))
                .size_full()
                .occlude()
                .bg(color(c.surface_scrim))
                .flex()
                .justify_center()
                .child(
                    div()
                        .debug_selector(move || match transfer {
                            Transfer::Copy => "tree-copy-dialog".into(),
                            _ => "tree-move-dialog".into(),
                        })
                        .absolute()
                        .top(relative(s.metric.dialog_top_fraction))
                        .w(length(s.metric.dialog_width))
                        .p(length(s.space.step_5))
                        .bg(color(c.surface_overlay))
                        .rounded(length(s.radius.lg))
                        .shadow(shadow(a.theme.shadow.dialog))
                        .border(length(a.theme.shadow.dialog.ring.width))
                        .border_color(color(a.theme.shadow.dialog.ring.color))
                        .flex()
                        .flex_col()
                        .gap(length(s.space.step_2))
                        .child(
                            div()
                                .text_size(length(s.typography.ui_lg.size))
                                .truncate()
                                .child(format!("{verb} {item}")),
                        )
                        .when(form.name.is_some(), |dialog| {
                            dialog.child("Name").child(field(NAME))
                        })
                        .child("Destination folder")
                        .child(field(DESTINATION))
                        .children(form.error.as_ref().map(|error| {
                            div()
                                .debug_selector(|| "move-error".into())
                                .text_color(color(c.diag_error))
                                .child(error.clone())
                        }))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(length(s.space.step_2))
                                .children(buttons),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn arrange_move_scene(
        &mut self,
        scene: crate::state::refactor_scenes::RefactorScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::refactor_scenes::RefactorScene::*;
        let Some(root) = self.project_root.as_ref() else {
            return;
        };
        let source = root.join("src/refactor/consumer.ts");
        if scene == TreeCopyDialog {
            self.open_copy_dialog(source, window, cx);
        } else {
            self.open_move_dialog(source, window, cx);
        }
        if scene == TreeMoveDialogTelex {
            self.replace_and_mark_text_in_range(None, "tiếng", Some(5..5), window, cx);
        } else if scene == TreeMoveError
            && let Some(form) = &mut self.move_dialog
        {
            form.error = Some(crate::state::file_ops::NAME_COLLISION.into());
        }
        cx.notify();
    }

    pub(crate) fn move_scene_ready(
        &self,
        scene: crate::state::refactor_scenes::RefactorScene,
    ) -> bool {
        use crate::state::refactor_scenes::RefactorScene::*;
        self.move_dialog.as_ref().is_some_and(|form| match scene {
            TreeMoveDialog => true,
            TreeCopyDialog => form.name.is_some(),
            TreeMoveDialogTelex => {
                form.input.composition().is_some() && form.input.text() == "tiếng"
            }
            TreeMoveError => form.error.as_deref() == Some(crate::state::file_ops::NAME_COLLISION),
            _ => false,
        })
    }
}

#[cfg(test)]
#[path = "move_dialog_tests.rs"]
mod move_dialog_tests;
