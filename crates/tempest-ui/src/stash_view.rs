//! The Stash tab, creation form, and Git worker integration.

use std::{cell::Cell, sync::Arc};

use gpui::{prelude::*, *};
use tempest_git::{ApplyOutcome, Cancel, ChangedFile, GitError, PathChange, StashDropError};

use crate::{
    commit_panel::{Check, button, checkbox},
    foundation::Foundation,
    git::ReadOutcome,
    git_log::git_commit_row,
    popup::{QueryPaint, paint_query},
    state::{
        actions::ActionId,
        dialog::{Choice, Dialog},
        dock::ToolWindowId,
        documents::SavePurpose,
        focus::FocusRegion,
        git::Repo,
        git_window::Tab,
        line_input::LineInput,
        measurement::Target,
        stash::{FormEffect, FormFocus, StashForm, StashList},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};

pub(crate) struct Form {
    pub(crate) model: StashForm,
    previous_focus: FocusRegion,
    scroll: Cell<f32>,
}

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) form: Option<Form>,
    pub(crate) list: StashList,
    pub(crate) list_read: Option<Cancel>,
    pub(crate) file_read: Option<Cancel>,
    shown: bool,
    reload: bool,
    error: Option<String>,
    file_generation: u64,
    selected_file: Option<usize>,
    scroll: UniformListScrollHandle,
    files_scroll: UniformListScrollHandle,
    pending_drop: Option<String>,
    #[cfg(test)]
    pub(crate) before_file_read: Option<Box<dyn FnOnce() + Send>>,
}

impl Foundation {
    fn stash_available(&self) -> bool {
        matches!(self.git.state.repo, Repo::Ready(_))
            && self.git.session.is_some()
            && !self.git_write_pending()
            && !self
                .save_batch
                .as_ref()
                .is_some_and(|batch| matches!(batch.purpose, SavePurpose::CreateStash))
    }

    pub(crate) fn open_stash_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.stash_available()
            || self.action_context().dialog_open
            || self.save_batch.is_some()
            || self.project_switch_waiting
            || self.project_prompt_open
        {
            return;
        }
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.cancel_tree_edit(cx);
        self.commit_composition();
        self.clear_menu(cx);
        self.git.stash.form = Some(Form {
            model: StashForm::default(),
            previous_focus: self.focus.owner(),
            scroll: Cell::default(),
        });
        self.focus_region(FocusRegion::Query, window, cx);
        self.refresh_stash_input(window, cx);
    }

    pub(crate) fn stash_text(&self) -> Option<&LineInput> {
        let form = self.git.stash.form.as_ref()?;
        (self.dialog.is_none() && form.model.focus == FormFocus::Message)
            .then_some(&form.model.message)
    }

    fn refresh_stash_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn close_stash_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.git.stash.form.take() {
            self.focus_region(form.previous_focus, window, cx);
            self.refresh_stash_input(window, cx);
        }
    }

    pub(crate) fn stash_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let marked = self
            .stash_text()
            .is_some_and(|input| input.composition().is_some());
        match key.key.as_str() {
            "tab" if marked => self.commit_composition(),
            "tab" => self
                .git
                .stash
                .form
                .as_mut()
                .unwrap()
                .model
                .tab(key.modifiers.shift),
            "enter" | "escape" | "space" => {
                if key.key == "space" && self.stash_text().is_some() {
                    return false;
                }
                let effect = self
                    .git
                    .stash
                    .form
                    .as_mut()
                    .unwrap()
                    .model
                    .key(&key.key, marked);
                match effect {
                    Some(FormEffect::Submit) => self.create_stash(window, cx),
                    Some(FormEffect::Close) => self.close_stash_dialog(window, cx),
                    None if marked && key.key == "escape" => self.clear_composition(),
                    None if marked => self.commit_composition(),
                    None => {}
                }
            }
            _ if self.stash_text().is_some() => {
                let handled = self.line_input_key(event, cx);
                if handled {
                    window.notify_text_input_changed(&self.focus_handle);
                }
                return handled || key.modifiers.platform || key.modifiers.control;
            }
            _ => return true,
        }
        self.refresh_stash_input(window, cx);
        true
    }

    fn create_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.stash_available() || self.save_batch.is_some() {
            return;
        }
        self.commit_composition();
        let Some(form) = &self.git.stash.form else {
            return;
        };
        let message = form.model.message.text();
        let options = form.model.options();
        self.close_stash_dialog(window, cx);
        self.show_git_tab(Tab::Stash, window, cx);
        self.save_vcs_worktree(
            Box::new(move |this, _| {
                this.git_write(
                    "Creating stash…",
                    true,
                    move |repo, _, cancel| repo.stash_push_cancellable(&message, options, cancel),
                    |this, result, _| {
                        if let Ok(stash) = result {
                            this.git.state.result_line = Some(if stash.is_some() {
                                "Stash created".into()
                            } else {
                                "No changes to stash".into()
                            });
                        }
                    },
                );
            }),
            cx,
        );
        if let Some(batch) = &mut self.save_batch {
            batch.purpose = SavePurpose::CreateStash;
        }
    }

    pub(crate) fn sync_stash_visibility(&mut self, cx: &mut Context<Self>) {
        let shown =
            self.git_tab_showing(Tab::Stash) && matches!(self.git.state.repo, Repo::Ready(_));
        if shown == self.git.stash.shown {
            return;
        }
        self.git.stash.shown = shown;
        if shown {
            self.load_stashes(cx);
            self.load_stash_files(cx);
        } else {
            for read in [&self.git.stash.list_read, &self.git.stash.file_read]
                .into_iter()
                .flatten()
            {
                read.cancel();
            }
        }
    }

    // This is a refresh of the visible stack, including after writes. It does not
    // analyze or index the repository in the background.
    pub(crate) fn load_stashes(&mut self, cx: &mut Context<Self>) {
        if self.git_tab_showing(Tab::Stash) && matches!(self.git.state.repo, Repo::Ready(_)) {
            self.git.stash.reload = true;
            self.read_stashes(cx);
        }
    }

    fn read_stashes(&mut self, cx: &mut Context<Self>) {
        let stash = &self.git.stash;
        if !self.git_tab_showing(Tab::Stash)
            || !matches!(self.git.state.repo, Repo::Ready(_))
            || !stash.reload
            || stash.list_read.is_some()
        {
            return;
        }
        let Some(session) = &self.git.session else {
            return;
        };
        let repo = Arc::clone(&session.repo);
        self.git.stash.reload = false;
        self.git.stash.list_read = self.git_read_cancellable(
            |repo, cancel| repo.stash_list_cancellable(cancel),
            move |this, outcome, cx| {
                if !this
                    .git
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(&session.repo, &repo))
                {
                    return;
                }
                let stash = &mut this.git.stash;
                stash.list_read = None;
                match outcome {
                    ReadOutcome::Done(Ok(rows)) => {
                        let previous = stash.list.selected().map(|row| row.oid.clone());
                        stash.list.adopt(rows);
                        stash.error = None;
                        if previous.as_deref() != stash.list.selected().map(|row| row.oid.as_str())
                            || stash
                                .list
                                .changes
                                .as_ref()
                                .is_some_and(|(_, files)| files.is_err())
                        {
                            this.reset_stash_files();
                            this.load_stash_files(cx);
                        }
                    }
                    ReadOutcome::Done(Err(error)) => stash.error = Some(error.to_string()),
                    ReadOutcome::Dropped | ReadOutcome::Cancelled => stash.reload = true,
                }
                this.read_stashes(cx);
                cx.notify();
            },
            cx,
        );
        cx.notify();
    }

    fn reset_stash_files(&mut self) {
        let stash = &mut self.git.stash;
        if let Some(cancel) = stash.file_read.take() {
            cancel.cancel();
        }
        stash.file_generation = stash.file_generation.wrapping_add(1);
        stash.list.changes = None;
        stash.selected_file = None;
        stash.files_scroll = Default::default();
    }

    pub(crate) fn select_stash(&mut self, index: usize, cx: &mut Context<Self>) {
        let list = &mut self.git.stash.list;
        if index < list.rows.len() && list.selected != Some(index) {
            list.selected = Some(index);
            self.reset_stash_files();
        }
        self.load_stash_files(cx);
        cx.notify();
    }

    fn load_stash_files(&mut self, cx: &mut Context<Self>) {
        let stash = &self.git.stash;
        if !self.git_tab_showing(Tab::Stash)
            || !matches!(self.git.state.repo, Repo::Ready(_))
            || stash.file_read.is_some()
            || stash.list.changes.is_some()
        {
            return;
        }
        let (Some(entry), Some(session)) = (stash.list.selected(), &self.git.session) else {
            return;
        };
        let oid = entry.oid.clone();
        let read_oid = oid.clone();
        let repo = Arc::clone(&session.repo);
        let generation = stash.file_generation;
        #[cfg(test)]
        let before_read = self.git.stash.before_file_read.take();
        self.git.stash.file_read = self.git_read_cancellable(
            move |repo, cancel| {
                #[cfg(test)]
                if let Some(before_read) = before_read {
                    before_read();
                }
                repo.stash_changes(&read_oid, cancel)
            },
            move |this, outcome, cx| {
                if !this
                    .git
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(&session.repo, &repo))
                    || this.git.stash.file_generation != generation
                {
                    return;
                }
                this.git.stash.file_read = None;
                match outcome {
                    ReadOutcome::Done(result) => {
                        this.git.stash.list.changes =
                            Some((oid, result.map_err(|error| error.to_string())));
                    }
                    ReadOutcome::Dropped | ReadOutcome::Cancelled => this.load_stash_files(cx),
                }
                cx.notify();
            },
            cx,
        );
    }

    pub(crate) fn apply_stash(&mut self, cx: &mut Context<Self>) {
        self.restore_stash(false, cx);
    }

    pub(crate) fn pop_stash(&mut self, cx: &mut Context<Self>) {
        self.restore_stash(true, cx);
    }

    fn restore_stash(&mut self, pop: bool, cx: &mut Context<Self>) {
        let Some(entry) = self
            .git
            .stash
            .list
            .selected()
            .filter(|_| self.stash_available())
        else {
            return;
        };
        let oid = entry.oid.clone();
        self.git_write(
            if pop {
                "Popping stash…"
            } else {
                "Applying stash…"
            },
            false,
            move |repo, _, cancel| {
                if pop {
                    let result = repo.stash_pop_cancellable(&oid, cancel)?;
                    Ok((result.apply, result.drop_error))
                } else {
                    Ok::<_, GitError>((repo.stash_apply_cancellable(&oid, cancel)?, None))
                }
            },
            move |this, result, cx| match result {
                Ok((ApplyOutcome::Conflicted(paths), _)) => {
                    let body = paths
                        .iter()
                        .map(|path| {
                            match &this.git.state.repo {
                                Repo::Ready(ready) => this.git_display_path(&ready.worktree, path),
                                _ => path.clone(),
                            }
                            .display()
                            .to_string()
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    this.stash_notice("Stash has conflicts", body, cx);
                }
                Ok((ApplyOutcome::Clean, Some(error))) => {
                    let body = match error {
                        StashDropError::Stale { restored, dropped } => {
                            GitError::StaleStash { restored, dropped }.to_string()
                        }
                        StashDropError::Other(message) => message,
                    };
                    this.stash_notice("Stash applied, but drop failed", body, cx);
                }
                Ok((ApplyOutcome::Clean, None)) => {
                    this.git.state.result_line =
                        Some(if pop { "Stash popped" } else { "Stash applied" }.into());
                }
                Err(error) => {
                    let body = this
                        .git
                        .state
                        .result_line
                        .clone()
                        .unwrap_or_else(|| error.to_string());
                    this.stash_notice(
                        if pop {
                            "Could not pop stash"
                        } else {
                            "Could not apply stash"
                        },
                        body,
                        cx,
                    );
                }
            },
        );
        cx.notify();
    }

    fn stash_notice(&mut self, title: &str, body: String, cx: &mut Context<Self>) {
        self.git.state.result_line = Some(format!("{title}. {body}"));
        if !self.action_context().dialog_open {
            self.replace_dialog(Some(Dialog::notice(title.into(), body)));
        }
        cx.notify();
    }

    pub(crate) fn request_drop_stash(&mut self, cx: &mut Context<Self>) {
        if self.action_context().dialog_open || !self.stash_available() {
            return;
        }
        let Some(entry) = self.git.stash.list.selected() else {
            return;
        };
        let dialog = Dialog::drop_stash(&StashList::row_label(entry));
        self.git.stash.pending_drop = Some(entry.oid.clone());
        self.replace_dialog(Some(dialog));
        cx.notify();
    }

    pub(crate) fn respond_drop_stash(&mut self, choice: Choice, cx: &mut Context<Self>) -> bool {
        if !self.dialog.as_ref().is_some_and(Dialog::is_stash_drop) {
            return false;
        }
        self.replace_dialog(None);
        let pending = self.git.stash.pending_drop.take();
        if choice == Choice::DropStash
            && self.stash_available()
            && let Some(oid) = pending
        {
            self.git_write(
                "Dropping stash…",
                false,
                move |repo, _, cancel| repo.stash_drop_cancellable(&oid, cancel),
                |this, result, cx| match result {
                    Ok(()) => this.git.state.result_line = Some("Stash dropped".into()),
                    Err(error) => this.stash_notice("Could not drop stash", error.to_string(), cx),
                },
            );
        }
        cx.notify();
        true
    }

    pub(crate) fn git_stash_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let stash = &self.git.stash;
        let enabled = stash.list.selected().is_some() && self.stash_available();
        let activity = self.git.state.activity.as_ref();
        let status = activity.map(|activity| activity.title.as_str()).or(self
            .git
            .state
            .result_line
            .as_deref());
        let tools = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(length(s.space.step_2))
            .p(length(s.space.step_2))
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .child(
                button("stash-apply", "Apply", enabled, false, a).when(enabled, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.apply_stash(cx)))
                }),
            )
            .child(
                button("stash-pop", "Pop", enabled, false, a).when(enabled, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.pop_stash(cx)))
                }),
            )
            .child(
                button("stash-drop", "Drop…", enabled, false, a).when(enabled, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.request_drop_stash(cx)))
                }),
            )
            .when_some(status, |el, status| {
                el.child(
                    div()
                        .text_color(color(c.text_secondary))
                        .text_ellipsis()
                        .child(status.to_owned()),
                )
            })
            .when(
                activity.is_some_and(|activity| activity.cancellable),
                |el| {
                    el.child(
                        button("stash-cancel-write", "Cancel", true, false, a)
                            .on_click(cx.listener(|this, _, _, _| this.cancel_git_write())),
                    )
                },
            );
        let list = if stash.list.rows.is_empty() || stash.error.is_some() {
            let message = stash.error.as_deref().unwrap_or_else(|| {
                if stash.list_read.is_some() || !stash.shown {
                    "Loading stashes…"
                } else {
                    "No stashes"
                }
            });
            stash_message(message, a)
        } else {
            uniform_list(
                "git-stash-stack",
                stash.list.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|index| {
                            let list = &this.git.stash.list;
                            let entry = list.rows.get(index)?;
                            let a = cx.global::<ThemeAdapter>();
                            let selected = list.selected == Some(index);
                            let oid = entry.oid.clone();
                            Some(
                                stash_row("git-stash-row", index, selected, a)
                                    .debug_selector(move || format!("git-stash-row-{index}"))
                                    .child(div().text_ellipsis().child(StashList::row_label(entry)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(index) = this
                                            .git
                                            .stash
                                            .list
                                            .rows
                                            .iter()
                                            .position(|entry| entry.oid == oid)
                                        {
                                            this.focus_tool_window(ToolWindowId::Git, window, cx);
                                            this.select_stash(index, cx);
                                        }
                                    })),
                            )
                        })
                        .collect()
                }),
            )
            .size_full()
            .track_scroll(&stash.scroll)
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(tools)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .child(div().flex_1().min_w(length(s.space.step_0)).child(list))
                    .when(!stash.list.rows.is_empty(), |el| {
                        el.child(self.stash_files_view(a, cx))
                    }),
            )
            .into_any_element()
    }

    fn stash_files_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> impl IntoElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let stash = &self.git.stash;
        let content = match &stash.list.changes {
            Some((_, Ok(files))) if !files.is_empty() => uniform_list(
                "git-stash-files",
                files.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    let Some((oid, Ok(files))) = &this.git.stash.list.changes else {
                        return Vec::new();
                    };
                    range
                        .filter_map(|index| {
                            let file = files.get(index)?;
                            Some(this.stash_file_row(
                                oid.clone(),
                                index,
                                file,
                                cx.global::<ThemeAdapter>(),
                                cx,
                            ))
                        })
                        .collect()
                }),
            )
            .size_full()
            .track_scroll(&stash.files_scroll)
            .into_any_element(),
            Some((_, Ok(_))) => stash_message("No stashed files", a),
            Some((_, Err(error))) => stash_message(error, a),
            None if stash.list.selected().is_some() => stash_message("Loading stashed files…", a),
            None => stash_message("Select a stash", a),
        };
        div()
            .w(length(s.metric.commit_list_width))
            .max_w(relative(0.5))
            .min_w(length(s.space.step_0))
            .border_l(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .overflow_hidden()
            .child(content)
    }

    fn stash_file_row(
        &self,
        oid: String,
        index: usize,
        file: &ChangedFile,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = &a.theme.color;
        let s = &a.scales;
        let path = match &self.git.state.repo {
            Repo::Ready(ready) => self.git_display_path(&ready.worktree, &file.path),
            _ => file.path.clone(),
        }
        .display()
        .to_string();
        let (symbol, ink) = match file.change {
            PathChange::Added => ("A", c.git_added),
            PathChange::Deleted => ("D", c.git_deleted),
            PathChange::Renamed => ("R", c.git_modified),
            PathChange::Copied => ("C", c.git_modified),
            PathChange::Modified => ("M", c.git_modified),
        };
        let selector = format!("git-stash-file-{path}");
        stash_row(
            "git-stash-file",
            index,
            self.git.stash.selected_file == Some(index),
            a,
        )
        .debug_selector(move || selector.clone())
        .child(div().text_color(color(ink)).child(symbol))
        .child(
            div()
                .flex_1()
                .min_w(length(s.space.step_0))
                .text_ellipsis()
                .child(path),
        )
        // Only entries from the stash's untracked parent have no left revision.
        .when(file.left.is_none(), |el| {
            el.child(
                div()
                    .debug_selector(|| "git-stash-untracked".into())
                    .flex_shrink_0()
                    .rounded(length(s.radius.xs))
                    .px(length(s.space.step_1))
                    .bg(color(c.fill_active))
                    .text_color(color(c.text_secondary))
                    .text_size(length(s.typography.ui_sm.size))
                    .child("Untracked"),
            )
        })
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let Some((active, Ok(files))) = &this.git.stash.list.changes else {
                return;
            };
            if *active != oid {
                return;
            }
            let Some(file) = files.get(index) else {
                return;
            };
            this.git.stash.selected_file = Some(index);
            if event.click_count() == 2 {
                let file = file.clone();
                this.focus_editor(window, cx);
                this.open_revision_diff(&file, cx);
            } else {
                this.focus_tool_window(ToolWindowId::Git, window, cx);
            }
            cx.notify();
        }))
    }

    pub(crate) fn render_stash_dialog(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let form = self
            .git
            .stash
            .form
            .as_ref()
            .filter(|_| self.dialog.is_none())?;
        let s = &a.scales;
        let c = &a.theme.color;
        let controls = [
            (
                FormFocus::KeepIndex,
                "stash-keep-index",
                "Keep index",
                form.model.keep_index,
            ),
            (
                FormFocus::IncludeUntracked,
                "stash-include-untracked",
                "Include untracked",
                form.model.include_untracked,
            ),
        ]
        .into_iter()
        .map(|(focus, id, label, checked)| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .gap(length(s.space.step_2))
                .p(length(s.space.step_1))
                .rounded(length(s.radius.sm))
                .border(length(s.border.hairline))
                .border_color(color(if form.model.focus == focus {
                    c.focus_ring
                } else {
                    c.surface_overlay
                }))
                .cursor_pointer()
                .hover(|style| style.bg(color(c.fill_hover)))
                .child(checkbox(
                    "stash-checkbox",
                    if checked { Check::On } else { Check::Off },
                    true,
                    a,
                ))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.commit_composition();
                    let form = &mut this.git.stash.form.as_mut().unwrap().model;
                    form.focus = focus;
                    form.key("space", false);
                    this.refresh_stash_input(window, cx);
                }))
        });
        let ready = self.stash_available();
        let cancel = button(
            "stash-form-cancel",
            "Cancel",
            true,
            form.model.focus == FormFocus::Cancel,
            a,
        )
        .on_click(cx.listener(|this, _, window, cx| this.close_stash_dialog(window, cx)));
        let create = div()
            .id("stash-create")
            .debug_selector(|| "stash-create".into())
            .h(length(s.metric.toolbar_button_height))
            .flex()
            .items_center()
            .px(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if form.model.focus == FormFocus::Create {
                c.focus_ring
            } else if ready {
                c.accent_base
            } else {
                c.border_subtle
            }))
            .text_color(color(if ready {
                c.text_on_accent
            } else {
                c.text_disabled
            }))
            .when(ready, |el| {
                el.cursor_pointer()
                    .bg(color(c.accent_base))
                    .hover(|style| style.bg(color(c.accent_hover)))
                    .on_click(cx.listener(|this, _, window, cx| this.create_stash(window, cx)))
            })
            .child("Create Stash");
        let panel = div()
            .id("stash-dialog")
            .debug_selector(|| "stash-dialog".into())
            .w(length(s.metric.dialog_width))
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
                    .child(ActionId::StashChanges.spec().title.trim_end_matches('…')),
            )
            .child(
                div()
                    .text_color(color(c.text_secondary))
                    .child("Stash changes across the whole worktree."),
            )
            .child(self.stash_message_field(a, cx))
            .children(controls)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(length(s.space.step_2))
                    .child(cancel)
                    .child(create),
            );
        Some(
            div()
                .id("stash-scrim")
                .absolute()
                .inset(length(s.space.step_0))
                .size_full()
                .occlude()
                .bg(color(c.surface_scrim))
                .flex()
                .items_center()
                .justify_center()
                .p(length(s.space.step_4))
                .child(panel)
                .into_any_element(),
        )
    }

    fn stash_message_field(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        div()
            .id("stash-message")
            .debug_selector(|| "stash-message".into())
            .h(length(s.metric.form_field_height))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if self.stash_text().is_some() {
                c.focus_ring
            } else {
                c.border_default
            }))
            .bg(color(c.surface_editor))
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let index = this.character_index_for_point(event.position, window, cx);
                    this.commit_composition();
                    let form = &mut this.git.stash.form.as_mut().unwrap().model;
                    form.focus = FormFocus::Message;
                    if let Some(index) = index {
                        let input = &mut form.message;
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    }
                    this.refresh_stash_input(window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let result = owner.update(cx, |view, cx| {
                            let form = view.git.stash.form.as_ref()?;
                            let input = &form.model.message;
                            let focused = view.stash_text().is_some();
                            let painted = paint_query(
                                view,
                                QueryPaint {
                                    input,
                                    placeholder: "Message (optional)",
                                    scroll: &form.scroll,
                                    target: Target::LineInput {
                                        session: 0,
                                        revision: input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            if focused {
                                view.input.line_bounds = Some(painted);
                                Some((view.focus_handle.clone(), painted))
                            } else {
                                None
                            }
                        });
                        if let Some((focus, bounds)) = result {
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
    }
}

fn stash_message(message: &str, a: &ThemeAdapter) -> AnyElement {
    let selector = format!("git-empty-{message}");
    div()
        .debug_selector(move || selector.clone())
        .p(length(a.scales.space.step_2))
        .text_color(color(a.theme.color.text_muted))
        .child(message.to_owned())
        .into_any_element()
}

fn stash_row(id: &'static str, index: usize, selected: bool, a: &ThemeAdapter) -> Stateful<Div> {
    let c = &a.theme.color;
    git_commit_row(a)
        .id((id, index))
        .cursor_pointer()
        .when(selected, |row| row.bg(color(c.fill_selected)))
        .when(!selected, |row| {
            row.hover(|style| style.bg(color(c.fill_hover)))
        })
}
