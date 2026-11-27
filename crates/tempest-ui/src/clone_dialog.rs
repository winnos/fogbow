use std::{
    cell::Cell,
    path::{Path, PathBuf},
};

use futures::{
    StreamExt as _,
    channel::{mpsc, oneshot},
    future::BoxFuture,
};
use gpui::{prelude::*, *};
use tempest_git::{Cancel, SyncError};

use crate::{
    actions,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        actions::{ActionContext, ActionId},
        clone_dialog::{Focus, Form as Model, Phase},
        dialog::{Choice, Dialog},
        focus::FocusRegion,
        label::single_line,
        line_input::LineInput,
        measurement::Target,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};

pub(crate) struct Form {
    pub model: Model,
    previous_focus: FocusRegion,
    scroll: [Cell<f32>; 2],
    generation: u64,
    cancel: Option<Cancel>,
    exited: Option<oneshot::Receiver<()>>,
    preview_progress: bool,
    #[cfg(test)]
    pub finished: Option<std::sync::mpsc::Receiver<()>>,
}

impl Drop for Form {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::CloneRepository.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::CloneRepository, window, cx| {
                    this.open_clone_dialog(window, cx);
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn open_clone_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_context().dialog_open
            || self.project_switch_waiting
            || self.pending_project.is_some()
            || self.project_prompt_open
            || self.file_operation
        {
            return;
        }
        let base = self
            .project_root
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .or_else(std::env::home_dir)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"));
        self.show_clone_dialog(base, window, cx);
    }

    pub(crate) fn show_clone_dialog(
        &mut self,
        base: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.cancel_tree_edit(cx);
        self.commit_composition();
        self.clear_menu(cx);
        self.clone_dialog = Some(Form {
            model: Model::new(base),
            previous_focus: self.focus.owner(),
            scroll: Default::default(),
            generation: 0,
            cancel: None,
            exited: None,
            preview_progress: false,
            #[cfg(test)]
            finished: None,
        });
        self.focus_region(FocusRegion::Query, window, cx);
        self.refresh_clone_input(window, cx);
    }

    pub(crate) fn sync_clone_dialog(&mut self) {
        if let Some(form) = &mut self.clone_dialog
            && !form.model.running()
        {
            form.model.sync_directory();
        }
    }

    pub(crate) fn clone_text(&self) -> Option<&LineInput> {
        self.clone_dialog
            .as_ref()
            .filter(|_| self.dialog.is_none() && !self.project_prompt_open)
            .and_then(|form| form.model.focused())
    }

    fn refresh_clone_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn commit_clone_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .clone_text()
            .is_some_and(|input| input.composition().is_some())
        {
            self.commit_composition();
            self.sync_clone_dialog();
            self.refresh_clone_input(window, cx);
        }
    }

    fn close_clone_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.clone_dialog.take() {
            self.focus_region(form.previous_focus, window, cx);
            self.refresh_clone_input(window, cx);
        }
    }

    fn cancel_clone_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cancel) = self
            .clone_dialog
            .as_ref()
            .and_then(|form| form.cancel.as_ref())
        {
            cancel.cancel();
            cx.notify();
        } else if !self.project_prompt_open {
            self.close_clone_dialog(window, cx);
        }
    }

    fn browse_clone_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_prompt_open
            || self
                .clone_dialog
                .as_ref()
                .is_none_or(|form| form.model.running())
        {
            return;
        }
        self.commit_clone_mark(window, cx);
        self.project_prompt_open = true;
        self.refresh_clone_input(window, cx);
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let selected = selection.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.project_prompt_open = false;
                if let Some(form) = &mut this.clone_dialog {
                    match selected {
                        Ok(Ok(Some(paths))) => {
                            if let Some(path) = paths.first() {
                                form.model.set_directory(path);
                                form.model.phase = Phase::Editing;
                                form.model.focus = Focus::Directory;
                                form.generation = form.generation.wrapping_add(1);
                            }
                        }
                        Ok(Err(error)) => form.model.phase = Phase::Failed(error.to_string()),
                        _ => {}
                    }
                    this.refresh_clone_input(window, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn start_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_prompt_open {
            return;
        }
        self.commit_clone_mark(window, cx);
        self.sync_clone_dialog();
        let Some(form) = &mut self.clone_dialog else {
            return;
        };
        if form.model.running() {
            return;
        }
        let Ok((source, destination)) = form.model.request() else {
            return;
        };
        form.model.start();
        let cancel = Cancel::new();
        form.cancel = Some(cancel.clone());
        let path = self.lsp_environment.path.clone();
        let target = destination.clone();
        let (mut progress_tx, mut progress_rx) = mpsc::channel(32);
        let (result_tx, result_rx) = oneshot::channel();
        let (exit, exited) = oneshot::channel();
        form.exited = Some(exited);
        #[cfg(test)]
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        #[cfg(test)]
        {
            form.finished = Some(finished_rx);
        }
        self.refresh_clone_input(window, cx);
        let work = move || {
            let result = tempest_git::clone(
                &source,
                &target,
                &path,
                &mut |event| {
                    let _ = progress_tx.try_send(event);
                },
                &cancel,
            );
            drop(progress_tx);
            let _ = exit.send(());
            let _ = result_tx.send(result);
            #[cfg(test)]
            let _ = finished_tx.send(());
        };
        #[cfg(not(test))]
        cx.background_spawn(async move { work() }).detach();
        #[cfg(test)]
        // The test executor shares the UI thread. Keep a held Git child from blocking input.
        std::thread::spawn(work);

        cx.spawn_in(window, async move |this, cx| {
            while let Some(mut event) = progress_rx.next().await {
                while let Ok(next) = progress_rx.try_recv() {
                    event = next;
                }
                if this
                    .update_in(cx, |this, _, cx| {
                        if let Some(form) = &mut this.clone_dialog {
                            form.model.progress(event);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = result_rx.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_clone(result.ok(), destination, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn shutdown_clone(&mut self) -> Option<BoxFuture<'static, ()>> {
        let form = self.clone_dialog.as_mut()?;
        form.cancel.as_ref()?.cancel();
        let exited = form.exited.take()?;
        Some(Box::pin(async move {
            let _ = exited.await;
        }))
    }

    fn finish_clone(
        &mut self,
        result: Option<Result<(), SyncError>>,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.clone_dialog else {
            return;
        };
        form.cancel = None;
        form.exited = None;
        match result {
            Some(Ok(())) if form.preview_progress => {}
            Some(Ok(())) => {
                self.close_clone_dialog(window, cx);
                self.replace_dialog(Some(Dialog::open_cloned(&destination)));
                self.cloned_project = Some(destination);
            }
            Some(Err(SyncError::Cancelled)) => form.model.phase = Phase::Editing,
            Some(Err(SyncError::AuthRequired { .. })) => {
                form.model.phase = Phase::Failed(
                    "Authentication required. Check Git’s credential helper or SSH configuration."
                        .into(),
                );
            }
            Some(Err(error)) => form.model.phase = Phase::Failed(error.to_string()),
            None => form.model.phase = Phase::Failed("The Git clone worker stopped.".into()),
        }
        self.refresh_clone_input(window, cx);
    }

    pub(crate) fn respond_clone_open(
        &mut self,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.dialog.as_ref().is_some_and(Dialog::is_clone_result) {
            return false;
        }
        let path = self.cloned_project.take();
        self.replace_dialog(None);
        if choice == Choice::OpenCloned
            && let Some(path) = path
        {
            self.request_project_switch(path, window, cx);
        }
        cx.notify();
        true
    }

    pub(crate) fn clone_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let form = self.clone_dialog.as_ref().unwrap();
        let key = &event.keystroke;
        if form.model.running() || self.project_prompt_open {
            if key.key == "escape" {
                self.cancel_clone_dialog(window, cx);
            }
            return true;
        }
        let focus = form.model.focus;
        let marked = self
            .clone_text()
            .is_some_and(|input| input.composition().is_some());
        match key.key.as_str() {
            "escape" if marked => {
                self.clear_composition();
                self.refresh_clone_input(window, cx);
            }
            "escape" => self.close_clone_dialog(window, cx),
            "tab" => {
                self.commit_clone_mark(window, cx);
                let form = self.clone_dialog.as_mut().unwrap();
                form.model.tab(key.modifiers.shift);
                form.generation = form.generation.wrapping_add(1);
                self.refresh_clone_input(window, cx);
            }
            "enter" if marked => self.commit_clone_mark(window, cx),
            "enter" | "space" if focus == Focus::Browse => self.browse_clone_directory(window, cx),
            "enter" | "space" if focus == Focus::Cancel => self.cancel_clone_dialog(window, cx),
            "enter" => self.start_clone(window, cx),
            "space" if focus == Focus::Clone => self.start_clone(window, cx),
            _ if self.clone_text().is_some() => {
                let handled = self.line_input_key(event, cx);
                if handled {
                    window.notify_text_input_changed(&self.focus_handle);
                }
                return handled || key.modifiers.platform || key.modifiers.control;
            }
            _ => {}
        }
        true
    }

    pub(crate) fn arrange_clone_scene(
        &mut self,
        fixture: &Path,
        kind: crate::state::scenes::GitScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::scenes::GitScene;
        let base = fixture.parent().unwrap();
        self.show_clone_dialog(base.to_owned(), window, cx);
        let form = self.clone_dialog.as_mut().unwrap();
        let source = format!("file://{}", fixture.display());
        form.model.url.edit(
            tempest_text::EditCommand::Insert(&source),
            tempest_text::EditKind::Isolated,
            Default::default(),
        );
        form.model.sync_directory();
        if kind == GitScene::CloneInvalid {
            form.model
                .set_directory(&base.join("Missing folder").join("Tempest Demo"));
        } else if kind == GitScene::CloneProgress {
            // Keep the real local clone's last progress event visible for the capture.
            form.preview_progress = true;
            self.start_clone(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn render_clone_dialog(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let form = self
            .clone_dialog
            .as_ref()
            .filter(|_| self.dialog.is_none())?;
        let s = &a.scales;
        let c = &a.theme.color;
        let running = form.model.running();
        let cancelling = form.cancel.as_ref().is_some_and(Cancel::is_cancelled);
        let invalid = (!running).then(|| form.model.request().err()).flatten();
        let message = match &form.model.phase {
            Phase::Cloning(_) if cancelling => Some(("Cancelling clone…".into(), false)),
            Phase::Cloning(activity) => Some((
                match (&activity.phase, activity.percent) {
                    (Some(phase), Some(percent)) => format!("{phase} · {percent}%"),
                    (Some(phase), None) => single_line(phase),
                    (None, _) => activity.title.clone(),
                },
                false,
            )),
            Phase::Failed(error) if invalid.is_none() => Some((error.clone(), true)),
            Phase::Editing | Phase::Failed(_) => {
                invalid.map(|reason| (reason.message().into(), true))
            }
        };
        Some(
            div()
                .id("clone-dialog-scrim")
                .absolute()
                .inset(length(s.space.step_0))
                .size_full()
                .occlude()
                .bg(color(c.surface_scrim))
                .flex()
                .items_center()
                .justify_center()
                .p(length(s.space.step_4))
                .child(
                    div()
                        .id("clone-dialog")
                        .debug_selector(|| "clone-dialog".into())
                        .w(length(s.metric.clone_dialog_width))
                        .max_w_full()
                        .p(length(s.space.step_5))
                        .rounded(length(s.radius.lg))
                        .bg(color(c.surface_overlay))
                        .shadow(shadow(a.theme.shadow.dialog))
                        .border(length(a.theme.shadow.dialog.ring.width))
                        .border_color(color(a.theme.shadow.dialog.ring.color))
                        .flex()
                        .flex_col()
                        .gap(length(s.space.step_3))
                        .child(
                            div()
                                .text_size(length(s.typography.ui_lg.size))
                                .font_weight(weight(&s.typography.ui_md_strong))
                                .child("Clone Repository"),
                        )
                        .child(self.clone_field(
                            Focus::Url,
                            "URL",
                            "Repository URL or local path",
                            a,
                            cx,
                        ))
                        .child(self.clone_field(
                            Focus::Directory,
                            "Directory",
                            "Destination directory",
                            a,
                            cx,
                        ))
                        .when_some(message, |el, (message, error)| {
                            el.child(
                                div()
                                    .debug_selector(|| "clone-dialog-message".into())
                                    .text_color(color(if error {
                                        c.diag_error
                                    } else {
                                        c.text_secondary
                                    }))
                                    .child(message),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(length(s.space.step_2))
                                .child(self.clone_button(
                                    Focus::Cancel,
                                    "Cancel",
                                    !cancelling,
                                    a,
                                    cx,
                                ))
                                .when(!running, |el| {
                                    el.child(self.clone_button(
                                        Focus::Clone,
                                        "Clone",
                                        invalid.is_none(),
                                        a,
                                        cx,
                                    ))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    fn clone_field(
        &self,
        field: Focus,
        label: &'static str,
        placeholder: &'static str,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let form = self.clone_dialog.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let (index, id) = if field == Focus::Url {
            (0, "clone-dialog-url")
        } else {
            (1, "clone-dialog-directory")
        };
        let focused = form.model.focus == field && self.clone_text().is_some();
        let owner = cx.entity();
        div()
            .id(label)
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .child(
                div()
                    .w(length(s.metric.clone_dialog_label_width))
                    .flex_shrink_0()
                    .child(label),
            )
            .child(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .h(length(s.metric.form_field_height))
                    .rounded(length(s.radius.sm))
                    .border(length(s.border.hairline))
                    .border_color(color(if focused {
                        c.focus_ring
                    } else {
                        c.border_default
                    }))
                    .bg(color(c.surface_editor))
                    .overflow_hidden()
                    .when(!form.model.running() && !self.project_prompt_open, |el| {
                        el.cursor(CursorStyle::IBeam).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.clone_field_pointer(field, event, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                    })
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let Some((focus, bounds)) = owner.update(cx, |view, cx| {
                                    let form = view.clone_dialog.as_ref()?;
                                    let input = if index == 0 {
                                        &form.model.url
                                    } else {
                                        &form.model.directory
                                    };
                                    let focused = view
                                        .clone_text()
                                        .is_some_and(|active| std::ptr::eq(input, active));
                                    let bounds = paint_query(
                                        view,
                                        QueryPaint {
                                            input,
                                            placeholder,
                                            scroll: &form.scroll[index],
                                            target: Target::LineInput {
                                                session: form.generation,
                                                revision: input.revision,
                                                generation: view.input.composition_generation,
                                            },
                                        },
                                        bounds,
                                        window,
                                        cx,
                                    );
                                    if focused {
                                        view.input.line_bounds = Some(bounds);
                                        Some((view.focus_handle.clone(), bounds))
                                    } else {
                                        None
                                    }
                                }) else {
                                    return;
                                };
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, owner),
                                    cx,
                                );
                            },
                        )
                        .size_full(),
                    ),
            )
            .when(field == Focus::Directory, |el| {
                el.child(self.clone_button(
                    Focus::Browse,
                    "Browse…",
                    !form.model.running() && !self.project_prompt_open,
                    a,
                    cx,
                ))
            })
    }

    fn clone_field_pointer(
        &mut self,
        field: Focus,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.clone_dialog.as_ref() else {
            return;
        };
        if form.model.running() || self.project_prompt_open {
            return;
        }
        if form.model.focus == field {
            let index = self.character_index_for_point(event.position, window, cx);
            self.commit_clone_mark(window, cx);
            if let (Some(index), Some(input)) = (index, self.text_target_mut()) {
                let byte = input.buffer.utf16_offset_to_byte(index);
                input.select_pointer(byte, event.modifiers.shift, event.click_count);
            }
        } else {
            self.commit_clone_mark(window, cx);
            let form = self.clone_dialog.as_mut().unwrap();
            form.model.focus = field;
            form.generation = form.generation.wrapping_add(1);
        }
        self.refresh_clone_input(window, cx);
    }

    fn clone_button(
        &self,
        button: Focus,
        label: &'static str,
        enabled: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let form = self.clone_dialog.as_ref().unwrap();
        let focused =
            form.model.focus == button || (button == Focus::Cancel && form.model.running());
        let primary = enabled && button == Focus::Clone;
        let id = match button {
            Focus::Browse => "clone-dialog-browse",
            Focus::Cancel => "clone-dialog-cancel",
            _ => "clone-dialog-clone",
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .h(length(s.metric.button_height))
            .min_w(length(s.metric.button_min_width))
            .flex()
            .items_center()
            .justify_center()
            .rounded(length(s.radius.md))
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else if primary {
                c.accent_base
            } else {
                c.border_default
            }))
            .when(primary, |el| el.bg(color(c.accent_base)))
            .text_color(color(if primary {
                c.text_on_accent
            } else if enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|style| {
                        style.bg(color(if primary {
                            c.accent_hover
                        } else {
                            c.fill_hover
                        }))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| match button {
                        Focus::Browse => this.browse_clone_directory(window, cx),
                        Focus::Cancel => this.cancel_clone_dialog(window, cx),
                        Focus::Clone => this.start_clone(window, cx),
                        _ => {}
                    }))
            })
            .child(label)
    }
}
